//! The web UI against a running service: live pages in headless Chromium
//! (`podstage_testkit::browser`) over a test world and the fake runner.
//!
//! The canned-answer page tests (`web_*.rs`) hold what a page renders and
//! sends. Here the service answers itself, so these hold what only the two
//! together show: sign-in and caller class, two devices at once, real key
//! and mouse events, and pages without console errors.

use podstage_core::run::Outcome;
use podstage_core::saves::engine;
use podstage_core::saves::vault::Vault;
use podstage_proto::session_files::VaultPair;
use podstage_service::Running;
use podstage_testkit::browser::{self, Page};
use podstage_testkit::{World, covers, session_scene as scene};

use std::fs;
use std::sync::atomic::Ordering;

use crate::common::local_session::{host_of, origin, ticket};
use crate::common::manage::programs;
use crate::common::{LAN_ON, Request, local, opts, start_with, token};
use crate::routes_support::{Fix, SHARED, heroic_sideload, put};

const GAME: &str = r#"
[[sandbox]]
name = "stream-a"
port_base = 52000

[[sandbox]]
name = "stream-b"
port_base = 52400

[[game]]
id = "example-game"
name = "Example Game"
kind = "proton"
target = "/srv/games/example/Example.exe"
compat_tool = "GE-Proton9-20"
prefix_mode = "parallel"
"#;

const PNG_HEAD: &[u8] = b"\x89PNG\r\n\x1a\n";

/// One line of `journalctl -o json` from the session of `stream-a`.
const LOG_LINE: &str = concat!(
    r#"{"__REALTIME_TIMESTAMP":"1800000000000000","__CURSOR":"c1","#,
    r#""CONTAINER_NAME":"podstage-session-stream-a","MESSAGE":"Example line"}"#,
    "\n"
);

/// A service with LAN access on, sandboxes `stream-a` and `stream-b`, one
/// game, and every program a page may ask for declared.
fn host() -> (World, Running) {
    let world = World::new();
    programs(&world);
    world.run().on("journalctl", [""; 0]).ok(LOG_LINE);
    // The Devices page looks for other podstages when it opens.
    world.run().on("avahi-browse", [""; 0]).ok("");
    world.config(&format!("{LAN_ON}{GAME}"));
    let svc = start_with(&world, opts());
    (world, svc)
}

/// Signs `page` in as the local session on the Manage page `name`, as
/// `podstage open --page` does.
fn open_local(page: &Page<'_>, svc: &Running, name: &str) {
    page.goto(&local_url(svc, name));
    page.wait_for("#manage .m-content > *");
}

/// Signs `page` in as the local session and switches to Play.
fn open_play(page: &Page<'_>, svc: &Running) {
    page.goto(&local_url(svc, ""));
    page.click_on("#mode-switch");
    page.wait_for("[data-key=\"tile:stream-b\"]");
}

/// True for the failed loads a visit may log, each a last result there is
/// none of yet, which the contract answers 404 `not_found`: the doctor report
/// for Setup and the first run, the size of a sandbox for Sandboxes.
fn expected(error: &str) -> bool {
    error.contains("status of 404")
        && (error.ends_with("/api/v1/doctor") || error.ends_with("/sizes"))
}

/// The address of a fresh ticket; `name` is a Manage page or empty.
fn local_url(svc: &Running, name: &str) -> String {
    let body = if name.is_empty() {
        "{}".to_owned()
    } else {
        format!("{{\"page\":\"{name}\"}}")
    };
    ticket(svc, &body).1
}

fn url(svc: &Running, path: &str) -> String {
    format!("{}{path}", origin(svc))
}

/// Waits until the page's polls are answered and drawn, for what a page
/// must not show.
fn settle() {
    std::thread::sleep(std::time::Duration::from_millis(1200));
}

#[test]
fn test_every_page_loads_without_console_errors() {
    covers!("F-WEB-01", "F-WEB-14");
    let Some(browser) = browser::open() else {
        return;
    };
    let (world, svc) = host();
    // One signed-in device, so the device list has a row.
    token(&world);
    let mut failed = Vec::new();
    let mut check = |name: &str, page: &Page<'_>| {
        // A page that could not draw says so where it would show its data.
        let said = page.eval(
            "[...document.querySelectorAll('.error, [role=alert]')]
               .filter((n) => !n.closest('[hidden]')).map((n) => n.textContent)
               .filter(Boolean).join(' | ')",
        );
        if said != "" && !name.starts_with("used ticket") {
            failed.push(format!("{name}: shows {said}"));
        }
        for error in page.console_errors().into_iter().filter(|e| !expected(e)) {
            failed.push(format!("{name}: {error}"));
        }
    };

    // Per page, something that is drawn from the world's data only.
    for (name, drawn) in [
        ("session", "option[value=\"stream-a\"]"),
        ("sandboxes", "[data-action=\"session.start\"]"),
        ("games", "[data-key=\"example-game\"]"),
        ("setup", ".m-check-row"),
        ("logs", ".m-log-line"),
        ("devices", "[data-action=\"devices.revoke\"]"),
    ] {
        let page = browser.page();
        open_local(&page, &svc, name);
        page.wait_for(drawn);
        check(name, &page);
    }

    let page = browser.page();
    open_local(&page, &svc, "quit");
    page.wait_for(".m-dialog");
    check("quit", &page);

    let page = browser.page();
    open_play(&page, &svc);
    check("play", &page);

    let invite = local(&svc, &Request::post("/api/v1/auth/invite", "{}")).json();
    let code = invite["code"].as_str().expect("code");
    for (name, path, mark) in [
        (
            "login",
            "/login".to_owned(),
            "#request-access:not([hidden])",
        ),
        ("invite", format!("/i/{code}"), "#invite-form"),
        ("used ticket", "/local?t=used".to_owned(), "#login-form"),
    ] {
        let page = browser.page();
        page.goto(&url(&svc, &path));
        page.wait_for(mark);
        check(name, &page);
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn test_access_request_and_approval() {
    covers!("F-AUT-04", "F-WEB-02", "F-WEB-12");
    let Some(browser) = browser::open() else {
        return;
    };
    let (_world, svc) = host();
    let device = browser.page();
    device.goto(&url(&svc, "/login"));
    device.wait_for("#request-access:not([hidden])");
    device.fill("[name=device]", "tablet");
    device.click_on("[data-role=request]");
    device.wait_until("document.querySelector('[data-role=check]').textContent !== ''");
    let shown = device.text("[data-role=check]");
    let check = shown.rsplit(' ').next().unwrap_or_default().to_owned();
    assert!(check.parse::<u32>().is_ok(), "{shown}");

    let host_page = browser.page();
    open_local(&host_page, &svc, "devices");
    host_page.wait_for("[data-action=\"devices.allow\"]");
    let asked = host_page.text("#manage .m-content");
    assert!(
        asked.contains(&format!("Allow only if the device shows {check}.")),
        "{asked}"
    );
    host_page.click("devices.allow");
    host_page.click_on(".m-dialog input[type=radio][value=manage]");
    host_page.click_on(".m-dialog button.primary");
    host_page.wait_until("document.body.textContent.includes(\"'tablet' allowed.\")");

    // The device's next poll sets its cookie and leaves the sign-in page.
    device.wait_until("location.pathname === '/' && document.querySelector('#bar .brand')");
    device.wait_for("[data-page=\"session\"]");
    // Before the first report the doctor answers 404, which the browser logs.
    let errors: Vec<String> = device
        .console_errors()
        .into_iter()
        .filter(|e| !e.ends_with("/api/v1/doctor"))
        .collect();
    assert_eq!(errors, Vec::<String>::new());
    // A signed-in device is not the host: no action of the desktop.
    settle();
    assert_eq!(
        device.eval("document.querySelector('[data-action=\"session.quit\"]') === null"),
        true
    );
}

#[test]
fn test_ticket_link_opens_a_local_session_once() {
    covers!("F-WEB-02", "F-UI-12");
    let Some(browser) = browser::open() else {
        return;
    };
    let (_world, svc) = host();
    let link = local_url(&svc, "");
    assert!(link.contains(&host_of(&svc)), "{link}");

    let first = browser.page();
    first.goto(&link);
    first.wait_for("[data-action=\"session.quit\"]");
    // The ticket left the address.
    assert_eq!(first.eval("location.search"), "");

    let second = browser.page();
    second.goto(&link);
    second.wait_until("document.querySelector('[data-role=error]').textContent !== ''");
    let said = second.text("[data-role=error]");
    assert!(said.contains("Run podstage open again."), "{said}");
    second.goto(&url(&svc, "/"));
    second.wait_until("location.pathname === '/login'");
}

/// A link of another program or site comes without the SameSite=Strict
/// cookie, here from a page of another origin: a signed-in browser is sent to
/// the sign-in page and has to come from there to where the link led.
#[test]
fn test_a_link_from_outside_opens_its_page_for_a_signed_in_browser() {
    covers!("F-WEB-02", "F-UI-12");
    let Some(browser) = browser::open() else {
        return;
    };
    let (_world, svc) = host();
    let outside = format!(
        "data:text/html,<a href='{}'>podstage</a>",
        url(&svc, "/%23devices")
    );
    let device = browser.page();
    sign_in(&device, &svc);
    let desktop = browser.page();
    open_local(&desktop, &svc, "session");
    for page in [&device, &desktop] {
        page.goto(&outside);
        page.click_on("a");
        page.wait_for("[data-page=\"devices\"][aria-current=page]");
        assert_eq!(page.eval("location.pathname"), "/");
    }

    // Without a session it stays, and asks once.
    let stranger = browser.page();
    stranger.goto(&outside);
    stranger.click_on("a");
    stranger.wait_for("#request-access:not([hidden])");
    settle();
    assert_eq!(stranger.eval("location.pathname"), "/login");
    assert_eq!(
        stranger.eval(
            "performance.getEntriesByType('resource').filter((e) => new URL(e.name).pathname === '/').length"
        ),
        1
    );
    assert_eq!(stranger.console_errors(), Vec::<String>::new());
}

#[test]
fn test_arrow_keys_move_the_focus_on_play() {
    covers!("F-WEB-13", "F-WEB-04");
    let Some(browser) = browser::open() else {
        return;
    };
    let (_world, svc) = host();
    let page = browser.page();
    open_play(&page, &svc);
    let focused = "document.activeElement.dataset.key || document.activeElement.id";
    let expect = |key: &str, at: &str| {
        page.press(key);
        assert_eq!(page.eval(focused), at, "after {key}");
    };
    page.eval("document.querySelector('[data-key=\"tile:stream-a\"]').focus()");
    expect("ArrowRight", "tile:stream-b");
    expect("ArrowRight", "tile:+");
    // The end of a row keeps the focus inside Play.
    expect("ArrowRight", "tile:+");
    expect("ArrowLeft", "tile:stream-b");
    expect("ArrowUp", "mode-switch");
    // Down takes the tile nearest below the bar's switch at the right.
    expect("ArrowDown", "tile:+");
    expect("ArrowLeft", "tile:stream-b");
    page.press("Enter");
    page.wait_for("[data-key=\"back\"]");
    page.press("Escape");
    page.wait_for("[data-key=\"tile:stream-b\"]");

    let shot = tempfile::tempdir().expect("folder");
    let file = shot.path().join("play.png");
    page.screenshot(&file);
    assert!(std::fs::read(&file).expect("png").starts_with(PNG_HEAD));
}

#[test]
fn test_add_a_game_from_a_source() {
    covers!("F-UI-07", "F-WEB-09");
    let Some(browser) = browser::open() else {
        return;
    };
    let world = World::new();
    programs(&world);
    world.config(&format!("{LAN_ON}{GAME}"));
    let svc = start_with(&world, opts());
    let fix = Fix::around(world, svc);
    heroic_sideload(&fix);

    let page = browser.page();
    open_local(&page, &fix.svc, "games");
    // Add does nothing until the sandboxes are read, which the tiles show.
    page.wait_for("[data-key=\"example-game\"]");
    page.click("games.add_batch");
    page.click_on("[data-key=\"source:heroic\"]");
    page.wait_for("[data-key=\"row:Sample Quest\"] input[type=checkbox]:checked");
    page.click_on("[data-key=\"add-batch\"]");
    page.wait_until(
        "!document.querySelector('.m-dialog') || document.querySelector('.m-add-note.warn')",
    );
    page.wait_for("#manage [data-key=\"sample-quest\"]");
    let config = fix.config_text();
    assert!(config.contains("name = \"Sample Quest\""), "{config}");
}

#[test]
fn test_root_fix_falls_back_to_the_line_to_copy() {
    covers!("F-UI-09", "F-WEB-10");
    let Some(browser) = browser::open() else {
        return;
    };
    let world = World::new();
    // No polkit agent: pkexec answers 127.
    world
        .run()
        .on("pkexec", [""; 0])
        .ran(127, "", "Error executing command as another user\n");
    programs(&world);
    world.config(&format!("{LAN_ON}{GAME}"));
    let svc = start_with(&world, opts());

    let page = browser.page();
    open_local(&page, &svc, "setup");
    page.click("setup.fix_show");
    let line = page.text("#manage .m-check-row .m-full .mono");
    assert!(!line.is_empty());
    page.click("setup.root_run");
    page.wait_until("document.body.textContent.includes('Run the command by hand.')");
    assert_eq!(page.text("#manage .m-check-row .m-full .mono"), line);
    assert!(
        world.run().calls().iter().any(|c| c.program == "pkexec"),
        "pkexec was not asked"
    );
}

/// Signs `page` in as a managing device with a code, as a person types it in.
fn sign_in(page: &Page<'_>, svc: &Running) {
    let invite = Request::post("/api/v1/auth/invite", r#"{"right":"manage"}"#);
    let invite = local(svc, &invite).json();
    page.goto(&url(svc, "/login"));
    page.fill("[name=code]", invite["code"].as_str().expect("code"));
    page.fill("[name=device]", "tablet");
    page.click_on("#login-form button[type=submit]");
    page.wait_until("location.pathname === '/' && document.querySelector('#bar .brand')");
}

/// The desktop Steam of this user runs and closes on `steam -shutdown`: a
/// signed-in device is asked before a start closes it.
#[test]
fn test_start_with_a_blocker_and_its_answer() {
    covers!("F-UI-03", "F-WEB-07", "R-SRV-09");
    let Some(browser) = browser::open() else {
        return;
    };
    let s = scene::bare(52900);
    s.w.sandbox("stream-a").logged_in("player_one");
    s.w.sandbox("stream-b");
    s.config("steam = true", "");
    let home = s.ctx.paths.home.clone().expect("home");
    s.procs
        .add_complete(2000, "steamwebhelper")
        .cmdline(["/x/steamwebhelper"])
        .environ([("HOME", home.to_str().expect("utf-8"))]);
    s.runs();
    let procs = s.procs.clone();
    s.w.run().on("steam", ["-shutdown"]).answer_with(move |_| {
        procs.remove(2000);
        Outcome::Ran {
            status: 0,
            out: String::new(),
            err: String::new(),
            truncated: false,
        }
    });
    s.w.run().on("journalctl", [""; 0]).ok("");
    // For the first run's doctor, which a signed-in device starts too.
    programs(&s.w);
    let config = fs::read_to_string(s.ctx.paths.config_file()).expect("config");
    s.w.config(&format!("{config}\n[web]\nlan = true\n"));
    let svc = podstage_service::start(s.ctx.clone(), opts()).expect("start the service");

    let page = browser.page();
    sign_in(&page, &svc);
    // Chosen by hand: the first run's jump to Setup would otherwise replace
    // the page under the click.
    page.click_on("[data-page=\"session\"]");
    page.click("session.start");
    page.wait_for("[data-action=\"session.answer_close_desktop_steam\"]");
    assert_eq!(s.runs.load(Ordering::SeqCst), 0, "started unasked");
    // A destructive answer takes no press from the first 600 ms.
    settle();
    page.click("session.answer_close_desktop_steam");
    page.wait_until("document.querySelector('[data-action=\"session.stop\"]:not([disabled])')");
    assert_eq!(s.runs.load(Ordering::SeqCst), 1);
    assert!(
        s.w.run().calls().iter().any(|c| c.program == "steam"),
        "the desktop Steam was not closed"
    );
    let errors: Vec<String> = page
        .console_errors()
        .into_iter()
        .filter(|e| !expected(e))
        .collect();
    assert_eq!(errors, Vec::<String>::new());
    svc.stop().expect("stop");
}

#[test]
fn test_add_a_sandbox_on_an_existing_folder() {
    covers!("F-UI-04", "F-WEB-08");
    let Some(browser) = browser::open() else {
        return;
    };
    let (world, svc) = host();
    let folder = world.paths().data_dir.join("homes/stream-c");
    fs::create_dir_all(folder.join(".local/share/Steam/steamapps/compatdata/4000"))
        .expect("an old HOME");

    let page = browser.page();
    open_local(&page, &svc, "sandboxes");
    page.click("sandboxes.add");
    page.click("sandboxes.adopt");
    page.wait_until("document.querySelector('.m-dialog option[value$=\"/stream-c\"]')");
    page.click("sandboxes.adopt_check");
    page.wait_until("document.querySelector('.m-dialog').textContent.includes('1 Wine prefixes.')");
    assert_eq!(
        page.eval("document.querySelector('.m-dialog input[name=name]').value"),
        "stream-c"
    );
    // Another name than the folder's: the sandbox is on the folder only if
    // the page sends its path.
    page.fill(".m-dialog input[name=name]", "stream-d");
    page.click_on(".m-dialog button[type=submit]");
    page.wait_until("document.querySelector('.m-sb-head h1').textContent === 'stream-d'");
    let listed = local(&svc, &Request::get("/api/v1/sandboxes")).json();
    let made = listed["sandboxes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|sb| sb["name"] == "stream-d")
        .map(|sb| sb["home_dir"].clone());
    assert_eq!(
        made,
        Some(folder.to_str().expect("utf-8").into()),
        "{listed}"
    );
    assert!(
        folder
            .join(".local/share/Steam/steamapps/compatdata/4000")
            .is_dir()
    );
}

#[test]
fn test_a_setting_of_a_sandbox_saves_by_itself() {
    covers!("F-UI-04", "F-WEB-08");
    let Some(browser) = browser::open() else {
        return;
    };
    let (_world, svc) = host();
    let listed = || local(&svc, &Request::get("/api/v1/sandboxes")).json();
    let before = listed();
    let page = browser.page();
    open_local(&page, &svc, "sandboxes");
    page.click_on("[data-key=\"advanced\"]");
    let field = "[data-key=\"port_base\"]";
    let said = format!("document.querySelector('{field}').closest('.m-set').textContent");

    // The host refuses it: the reason is at the field, which keeps the text.
    page.fill(field, "80");
    page.wait_until(&format!("{said}.includes('Not saved')"));
    settle();
    let typed = page.eval(&format!("document.querySelector('{field}').value"));
    assert_eq!((typed, listed()), ("80".into(), before));

    page.fill(field, "53000");
    page.wait_until(&format!("{said}.includes('Saved.')"));
    assert_eq!(listed()["sandboxes"][0]["port_base"], 53000);
}

#[test]
fn test_resolve_a_save_conflict() {
    covers!("F-SAV-07", "F-SAV-13", "F-WEB-09", "R-UI-09");
    let Some(browser) = browser::open() else {
        return;
    };
    let world = World::new();
    programs(&world);
    world.config(&format!(
        "{LAN_ON}{}",
        GAME.split("[[game]]").next().unwrap_or_default()
    ));
    let svc = start_with(&world, opts());
    let fix = Fix::around(world, svc);
    fix.config(SHARED);
    // Both sides hold a save and no state they agreed on: a conflict.
    let vault = fix.data().join("saves/_shared/example-game");
    let (desktop, sandbox) = (
        fix.world.root().join("bound/host"),
        fix.world.root().join("bound/sandbox"),
    );
    put(vault.join("lock"), "");
    let pair = VaultPair {
        host: desktop.display().to_string(),
        sandbox: sandbox.display().to_string(),
        host_real: Some(desktop.display().to_string()),
        lock: None,
    };
    put(
        vault.join("pairs.json"),
        serde_json::to_string(&[pair]).expect("pairs"),
    );
    put(desktop.join("a.sav"), "host");
    put(sandbox.join("a.sav"), "sandbox");
    engine::pre(
        &fix.world.ctx(),
        &Vault::open(&vault).expect("vault"),
        "example-game",
        4242,
    )
    .expect("the sync before a session");

    let page = browser.page();
    open_local(&page, &fix.svc, "games");
    // Through the list of all saves.
    page.wait_until(
        "document.querySelector('[data-action=\"games.saves_list\"]').checkVisibility()",
    );
    page.click("games.saves_list");
    page.wait_for("[data-key=\"example-game/\"]");
    assert!(
        page.text("[data-key=\"example-game/\"]")
            .contains("Conflict")
    );
    page.click_on("[data-key=\"example-game/\"]");
    page.wait_for("[data-action=\"games.saves_keep_sandbox\"]");
    page.click("games.saves_keep_sandbox");
    page.wait_until("document.querySelectorAll('.m-dialog').length === 2");
    settle();
    page.click_on(".m-dialog button.primary");
    page.wait_until("document.body.textContent.includes('keeping sandbox')");
    let status = fix
        .local(
            "GET",
            "/api/v1/sandboxes/stream-a/games/example-game/saves",
            None,
        )
        .json();
    assert_eq!(status["pending_resolution"], "sandbox", "{status}");
    assert_eq!(page.console_errors(), Vec::<String>::new());
}
