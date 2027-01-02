//! The uninstall of the head and the host files: their order after the
//! unit, what stays when a step before them fails, and what one instance
//! leaves of another.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use podstage_core::podman::image::IMAGE_LABEL;
use podstage_core::run::Ctx;
use podstage_core::setup::unit;
use podstage_proto::api::{UninstallItem, UninstallKey, UninstallState, UninstallWhy};
use podstage_testkit::{PodmanFake, World, covers};

use super::uninstall::{CONFIG, installed, item, items, keep, keys, no_firewall, run};
use super::{ctx, lines};

/// The session image of `ctx`'s instance.
fn image(ctx: &Ctx, p: &PodmanFake) {
    let image = ctx.paths.session_image();
    p.image("aaaaaaaaaaaa0001")
        .name(&image)
        .label(IMAGE_LABEL, &image)
        .add();
}

/// The head of `ctx`'s instance runs on the session image, and the host
/// files are there: the identity, the probe, the head's socket. The
/// socket folder.
fn head_and_host(ctx: &Ctx, p: &PodmanFake, id: &str) -> PathBuf {
    let mut head = p
        .container(&ctx.paths.head_container())
        .id(id)
        .head()
        .image("aaaaaaaaaaaa0001")
        .state("running");
    if !ctx.paths.instance.is_empty() {
        head = head.instance(&ctx.paths.instance);
    }
    head.add();
    fs::create_dir_all(ctx.paths.identity_dir()).unwrap();
    fs::write(ctx.paths.identity_dir().join("cert.pem"), "cert").unwrap();
    fs::write(ctx.paths.caps_file(), "{}").unwrap();
    let socket = ctx.paths.head_socket().parent().unwrap().to_path_buf();
    fs::create_dir_all(&socket).unwrap();
    fs::write(ctx.paths.head_socket(), "").unwrap();
    socket
}

#[test]
fn test_a_failed_stop_keeps_the_unit_the_head_and_the_host_files() {
    covers!("F-SET-07", "R-SVC-02", "F-SET-13");
    let w = World::new();
    w.config(CONFIG);
    no_firewall(&w);
    let p = w.run().podman();
    let ctx = ctx(&w);
    image(&ctx, &p);
    let socket = head_and_host(&ctx, &p, "head0001");
    installed(&w, &ctx);
    w.run()
        .on("systemctl", ["--user", "disable"])
        .ran(1, "", "Failed to stop the unit");
    let done = run(&ctx, &w, &keep());
    let row = item(&done.left, UninstallKey::Unit);
    assert_eq!(row.why, Some(UninstallWhy::Failed));
    assert!(!keys(&done.removed).contains(&UninstallKey::Unit));
    assert!(unit::path(&ctx.paths).unwrap().exists());
    // The service stays and would start the head again, with an identity
    // made anew: the head and the host files stay, reported as failed.
    for key in [UninstallKey::Head, UninstallKey::Host] {
        assert_eq!(
            item(&done.left, key).why,
            Some(UninstallWhy::Failed),
            "{key:?}"
        );
        assert!(!keys(&done.removed).contains(&key), "{key:?}");
    }
    let head = ctx.paths.head_container();
    assert_eq!(p.state_of(&head).as_deref(), Some("running"));
    assert!(ctx.paths.identity_dir().join("cert.pem").exists());
    assert!(socket.exists());
    assert!(!lines(&w).iter().any(|l| l.starts_with("podman stop -t 3")));

    // The head does not go: the host files it uses stay too.
    let w = World::new();
    w.config(CONFIG);
    no_firewall(&w);
    let p = w.run().podman();
    let ctx = super::ctx(&w);
    image(&ctx, &p);
    let socket = head_and_host(&ctx, &p, "head0001");
    installed(&w, &ctx);
    w.run()
        .on("podman", ["rm", "--"])
        .ran(125, "", "Error: in use\n");
    let done = run(&ctx, &w, &keep());
    assert!(keys(&done.removed).contains(&UninstallKey::Unit));
    for key in [UninstallKey::Head, UninstallKey::Host] {
        assert_eq!(
            item(&done.left, key).why,
            Some(UninstallWhy::Failed),
            "{key:?}"
        );
    }
    assert!(ctx.paths.identity_dir().exists() && socket.exists());
}

#[test]
fn test_one_instance_leaves_the_head_and_socket_of_another() {
    covers!("F-SET-13", "F-SET-07");
    // Without a runtime dir the socket folders lie in the shared data
    // folder: each instance's carries its suffix.
    let w = World::new();
    w.config(CONFIG);
    no_firewall(&w);
    let p = w.run().podman();
    let mut main = ctx(&w);
    main.paths.runtime_dir = None;
    let mut dev = main.clone();
    dev.paths.instance = "dev".into();
    image(&main, &p);
    let dev_socket = head_and_host(&dev, &p, "head0002");
    let main_socket = head_and_host(&main, &p, "head0001");
    assert_ne!(main_socket, dev_socket);
    installed(&w, &dev);
    run(&dev, &w, &keep());
    assert!(!dev_socket.exists());
    assert!(!p.has_container(&dev.paths.head_container()));
    assert!(main_socket.join("head.sock").exists());
    assert_eq!(
        p.state_of(&main.paths.head_container()).as_deref(),
        Some("running")
    );
    // The default instance's run leaves the other's head alone.
    let dev_socket = head_and_host(&dev, &p, "head0003");
    run(&main, &w, &keep());
    assert!(!main_socket.exists());
    assert!(!p.has_container(&main.paths.head_container()));
    assert!(dev_socket.exists());
    assert_eq!(
        p.state_of(&dev.paths.head_container()).as_deref(),
        Some("running")
    );
}

/// NVIDIA's fetched graphics part goes with the host files, listed with
/// its size; another instance keeps it for the default one.
#[test]
fn test_the_fetched_nvidia_part_goes_and_is_listed_with_its_size() {
    covers!("F-SET-14", "F-SET-07");
    let w = World::new();
    w.config(CONFIG);
    no_firewall(&w);
    let p = w.run().podman();
    let main = ctx(&w);
    image(&main, &p);
    installed(&w, &main);
    // Without one the row names none.
    let host = item(&items(&main, &w, &keep()), UninstallKey::Host);
    assert!(!host.present && !host.detail.contains("nvidia"));

    let part = main.paths.data_dir.join("nvidia");
    fs::create_dir_all(part.join("620.85.02/lib64")).unwrap();
    let lib = part.join("620.85.02/lib64/libGLX_nvidia.so.620.85.02");
    fs::write(&lib, vec![0u8; 3_000_000]).unwrap();
    symlink("libGLX_nvidia.so.620.85.02", lib.with_extension("link")).unwrap();
    let mut dev = main.clone();
    dev.paths.instance = "dev".into();
    let kept: Vec<UninstallItem> = items(&dev, &w, &keep())
        .into_iter()
        .filter(|i| i.detail.contains("nvidia"))
        .collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].state, UninstallState::Kept);
    assert_eq!(kept[0].why, Some(UninstallWhy::DefaultInstance));

    let host = item(&items(&main, &w, &keep()), UninstallKey::Host);
    assert_eq!(host.state, UninstallState::Removed);
    assert!(host.present);
    let says = format!("{} (3", part.display());
    assert!(host.detail.contains(&says), "{}", host.detail);
    run(&main, &w, &keep());
    assert!(!part.exists());
}

#[test]
fn test_uninstall_order_and_inventory() {
    covers!("F-SET-13", "F-SET-07");
    let w = World::new();
    w.config(CONFIG);
    no_firewall(&w);
    let p = w.run().podman();
    let ctx = ctx(&w);
    let image = ctx.paths.session_image();
    p.image("aaaaaaaaaaaa0001")
        .name(&image)
        .label(IMAGE_LABEL, &image)
        .add();
    let head_name = ctx.paths.head_container();
    p.container(&head_name)
        .id("head0001")
        .head()
        .image("aaaaaaaaaaaa0001")
        .state("running")
        .add();
    // Still up for the last seconds after the sessions.
    let switch = ctx.paths.lan_container();
    p.container(&switch)
        .id("switch0001")
        .switch()
        .image("aaaaaaaaaaaa0001")
        .add();
    installed(&w, &ctx);
    // The host files: the identity, the probe and the stream page's
    // certificate, the head's socket.
    let host_dir = ctx.paths.host_dir();
    fs::create_dir_all(ctx.paths.identity_dir()).unwrap();
    fs::write(ctx.paths.identity_dir().join("cert.pem"), "cert").unwrap();
    fs::write(ctx.paths.caps_file(), "{}").unwrap();
    fs::write(ctx.paths.stream_page_file(), "{}").unwrap();
    let socket = ctx.paths.head_socket().parent().unwrap().to_path_buf();
    fs::create_dir_all(&socket).unwrap();
    fs::write(ctx.paths.head_socket(), "").unwrap();
    // A link inside leads out: it goes as a link, its target stays.
    let outside = w.root().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep"), "x").unwrap();
    symlink(&outside, host_dir.join("link")).unwrap();

    // Listed after the unit, as the contract orders the keys.
    let listed = items(&ctx, &w, &keep());
    assert_eq!(
        item(&listed, UninstallKey::Head),
        UninstallItem {
            key: UninstallKey::Head,
            label: "head container".into(),
            present: true,
            state: UninstallState::Removed,
            why: None,
            detail: head_name.clone(),
            sandboxes: vec![],
            root: false,
        }
    );
    let host_row = item(&listed, UninstallKey::Host);
    assert_eq!(host_row.label, "host files");
    assert_eq!(host_row.state, UninstallState::Removed);
    assert_eq!(
        host_row.detail,
        format!("{}, {}", host_dir.display(), socket.display())
    );
    let order = keys(&listed);
    let at = |key: UninstallKey| order.iter().position(|k| *k == key).unwrap();
    assert!(at(UninstallKey::Unit) < at(UninstallKey::Head));
    assert!(at(UninstallKey::Head) < at(UninstallKey::Host));
    assert!(at(UninstallKey::Host) < at(UninstallKey::Desktop));
    // The switch of the session LAN ends with the sessions: like them it
    // is no row.
    assert!(
        !format!("{listed:?}").contains("podstage-lan"),
        "{listed:?}"
    );

    // The run: the unit (and with it the companion) first, then the head
    // is stopped and removed, then its folders, then the image it held.
    let done = run(&ctx, &w, &keep());
    let calls = lines(&w);
    let call = |prefix: &str| {
        calls
            .iter()
            .position(|l| l.starts_with(prefix))
            .unwrap_or_else(|| panic!("no {prefix}: {calls:?}"))
    };
    let unit_stop = call("systemctl --user disable --now");
    let head_stop = call("podman stop -t 3 -- ");
    let head_rm = call("podman rm -- ");
    let image_rm = call("podman image rm");
    assert!(unit_stop < head_stop, "{calls:?}");
    assert!(head_stop < head_rm && head_rm < image_rm, "{calls:?}");
    // The image goes: what ran on it went before it.
    assert!(!p.has_container(&head_name) && !p.has_container(&switch));
    assert!(!p.has_image("aaaaaaaaaaaa0001"), "{calls:?}");
    assert!(!host_dir.exists() && !socket.exists());
    assert!(outside.join("keep").exists(), "a link was followed");
    assert!(ctx.paths.data_dir.exists(), "the data folder stays");
    let removed = keys(&done.removed);
    let pos = |key: UninstallKey| removed.iter().position(|k| *k == key).unwrap();
    assert!(pos(UninstallKey::Unit) < pos(UninstallKey::Head));
    assert!(pos(UninstallKey::Head) < pos(UninstallKey::Host));
    assert!(pos(UninstallKey::Host) < pos(UninstallKey::Images));
    assert_eq!(
        item(&done.removed, UninstallKey::Host).detail,
        host_row.detail
    );

    // Another instance keeps the shared host folder for the default one
    // and removes only its own head and socket folder.
    let w = World::new();
    w.config(CONFIG);
    no_firewall(&w);
    let p = w.run().podman();
    let mut dev = super::ctx(&w);
    dev.paths.instance = "dev".into();
    p.image("bbbbbbbbbbbb0002")
        .name("localhost/base:latest")
        .add();
    p.container(&dev.paths.head_container())
        .id("head0002")
        .image("bbbbbbbbbbbb0002")
        .head()
        .instance("dev")
        .state("exited")
        .add();
    fs::create_dir_all(dev.paths.identity_dir()).unwrap();
    let socket = dev.paths.head_socket().parent().unwrap().to_path_buf();
    fs::create_dir_all(&socket).unwrap();
    let listed = items(&dev, &w, &keep());
    let rows: Vec<&UninstallItem> = listed
        .iter()
        .filter(|r| r.key == UninstallKey::Host)
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0].state, UninstallState::Removed);
    assert_eq!(rows[0].detail, socket.to_string_lossy());
    assert_eq!(rows[1].state, UninstallState::Kept);
    assert_eq!(rows[1].why, Some(UninstallWhy::DefaultInstance));
    run(&dev, &w, &keep());
    assert!(!socket.exists());
    assert!(dev.paths.identity_dir().exists());
    assert!(!p.has_container(&dev.paths.head_container()));
}
