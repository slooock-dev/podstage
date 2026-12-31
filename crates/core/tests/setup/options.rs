//! The uninstall's two options in one place: the inventory answers each
//! part for the request it is asked with, and the run removes exactly the
//! rows that answer calls removed.

use std::collections::BTreeSet;
use std::fs;

use podstage_core::run::Ctx;
use podstage_core::setup::{desktop, udev, uninstall};
use podstage_proto::api::{
    UninstallItem, UninstallKey, UninstallRequest, UninstallState, UninstallWhy,
};
use podstage_testkit::{PodmanFake, World, covers};

use super::{Quiet, confirmed, ctx, host, lines, system_file};

const CONFIG: &str = "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\n\
                      [[sandbox]]\nname = \"stream-b\"\nport_base = 48289\n";

const IMAGE_ID: &str = "aaaaaaaaaaaa0001";

/// The four option pairs.
fn pairs() -> Vec<UninstallRequest> {
    let mut all = Vec::new();
    for sandboxes in [false, true] {
        for shared in [false, true] {
            all.push(UninstallRequest {
                sandboxes,
                shared,
                sandbox_ids: confirmed(),
            });
        }
    }
    all
}

/// A default instance with every part: the owner rule, ufw with the
/// record of one port and mDNS (its rule list unreadable, so the record
/// alone counts), the session image, unit and entries, the head container
/// and its files, two sandboxes.
fn installed(w: &World) -> (Ctx, PodmanFake) {
    w.config(CONFIG);
    w.sandbox("stream-a");
    w.sandbox("stream-b");
    w.run().on("firewall-cmd", [""; 0]).not_found();
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    system_file(w, "/usr/sbin/ufw", "");
    system_file(w, "/etc/ufw/ufw.conf", "ENABLED=yes\n");
    system_file(w, udev::SESSION_RULE, "rule");
    let p = w.run().podman();
    let ctx = ctx(w);
    fs::create_dir_all(&ctx.paths.data_dir).unwrap();
    fs::write(
        ctx.paths.data_dir.join("ufw-fix.json"),
        r#"{"stream firewall": ["47989/tcp"], "mdns firewall": true}"#,
    )
    .unwrap();
    let image = ctx.paths.session_image();
    p.image(IMAGE_ID).name(&image).add();
    p.container(&ctx.paths.head_container())
        .id("head0001")
        .image(IMAGE_ID)
        .head()
        .state("running")
        .add();
    fs::create_dir_all(ctx.paths.identity_dir()).unwrap();
    fs::create_dir_all(ctx.paths.head_socket().parent().unwrap()).unwrap();
    podstage_core::setup::install_unit(&ctx).unwrap();
    super::old_window_entry(&ctx);
    desktop::menu_entry(&ctx, true).unwrap();
    (ctx, p)
}

fn rows(w: &World, ctx: &Ctx, req: &UninstallRequest) -> Vec<UninstallItem> {
    uninstall::inventory(ctx, &host(w), req)
        .unwrap()
        .to_api()
        .items
}

/// The keys of `rows`, by their wire name.
fn keys<'a>(rows: impl IntoIterator<Item = &'a UninstallItem>) -> BTreeSet<&'static str> {
    rows.into_iter().map(|r| r.key.as_str()).collect()
}

fn answer(rows: &[UninstallItem], key: UninstallKey) -> (UninstallState, Option<UninstallWhy>) {
    let row = rows.iter().find(|r| r.key == key).unwrap();
    (row.state, row.why)
}

#[test]
fn test_the_inventory_answers_for_the_options_it_is_asked_with() {
    covers!("F-SET-07");
    let w = World::new();
    let (ctx, _p) = installed(&w);
    let gone = (UninstallState::Removed, None);
    let off = (UninstallState::Kept, Some(UninstallWhy::OptionOff));
    let plain = rows(&w, &ctx, &UninstallRequest::default());
    for req in pairs() {
        let listed = rows(&w, &ctx, &req);
        let sandboxes = answer(&listed, UninstallKey::Sandboxes);
        assert_eq!(sandboxes, if req.sandboxes { gone } else { off }, "{req:?}");
        let mdns = answer(&listed, UninstallKey::Mdns);
        assert_eq!(mdns, if req.shared { gone } else { off }, "{req:?}");
        // Every other part is answered as without an option.
        let others = |rows: &[UninstallItem]| -> Vec<UninstallItem> {
            let optional = [UninstallKey::Sandboxes, UninstallKey::Mdns];
            rows.iter()
                .filter(|r| !optional.contains(&r.key))
                .cloned()
                .collect()
        };
        assert_eq!(others(&listed), others(&plain), "{req:?}");
    }

    // A part the option keeps is kept, whether it was looked at or not; a
    // part another instance keeps stays the default instance's.
    let w = World::new();
    let (ctx, _p) = installed(&w);
    w.run().on("firewall-cmd", ["--state"]).no_answer();
    let silent = (UninstallState::Unread, Some(UninstallWhy::FirewallSilent));
    let both = UninstallRequest {
        sandboxes: true,
        shared: true,
        sandbox_ids: confirmed(),
    };
    assert_eq!(answer(&rows(&w, &ctx, &both), UninstallKey::Mdns), silent);
    let listed = rows(&w, &ctx, &UninstallRequest::default());
    assert_eq!(answer(&listed, UninstallKey::Mdns), off);
    assert_eq!(answer(&listed, UninstallKey::Ports), silent);
    let mut ctx = ctx;
    ctx.paths.instance = "dev".into();
    let theirs = (UninstallState::Kept, Some(UninstallWhy::DefaultInstance));
    for req in pairs() {
        assert_eq!(answer(&rows(&w, &ctx, &req), UninstallKey::Mdns), theirs);
    }
}

#[test]
fn test_the_run_removes_exactly_what_the_inventory_answers_removed() {
    covers!("F-SET-07", "R-SET-07");
    for req in pairs() {
        let w = World::new();
        let (ctx, p) = installed(&w);
        let listed = rows(&w, &ctx, &req);
        let present: Vec<&UninstallItem> = listed.iter().filter(|r| r.present).collect();
        let answered = keys(
            present
                .iter()
                .copied()
                .filter(|r| r.state == UninstallState::Removed),
        );
        // The hand-off's root steps are the inventory's.
        let planned = uninstall::inventory(&ctx, &host(&w), &req)
            .unwrap()
            .root_steps();
        let handed = uninstall::Root::find(&ctx, &host(&w)).steps(&req);
        assert_eq!(handed, planned, "{req:?}");

        let done = uninstall::run(&ctx, &host(&w), &req, &Quiet).unwrap();
        // What went, by the runner's calls, the root line and the files.
        let calls = lines(&w);
        let root = done.root.join("\n");
        let homes = ctx.paths.data_dir.join("homes");
        let proof = [
            (UninstallKey::Udev, root.contains(udev::SESSION_RULE)),
            (
                UninstallKey::Ports,
                root.contains("ufw delete allow 47989/tcp"),
            ),
            (
                UninstallKey::Mdns,
                root.contains("ufw delete allow 5353/udp"),
            ),
            (
                UninstallKey::Images,
                calls.iter().any(|l| l.starts_with("podman image rm")) && !p.has_image(IMAGE_ID),
            ),
            (
                UninstallKey::Unit,
                calls.contains(&"systemctl --user disable --now podstage.service".to_owned()),
            ),
            (
                UninstallKey::Head,
                !p.has_container(&ctx.paths.head_container()),
            ),
            (
                UninstallKey::Host,
                !ctx.paths.host_dir().exists()
                    && !ctx.paths.head_socket().parent().unwrap().exists(),
            ),
            (
                UninstallKey::Desktop,
                !desktop::menu_path(&ctx.paths).unwrap().exists(),
            ),
            (
                UninstallKey::Sandboxes,
                !homes.join("stream-a").exists() && !homes.join("stream-b").exists(),
            ),
            (UninstallKey::Data, !ctx.paths.data_dir.exists()),
            (UninstallKey::Config, !ctx.paths.config_file().exists()),
        ];
        let went: BTreeSet<&str> = proof
            .iter()
            .filter(|(_, gone)| *gone)
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(went, answered, "{req:?}");
        assert_eq!(keys(&done.removed), answered, "{req:?}");
        // The options decide only their own parts.
        let mut expected =
            BTreeSet::from(["udev", "ports", "images", "unit", "head", "host", "desktop"]);
        if req.sandboxes {
            expected.insert("sandboxes");
        }
        if req.shared {
            expected.insert("mdns");
        }
        assert_eq!(answered, expected, "{req:?}");
        // What stays is the inventory's other present rows, as answered.
        let stays: Vec<UninstallItem> = present
            .iter()
            .filter(|r| r.state != UninstallState::Removed)
            .map(|r| (*r).clone())
            .collect();
        assert_eq!(done.left, stays, "{req:?}");
        assert_eq!(done.root.len(), planned.len(), "{req:?}");
    }
}

#[test]
fn test_every_key_is_a_part_the_inventory_answers() {
    covers!("F-SET-07");
    let w = World::new();
    let (ctx, _p) = installed(&w);
    let listed = rows(&w, &ctx, &UninstallRequest::default());
    let mut seen: Vec<UninstallKey> = Vec::new();
    for row in &listed {
        if !seen.contains(&row.key) {
            seen.push(row.key);
        }
        let german = podstage_core::i18n::tr("de", &row.label, &[]);
        assert_ne!(german, row.label, "{:?} has no German label", row.key);
    }
    // Every key the contract names is a part the core answers, in the
    // contract's order: a key without a part would never be answered.
    assert_eq!(seen, UninstallKey::ALL);
}
