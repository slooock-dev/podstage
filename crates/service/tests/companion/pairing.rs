//! A waiting pairing, on the service and in the tray.

use super::*;

#[test]
fn test_a_waiting_pairing_is_seen_while_watched() {
    covers!("F-DEV-12", "R-UI-03");
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    let companion = svc.shared().companion.clone();
    let asked = || rig.head(|h| h.requests().iter().any(|r| r == "pair.pending"));
    rig.head(|h| {
        h.pending_with(tablet_waits());
    });
    // Nobody shows it: the head is not asked.
    std::thread::sleep(Duration::from_millis(300));
    assert!(!asked());
    assert!(companion.pairing().is_empty());

    companion.watch_pairing();
    until("the waiting pairing", || !companion.pairing().is_empty());
    rig.head(|h| h.pending_with(Vec::new()));
    until("no pairing", || companion.pairing().is_empty());

    // A head that is gone has nobody waiting.
    rig.head(|h| {
        h.pending_with(tablet_waits());
    });
    until("the waiting pairing", || !companion.pairing().is_empty());
    companion.set_up(false);
    assert!(companion.pairing().is_empty());
    // An ask that was in flight when the head went down sets it again.
    companion.set_pairing(vec![PendingPairing {
        request: "r1".to_owned(),
        name: "tablet".to_owned(),
        address: "192.168.1.50".to_owned(),
        since: 1,
    }]);
    until("the cleared pairing", || companion.pairing().is_empty());
}

/// How often the head was asked which pairings wait.
fn asks(rig: &Rig) -> usize {
    rig.head(|h| h.requests().iter().filter(|r| *r == "pair.pending").count())
}

fn tablet_waits() -> Vec<Pending> {
    vec![waiting("r1", "tablet", "192.168.1.50")]
}

#[test]
fn test_no_answer_keeps_the_pairing_and_backs_off() {
    covers!("F-DEV-12");
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    let companion = svc.shared().companion.clone();
    rig.head(|h| h.pending_with(tablet_waits()));
    companion.watch_pairing();
    until("the waiting pairing", || !companion.pairing().is_empty());

    rig.head(|h| h.drop_pending(true));
    let before = asks(&rig);
    // 30 ticks: without a backoff, as many asks.
    std::thread::sleep(Duration::from_millis(1500));
    let failed = asks(&rig) - before;
    assert!((2..10).contains(&failed), "{failed} asks");
    assert!(
        !companion.pairing().is_empty(),
        "no answer is not an empty list"
    );

    rig.head(|h| {
        h.pending_with(Vec::new());
        h.drop_pending(false);
    });
    until("the answered empty list", || companion.pairing().is_empty());
}

/// The tray's logic on the rig's service, its outputs recorded.
pub(crate) struct Tray {
    seen: Recorder,
    events: Option<mpsc::Sender<Event>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Tray {
    pub(crate) fn start(svc: &Running) -> Tray {
        let seen = Recorder::default();
        let (events, rx) = mpsc::channel(4);
        let (shared, out) = (svc.shared().clone(), seen.clone());
        let doctor: Doctor = Arc::new(|_| Checked::default());
        let thread = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(drive(shared, "en".to_owned(), doctor, out, rx));
        });
        let tray = Tray {
            seen,
            events: Some(events),
            thread: Some(thread),
        };
        // The first read and the one after the doctor: nothing else makes
        // the tray read from here on.
        until("the tray", || tray.seen.0.lock().unwrap().models.len() >= 2);
        tray
    }

    fn shows_pairing(&self) -> bool {
        let seen = self.seen.0.lock().unwrap();
        seen.models
            .last()
            .is_some_and(|(_, m)| m.find(&format!("{PAIR}:r1")).is_some())
    }

    /// The tooltip of the last model.
    pub(crate) fn tooltip(&self) -> String {
        let seen = self.seen.0.lock().unwrap();
        seen.models
            .last()
            .map_or_else(String::new, |(_, m)| m.tooltip.clone())
    }

    pub(crate) fn told(&self) -> Vec<String> {
        let seen = self.seen.0.lock().unwrap();
        seen.notices.iter().map(|n| n.body.clone()).collect()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.events.take();
        if let Some(thread) = self.thread.take()
            && !std::thread::panicking()
        {
            until("the tray's end", || thread.is_finished());
        }
    }
}

#[test]
fn test_the_tray_shows_a_pairing_the_head_holds() {
    covers!("F-DEV-12", "F-TRY-01");
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    let tray = Tray::start(&svc);
    assert!(!tray.shows_pairing());

    rig.head(|h| h.pending_with(tablet_waits()));
    until("the tray's entry", || tray.shows_pairing());
    assert_eq!(
        tray.told(),
        ["192.168.1.50 (name: \"tablet\"): Moonlight device waiting for a PIN"]
    );
    rig.head(|h| h.pending_with(Vec::new()));
    until("the entry gone", || !tray.shows_pairing());
    assert_eq!(tray.told().len(), 1);
}

#[test]
fn test_a_pairing_waiting_at_tray_start_is_shown_not_told() {
    covers!("F-DEV-12");
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    let companion = svc.shared().companion.clone();
    rig.head(|h| h.pending_with(tablet_waits()));
    companion.watch_pairing();
    until("the waiting pairing", || !companion.pairing().is_empty());

    let tray = Tray::start(&svc);
    assert!(tray.shows_pairing());
    assert!(tray.told().is_empty(), "{:?}", tray.told());
}

#[test]
fn test_the_tray_lists_each_waiting_device_and_tells_once() {
    covers!("F-DEV-12", "F-TRY-01");
    let rig = Rig::new(CONFIG);
    let svc = rig.serve();
    rig.serving(&svc);
    let tray = Tray::start(&svc);
    rig.head(|h| h.pending_with(tablet_waits()));
    until("the first", || tray.told().len() == 1);
    // A second request of the same name is its own entry, and no notice.
    rig.head(|h| {
        let mut both = tablet_waits();
        both.push(waiting("r2", "tablet", "192.0.2.66"));
        h.pending_with(both);
    });
    until("the second entry", || {
        let seen = tray.seen.0.lock().unwrap();
        let model = &seen.models.last().unwrap().1;
        model.find(&format!("{PAIR}:r2")).is_some()
    });
    assert_eq!(tray.told().len(), 1);
}
