//! Certificates and the list of hosts: one of several that changed or lost
//! TLS, and which sign-ins are of one PC.

use podstage_remote::screens::{PcRow, PromptPick};

use super::*;

fn lines(app: &App) -> Vec<String> {
    let line = |pc| app.pc_line(pc).map_or(String::new(), |(text, _)| text);
    app.pcs().iter().map(line).collect()
}

/// Among several hosts the question waits until it is asked for: at the tile
/// of its group, or under PCs.
#[test]
fn test_among_several_the_group_says_it_and_its_tile_asks() {
    covers!("F-CLT-11", "F-CLT-12");
    for under_pcs in [false, true] {
        let (a, b) = (Pc::new("pc-a"), Pc::new("pc-b"));
        let other = b.changes();
        let home = Home::new("");
        let mut c = client(&[a.known("pc-a", true), b.known("pc-b", true)], &home);
        c.until("both hosts", |a| lines(a) == ["", CHANGED]);
        c.tick(10);
        assert!(c.app.overlay.is_none(), "the other host stays usable");
        let (mut c, page) = c.texts();
        for text in ["stream-a", "Check this PC"] {
            let shown = page.iter().filter(|t| *t == text).count();
            assert_eq!(shown, 1, "{text}: {page:?}");
        }
        if under_pcs {
            c.pick(Pick::Pcs);
            let key = c.app.pcs()[1].key;
            let Page::Pcs(page) = &c.app.page else {
                panic!("the PCs");
            };
            let rows = c.app.pc_rows(page);
            let at = rows.iter().position(|r| *r == PcRow::Known(key));
            press(&mut c.app, at.expect("row"));
            let Some(Overlay::Pc(prompt)) = &c.app.overlay else {
                panic!("the question about the PC");
            };
            assert_eq!(prompt.picks[prompt.focus], PromptPick::Cancel);
            assert_eq!(prompt.picks[0], PromptPick::Check);
            press(&mut c.app, 0);
        } else {
            c.app.act(Action::Move(Dir::Down));
            assert_eq!(c.app.host().base, b.host.base);
            c.app.act(Action::Confirm);
        }
        assert!(trust_open(&c.app));
        // Cancel goes back to where it was asked.
        c.app.act(Action::Confirm);
        assert!(c.app.overlay.is_none());
        assert!(b.host.requests().is_empty());
        if under_pcs {
            press(&mut c.app, 1);
            press(&mut c.app, 0);
            c.trust();
            assert!(matches!(c.app.page, Page::Pcs(_)));
            c.until("its name", |a| a.pcs()[1].hello.is_some());
            c.app.act(Action::Back);
        } else {
            c.app.act(Action::Confirm);
            c.trust();
        }
        c.until("both hosts", |a| lines(a) == ["", ""]);
        let file = saved(&home);
        assert_eq!(file.cert, Some(a.cert()));
        assert_eq!(file.hosts[0].cert, Some(other));
        assert_eq!(file.hosts[0].name, "pc-b");
        assert!(a.host.plain().is_empty() && b.host.plain().is_empty());
    }
}

/// One of several without the API over TLS: its line, and the sign-in under
/// PCs.
#[test]
fn test_among_several_a_host_without_tls_is_signed_in_anew_under_pcs() {
    covers!("F-CLT-11", "F-CLT-12");
    let (a, b) = (Pc::new("pc-a"), Pc::new("pc-b"));
    b.old.store(true, Ordering::SeqCst);
    let home = Home::new("");
    let mut c = client(&[a.known("pc-a", true), b.known("pc-b", true)], &home);
    let line = "This PC no longer answers over the encrypted connection. If an older podstage was put there, sign in again under Menu, PCs. Otherwise another device may be answering.";
    c.until("both hosts", |a| lines(a) == ["", line]);
    c.pick(Pick::Pcs);
    press(&mut c.app, 1);
    let Some(Overlay::Pc(prompt)) = &c.app.overlay else {
        panic!("the question about the PC");
    };
    assert_eq!(prompt.picks[0], PromptPick::SignIn);
    press(&mut c.app, 0);
    assert_eq!(c.sign_in_page().0, b.address());
    assert!(b.host.plain().is_empty());
    c.press_host(HostRow::SignIn);
    c.until("both hosts", |a| {
        matches!(a.page, Page::Tiles(_)) && lines(a) == ["", ""]
    });
    let file = saved(&home);
    assert_eq!((&file.host, file.cert), (&b.host.base, None));
    assert_eq!(file.hosts[0].cert, Some(a.cert()));
}

/// Signs in at `new` from the page of the only host, `old`, which is silent.
fn moved(old: &Pc, new: &Pc, pinned: bool) -> ClientState {
    let home = Home::new("");
    let mut known = old.known("pc-a", pinned);
    // Nothing listens there any more.
    known.host = "http://127.0.0.1:1".to_owned();
    let mut c = client(&[known], &home);
    c.until("the overlay", unreachable);
    press(&mut c.app, 1);
    if let Page::Host(page) = &mut c.app.page {
        page.address = new.address().to_owned();
    }
    c.press_host(HostRow::SignIn);
    c.until("the tiles", |a| matches!(a.page, Page::Tiles(_)));
    let file = saved(&home);
    assert_eq!(file.host, new.host.base);
    file
}

#[test]
fn test_a_silent_host_is_replaced_unless_another_pc_answers() {
    covers!("F-CLT-11", "F-CLT-12");
    let old = Pc::new("pc-a");
    // One PC at a new address.
    let same = Pc::with("pc-a", old.identity.clone());
    let file = moved(&old, &same, true);
    assert_eq!((file.cert, file.hosts.len()), (Some(old.cert()), 0));
    // No certificate known there: as podstage 0.12 does.
    let other = Pc::new("pc-b");
    let file = moved(&old, &other, false);
    assert_eq!((file.cert, file.hosts.len()), (Some(other.cert()), 0));
    // None at the new one.
    let plain = Pc::new("pc-b");
    plain.old.store(true, Ordering::SeqCst);
    let file = moved(&old, &plain, true);
    assert_eq!((file.cert, file.hosts.len()), (None, 0));
    // Two that differ are two PCs.
    let file = moved(&old, &other, true);
    assert_eq!(file.cert, Some(other.cert()));
    assert_eq!(file.hosts.len(), 1);
    assert_eq!(file.hosts[0].cert, Some(old.cert()));
}

/// "Add a PC" at an address where a remembered PC answers now.
#[test]
fn test_a_known_pc_at_a_new_address_is_listed_once() {
    covers!("F-CLT-11", "F-CLT-12");
    let (a, b) = (Pc::new("pc-a"), Pc::new("pc-b"));
    let moved = Pc::with("pc-b", b.identity.clone());
    let home = Home::new("");
    let mut c = client(&[a.known("pc-a", true), b.known("pc-b", true)], &home);
    c.until("both hosts", |a| lines(a) == ["", ""]);
    c.pick(Pick::Pcs);
    press(&mut c.app, 2);
    if let Page::Host(page) = &mut c.app.page {
        page.address = moved.address().to_owned();
    }
    c.press_host(HostRow::SignIn);
    c.until("both hosts", |a| {
        matches!(a.page, Page::Tiles(_)) && lines(a) == ["", ""]
    });
    let bases: Vec<&str> = c.app.pcs().iter().map(|pc| pc.base.as_str()).collect();
    assert_eq!(bases, [&*moved.host.base, &*a.host.base]);
    assert_eq!(saved(&home).hosts, [a.known("pc-a", true)]);
}
