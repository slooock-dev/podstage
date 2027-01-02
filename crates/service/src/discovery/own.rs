//! The own mDNS responder's task and sockets: it runs while avahi does not
//! and answers for the records the handle wants, as [`super::responder`]
//! says. It reads what is wanted itself, so it holds on while the bus
//! connection is away.
//!
//! One socket per interface of the local network, bound to the group on
//! that interface: UDP 5353 is shared with every other program that shares
//! it, no unicast packet arrives (one from outside the network could only
//! be unicast), and an answer leaves where its query came in. A program
//! that holds the port for itself alone is one log line and no answers.
//! The interfaces are read when the handle changes, which the companion
//! does once the host's addresses do; nothing is polled.

use std::ffi::OsString;
use std::io;
use std::net::{SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;

use podstage_core::sys::{self, Link};
use socket2::{Domain, InterfaceIndexOrAddress, Protocol, Socket, Type};
use tokio::io::ReadBuf;
use tokio::net::UdpSocket;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

use super::avahi::Record;
use super::packet::PACKET_MAX;
use super::responder::{Speaker, Wanted, Window};
use super::{Feed, Want, base_name};

/// Packets read a second and link; the rest of a flood is left to the
/// kernel, which drops it. By link, so a container bridge cannot mute the
/// home network.
const HEARD_MAX: u32 = 500;

/// How the service answers mDNS queries itself.
#[derive(Debug, Clone)]
pub struct Responder {
    /// Where queries go: `podstage_client::mdns::GROUP` on a network. An
    /// address that is no group is listened at as it is (a test).
    pub group: SocketAddrV4,
    pub links: Links,
}

/// The interfaces it answers on.
#[derive(Debug, Clone)]
pub enum Links {
    /// Those of the local network, [`sys::local_links`].
    Lan,
    Fixed(Vec<Link>),
}

/// The responder's switch. Dropped, the task ends by itself, its goodbye
/// sent.
pub(crate) struct Own {
    opts: Option<Responder>,
    node: Option<OsString>,
    want: watch::Receiver<Want>,
    up: Arc<AtomicBool>,
    head_up: Arc<AtomicBool>,
    running: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
}

impl Own {
    pub(crate) fn new(opts: Option<Responder>, node: Option<OsString>, feed: &Feed) -> Own {
        Own {
            opts,
            node,
            want: feed.want.clone(),
            up: feed.up.clone(),
            head_up: feed.head_up.clone(),
            running: None,
        }
    }

    pub(super) fn can(&self) -> bool {
        self.opts.is_some()
    }

    pub(super) fn on(&self) -> bool {
        self.running.is_some()
    }

    pub(super) fn start(&mut self) {
        let Some(opts) = self.opts.clone().filter(|_| !self.on()) else {
            return;
        };
        log::info!("avahi does not run, podstage answers mDNS queries for its records itself");
        let (end, ended) = oneshot::channel();
        let task = Task {
            links: opts.links,
            group: opts.group,
            node: self.node.clone(),
            up: self.up.clone(),
            head_up: self.head_up.clone(),
            speaker: Speaker::new(opts.group),
            ears: Vec::new(),
            tried: Vec::new(),
        };
        let running = tokio::spawn(task.run(self.want.clone(), ended));
        self.running = Some((end, running));
    }

    /// Ends it; returns once its goodbye is sent and its sockets are closed.
    pub(crate) async fn stop(&mut self) {
        if let Some((end, task)) = self.running.take() {
            drop(end);
            if let Err(e) = task.await {
                log::error!("the mDNS responder failed: {e}");
            }
        }
    }
}

/// The socket of a link, and until when it is not read.
struct Ear {
    socket: UdpSocket,
    heard: Window,
    deaf: Option<Instant>,
}

impl Ear {
    fn new(socket: UdpSocket) -> Ear {
        Ear {
            socket,
            heard: Window::default(),
            deaf: None,
        }
    }

    /// Counts a packet; not to be read past [`HEARD_MAX`].
    fn hears(&mut self, now: Instant) -> bool {
        self.deaf = self.heard.full(HEARD_MAX, now);
        self.deaf.is_none()
    }
}

struct Task {
    links: Links,
    group: SocketAddrV4,
    node: Option<OsString>,
    up: Arc<AtomicBool>,
    head_up: Arc<AtomicBool>,
    speaker: Speaker,
    /// One per link of the speaker.
    ears: Vec<Ear>,
    /// The links the sockets were last opened for, those without one too.
    tried: Vec<Link>,
}

enum Event {
    Want,
    Due,
    Heard(usize, io::Result<(usize, SocketAddr)>),
}

impl Task {
    async fn run(mut self, mut want: watch::Receiver<Want>, mut ended: oneshot::Receiver<()>) {
        let mut buffer = [0; PACKET_MAX + 1];
        let mut turn = 0;
        want.mark_changed();
        loop {
            let hears_again = self.ears.iter().filter_map(|ear| ear.deaf).min();
            let due = self.speaker.due().into_iter().chain(hears_again).min();
            let event = tokio::select! {
                _ = &mut ended => break,
                changed = want.changed() => match changed {
                    Ok(()) => Event::Want,
                    Err(_) => break,
                },
                () = sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => Event::Due,
                (at, got) = receive(&self.ears, &mut turn, &mut buffer) => Event::Heard(at, got),
            };
            match event {
                Event::Want => {
                    let now = want.borrow_and_update().clone();
                    self.follow(&now).await;
                }
                Event::Due => {}
                Event::Heard(at, got) => {
                    let now = Instant::now();
                    match got {
                        // A failing socket counts too: it is ready at once.
                        _ if !self.ears[at].hears(now) => {}
                        Ok((length, SocketAddr::V4(from))) => {
                            self.speaker.hear(at, &buffer[..length], from, now);
                        }
                        Ok(_) => {}
                        Err(e) => log::debug!("an mDNS socket failed: {e}"),
                    }
                }
            }
            let now = Instant::now();
            for ear in &mut self.ears {
                ear.deaf = ear.deaf.filter(|until| *until > now);
            }
            self.speaker.tick(now);
            self.say().await;
        }
        self.speaker.withdraw(&[]);
        self.say().await;
    }

    /// Brings the record sets and the sockets to what is wanted. Without a
    /// record nothing is open.
    async fn follow(&mut self, want: &Want) {
        let mut wanted: Vec<Wanted> = Vec::new();
        if let Some(port) = want.lan {
            wanted.push((Record::Podstage, base_name(self.node.as_deref()), port));
        }
        if let Some((name, port)) = &want.head {
            wanted.push((Record::Head, name.clone(), *port));
        }
        self.speaker.withdraw(&wanted);
        self.say().await;
        let links = if wanted.is_empty() {
            Vec::new()
        } else {
            self.read_links()
        };
        let fresh = links != self.tried || self.ears.is_empty();
        let opened = fresh.then(|| self.open(links));
        self.speaker.take(&wanted, opened, Instant::now());
    }

    fn read_links(&self) -> Vec<Link> {
        match &self.links {
            Links::Fixed(links) => links.clone(),
            Links::Lan => sys::local_links().unwrap_or_else(|e| {
                log::warn!("the network interfaces do not read, no mDNS answers: {e}");
                Vec::new()
            }),
        }
    }

    /// Opens a socket for each of `links`; those that have one.
    fn open(&mut self, links: Vec<Link>) -> Vec<Link> {
        self.ears.clear();
        self.tried = links;
        let mut opened = Vec::new();
        let mut failed = None;
        for link in &self.tried {
            match socket(link, self.group) {
                Ok(socket) => {
                    self.ears.push(Ear::new(socket));
                    opened.push(link.clone());
                }
                Err(e) => {
                    failed.get_or_insert_with(|| format!("{}: {e}", link.name));
                }
            }
        }
        if let Some(e) = failed {
            log::info!("no mDNS answers on an interface, UDP 5353 cannot be used: {e}");
        }
        opened
    }

    /// Sends what the speaker has to say, then tells whether the records
    /// stand.
    async fn say(&mut self) {
        for datagram in self.speaker.drain() {
            let Some(ear) = self.ears.get(datagram.link) else {
                continue;
            };
            if let Err(e) = ear.socket.send_to(&datagram.packet, datagram.to).await {
                log::debug!("an mDNS packet was not sent: {e}");
            }
        }
        let stands = |record| self.speaker.stands(record);
        self.up.store(stands(Record::Podstage), Ordering::Release);
        self.head_up.store(stands(Record::Head), Ordering::Release);
    }
}

/// The socket of `link`. Without the device it would hear and answer the
/// other links' queries too, with the addresses of this one.
fn socket(link: &Link, group: SocketAddrV4) -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_nonblocking(true)?;
    if group.ip().is_multicast() {
        socket.set_reuse_address(true)?;
        socket.bind_device(Some(link.name.as_bytes()))?;
        socket.set_multicast_ttl_v4(255)?;
        socket.set_ttl_v4(255)?;
    }
    socket.bind(&SocketAddr::V4(group).into())?;
    if group.ip().is_multicast() {
        let at = InterfaceIndexOrAddress::Index(link.index);
        socket.join_multicast_v4_n(group.ip(), &at)?;
    }
    UdpSocket::from_std(socket.into())
}

/// The next packet and the link it came to, each socket in its `turn`: a
/// busy one keeps none of the others waiting. Never without a socket that
/// is read.
async fn receive(
    ears: &[Ear],
    turn: &mut usize,
    buffer: &mut [u8],
) -> (usize, io::Result<(usize, SocketAddr)>) {
    std::future::poll_fn(|cx| {
        for step in 0..ears.len() {
            let at = (*turn + step) % ears.len();
            if ears[at].deaf.is_some() {
                continue;
            }
            let mut read = ReadBuf::new(buffer);
            if let Poll::Ready(got) = ears[at].socket.poll_recv_from(cx, &mut read) {
                *turn = at + 1;
                return Poll::Ready((at, got.map(|from| (read.filled().len(), from))));
            }
        }
        Poll::Pending
    })
    .await
}

#[cfg(test)]
mod tests {
    use podstage_testkit::covers;

    use super::*;

    /// A flood on one link leaves the other one heard.
    #[tokio::test]
    async fn test_packets_are_counted_by_link() {
        covers!("F-SVC-04");
        let mut ears = Vec::new();
        for _ in 0..2 {
            ears.push(Ear::new(UdpSocket::bind("127.0.0.1:0").await.unwrap()));
        }
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (mut turn, mut buffer) = (0, [0; 16]);
        let now = Instant::now();
        assert!((0..HEARD_MAX).all(|_| ears[0].hears(now)));
        assert!(!ears[0].hears(now), "past the limit");
        for (at, text) in [
            (0, b"bridge"),
            (0, b"bridge"),
            (1, b"home 1"),
            (1, b"home 2"),
        ] {
            let to = ears[at].socket.local_addr().unwrap();
            sender.send_to(text, to).await.unwrap();
        }
        for text in [b"home 1", b"home 2"] {
            let (at, got) = receive(&ears, &mut turn, &mut buffer).await;
            assert_eq!((at, &buffer[..got.unwrap().0]), (1, &text[..]));
            assert!(ears[1].hears(now));
        }
        // The next second it is read again.
        ears[0].deaf = None;
        assert_eq!(receive(&ears, &mut turn, &mut buffer).await.0, 0);
        assert!(ears[0].hears(now + std::time::Duration::from_secs(1)));
    }
}
