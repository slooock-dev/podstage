//! End session and resolve go through request.json and answer.json.

mod common;

use std::fs;

use common::{STARTED, Scene, wait_for};
use podstage_launcher::app::Launcher;
use podstage_launcher::overlay::Choice;
use podstage_launcher::requests;
use podstage_proto::GameId;
use podstage_proto::api::Side;
use podstage_proto::session_files::{RequestFile, RequestOp};
use podstage_sdlui::Action;

fn request(s: &Scene) -> std::path::PathBuf {
    s.file(".cache/podstage/request.json")
}

fn answer(s: &Scene, text: &str) {
    s.write(".cache/podstage/answer.json", text);
}

/// Ticks until the request is written.
fn until_requested(s: &Scene, l: &mut Launcher, now: &mut u64) {
    wait_for("the request", || {
        *now += 100;
        l.tick(*now);
        request(s).exists()
    });
}

#[test]
fn request_is_written_atomically_and_answer_read_once() {
    podstage_testkit::covers!("F-LCH-09", "R-LCH-02", "R-LCH-06");
    let s = Scene::new();
    s.write(
        ".cache/podstage/answer.json",
        "{\"op\":\"stop\",\"started\":1,\"ok\":true}",
    );
    let req = RequestFile {
        op: RequestOp::Stop,
        started: STARTED,
        game: None,
        keep: None,
    };
    requests::send(&s.home(), &req).expect("send");
    assert_eq!(
        fs::read_to_string(request(&s)).expect("request"),
        format!("{{\"op\":\"stop\",\"started\":{STARTED}}}")
    );
    let left: Vec<String> = fs::read_dir(s.file(".cache/podstage"))
        .expect("folder")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["request.json"], "the old answer and no temp file");
    assert!(requests::take_answer(&s.home(), &req).is_none());
    // Another request's answer is not ours.
    answer(
        &s,
        "{\"op\":\"stop\",\"started\":2,\"ok\":true,\"detail\":\"\"}",
    );
    assert!(requests::take_answer(&s.home(), &req).is_none());
    answer(
        &s,
        &format!(
            "{{\"op\":\"stop\",\"started\":{STARTED},\"ok\":false,\"code\":\"busy\",\"detail\":\"no\",\"x\":1}}"
        ),
    );
    let got = requests::take_answer(&s.home(), &req).expect("answer");
    assert!(!got.ok);
    assert_eq!(got.detail, "no");
    assert!(
        requests::take_answer(&s.home(), &req).is_none(),
        "read once"
    );
}

#[test]
fn no_request_without_a_stamp() {
    podstage_testkit::covers!("F-LCH-09", "R-LCH-06", "T-LCH-01");
    let s = Scene::new();
    s.games(0, "", &[("example-game", "Example Game")]);
    let mut l = s.launcher();
    l.choose(Choice::ConfirmEndSession);
    l.tick(1000);
    assert!(!request(&s).exists());
    assert_eq!(
        l.note(),
        "The session could not be ended from here. Stop it on the host."
    );
}

#[test]
fn end_session_ends_the_game_first() {
    podstage_testkit::covers!("F-LCH-09", "T-LCH-03");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    let home = s.home();
    s.stub(
        "example-game",
        &format!(
            "export HOME='{}'\nPODSTAGE_SAVES_GAME=example-game sh -c 'echo $$ > \"$HOME/game.pid\"; exec sleep 60'\n\
             echo posted > \"$HOME/posted\"\n",
            home.display()
        ),
    );
    let mut l = s.launcher();
    l.play(&GameId::parse("example-game").expect("id"));
    wait_for("the game", || s.file("game.pid").exists());
    l.choose(Choice::ConfirmEndSession);
    let mut now = 0;
    until_requested(&s, &mut l, &mut now);
    assert!(
        s.file("posted").exists(),
        "the runner posted before the stop request"
    );
}

#[test]
fn refusal_detail_reaches_the_menu() {
    podstage_testkit::covers!("F-LCH-07", "F-LCH-09");
    let s = Scene::new();
    s.games(STARTED, "", &[]);
    let mut l = s.launcher();
    l.choose(Choice::ConfirmEndSession);
    let mut now = 0;
    until_requested(&s, &mut l, &mut now);
    answer(
        &s,
        &format!(
            "{{\"op\":\"stop\",\"started\":{STARTED},\"ok\":false,\"code\":\"busy\",\"detail\":\"the session is busy\"}}"
        ),
    );
    now += 1000;
    l.tick(now);
    let top = l.top().expect("the menu");
    assert!(
        top.lines.iter().any(|(t, _)| t == "the session is busy"),
        "{top:?}"
    );
    assert!(top.buttons.iter().any(|(_, c)| *c == Choice::EndSession));
}

#[test]
fn an_unanswered_end_session_gives_up_after_90_s() {
    podstage_testkit::covers!("F-LCH-09");
    let s = Scene::new();
    s.games(STARTED, "", &[]);
    let mut l = s.launcher();
    l.choose(Choice::ConfirmEndSession);
    let mut now = 0;
    until_requested(&s, &mut l, &mut now);
    l.tick(now + 89_000);
    assert!(l.top().is_some(), "still waiting");
    l.tick(now + 91_000);
    assert!(l.top().is_none());
    assert_eq!(
        l.note(),
        "The session could not be ended from here. Stop it on the host."
    );
    assert!(
        !request(&s).exists(),
        "a late service must not stop the session"
    );
}

#[test]
fn a_save_conflict_is_resolved_by_request() {
    podstage_testkit::covers!("F-LCH-08", "F-LCH-07");
    let s = Scene::new();
    let vault = s.dir.path().join("vault");
    fs::create_dir_all(&vault).expect("vault");
    fs::write(vault.join("pairs.json"), "[{}]").expect("pairs");
    fs::write(
        vault.join("state.json"),
        "{\"pairs\":{\"0\":{\"status\":\"conflict\",\"conflict\":{}}}}",
    )
    .expect("state");
    s.write(
        ".local/share/podstage/games.json",
        &format!(
            "{{\"sandbox\":\"stream-a\",\"started\":{STARTED},\"language\":\"en\",\"games\":[\
             {{\"id\":\"example-game\",\"name\":\"Example Game\",\"prefix_kind\":\"parallel\",\
             \"vault\":\"{}\"}}]}}",
            vault.display()
        ),
    );
    let mut l = s.launcher();
    l.on(Action::Menu);
    l.choose(Choice::Conflicts);
    let id = GameId::parse("example-game").expect("id");
    l.choose(Choice::Pick(id.clone()));
    let question = l.top().expect("question");
    let labels: Vec<&str> = question.buttons.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(labels, ["Keep host", "Keep stream-a", "Cancel"]);
    l.choose(Choice::Keep(id, Side::Sandbox));
    assert_eq!(
        fs::read_to_string(request(&s)).expect("request"),
        format!(
            "{{\"op\":\"resolve\",\"started\":{STARTED},\"game\":\"example-game\",\
             \"keep\":\"sandbox\"}}"
        )
    );
    answer(
        &s,
        &format!(
            "{{\"op\":\"resolve\",\"started\":{STARTED},\"game\":\"example-game\",\
             \"ok\":false,\"code\":\"busy\",\"detail\":\"the desktop game runs\"}}"
        ),
    );
    l.tick(1000);
    let menu = l.top().expect("menu");
    assert!(
        menu.lines.iter().any(|(t, _)| t == "the desktop game runs"),
        "{menu:?}"
    );
}

#[test]
fn the_log_holds_no_terminal_sequences() {
    podstage_testkit::covers!("F-LCH-09");
    let s = Scene::new();
    s.games(STARTED, "", &[("example-game", "Example Game")]);
    // Colour, erase line, a window title ended by BEL and one by ST.
    s.stub(
        "example-game",
        "printf '\\033[2K\\033[1;31mred\\033[0m \\033]0;a\\007title\\033]2;b\\033\\\\ end\\n'\n",
    );
    let log = s.file(".cache/podstage/launcher.log");
    std::fs::create_dir_all(log.parent().expect("parent")).expect("dir");
    // An earlier launcher's part, whose end it never saw.
    std::fs::write(&log, "old\u{1b}[K line\n").expect("log");
    let mut l = s.launcher();
    l.play(&GameId::parse("example-game").expect("id"));
    let mut now = 0;
    wait_for("the plain log", || {
        l.tick(now);
        now += 100;
        std::fs::read_to_string(&log)
            .is_ok_and(|t| t.contains("red title end\n") && !t.contains('\u{1b}'))
    });
    let text = std::fs::read_to_string(&log).expect("log");
    assert!(text.starts_with("old line\n"), "{text:?}");
    assert!(text.contains("\nred title end\n"), "{text:?}");
}
