//! What the uninstall cannot read is listed as not looked at, never as
//! absent: the ufw record and the config.

use std::fs;

use podstage_core::run::Ctx;
use podstage_core::setup::{udev, uninstall};
use podstage_proto::api::{
    UninstallItem, UninstallKey, UninstallRequest, UninstallState, UninstallWhy,
};
use podstage_testkit::{World, covers};

use super::{confirmed, ctx, host, system_file};

const CONFIG: &str = "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n";

fn all() -> UninstallRequest {
    UninstallRequest {
        sandboxes: false,
        shared: true,
        sandbox_ids: confirmed(),
    }
}

/// The rows with the shared option set: mDNS is answered as looked at.
fn items(ctx: &Ctx, w: &World) -> Vec<UninstallItem> {
    uninstall::inventory(ctx, &host(w), &all())
        .unwrap()
        .to_api()
        .items
}

fn item(items: &[UninstallItem], key: UninstallKey) -> UninstallItem {
    items.iter().find(|i| i.key == key).unwrap().clone()
}

fn root_steps(ctx: &Ctx, w: &World) -> Vec<Vec<String>> {
    uninstall::inventory(ctx, &host(w), &all())
        .unwrap()
        .root_steps()
}

/// ufw on, its rule list unreadable: the record alone would name ports.
fn ufw_on(w: &World) {
    w.run().on("firewall-cmd", [""; 0]).not_found();
    system_file(w, "/usr/sbin/ufw", "");
    system_file(w, "/etc/ufw/ufw.conf", "ENABLED=yes\n");
}

#[test]
fn test_an_unreadable_ufw_record_is_not_looked_at() {
    covers!("R-SET-08");
    let w = World::new();
    w.config(CONFIG);
    w.run().podman();
    ufw_on(&w);
    let ctx = ctx(&w);
    let record = ctx.paths.data_dir.join("ufw-fix.json");
    fs::create_dir_all(&ctx.paths.data_dir).unwrap();
    // A cut file, a JSON value that is no object, and a folder in its
    // place: each may stand for open ports, none removes one.
    for bad in [
        Some(&b"{\"stream firewall\": [\"47989/tcp\""[..]),
        Some(&b"[1]"[..]),
        None,
    ] {
        let _ = fs::remove_file(&record);
        match bad {
            Some(bytes) => fs::write(&record, bytes).unwrap(),
            None => fs::create_dir_all(&record).unwrap(),
        }
        let listed = items(&ctx, &w);
        for key in [UninstallKey::Ports, UninstallKey::Mdns] {
            let part = item(&listed, key);
            assert!(part.present, "{part:?}");
            assert_eq!(
                (part.state, part.why),
                (UninstallState::Unread, Some(UninstallWhy::FileUnreadable)),
                "{part:?}"
            );
            assert_eq!(part.detail, record.to_string_lossy());
        }
        let steps = root_steps(&ctx, &w);
        assert!(steps.is_empty(), "{steps:?}");
        if bad.is_none() {
            fs::remove_dir(&record).unwrap();
        }
    }
}

#[test]
fn test_sandboxes_of_an_unreadable_config_are_not_looked_at() {
    covers!("F-SET-07");
    let w = World::new();
    w.config("schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_bse = 47989\n");
    w.run().podman();
    w.run().on("firewall-cmd", [""; 0]).not_found();
    let ctx = ctx(&w);
    // Asked with the option: unread, whatever the option.
    let sandboxes = uninstall::inventory(
        &ctx,
        &host(&w),
        &UninstallRequest {
            sandboxes: true,
            shared: false,
            sandbox_ids: confirmed(),
        },
    )
    .unwrap()
    .to_api()
    .items
    .into_iter()
    .find(|i| i.key == UninstallKey::Sandboxes)
    .unwrap();
    assert!(sandboxes.present, "{sandboxes:?}");
    assert_eq!(
        (sandboxes.state, sandboxes.why),
        (UninstallState::Unread, Some(UninstallWhy::FileUnreadable))
    );
    assert_eq!(sandboxes.detail, ctx.paths.config_file().to_string_lossy());
}

#[test]
fn test_an_instance_lists_the_host_wide_parts_as_the_default_ones() {
    covers!("F-SET-07");
    let w = World::new();
    w.config(CONFIG);
    w.run().podman();
    let mut ctx = ctx(&w);
    ctx.paths.instance = "dev".into();
    // The owner rule is there; the firewall is never asked.
    system_file(&w, udev::SESSION_RULE, "rule");
    let listed = items(&ctx, &w);
    for key in [UninstallKey::Udev, UninstallKey::Ports, UninstallKey::Mdns] {
        let part = item(&listed, key);
        assert_eq!(
            (part.state, part.why),
            (UninstallState::Kept, Some(UninstallWhy::DefaultInstance)),
            "{part:?}"
        );
    }
    assert!(item(&listed, UninstallKey::Udev).present);
    let steps = root_steps(&ctx, &w);
    assert!(steps.is_empty(), "{steps:?}");
}

#[test]
fn test_every_reason_has_a_sentence_in_the_catalog() {
    covers!("F-SET-07");
    let mut seen = std::collections::BTreeSet::new();
    for why in UninstallWhy::ALL {
        let text = uninstall::why_text(*why);
        assert!(seen.insert(text), "{why:?} shares its sentence");
        assert!(text.ends_with('.'), "{text}");
        let german = podstage_core::i18n::tr("de", text, &[]);
        assert_ne!(german, text, "{why:?} has no German entry");
    }
}
