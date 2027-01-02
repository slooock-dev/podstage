//! The end of the launched game (`launch-when-ready --report-end`).

use super::*;

/// What Steam logs of the processes of `app` at their start or end.
fn process(what: &str, app: &str) -> String {
    format!("[2027-01-15 08:00:31] Game process {what}AppID {app} \"/srv/games/game\"")
}

fn added(app: &str) -> String {
    process("added : ", app)
}

fn removed(app: &str) -> String {
    process("removed: ", app)
}

fn step(app: &str, step: &str) -> String {
    format!(
        "[2027-01-15 08:00:31] GameAction [AppID {app}, ActionID 1] : LaunchApp changed task \
         to {step} with \"\""
    )
}

const MINE: &str = "1234";

/// Steam took the launch and the game came up; then `more`, in seconds
/// after the launch.
fn played(more: Vec<(u64, &'static str, String)>) -> Scene {
    let after = |s| Due::AfterLaunch(1, s);
    let mut lines = ready_at(5);
    lines.push((after(2), CONSOLE, step(MINE, "CreatingProcess")));
    lines.push((after(3), CONSOLE, added(MINE)));
    lines.push((after(4), CONSOLE, step(MINE, "Completed")));
    lines.extend(more.into_iter().map(|(s, log, text)| (after(s), log, text)));
    scene(lines)
}

/// Runs the role to its end; how long after the launch it said that the
/// game is over, if it did.
fn over(s: &Scene, id: &str) -> Option<u64> {
    assert_eq!(launch::run(&s.ctx, &s.at, id, true), 0);
    let said: serde_json::Value = serde_json::from_str(&s.hold()?).unwrap();
    assert_eq!(
        (&said["app"], &said["state"]),
        (&id.into(), &"ended".into())
    );
    let since = said["since"].as_u64().unwrap();
    assert!(since > 0 && s.hold().unwrap().ends_with("}\n"));
    Some((s.clock.elapsed() - s.launches()[0]).as_secs())
}

#[test]
fn the_game_is_over_a_few_seconds_after_its_last_process() {
    covers!("F-SES-13", "F-IMG-04");
    let s = played(vec![(60, CONSOLE, removed(MINE))]);
    let at = over(&s, MINE).expect("the end is said");
    assert!((65..=67).contains(&at), "{at}");

    // Without the flag nobody waits for it, and nothing is said.
    let s = played(vec![(60, CONSOLE, removed(MINE))]);
    assert_eq!(s.launch(), 0);
    assert!(s.hold().is_none());
    assert!(s.clock.elapsed() < Duration::from_secs(20));

    // Steam logs a shortcut by the upper half of its id.
    let id = (0x8000_0001u64 << 32 | 0x0200_0000).to_string();
    let after = |s| Due::AfterLaunch(1, s);
    let mut lines = ready_at(5);
    lines.push((after(2), CONSOLE, step(&id, "CreatingProcess")));
    lines.push((after(3), CONSOLE, added("2147483649")));
    lines.push((after(9), CONSOLE, removed("2147483649")));
    let s = scene(lines);
    let url = format!("steam://rungameid/{id}");
    s.clock.run.on("steam", [url.as_str()]).spawns(4001);
    assert!(over(&s, &id).is_some());
}

/// A game that restarts itself, at once or through the steps of a new
/// launch, is over after its second run alone; the last steps of its first
/// launch are no second one.
#[test]
fn a_game_that_starts_again_is_not_over() {
    covers!("F-SES-13");
    let s = played(vec![
        (20, CONSOLE, removed(MINE)),
        (23, CONSOLE, added(MINE)),
        (60, CONSOLE, removed(MINE)),
    ]);
    assert!(over(&s, MINE).expect("the end is said") >= 65);

    let s = played(vec![
        (20, CONSOLE, removed(MINE)),
        (21, CONSOLE, step(MINE, "SynchronizingCloud")),
        (50, CONSOLE, added(MINE)),
        (90, CONSOLE, removed(MINE)),
    ]);
    assert!(over(&s, MINE).expect("the end is said") >= 95);

    // It came up and ended before its launch was through.
    let s = played(vec![
        (20, CONSOLE, removed(MINE)),
        (21, CONSOLE, step(MINE, "WaitingGameWindow")),
        (22, CONSOLE, step(MINE, "Completed")),
    ]);
    let at = over(&s, MINE).expect("the end is said");
    assert!((27..=29).contains(&at), "{at}");
}

const CLOUD: &str = "cloud_log.txt";

/// What Steam logs of the saves of `app`.
fn cloud(app: &str, text: &str) -> String {
    format!("[2027-01-15 08:00:31] [AppID {app}] {text}")
}

/// The saves of a game that ends are up once Steam says so, however long it
/// is silent meanwhile, and at the latest two minutes after the game.
#[test]
fn the_upload_of_the_saves_is_waited_for() {
    covers!("F-SES-13");
    let up = |at, app: &str| (at, CLOUD, cloud(app, "Starting sync (up,AC Exit,)"));
    let runs = || {
        vec![
            up(19, MINE),
            (20, CONSOLE, removed(MINE)),
            (20, CLOUD, cloud(MINE, "Need to upload file save.dat")),
            (
                21,
                CLOUD,
                cloud(MINE, "HTTP upload for file 'save.dat' beginning . . ."),
            ),
        ]
    };
    for end in [
        "Upload complete, result OK",
        "Upload complete in build list",
        "Upload complete, result Failure",
        "Failed sync for 'game' [login=true][offlineMode=false]",
    ] {
        let mut lines = runs();
        lines.push((61, CLOUD, cloud(MINE, end)));
        let at = over(&played(lines), MINE).expect("the end is said");
        assert!((66..=68).contains(&at), "{end}: {at}");
    }
    let at = over(&played(runs()), MINE).expect("the end is said");
    assert!((140..=142).contains(&at), "no end of the upload: {at}");

    // Nothing to upload, and the upload of another app.
    let at = over(
        &played(vec![
            up(20, MINE),
            (20, CONSOLE, removed(MINE)),
            (21, CLOUD, cloud(MINE, "Upload complete in build list")),
            up(22, "999"),
        ]),
        MINE,
    );
    let at = at.expect("the end is said");
    assert!((26..=28).contains(&at), "{at}");
}

/// Another game that runs at the end keeps the session for good; one that
/// ended before does not.
#[test]
fn another_game_keeps_the_session() {
    covers!("F-SES-13");
    let s = played(vec![
        (10, CONSOLE, added("999")),
        (20, CONSOLE, removed(MINE)),
        (40, CONSOLE, removed("999")),
    ]);
    assert_eq!(over(&s, MINE), None);
    let s = played(vec![
        (10, CONSOLE, added("999")),
        (15, CONSOLE, removed("999")),
        (20, CONSOLE, removed(MINE)),
    ]);
    assert!(over(&s, MINE).is_some());
}

/// A game that never came up is never over: a launch Steam does not take, a
/// hold nobody confirms. A confirmed one is, and its hold goes first.
#[test]
fn a_game_that_never_came_up_is_not_over() {
    covers!("F-SES-13", "F-MON-06");
    let s = scene(ready_at(5));
    assert_eq!(over(&s, MINE), None);

    let held = || {
        let mut lines = ready_at(5);
        lines.push((Due::AfterLaunch(1, 3), CONSOLE, fixture(CONSOLE, 5)));
        lines
    };
    let s = scene(held());
    assert_eq!(launch::run(&s.ctx, &s.at, MINE, true), 0);
    let hold = s.hold().expect("the hold stays");
    assert!(hold.contains("interstitial"), "{hold}");

    let mut lines = held();
    for (at, line) in [
        (40, step(MINE, "CreatingProcess")),
        (41, added(MINE)),
        (80, removed(MINE)),
    ] {
        lines.push((Due::AfterLaunch(1, at), CONSOLE, line));
    }
    let s = scene(lines);
    assert!(over(&s, MINE).expect("the end is said") >= 85);
}

/// A game whose launch is under way when the first one is over keeps the
/// session as one that runs does; a launch that ended or failed before does
/// not.
#[test]
fn a_game_on_its_way_keeps_the_session() {
    covers!("F-SES-13");
    // Chosen in the moment after the end, and up long after it.
    let s = played(vec![
        (20, CONSOLE, removed(MINE)),
        (23, CONSOLE, step("999", "UpdatingAppInfo")),
        (24, CONSOLE, step("999", "SynchronizingCloud")),
        (50, CONSOLE, added("999")),
    ]);
    assert_eq!(over(&s, MINE), None, "started after the end");
    // Chosen before the end.
    let s = played(vec![
        (18, CONSOLE, step("999", "ProcessingShaderCache")),
        (20, CONSOLE, removed(MINE)),
    ]);
    assert_eq!(over(&s, MINE), None, "started before the end");

    for ended in [
        vec![step("999", "Completed")],
        vec![
            step("999", "AppError").replace("changed task to AppError", "failed with AppError_18"),
            step("999", "Failed"),
        ],
        vec![
            step("999", "CreatingProcess"),
            added("999"),
            step("999", "WaitingGameWindow"),
            step("999", "Completed"),
            removed("999"),
        ],
    ] {
        let mut lines = vec![(10, CONSOLE, step("999", "SynchronizingStats"))];
        lines.extend(ended.iter().map(|l| (11, CONSOLE, l.clone())));
        lines.push((20, CONSOLE, removed(MINE)));
        assert!(over(&played(lines), MINE).is_some(), "{ended:?}");
    }
}
