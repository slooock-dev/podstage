//! How hosts come to a client that knows several, and how they go.

use std::sync::atomic::AtomicUsize;

use podstage_core::run::{Cmd, Outcome, Runner, Stream};
use podstage_remote::screens::HostRow;

use super::*;

#[test]
fn test_a_host_that_forgot_this_device_leaves_the_others_alone() {
    covers!("F-CLT-02", "F-CLT-11");
    let (a, b) = (
        Side::new("pc-a", &["stream-a"]),
        Side::new("pc-b", &["stream-b"]),
    );
    let home = Home::new("");
    let mut c = client(&[&a, &b], &home);
    c.until("both hosts", |a| lines(a) == ["", ""]);
    b.set(REFUSES);
    let gone = "This PC no longer knows this device. Sign in again under Menu, PCs.";
    c.until("the refusal", |a| lines(a) == ["", gone]);
    assert!(matches!(c.app.page, Page::Tiles(_)));
    assert_eq!(c.tile().1.as_deref(), Some("stream-a"));
    let asked = b.host.requests().len();
    c.now += 60_000;
    c.tick(20);
    assert_eq!(
        b.host.requests().len(),
        asked,
        "no poll with a refused token"
    );
    // Its card leads to the sign-in at its address.
    b.set(ANSWERS);
    c.pick(Pick::Pcs);
    let card = c.pc_row(&b);
    c.press_pc(card);
    c.app.act(Action::Confirm);
    let Page::Host(page) = &c.app.page else {
        panic!("the sign-in page");
    };
    assert_eq!(page.address, b.address());
    c.sign_in();
    c.until("both hosts", |a| lines(a) == ["", ""]);
    assert_eq!(names(&c.app), ["pc-b", "pc-a"]);
    assert_eq!(saved(&home).hosts, [a.known()]);
}

#[test]
fn test_another_host_joins_the_first() {
    covers!("F-CLT-02", "F-CLT-11");
    let (a, b) = (
        Side::new("pc-a", &["stream-a"]),
        Side::new("pc-b", &["stream-b"]),
    );
    let home = Home::new("");
    let mut c = client(&[&a], &home);
    c.until("the first host", |a| {
        !a.shown().is_empty() && names(a) == ["pc-a"]
    });
    c.pick(Pick::OtherHost);
    c.type_address(&b);
    c.sign_in();
    c.until("both hosts", |a| lines(a) == ["", ""]);
    let file = saved(&home);
    assert_eq!((&file.host, &*file.token), (&b.host.base, "token-pc-b"));
    assert_eq!(file.hosts, [a.known()]);
    let (_, page) = c.texts();
    in_order(&page, &["pc-b", "stream-b", "pc-a", "stream-a"]);
    a.check_tokens();
    b.check_tokens();
}

#[test]
fn test_a_removed_host_is_gone_with_its_answers() {
    covers!("F-CLT-11", "R-CLT-02");
    let (a, b) = (
        Side::new("pc-a", &["stream-a"]),
        Side::new("pc-b", &["stream-b"]),
    );
    let home = Home::new("");
    let mut c = client(&[&a, &b], &home);
    c.until("both hosts", |a| lines(a) == ["", ""]);
    c.pick(Pick::Pcs);
    let card = c.pc_row(&b);
    c.press_pc(card);
    assert!(matches!(c.app.overlay, Some(Overlay::Pc(_))));
    // The question starts on Cancel.
    c.app.act(Action::Confirm);
    assert!(c.app.overlay.is_none());
    assert_eq!(saved(&home).hosts, [b.known()]);
    c.app.act(Action::Back);
    // Its next answer is on the way while it is removed.
    let before = b.host.requests().len();
    b.set(HANGS);
    c.until("a call to it", |_| b.host.requests().len() > before);
    c.pick(Pick::Pcs);
    c.press_pc(card);
    c.app.act(Action::Move(Dir::Up));
    c.app.act(Action::Confirm);
    assert!(matches!(c.app.page, Page::Tiles(_)), "one is left");
    b.set(REFUSES);
    c.tick(30);
    assert_eq!(names(&c.app), ["pc-a"]);
    assert!(matches!(c.app.page, Page::Tiles(_)));
    let file = saved(&home);
    assert_eq!(
        file,
        ClientState {
            hosts: vec![],
            ..state_of(&[&a], &home)
        }
    );
    let (mut c, page) = c.texts();
    assert!(!page.iter().any(|t| t == "pc-b"));
    // With one host the menu is that of one host again.
    c.app.act(Action::Menu);
    let Some(Overlay::Menu(menu)) = &c.app.overlay else {
        panic!("the menu");
    };
    let picks = [
        Pick::Close,
        Pick::Stream,
        Pick::Pointer,
        Pick::Controller,
        Pick::UpdatePc,
        Pick::OtherHost,
        Pick::SignOut,
        Pick::Quit,
    ];
    assert_eq!(menu.picks, picks);
}

#[test]
fn test_sign_out_is_of_the_selected_host_alone() {
    covers!("F-CLT-07", "F-CLT-11");
    let (a, b) = (
        Side::new("pc-a", &["stream-a"]),
        Side::new("pc-b", &["stream-b"]),
    );
    let home = Home::new("");
    let mut c = client(&[&a, &b], &home);
    c.until("both hosts", |a| lines(a) == ["", ""]);
    c.app.act(Action::Menu);
    let (mut c, menu) = c.texts();
    in_order(&menu, &["Stream", "PCs", "Sign out of pc-a", "Quit"]);
    // The menu stays about its host when the tiles below change.
    a.set(SILENT);
    c.until("the miss", |a| lines(a)[0] == "Not reachable");
    let (mut c, menu) = c.texts();
    in_order(&menu, &["Sign out of pc-a"]);
    c.press_pick(Pick::SignOut);
    assert_eq!(names(&c.app), ["pc-b"]);
    assert_eq!(
        saved(&home).known(&b.host.base).map(|k| k.token),
        Some(b.known().token)
    );
    assert!(saved(&home).hosts.is_empty());
    assert_eq!(c.tile().1.as_deref(), Some("stream-b"));
    // The last one leads to the sign-in, as in 0.12.
    c.pick(Pick::SignOut);
    assert!(matches!(&c.app.page, Page::Host(p) if p.address == b.address() && !p.can_leave));
    assert!(saved(&home).token.is_empty());
}

/// Counts the host searches.
struct Searches(AtomicUsize);

impl Runner for Searches {
    fn run_lines(&self, cmd: &Cmd, on: &mut dyn FnMut(Stream, &[u8])) -> Outcome {
        self.0.fetch_add(1, Ordering::SeqCst);
        NoPrograms.run_lines(cmd, on)
    }

    fn spawn_detached(&self, cmd: &Cmd) -> Result<u32, podstage_core::error::Error> {
        NoPrograms.spawn_detached(cmd)
    }
}

#[test]
fn test_the_network_is_searched_only_on_the_pages_that_add_a_host() {
    covers!("F-CLT-11", "F-RMT-08");
    let (a, b) = (
        Side::new("pc-a", &["stream-a"]),
        Side::new("pc-b", &["stream-b"]),
    );
    let home = Home::new("");
    let run = Arc::new(Searches(AtomicUsize::new(0)));
    let mut env = home.env();
    env.runner = run.clone();
    let state = state_of(&[&a, &b], &home);
    let app = App::new(env, state, StartMode::Tiles, "", "");
    let mut c = Client { app, now: 0 };
    let searched = || run.0.load(Ordering::SeqCst);
    c.until("both hosts", |a| lines(a) == ["", ""]);
    c.now += 60_000;
    c.tick(10);
    c.app.act(Action::Confirm);
    c.tick(10);
    c.app.act(Action::Back);
    assert_eq!(searched(), 0);
    c.pick(Pick::Pcs);
    c.until("the search", |_| searched() == 1);
    c.tick(10);
    assert_eq!(searched(), 1);
    c.press_pc(PcRow::Add);
    assert!(matches!(&c.app.page, Page::Host(p) if p.address.is_empty() && p.can_leave));
    c.until("the search", |_| searched() == 2);
    // Back leads to where it came from.
    c.app.act(Action::Back);
    assert!(matches!(c.app.page, Page::Pcs(_)));
    c.until("the search", |_| searched() == 3);
}

#[test]
fn test_the_name_of_a_pc_is_kept_as_last_seen() {
    covers!("F-CLT-11");
    let (a, b) = (Side::new("pc-a", &[]), Side::new("pc-b", &[]));
    let home = Home::new("");
    let mut state = state_of(&[&a, &b], &home);
    state.name = "older-name".to_owned();
    state.hosts[0].name = "old-name".to_owned();
    state.save(&home.dirs().state_file()).expect("save");
    let mut c = Client::of(state, &home);
    assert_eq!(names(&c.app), ["older-name", "old-name"]);
    c.until("the names", |a| names(a) == ["pc-a", "pc-b"]);
    assert_eq!(saved(&home).name, "pc-a");
    assert_eq!(saved(&home).hosts, [b.known()]);
}

#[test]
fn test_pcs_of_one_name_show_their_addresses() {
    covers!("F-CLT-11");
    let (a, b) = (Side::new("pc", &[]), Side::new("pc", &[]));
    let home = Home::new("");
    let mut c = client(&[&a, &b], &home);
    let both = [
        format!("pc ({})", a.address()),
        format!("pc ({})", b.address()),
    ];
    c.until("the names", |a| names(a) == both);
}

impl Client {
    fn pc_row(&self, side: &Side) -> PcRow {
        let pc = self.app.pcs().iter().find(|pc| pc.base == side.host.base);
        PcRow::Known(pc.expect("the host").key)
    }

    fn type_address(&mut self, side: &Side) {
        if let Page::Host(page) = &mut self.app.page {
            page.address = side.address().to_owned();
        }
    }

    /// Fills in a code and presses Sign in.
    fn sign_in(&mut self) {
        let Page::Host(page) = &mut self.app.page else {
            panic!("the sign-in page");
        };
        page.code = "ABC234".to_owned();
        let at = page.rows().iter().position(|r| *r == HostRow::SignIn);
        let at = at.expect("row");
        press(&mut self.app, at);
        self.until("the tiles", |a| matches!(a.page, Page::Tiles(_)));
    }
}
