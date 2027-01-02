//! The uninstall: what it lists, what it removes and what it keeps.

use std::fs;
use std::os::unix::fs::symlink;

use podstage_core::podman::calls::OLD_CONTAINER;
use podstage_core::podman::image::{IMAGE_LABEL, SRC_HASH_LABEL};
use podstage_core::run::Ctx;
use podstage_core::setup::{desktop, uninstall, unit};
use podstage_proto::Code;
use podstage_proto::api::{
    UninstallItem, UninstallKey, UninstallRequest, UninstallState, UninstallWhy,
};
use podstage_testkit::{World, covers};

use super::{Quiet, confirmed, ctx, host, ids, lines, system_file};

pub(crate) const CONFIG: &str = "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n\n\
                      [[sandbox]]\nname = \"stream-b\"\nport_base = 48289\n";

pub(crate) fn keep() -> UninstallRequest {
    UninstallRequest::default()
}

/// Installs unit and entries through the setup functions.
pub(crate) fn installed(w: &World, ctx: &Ctx) {
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    podstage_core::setup::install_unit(ctx).unwrap();
    super::old_window_entry(ctx);
    desktop::menu_entry(ctx, true).unwrap();
}

pub(crate) fn no_firewall(w: &World) {
    w.run().on("firewall-cmd", [""; 0]).not_found();
}

/// The user part of the uninstall of `req`.
pub(crate) fn run(ctx: &Ctx, w: &World, req: &UninstallRequest) -> uninstall::Removed {
    uninstall::run(ctx, &host(w), req, &Quiet).unwrap()
}

pub(crate) fn items(ctx: &Ctx, w: &World, req: &UninstallRequest) -> Vec<UninstallItem> {
    uninstall::inventory(ctx, &host(w), req)
        .unwrap()
        .to_api()
        .items
}

pub(crate) fn item(items: &[UninstallItem], key: UninstallKey) -> UninstallItem {
    items.iter().find(|i| i.key == key).unwrap().clone()
}

pub(crate) fn keys(items: &[UninstallItem]) -> Vec<UninstallKey> {
    items.iter().map(|i| i.key).collect()
}

/// The root steps of `req` as text.
fn root_text(ctx: &Ctx, w: &World, req: &UninstallRequest) -> Vec<String> {
    uninstall::inventory(ctx, &host(w), req)
        .unwrap()
        .root_steps()
        .iter()
        .map(|s| s.join(" "))
        .collect()
}

/// What stays of every uninstall: the data folder and the config, by
/// their path.
fn kept_folders(ctx: &Ctx) -> Vec<UninstallItem> {
    [
        (UninstallKey::Data, "runtime data", &ctx.paths.data_dir),
        (UninstallKey::Config, "configuration", &ctx.paths.config_dir),
    ]
    .into_iter()
    .map(|(key, label, path)| UninstallItem {
        key,
        label: label.into(),
        present: true,
        state: UninstallState::Kept,
        why: Some(UninstallWhy::SharedFolder),
        detail: path.to_string_lossy().into_owned(),
        sandboxes: vec![],
        root: false,
    })
    .collect()
}

/// The sandboxes the config lists, kept while their option is off.
fn sandboxes_off() -> UninstallItem {
    UninstallItem {
        key: UninstallKey::Sandboxes,
        label: "sandboxes".into(),
        present: true,
        state: UninstallState::Kept,
        why: Some(UninstallWhy::OptionOff),
        detail: "stream-a, stream-b".into(),
        sandboxes: vec!["stream-a".into(), "stream-b".into()],
        root: false,
    }
}

#[test]
fn test_uninstall_keeps_data_by_default() {
    covers!("F-SET-07", "R-SET-07", "T-SET-03");
    let w = World::new();
    w.config(CONFIG);
    w.sandbox("stream-a");
    no_firewall(&w);
    let p = w.run().podman();
    let mut ctx = ctx(&w);
    let image = ctx.paths.session_image();
    p.image("aaaaaaaaaaaa0001")
        .name(&image)
        .label(IMAGE_LABEL, &image)
        .add();
    installed(&w, &ctx);
    let data = ctx.paths.data_dir.clone();
    let kept = [
        ctx.paths.config_file(),
        data.join("homes/stream-a"),
        data.join("saves/stream-a/vault.json"),
        data.join("setup/71-podstage-input-owner.rules"),
        data.join("ufw-fix.json"),
        data.join("runtime/session.lock"),
    ];
    for path in &kept[2..] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "kept").unwrap();
    }
    // The data folder through another spelling: a link to it.
    let alias = w.root().join("data-link");
    symlink(&data, &alias).unwrap();
    ctx.paths.data_dir = alias.clone();

    let inventory = items(&ctx, &w, &keep());
    let present: Vec<UninstallKey> = inventory
        .iter()
        .filter(|i| i.present)
        .map(|i| i.key)
        .collect();
    use UninstallKey as K;
    assert_eq!(
        present,
        [
            K::Images,
            K::Unit,
            K::Desktop,
            K::Sandboxes,
            K::Data,
            K::Config
        ]
    );
    // The sandboxes stay without their option.
    assert_eq!(item(&inventory, K::Sandboxes), sandboxes_off());
    // Data and config are listed with their path, as kept.
    for (key, path) in [(K::Data, &alias), (K::Config, &ctx.paths.config_dir)] {
        let folder = item(&inventory, key);
        assert!(!folder.root, "{folder:?}");
        assert_eq!(
            (folder.state, folder.why),
            (UninstallState::Kept, Some(UninstallWhy::SharedFolder))
        );
        assert_eq!(folder.detail, path.to_string_lossy());
    }

    let removed = run(&ctx, &w, &keep());
    assert_eq!(keys(&removed.removed), [K::Unit, K::Images, K::Desktop]);
    let mut stays = vec![sandboxes_off()];
    stays.extend(kept_folders(&ctx));
    assert_eq!(removed.left, stays);
    assert!(removed.root_shell.is_none());
    for path in &kept {
        assert!(path.exists(), "{} is gone", path.display());
    }
    assert!(alias.is_symlink());
    assert!(!unit::path(&ctx.paths).unwrap().exists());
    assert!(!desktop::autostart_path(&ctx.paths).unwrap().exists());
    assert!(!desktop::menu_path(&ctx.paths).unwrap().exists());
    assert!(!desktop::icon_path(&ctx.paths).unwrap().exists());
    assert!(!desktop::symbolic_icon_path(&ctx.paths).unwrap().exists());
    assert!(!desktop::badged_icon_path(&ctx.paths).unwrap().exists());
    assert!(!p.has_image("aaaaaaaaaaaa0001"));
    let calls = lines(&w);
    assert!(calls.contains(&"systemctl --user disable --now podstage.service".to_owned()));
    // Run again: nothing of it is left to remove.
    let again = run(&ctx, &w, &keep());
    assert!(again.removed.is_empty(), "{again:?}");
    assert_eq!(again.left, stays);
}

#[test]
fn test_uninstall_finds_every_image_of_this_version() {
    covers!("F-SET-07");
    let w = World::new();
    no_firewall(&w);
    let p = w.run().podman();
    let ctx = ctx(&w);
    let image = ctx.paths.session_image();
    let previous = ctx.paths.previous_image();
    // The current build, the one before it, a superseded one, a build of
    // another instance, an image of the older version and an unrelated
    // image.
    p.image("bbbbbbbbbbbb0001")
        .name(&previous)
        .label(IMAGE_LABEL, &image)
        .add();
    p.image("aaaaaaaaaaaa0001")
        .name(&image)
        .label(IMAGE_LABEL, &image)
        .add();
    p.image("aaaaaaaaaaaa0002").label(IMAGE_LABEL, &image).add();
    p.image("dddddddddddd0001")
        .name("localhost/podstage-session-dev:latest")
        .label(IMAGE_LABEL, "localhost/podstage-session-dev:latest")
        .add();
    p.image("0ld0000000000001")
        .name("localhost/podstage-runtime:latest")
        .label(SRC_HASH_LABEL, "abc")
        .add();
    p.image("eeeeeeeeeeee0001")
        .name("docker.io/library/alpine:latest")
        .add();
    let images = item(&items(&ctx, &w, &keep()), UninstallKey::Images);
    assert!(images.present);
    // Tagged by name, untagged by short id.
    assert_eq!(images.detail, format!("{image}, {previous}, aaaaaaaaaaaa"));
    assert_eq!(images.state, UninstallState::Removed);
    let removed = run(&ctx, &w, &keep());
    assert_eq!(keys(&removed.removed), [UninstallKey::Images]);
    assert_eq!(removed.removed[0].detail, images.detail);
    assert!(!p.has_image("aaaaaaaaaaaa0001") && !p.has_image("aaaaaaaaaaaa0002"));
    assert!(!p.has_image("bbbbbbbbbbbb0001"));
    for other in ["dddddddddddd0001", "0ld0000000000001", "eeeeeeeeeeee0001"] {
        assert!(p.has_image(other), "{other}");
    }

    // By name: an image of the session name without the label is this
    // version's too; an image a container uses is named, not forced.
    let w = World::new();
    no_firewall(&w);
    let p = w.run().podman();
    let ctx = super::ctx(&w);
    p.image("ffffffffffff0001").name(&image).add();
    p.image("ffffffffffff0002").name(&previous).add();
    p.image("aaaaaaaaaaaa0003").label(IMAGE_LABEL, &image).add();
    p.container("my-box")
        .id("b0b000000001")
        .state("exited")
        .image("aaaaaaaaaaaa0003")
        .add();
    // Under the name of the session LAN's switch, without its label.
    let same_name = ctx.paths.lan_container();
    p.image("b0b000000009")
        .name("docker.io/library/other:latest")
        .add();
    p.container(&same_name)
        .id("b0b000000002")
        .state("running")
        .image("b0b000000009")
        .add();
    let removed = run(&ctx, &w, &keep());
    assert!(p.has_container(&same_name), "a container of the user");
    assert!(!p.has_image("ffffffffffff0001") && !p.has_image("ffffffffffff0002"));
    assert!(p.has_image("aaaaaaaaaaaa0003"));
    let images: Vec<&UninstallItem> = removed
        .left
        .iter()
        .filter(|l| l.key == UninstallKey::Images)
        .collect();
    assert_eq!(images.len(), 1, "{:?}", removed.left);
    assert_eq!(images[0].detail, "aaaaaaaaaaaa0003");
    assert_eq!(
        (images[0].state, images[0].why),
        (UninstallState::Kept, Some(UninstallWhy::Failed))
    );
    assert!(
        lines(&w)
            .iter()
            .all(|l| !l.contains(" -f") && !l.contains("--force"))
    );
}

#[test]
fn test_uninstall_deletes_only_the_ports_its_record_names() {
    covers!("R-SET-08", "T-SET-02");
    let w = World::new();
    w.config(CONFIG);
    w.run().podman();
    w.run().on("firewall-cmd", [""; 0]).not_found();
    let ctx = ctx(&w);
    system_file(&w, "/usr/sbin/ufw", "");
    system_file(&w, "/etc/ufw/ufw.conf", "ENABLED=yes\n");
    fs::create_dir_all(&ctx.paths.data_dir).unwrap();
    fs::write(
        ctx.paths.data_dir.join("ufw-fix.json"),
        r#"{"stream firewall": ["47989/tcp", "48100/udp", "48289/tcp"], "mdns firewall": true}"#,
    )
    .unwrap();
    let rule = |port: &str, proto: &str| {
        format!("-A ufw-user-input -p {proto} --dport {port} -j ACCEPT\n")
    };
    // The user's own allow of a range covers a recorded port: not ours to
    // delete, and `ufw delete allow` would not match it anyway.
    let rules = [
        "*filter\n".to_owned(),
        rule("47989", "tcp"),
        rule("48100", "udp"),
        rule("48280:48300", "tcp"),
        rule("50000", "tcp"),
        rule("5353", "udp"),
    ]
    .concat();
    system_file(&w, "/etc/ufw/user.rules", &rules);
    let text = root_text(&ctx, &w, &keep());
    assert!(
        text.contains(&"ufw delete allow 47989/tcp".to_owned()),
        "{text:?}"
    );
    assert!(
        text.contains(&"ufw delete allow 48100/udp".to_owned()),
        "{text:?}"
    );
    assert!(
        !text
            .iter()
            .any(|t| t.contains("48289") || t.contains("50000")),
        "{text:?}"
    );
    // mDNS is shared: only when asked.
    assert!(!text.iter().any(|t| t.contains("5353")), "{text:?}");
    let shared = UninstallRequest {
        sandboxes: false,
        shared: true,
        sandbox_ids: confirmed(),
    };
    let text = root_text(&ctx, &w, &shared);
    assert!(text.contains(&"ufw delete allow 5353/udp".to_owned()));

    // Unreadable rules: the record alone says what is ours.
    fs::remove_file(host(&w).path("/etc/ufw/user.rules")).unwrap();
    let text = root_text(&ctx, &w, &keep());
    assert!(
        text.contains(&"ufw delete allow 48289/tcp".to_owned()),
        "{text:?}"
    );
    assert!(!text.iter().any(|t| t.contains("50000")));

    // The record survives the uninstall: it is data, and the root part
    // runs after the user part has ended.
    let removed = run(&ctx, &w, &keep());
    assert!(
        removed
            .root_shell
            .as_deref()
            .unwrap()
            .contains("ufw delete allow")
    );
    assert!(removed.root.iter().all(|c| c.starts_with("sudo ")));
    assert!(ctx.paths.data_dir.join("ufw-fix.json").exists());
}

#[test]
fn test_firewalld_ports_and_one_reload() {
    covers!("R-SET-08");
    let w = World::new();
    w.config(CONFIG);
    w.run().podman();
    w.run().on("firewall-cmd", ["--state"]).ok("running\n");
    w.run()
        .on("firewall-cmd", ["--list-ports"])
        .ok("47989/tcp 50000/tcp 48100/udp\n");
    w.run()
        .on("firewall-cmd", ["--query-service=mdns"])
        .ok("yes\n");
    let ctx = ctx(&w);
    let shared = UninstallRequest {
        sandboxes: false,
        shared: true,
        sandbox_ids: confirmed(),
    };
    let text = root_text(&ctx, &w, &shared);
    assert_eq!(
        text,
        [
            "firewall-cmd --permanent --remove-port=47989/tcp --remove-port=48100/udp",
            "firewall-cmd --permanent --remove-service=mdns",
            "firewall-cmd --reload",
        ]
    );
}

#[test]
fn test_with_sandboxes_every_one_is_checked_before_any_goes() {
    covers!("F-SET-07", "R-SET-07");
    let w = World::new();
    w.config(CONFIG);
    w.sandbox("stream-a");
    w.sandbox("stream-b");
    no_firewall(&w);
    let p = w.run().podman();
    let ctx = ctx(&w);
    installed(&w, &ctx);
    let homes = ctx.paths.data_dir.join("homes");
    let with = UninstallRequest {
        sandboxes: true,
        shared: false,
        sandbox_ids: confirmed(),
    };
    let image = ctx.paths.session_image();
    p.image("aaaaaaaaaaaa0001").name(&image).add();

    // The session of stream-b does not stop: every session stops before
    // any sandbox goes, so stream-a is not removed either, nor anything
    // else.
    p.container("podstage-session-stream-b")
        .id("5e5000000002")
        .state("running")
        .image("aaaaaaaaaaaa0001")
        .session("stream-b")
        .add();
    w.run()
        .on("podman", ["stop", "-t"])
        .once()
        .ran(125, "", "Error: refused\n");
    let err = uninstall::run(&ctx, &host(&w), &with, &Quiet).unwrap_err();
    assert_eq!(err.extra["sandboxes"], serde_json::json!(["stream-b"]));
    assert_eq!(err.code, Code::SessionRunning, "{err}");
    assert!(homes.join("stream-a").is_dir() && homes.join("stream-b").is_dir());
    assert!(unit::path(&ctx.paths).unwrap().exists());
    assert!(p.has_image("aaaaaaaaaaaa0001"));
    p.set_state("podstage-session-stream-b", "exited");

    // A session of the version before may use any sandbox: refused too.
    p.image("aaaaaaaaaaaa0009")
        .name("localhost/podstage-runtime:latest")
        .add();
    p.container(OLD_CONTAINER)
        .id("01dc00000001")
        .state("running")
        .image("aaaaaaaaaaaa0009")
        .add();
    let err = uninstall::run(&ctx, &host(&w), &with, &Quiet).unwrap_err();
    assert_eq!(err.code, Code::OtherSession, "{err}");
    assert!(homes.join("stream-a").is_dir() && homes.join("stream-b").is_dir());
    p.set_state(OLD_CONTAINER, "exited");

    // Nothing refuses: each goes through the sandbox removal, folder and
    // config entry; the data folder and the config file stay.
    let removed = run(&ctx, &w, &with);
    assert_eq!(
        keys(&removed.removed),
        [
            UninstallKey::Unit,
            UninstallKey::Sandboxes,
            UninstallKey::Desktop
        ]
    );
    assert_eq!(removed.removed[1].detail, "stream-a, stream-b");
    assert_eq!(removed.removed[1].sandboxes, ["stream-a", "stream-b"]);
    assert!(!homes.join("stream-a").exists() && !homes.join("stream-b").exists());
    assert!(ctx.paths.config_file().exists());
    let left = podstage_core::config::load(&ctx).unwrap();
    assert!(left.sandboxes.is_empty());
    // The exited session still holds the image: named, not forced, kept
    // after the rows that stay by design.
    assert_eq!(removed.left[..2], kept_folders(&ctx));
    let image = &removed.left[2];
    assert_eq!(image.key, UninstallKey::Images, "{removed:?}");
    assert_eq!(
        (image.state, image.why),
        (UninstallState::Kept, Some(UninstallWhy::Failed))
    );
}

#[test]
fn test_a_silent_firewall_is_not_looked_at_and_keeps_its_ports() {
    covers!("R-SET-08");
    let w = World::new();
    w.config(CONFIG);
    w.run().podman();
    let all = UninstallRequest {
        sandboxes: false,
        shared: true,
        sandbox_ids: confirmed(),
    };
    let ctx = ctx(&w);
    w.run().on("firewall-cmd", ["--state"]).no_answer();
    let listed = items(&ctx, &w, &all);
    let unread = (UninstallState::Unread, Some(UninstallWhy::FirewallSilent));
    for key in [UninstallKey::Ports, UninstallKey::Mdns] {
        let part = item(&listed, key);
        // Something may be open: present, and not looked at.
        assert!(part.present, "{part:?}");
        assert_eq!((part.state, part.why), unread, "{part:?}");
    }
    let removed = run(&ctx, &w, &all);
    assert!(removed.root_shell.is_none(), "{removed:?}");
    let left: Vec<(UninstallKey, UninstallState, Option<UninstallWhy>)> = removed.left[..2]
        .iter()
        .map(|i| (i.key, i.state, i.why))
        .collect();
    assert_eq!(
        left,
        [
            (UninstallKey::Ports, unread.0, unread.1),
            (UninstallKey::Mdns, unread.0, unread.1)
        ]
    );

    // firewalld runs and does not list its ports: the same for the ports.
    let w = World::new();
    w.config(CONFIG);
    w.run().podman();
    w.run().on("firewall-cmd", ["--state"]).ok("running\n");
    w.run().on("firewall-cmd", ["--list-ports"]).no_answer();
    w.run()
        .on("firewall-cmd", ["--query-service=mdns"])
        .ran(1, "no\n", "");
    let ctx = super::ctx(&w);
    let listed = items(&ctx, &w, &all);
    let ports = item(&listed, UninstallKey::Ports);
    assert!(ports.present);
    assert_eq!((ports.state, ports.why), unread, "{ports:?}");
    let mdns = item(&listed, UninstallKey::Mdns);
    assert!(!mdns.present, "{mdns:?}");
    let removed = run(&ctx, &w, &all);
    assert!(removed.root_shell.is_none(), "{removed:?}");
    assert_eq!(
        (removed.left[0].key, removed.left[0].state),
        (UninstallKey::Ports, UninstallState::Unread),
        "{removed:?}"
    );
}

#[test]
fn test_a_sandbox_added_after_the_inventory_is_kept() {
    covers!("F-SET-07", "R-SET-07");
    let w = World::new();
    w.config(CONFIG);
    for sid in ["stream-a", "stream-b"] {
        w.sandbox(sid);
    }
    no_firewall(&w);
    w.run().podman();
    let ctx = ctx(&w);
    installed(&w, &ctx);
    // The person saw stream-a and stream-c; stream-b was added since and
    // stream-c is gone.
    let req = UninstallRequest {
        sandboxes: true,
        shared: false,
        sandbox_ids: ids(&["stream-a", "stream-c"]),
    };
    // Each row names its ids as a list too, the one a reader takes.
    let of = |rows: &[UninstallItem]| -> Vec<(bool, UninstallState, Option<UninstallWhy>, String)> {
        rows.iter()
            .filter(|r| r.key == UninstallKey::Sandboxes)
            .inspect(|r| assert_eq!(r.sandboxes.join(", "), r.detail, "{r:?}"))
            .map(|r| (r.present, r.state, r.why, r.detail.clone()))
            .collect()
    };
    let kept = (
        true,
        UninstallState::Kept,
        Some(UninstallWhy::NotConfirmed),
        "stream-b".to_owned(),
    );
    assert_eq!(
        of(&items(&ctx, &w, &req)),
        [
            (true, UninstallState::Removed, None, "stream-a".to_owned()),
            kept.clone(),
            (false, UninstallState::Removed, None, "stream-c".to_owned()),
        ]
    );
    let done = run(&ctx, &w, &req);
    assert_eq!(
        of(&done.removed),
        [(true, UninstallState::Removed, None, "stream-a".to_owned())]
    );
    assert_eq!(of(&done.left), [kept]);
    assert_eq!(done.gone, ["stream-c"]);
    assert!(!ctx.paths.data_dir.join("homes/stream-a").exists());
    assert!(ctx.paths.data_dir.join("homes/stream-b").is_dir());

    // None confirmed: every sandbox stays.
    let none = UninstallRequest {
        sandbox_ids: ids(&[]),
        ..req
    };
    let done = run(&ctx, &w, &none);
    assert!(of(&done.removed).is_empty());
    assert_eq!(of(&done.left)[0].3, "stream-b");
    assert!(ctx.paths.data_dir.join("homes/stream-b").is_dir());
}
