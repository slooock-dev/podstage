//! The play routes over the service: state, start check, start, stop,
//! preview and logs, on the machine of the core's lifecycle tests. Device
//! rights on them: `routes_play/rights.rs`; the stream ticket, connect and
//! the streamed login: `routes_play/stream.rs`.

mod common;

#[path = "routes_play/rights.rs"]
mod rights;
#[path = "../../core/tests/lifecycle/scene.rs"]
mod scene;
#[path = "routes_play/stream.rs"]
mod stream;

use std::sync::mpsc;
use std::time::Duration;

use common::jobs::{held, route, session, wait_done};
use common::local_session::{host_of, loopback, origin, session as page_cookie};
use common::{Answer, Request, local, opts, send, tcp, token};
use podstage_core::config::{self, Surface};
use podstage_core::locks;
use podstage_core::run::{Caller, Outcome};
use podstage_core::session::Kind;
use podstage_core::session::state::{self, Record};
use podstage_proto::Code;
use podstage_proto::api::{JobState, Origin};
use podstage_proto::contract::{Contract, check_sample};
use podstage_service::Running;
use podstage_service::tray::model::{self, Action, Extras};
use podstage_testkit::covers;
use scene::{Scene, bare, container_id, put, scene, sid};
use serde_json::{Value, json};

const STARTED: u64 = 1_000_000;

fn contract() -> Contract {
    Contract::load(include_str!("../../../contracts/client-v2.json")).unwrap()
}

/// A service on the scene's machine with LAN access on.
fn serve(s: &Scene) -> Running {
    let config = std::fs::read_to_string(s.ctx.paths.config_file()).unwrap();
    s.w.config(&format!("{config}\n[web]\nlan = true\n"));
    podstage_service::start(s.ctx.clone(), opts()).expect("start the service")
}

fn sample(object: &str, answer: &Answer) -> Value {
    assert_eq!(answer.status, 200, "{answer:?}");
    let value = answer.json();
    check_sample(&contract(), object, &value).unwrap_or_else(|e| panic!("{e}: {value}"));
    value
}

fn post(target: &str, body: Value) -> Request {
    Request::post(target, &body.to_string())
}

/// The id of a job a route started.
fn job_id(answer: &Answer) -> String {
    assert_eq!(answer.status, 202, "{answer:?}");
    let value = answer.json();
    check_sample(&contract(), "JobStarted", &value).unwrap();
    value["job"].as_str().unwrap().to_owned()
}

/// A session state of `name` with a running container.
fn running(s: &Scene, name: &str, surface: Surface) {
    let id = container_id(1);
    s.running(name, &id);
    let record = Record {
        owner: "owner".to_owned(),
        started: STARTED,
        origin: Origin::Surface,
        kind: Kind::Play,
        surface,
        resolution: "1920x1080@60".to_owned(),
        container: Some(id),
        home: s.home(name),
        library_rw: false,
        writes: Some(vec![s.home(name)]),
        prefixes: Vec::new(),
        kept: Vec::new(),
        app: None,
        mouse_keyboard: true,
    };
    state::save(&s.ctx, &sid(name), &record).unwrap();
}

/// The desktop Steam of this user runs.
fn desktop_steam(s: &Scene) {
    let home = s.ctx.paths.home.clone().unwrap();
    s.procs
        .add_complete(2000, "steamwebhelper")
        .cmdline(["/x/steamwebhelper"])
        .environ([("HOME", home.to_str().unwrap())]);
}

fn blockers(value: &Value) -> Vec<&str> {
    value["blockers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["code"].as_str().unwrap())
        .collect()
}

#[test]
fn test_state_shows_what_the_monitor_reads() {
    covers!("F-API-03");
    let s = scene(52000);
    s.config_with("", "", "\n[host]\nmax_sessions = 2\n");
    running(&s, "stream-a", Surface::Podstage);
    let thumb = s.home("stream-a").join(".cache/podstage/thumb.png");
    put(&thumb, b"png");
    let svc = serve(&s);
    let state = sample("State", &local(&svc, &Request::get("/api/v1/state")));
    let session = &state["sessions"][0];
    assert_eq!(session["sandbox"], "stream-a");
    assert_eq!(session["status"], "running");
    assert_eq!(session["preview"], "ready");
    assert!(state["host"]["load"]["ram_total_mb"].is_number(), "{state}");
    assert_eq!(state["sandboxes"][0]["status"], "running");
    assert_eq!(state["sandboxes"][1]["status"], "ready");
    // One snapshot for every viewer, for a second.
    let asked = s.w.run().calls().len();
    let device = token(&s.w);
    let again = sample(
        "State",
        &send(&svc, &Request::get("/api/v1/state").bearer(&device)),
    );
    assert_eq!(again["sessions"], state["sessions"]);
    assert_eq!(s.w.run().calls().len(), asked, "no second build");
    send(&svc, &Request::get("/api/v1/state")).refused(401, "unauthorized");
    local(&svc, &Request::get("/api/v1/state?x=1")).refused(400, "invalid");
    svc.stop().unwrap();
}

/// A machine whose desktop Steam runs and closes on `steam -shutdown`,
/// with a set up Steam sandbox `stream-a`.
fn beside_desktop_steam(base: u16) -> Scene {
    let s = bare(base);
    s.w.sandbox("stream-a").logged_in("player_one");
    s.w.sandbox("stream-b");
    s.config("steam = true", "");
    desktop_steam(&s);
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
    s
}

/// `req` as the page of a local session sends it.
fn from_page(svc: &Running, req: Request, cookie: &str) -> Answer {
    let req = req
        .set("Host", &host_of(svc))
        .header("Cookie", cookie)
        .header("Origin", &origin(svc));
    tcp(loopback(svc), &req)
}

fn desktop_steam_asked(state: &Value) -> bool {
    state["sandboxes"][0]["blockers"]
        .to_string()
        .contains("desktop_steam")
}

/// The host's own page is at the host, as the socket is: the setting is the
/// standing answer and nothing asks about the desktop Steam.
#[test]
fn test_the_cookie_page_is_not_asked_about_the_desktop_steam() {
    covers!("R-SRV-09", "T-API-17");
    let s = beside_desktop_steam(52600);
    let svc = serve(&s);
    let cookie = page_cookie(&svc);
    let body = json!({"sandbox": "stream-a"});
    let check = from_page(&svc, post("/api/v1/session/check", body.clone()), &cookie);
    let check = sample("StartCheck", &check);
    assert!(!blockers(&check).contains(&"desktop_steam"), "{check}");
    let state = from_page(&svc, Request::get("/api/v1/state"), &cookie);
    let state = sample("State", &state);
    assert!(!desktop_steam_asked(&state), "{state}");
    assert_eq!(state["sandboxes"][0]["status"], "ready", "{state}");
    let answer = from_page(&svc, post("/api/v1/session/start", body), &cookie);
    wait_done(svc.jobs(), &job_id(&answer));
    svc.stop().unwrap();
}

/// A token caller is a device: asked, and its "always close" stores the
/// remote setting and nothing else.
#[test]
fn test_a_token_device_is_asked_and_always_close_stores_the_remote_setting() {
    covers!("R-SRV-09", "T-API-17");
    crate::calls!("play.check");
    let s = beside_desktop_steam(52700);
    let svc = serve(&s);
    let device = token(&s.w);
    let body = json!({"sandbox": "stream-a"});
    let start = |body: Value| send(&svc, &post("/api/v1/session/start", body).bearer(&device));
    let check = send(
        &svc,
        &post("/api/v1/session/check", body.clone()).bearer(&device),
    );
    let check = sample("StartCheck", &check);
    assert!(blockers(&check).contains(&"desktop_steam"), "{check}");
    let state = send(&svc, &Request::get("/api/v1/state").bearer(&device));
    let state = sample("State", &state);
    assert!(desktop_steam_asked(&state), "{state}");
    assert_eq!(state["sandboxes"][0]["status"], "blocked", "{state}");
    let answer = start(body.clone());
    answer.refused(409, "blocked");
    assert!(answer.json().to_string().contains("desktop_steam"));
    assert!(svc.jobs().running().is_empty());
    // No body key names the caller.
    for key in ["remote", "attach", "app", "caller"] {
        let mut named = body.clone();
        named[key] = json!(false);
        start(named).refused(400, "bad_json");
    }
    let before = config::load(&s.ctx).unwrap();
    let mut always = body;
    always["always_close_desktop_steam"] = json!(true);
    wait_done(svc.jobs(), &job_id(&start(always)));
    let mut after = config::load(&s.ctx).unwrap();
    assert!(after.host.close_desktop_steam_remote);
    after.host.close_desktop_steam_remote = false;
    assert_eq!(after, before, "nothing else is stored");
    svc.stop().unwrap();
}

/// The tray is at the host: its Start starts beside a running desktop Steam
/// and opens no page for a question only a device is asked.
#[test]
fn test_the_tray_starts_beside_the_desktop_steam() {
    covers!("R-SRV-09");
    let s = beside_desktop_steam(52800);
    let svc = serve(&s);
    let shared = svc.shared();
    let built = shared.snapshot.subscribe();
    let read = shared
        .snapshot
        .for_reader(&shared.ctx, &shared.jobs, Some(&Caller::Local))
        .unwrap();
    let handed = built.borrow().clone().unwrap();
    for state in [&read, &handed] {
        let menu = model::model(state, &Extras::default(), "en");
        let entry = menu
            .find("session.start:stream-a")
            .unwrap_or_else(|| panic!("no Start entry: {menu:?}"));
        assert_eq!(
            entry.action,
            Some(Action::Call {
                route: "play.start",
                body: json!({"sandbox": "stream-a"}),
            })
        );
    }
    svc.stop().unwrap();
}

#[test]
fn test_check_refuses_what_it_cannot_judge() {
    let s = scene(52900);
    let svc = serve(&s);
    let check = |body| local(&svc, &post("/api/v1/session/check", body));
    check(json!({"sandbox": "_runtime"})).refused(400, "invalid");
    check(json!({"sandbox": "stream-z"})).refused(404, "not_found");
    let ok = sample("StartCheck", &check(json!({"sandbox": "stream-a"})));
    assert_eq!(blockers(&ok), Vec::<&str>::new());
    send(
        &svc,
        &post("/api/v1/session/check", json!({"sandbox": "stream-a"})),
    )
    .refused(401, "unauthorized");
    svc.stop().unwrap();
}

/// A field error answers before the lane's `busy`.
#[test]
fn test_field_errors_answer_before_busy() {
    covers!("T-API-15");
    let s = scene(53200);
    let svc = serve(&s);
    let (_id, release) = held(svc.jobs(), session("stream-a"));
    let start = |body| local(&svc, &post("/api/v1/session/start", body));
    start(json!({"sandbox": "stream-a", "surface": "desktop"})).refused(400, "bad_json");
    let answer = start(json!({"sandbox": "stream-a", "resolution": "large"}));
    answer.refused(400, "invalid");
    assert!(answer.json()["error"]["fields"]["resolution"].is_string());
    start(json!({"sandbox": "_runtime"})).refused(400, "invalid");
    start(json!({"sandbox": "stream-z"})).refused(404, "not_found");
    start(json!({"sandbox": "stream-a"})).refused(409, "busy");
    drop(release);
    svc.stop().unwrap();
}

#[test]
fn test_a_second_start_is_busy_and_blockers_answer_before_a_job() {
    covers!("T-API-16");
    crate::calls!("play.start", "play.stop");
    let s = scene(53500);
    let svc = serve(&s);
    let (tx, rx) = mpsc::channel::<()>();
    let (entered, at_run) = mpsc::channel::<()>();
    let rx = std::sync::Mutex::new(rx);
    s.runs_with(move |_| {
        let _ = entered.send(());
        let _ = rx.lock().unwrap().recv_timeout(Duration::from_secs(20));
    });
    let start = |body| local(&svc, &post("/api/v1/session/start", body));
    let id = job_id(&start(json!({"sandbox": "stream-a"})));
    at_run.recv_timeout(Duration::from_secs(20)).unwrap();
    let second = start(json!({"sandbox": "stream-a"}));
    second.refused(409, "busy");
    assert_eq!(second.json()["error"]["job"], json!(id));
    drop(tx);
    let job = wait_done(svc.jobs(), &id);
    let read = sample(
        "Job",
        &local(&svc, &Request::get(&format!("/api/v1/jobs/{id}"))),
    );
    assert_eq!(read["state"], "done", "{read} {job:?}");
    check_sample(&contract(), "Started", &read["result"]).unwrap();
    assert_eq!(read["result"]["sandbox"], "stream-a");
    // Gates that hold refuse on the request, no job remains.
    let answer = start(json!({"sandbox": "stream-b", "surface": "bigpicture"}));
    answer.refused(409, "blocked");
    let found = &answer.json()["error"]["blockers"];
    assert!(found.to_string().contains("steam_off"), "{found}");
    assert!(svc.jobs().running().is_empty());
    // A lock of another process (the CLI) is busy without a job.
    let holder = lock_elsewhere(&s, "stream-b");
    let answer = start(json!({"sandbox": "stream-b"}));
    answer.refused(409, "busy");
    assert!(answer.json()["error"]["job"].is_null());
    drop(holder);
    // Stopping the session the start made.
    let stop = |body| local(&svc, &post("/api/v1/session/stop", body));
    let id = job_id(&stop(json!({"sandbox": "stream-a"})));
    wait_done(svc.jobs(), &id);
    let read = local(&svc, &Request::get(&format!("/api/v1/jobs/{id}"))).json();
    assert_eq!(read["state"], "done", "{read}");
    check_sample(&contract(), "Stopped", &read["result"]).unwrap();
    assert_eq!(read["result"]["stopped"], true);
    svc.stop().unwrap();
}

/// The session lock of `name` held by another thread. Dropped, the thread
/// lets it go and ends before the drop returns: a request right after it
/// finds the lock free, never busy by timing.
struct Elsewhere(Option<(mpsc::Sender<()>, std::thread::JoinHandle<()>)>);

impl Drop for Elsewhere {
    fn drop(&mut self) {
        if let Some((release, thread)) = self.0.take() {
            drop(release);
            let _ = thread.join();
        }
    }
}

fn lock_elsewhere(s: &Scene, name: &str) -> Elsewhere {
    let (release, held) = mpsc::channel::<()>();
    let (ready, is_ready) = mpsc::channel::<()>();
    let (ctx, name) = (s.ctx.clone(), sid(name));
    let thread = std::thread::spawn(move || {
        let _guard = locks::sandbox(&ctx, &name, Duration::ZERO).unwrap();
        ready.send(()).unwrap();
        let _ = held.recv();
    });
    is_ready.recv().unwrap();
    Elsewhere(Some((release, thread)))
}

#[test]
fn test_stop_refuses_and_fails_with_its_codes() {
    let s = scene(53800);
    let svc = serve(&s);
    let stop = |body| local(&svc, &post("/api/v1/session/stop", body));
    stop(json!({"sandbox": "no/name"})).refused(400, "invalid");
    send(
        &svc,
        &post("/api/v1/session/stop", json!({"sandbox": "stream-a"})),
    )
    .refused(401, "unauthorized");
    let (held_id, release) = held(svc.jobs(), session("stream-a"));
    let answer = stop(json!({"sandbox": "stream-a"}));
    answer.refused(409, "busy");
    assert_eq!(answer.json()["error"]["job"], json!(held_id));
    drop(release);
    let holder = lock_elsewhere(&s, "stream-b");
    stop(json!({"sandbox": "stream-b"})).refused(409, "busy");
    drop(holder);
    // No state names a container and podman does not answer.
    s.w.run()
        .on(
            "podman",
            ["ps", "-a", "--filter", "name=^podstage-session-"],
        )
        .no_answer();
    let id = job_id(&stop(json!({"sandbox": "stream-b"})));
    let job = wait_done(svc.jobs(), &id);
    assert_eq!(job.code.map(|c| c.as_str()), Some("no_answer"), "{job:?}");
    // The runtime session is stopped by its name.
    job_id(&stop(json!({"sandbox": "_runtime"})));
    svc.stop().unwrap();
}

/// A name that is no sandbox is refused before its lock file is made: lock
/// files are never removed, and past 1024 the guards that list them give up.
#[test]
fn test_stop_of_an_unknown_name_makes_no_lock_file() {
    let s = scene(53900);
    let svc = serve(&s);
    let stop = |body| local(&svc, &post("/api/v1/session/stop", body));
    stop(json!({"sandbox": "stream-z"})).refused(404, "not_found");
    assert!(!s.ctx.paths.locks_dir().join("stream-z.lock").exists());
    // A session that outlived its sandbox is still stopped.
    running(&s, "stream-c", Surface::Podstage);
    let id = job_id(&stop(json!({"sandbox": "stream-c"})));
    assert_eq!(wait_done(svc.jobs(), &id).state, JobState::Done);
    svc.stop().unwrap();
}

/// A live host login lease holds the sandbox against a start.
#[test]
fn test_a_start_is_refused_while_a_host_login_holds_the_sandbox() {
    covers!("T-API-23");
    crate::calls!("play.start", "sandboxes.host_login_prepare");
    let s = bare(54500);
    s.w.sandbox("stream-a").logged_in("player_one");
    s.w.sandbox("stream-b");
    s.config("steam = true", "");
    s.runs();
    let svc = serve(&s);
    let body = json!({"sandbox": "stream-a"});
    let check = local(&svc, &post("/api/v1/session/check", body.clone()));
    assert_eq!(blockers(&sample("StartCheck", &check)), Vec::<&str>::new());
    let prepare = "/api/v1/sandboxes/stream-a/host-login/prepare";
    let id = job_id(&local(&svc, &post(prepare, json!({}))));
    assert_eq!(wait_done(svc.jobs(), &id).state, JobState::Done);
    let answer = local(&svc, &post("/api/v1/session/start", body));
    answer.refused(409, "blocked");
    let found = &answer.json()["error"];
    assert_eq!(blockers(found), ["sandbox_steam_open"], "{found}");
    assert!(svc.jobs().running().is_empty());
    svc.stop().unwrap();
}

/// No core path answers `other_session` to a stop.
#[test]
fn test_stop_lists_no_other_session() {
    let route = route("play.stop");
    assert!(!route.codes.contains(&Code::OtherSession));
    assert!(!route.job_codes.contains(&Code::OtherSession));
}

#[test]
fn test_preview_answers_for_a_live_session_only() {
    covers!("F-API-04", "T-API-13");
    crate::calls!("play.preview");
    let s = scene(54100);
    running(&s, "stream-a", Surface::Podstage);
    let thumb = s.home("stream-a").join(".cache/podstage/thumb.png");
    put(&thumb, b"\x89PNG-one");
    let svc = serve(&s);
    let device = token(&s.w);
    let get =
        |sandbox: &str| Request::get(&format!("/api/v1/session/preview.png?sandbox={sandbox}"));
    let answer = send(&svc, &get("stream-a").bearer(&device));
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(answer.body, b"\x89PNG-one");
    assert_eq!(answer.header("Content-Type"), Some("image/png"));
    assert_eq!(answer.header("Cache-Control"), Some("private, no-cache"));
    let etag = answer.header("ETag").unwrap().to_owned();
    let same = send(
        &svc,
        &get("stream-a")
            .bearer(&device)
            .header("If-None-Match", &etag),
    );
    assert_eq!((same.status, same.body.len()), (304, 0), "{same:?}");
    assert_eq!(same.header("ETag"), Some(etag.as_str()));
    put(&thumb, b"\x89PNG-two");
    let new = send(
        &svc,
        &get("stream-a")
            .bearer(&device)
            .header("If-None-Match", &etag),
    );
    assert_eq!(new.status, 200, "{new:?}");
    send(&svc, &get("stream-a")).refused(401, "unauthorized");
    local(&svc, &get("stream-b")).refused(404, "no_preview");
    local(&svc, &get("stream-z")).refused(404, "no_preview");
    local(&svc, &Request::get("/api/v1/session/preview.png")).refused(400, "invalid");
    local(&svc, &get("no%2Fname")).refused(400, "invalid");
    // A link planted in the sandbox hands out nothing.
    let secret = s.root().join("secret");
    put(&secret, b"secret");
    std::fs::remove_file(&thumb).unwrap();
    std::os::unix::fs::symlink(&secret, &thumb).unwrap();
    local(&svc, &get("stream-a")).refused(404, "no_preview");
    // A dead session's state does not serve its last frame.
    std::fs::remove_file(&thumb).unwrap();
    put(&thumb, b"\x89PNG-old");
    s.pod
        .remove_container(&s.ctx.paths.container_name(&sid("stream-a")));
    local(&svc, &get("stream-a")).refused(404, "no_preview");
    svc.stop().unwrap();
}

#[test]
fn test_logs_read_the_named_session() {
    crate::calls!("play.logs");
    let s = scene(54400);
    let line = json!({
        "CONTAINER_NAME": s.ctx.paths.container_name(&sid("stream-a")),
        "__REALTIME_TIMESTAMP": "1000000000000",
        "__CURSOR": "c-1",
        "MESSAGE": "Example Game started",
    });
    s.w.run()
        .on("journalctl", ["-o", "json"])
        .ok(&format!("{line}\n"));
    let svc = serve(&s);
    let get = |q: &str| local(&svc, &Request::get(&format!("/api/v1/logs{q}")));
    let page = sample("LogPage", &get("?sandbox=stream-a&limit=5"));
    assert_eq!(page["lines"][0]["msg"], "Example Game started");
    assert_eq!(page["cursor"], "c-1");
    sample("LogPage", &get("?cursor=c-1"));
    sample("LogPage", &get("?sandbox=_runtime"));
    get("?sandbox=stream-z").refused(400, "invalid");
    get("?sandbox=no%2Fname").refused(400, "invalid");
    get("?limit=many").refused(400, "invalid");
    get("?since=c-1").refused(400, "invalid");
    send(&svc, &Request::get("/api/v1/logs")).refused(401, "unauthorized");
    svc.stop().unwrap();
}
