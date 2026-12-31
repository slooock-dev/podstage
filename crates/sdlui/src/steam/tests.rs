use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Mutex, MutexGuard};

use podstage_testkit::covers;
use x11rb::protocol::xproto::{PropertyNotifyEvent, Screen, Setup};
use x11rb::rust_connection::DefaultStream;
use x11rb::x11_utils::Serialize;

use super::*;

const ROOT: Window = 0x1234;
/// The atoms of [`INPUT`] and [`SHOWN`] on the server below.
const ATOMS: [Atom; 2] = [101, 102];
const OTHER: Atom = 103;

/// What the client asked, and gamescope's properties. `None`: not there.
#[derive(Default)]
struct Told {
    requests: Vec<Vec<u8>>,
    apps: [Option<Vec<u32>>; 2],
}

/// An X server as far as the watch goes: atoms, properties, news of them.
struct Server {
    told: Arc<Mutex<Told>>,
    out: UnixStream,
}

impl Server {
    fn start(apps: [Option<Vec<u32>>; 2]) -> (Server, RustConnection) {
        let (ours, theirs) = UnixStream::pair().expect("a socket pair");
        let told = Arc::new(Mutex::new(Told {
            requests: Vec::new(),
            apps,
        }));
        let server = Server {
            told: told.clone(),
            out: ours.try_clone().expect("the socket"),
        };
        thread::spawn(move || serve(ours, &told));
        let (stream, _) = DefaultStream::from_unix_stream(theirs).expect("a stream");
        let conn = RustConnection::connect_to_stream(stream, 0).expect("a connection");
        (server, conn)
    }

    fn told(&self) -> MutexGuard<'_, Told> {
        self.told.lock().expect("the lock")
    }

    /// gamescope writes a property.
    fn put(&mut self, at: usize, app: Vec<u32>) {
        let mut told = self.told();
        told.apps[at] = Some(app);
        let sequence = told.requests.len() as u16;
        drop(told);
        self.news(ATOMS[at], sequence);
    }

    fn news(&mut self, atom: Atom, sequence: u16) {
        let event = PropertyNotifyEvent {
            response_type: 28,
            sequence,
            window: ROOT,
            atom,
            ..Default::default()
        };
        self.out
            .write_all(&<[u8; 32]>::from(event))
            .expect("an event");
    }
}

fn serve(mut stream: UnixStream, told: &Mutex<Told>) {
    let mut hello = [0; 12];
    stream.read_exact(&mut hello).expect("the hello");
    let mut setup = Setup {
        status: 1,
        protocol_major_version: 11,
        resource_id_base: 0x20_0000,
        resource_id_mask: 0x1f_ffff,
        maximum_request_length: 0xffff,
        roots: vec![Screen {
            root: ROOT,
            ..Default::default()
        }],
        ..Default::default()
    };
    setup.length = ((setup.serialize().len() - 8) / 4) as u16;
    stream.write_all(&setup.serialize()).expect("the setup");
    let mut head = [0; 4];
    while stream.read_exact(&mut head).is_ok() {
        let mut request = head.to_vec();
        request.resize(usize::from(u16::from_le_bytes([head[2], head[3]])) * 4, 0);
        stream.read_exact(&mut request[4..]).expect("a request");
        let mut told = told.lock().expect("the lock");
        told.requests.push(request.clone());
        let mut reply = vec![1, 0];
        reply.extend((told.requests.len() as u16).to_le_bytes());
        reply.resize(32, 0);
        match request[0] {
            // InternAtom
            16 => {
                let name = &request[8..][..usize::from(request[4])];
                let at = [INPUT, SHOWN].iter().position(|n| *n == name);
                reply[8..12].copy_from_slice(&at.map_or(0, |at| ATOMS[at]).to_le_bytes());
            }
            // GetProperty
            20 => {
                let atom = Atom::from_le_bytes(request[8..12].try_into().expect("four bytes"));
                let at = ATOMS
                    .iter()
                    .position(|a| *a == atom)
                    .expect("one of the two");
                if let Some(app) = &told.apps[at] {
                    reply[1] = 32;
                    reply[4] = app.len() as u8;
                    reply[8] = u32::from(AtomEnum::CARDINAL) as u8;
                    reply[16] = app.len() as u8;
                    reply.extend(app.iter().flat_map(|a| a.to_le_bytes()));
                }
            }
            _ => continue,
        }
        stream.write_all(&reply).expect("a reply");
    }
}

fn watch(conn: RustConnection) -> (Gate, Receiver<Focus>) {
    let gate = Gate::with(Focus::Unknown);
    let (own, (tx, rx)) = (gate.clone(), mpsc::channel());
    thread::spawn(move || {
        let Ok(roots) = Roots::on(conn, 0) else {
            return;
        };
        follow(&roots, &own, &|focus, _: &str| {
            let _ = tx.send(focus);
        });
    });
    (gate, rx)
}

#[test]
fn an_overlay_with_the_input_takes_it_from_the_shown_program() {
    covers!("F-PLY-05", "F-CLT-09");
    let next = |rx: &Receiver<Focus>| rx.recv_timeout(podstage_testkit::wait::LIVENESS);
    let (mut server, conn) = Server::start([Some(vec![4000]), Some(vec![4000])]);
    let (gate, rx) = watch(conn);
    assert_eq!(next(&rx), Ok(Focus::Program));
    // The menu opens over the program, another property changes, it closes.
    server.put(0, vec![769]);
    assert_eq!(next(&rx), Ok(Focus::Steam));
    assert_eq!(gate.now(), Focus::Steam);
    let sequence = server.told().requests.len() as u16;
    server.news(OTHER, sequence);
    server.put(0, vec![4000]);
    assert_eq!(next(&rx), Ok(Focus::Program));
    // A window without an app holds the input: still not the program.
    server.put(0, vec![]);
    assert_eq!(next(&rx), Ok(Focus::Steam));
    // Nothing shown, nothing has the input.
    server.put(1, vec![]);
    assert_eq!(next(&rx), Ok(Focus::Program));

    // Nothing was written: atoms only looked up, properties read and not
    // deleted, one event mask of our own.
    for r in &server.told().requests {
        match r[0] {
            16 => assert_eq!(r[1], 1, "an atom that is not there stays so"),
            20 => assert_eq!(r[1], 0, "a read property stays"),
            2 => {
                let words = |at: usize| u32::from_le_bytes(r[at..at + 4].try_into().expect("word"));
                assert_eq!((words(8), words(12)), (0x800, 0x40_0000), "an event mask");
            }
            other => panic!("request {other}"),
        }
    }
}

#[test]
fn a_display_without_the_properties_is_not_followed() {
    covers!("F-PLY-05");
    let (_server, conn) = Server::start([None, None]);
    assert!(matches!(Roots::on(conn, 0), Err(Lost::NoProperties)));
}

/// A connect that hangs or fails is the thread's: the caller has its answer
/// at once.
#[test]
fn a_missing_display_says_nothing() {
    covers!("F-PLY-05");
    let gate = Gate::watch(vec![":65000".to_owned()], |_, _| {});
    assert_eq!(gate.now(), Focus::Unknown);
    assert_eq!(Gate::open().now(), Focus::Program);
}

#[test]
fn a_virtual_pad_is_told_from_the_controller_behind_it() {
    covers!("F-PLY-05", "F-CLT-09");
    let deck = Traits {
        vendor: VALVE,
        product: DECK,
        touchpads: 2,
        accel: true,
        gyro: true,
        ..Traits::default()
    };
    // SDL gives it the Deck's ids where Steam says what it stands for.
    let named = Traits {
        steam_handle: true,
        touchpads: 0,
        ..deck
    };
    let plain = Traits {
        vendor: VALVE,
        product: VIRTUAL,
        ..Traits::default()
    };
    let of_sony = Traits {
        vendor: 0x054c,
        product: 0x0ce6,
        ..named
    };
    let sony = Traits {
        steam_handle: false,
        touchpads: 1,
        ..of_sony
    };
    assert_eq!(deck.origin(), Origin::RawSteam);
    assert_eq!(sony.origin(), Origin::Other);
    for pad in [named, plain, of_sony] {
        assert_eq!(pad.origin(), Origin::Virtual, "{pad:?}");
    }
    assert!(named.stands_for(&deck) && plain.stands_for(&deck));
    assert!(!of_sony.stands_for(&deck), "another controller's");
    assert!(!deck.stands_for(&deck) && !named.stands_for(&named));
    for (pads, only) in [
        (&[named][..], true),
        (&[plain, sony], true),
        (&[named, deck], false),
        (&[of_sony, sony], false),
        (&[], false),
    ] {
        assert_eq!(only_steams(pads), only, "{pads:?}");
    }
    // The client's own screens: one pad of the two, none in Steam's menu but
    // the one Steam holds back itself.
    use Focus::{Program, Steam, Unknown};
    for (pad, beside, focus, hears) in [
        (named, &[named][..], Steam, true),
        (named, &[named, deck], Program, false),
        (named, &[named, sony], Program, true),
        (deck, &[named, deck], Program, true),
        (deck, &[deck], Unknown, true),
        (deck, &[deck], Steam, false),
        (sony, &[sony], Steam, false),
    ] {
        assert_eq!(heard(&pad, beside, focus), hears, "{pad:?} {focus:?}");
    }
}

/// What Steam gives a program on a Deck, seen in Gaming Mode: the low four
/// bits are the controllers Steam Input takes.
#[test]
fn steam_says_when_its_input_is_off() {
    covers!("F-PLY-05");
    let off = |value: Option<&str>| {
        input_off(|name| {
            assert_eq!(name, "EnableConfiguratorSupport");
            value.map(str::to_owned)
        })
    };
    assert!(off(Some("4096")) && off(Some("0")));
    assert!(!off(Some("4111")) && !off(Some("4098")));
    // Not started by Steam, or by one that says something else.
    assert!(!off(None) && !off(Some("")) && !off(Some("no")));
}

#[test]
fn only_the_decks_controller_leaves_steams_list() {
    covers!("F-PLY-05");
    let steams =
        "0x2808/0x1015,0x28de/0x1142,0x28de/0x1205,0x28DE/0x1205,0x28de/0x1220,0x0f0d/0x0196";
    let left = "0x2808/0x1015,0x28de/0x1142,0x28de/0x1220,0x0f0d/0x0196";
    assert_eq!(without_deck(steams), left);
    assert_eq!(without_deck(left), left);
    assert_eq!(without_deck("0x28de/0x1205"), "");
}
