//! The journal of the sessions (F-MON-07, F-SES-07) and its follow
//! (`session start --attach`, F-CLI-21a).

use podstage_core::config::Surface;
use podstage_core::logs;
use podstage_core::ops::play;
use podstage_core::run::{Caller, Cmd, Outcome};
use podstage_core::session::state;
use podstage_proto::api::LogQuery;
use podstage_proto::{Code, Sid};
use podstage_testkit::covers;

use super::scene::{STARTED, Scene, scene, sid};

fn entry(name: &str, cursor: &str, message: &str) -> String {
    format!(
        "{{\"CONTAINER_NAME\":\"podstage-session-{name}\",\"__CURSOR\":\"{cursor}\",\
         \"__REALTIME_TIMESTAMP\":\"1800000000123456\",\"MESSAGE\":{message}}}\n"
    )
}

fn journal_calls(s: &Scene) -> Vec<String> {
    s.w.run()
        .calls()
        .iter()
        .filter(|c| c.program == "journalctl")
        .map(Cmd::display)
        .collect()
}

#[test]
fn test_journal_match_per_session() {
    covers!("F-MON-07");
    let s = scene();
    let sids = [sid("stream-a"), sid("stream-b")];
    let out = [
        entry("stream-a", "c1", "\"one\""),
        "not json\n".to_owned(),
        entry("stream-b", "c2", "[116,119,111,255]"),
    ]
    .concat();
    s.w.run().on("journalctl", [] as [&str; 0]).once().ok(&out);
    let lines = logs::read(&s.ctx, &sids, Some("c0"), 50).unwrap();
    assert_eq!(
        journal_calls(&s),
        ["journalctl -o json --no-pager -n 50 --after-cursor=c0 \
          CONTAINER_NAME=podstage-session-stream-a \
          CONTAINER_NAME=podstage-session-stream-b"]
    );
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].sandbox.as_str(), "stream-a");
    assert_eq!(lines[0].t, "2027-01-15T08:00:00.123+00:00");
    assert_eq!(lines[0].msg, "one");
    assert_eq!(lines[1].sandbox.as_str(), "stream-b");
    assert_eq!(lines[1].msg, "two\u{fffd}");
    assert_eq!(lines[1].cursor, "c2");
    // No session named: no journal is read, never the whole journal.
    assert!(logs::read(&s.ctx, &[], None, 50).unwrap().is_empty());
    assert_eq!(journal_calls(&s).len(), 1);
}

#[test]
fn test_log_page_of_every_session_keeps_its_cursor_without_an_answer() {
    covers!("F-MON-07");
    let s = scene();
    s.w.run()
        .on("journalctl", [] as [&str; 0])
        .once()
        .ok(&entry("stream-b", "c9", "\"x\""));
    let query = |sandbox: Option<&str>, cursor: Option<&str>, limit| LogQuery {
        sandbox: sandbox.map(sid),
        cursor: cursor.map(str::to_owned),
        limit,
    };
    let page = play::logs(&s.ctx, Caller::Local, query(None, None, None)).unwrap();
    assert_eq!(page.cursor, "c9");
    assert_eq!(page.lines[0].sandbox.as_str(), "stream-b");
    assert_eq!(
        journal_calls(&s),
        ["journalctl -o json --no-pager -n 200 \
          CONTAINER_NAME=podstage-session-stream-a \
          CONTAINER_NAME=podstage-session-stream-b \
          CONTAINER_NAME=podstage-session-_runtime"]
    );
    for limit in [0, 5000] {
        s.w.run()
            .on("journalctl", [] as [&str; 0])
            .once()
            .ran(1, "", "no");
        let page = play::logs(
            &s.ctx,
            Caller::Local,
            query(Some("stream-a"), Some("c9"), Some(limit)),
        )
        .unwrap();
        assert!(page.lines.is_empty());
        assert_eq!(page.cursor, "c9");
    }
    let calls = journal_calls(&s);
    assert!(calls[1].contains("-n 1 "), "{calls:?}");
    assert!(calls[2].contains("-n 1000 "), "{calls:?}");
    // The runtime session's lines are part of the unfiltered page, so it
    // can be filtered on too.
    s.w.run().on("journalctl", [] as [&str; 0]).once().ok("");
    let runtime = LogQuery {
        sandbox: Some(Sid::RUNTIME),
        ..LogQuery::default()
    };
    play::logs(&s.ctx, Caller::Local, runtime).unwrap();
    assert!(
        journal_calls(&s)[3].ends_with("-n 200 CONTAINER_NAME=podstage-session-_runtime"),
        "{:?}",
        journal_calls(&s)
    );
    let e = play::logs(&s.ctx, Caller::Local, query(Some("stream-c"), None, None)).unwrap_err();
    assert_eq!(e.code, Code::Invalid);
}

#[test]
fn test_died_detail_prefers_an_error_line() {
    covers!("F-SES-07", "T-SES-08");
    let s = scene();
    let a = sid("stream-a");
    let say = |out: &str| {
        s.w.run().on("journalctl", [] as [&str; 0]).once().ok(out);
        logs::died_detail(&s.ctx, &a, STARTED)
    };
    let died = "the session container exited right after its start";
    assert_eq!(
        say("first\n\u{1b}[31mFATAL: no GPU\u{1b}[0m\nstderror is fine\nbye\n\n"),
        format!("{died}: FATAL: no GPU")
    );
    assert_eq!(
        say("Errors: 2\nFailed to start\nlast\n"),
        format!("{died}: Failed to start")
    );
    assert_eq!(say("one\n  two  \n"), format!("{died}: two"));
    assert_eq!(say(""), format!("{died}; see the session log"));
    assert_eq!(
        journal_calls(&s)[0],
        "journalctl -o cat --no-pager -n 200 --since=@1799999900 \
         CONTAINER_NAME=podstage-session-stream-a"
    );
    s.w.run().on("journalctl", [] as [&str; 0]).not_found();
    assert_eq!(
        logs::died_detail(&s.ctx, &a, STARTED),
        format!("{died}; see the session log")
    );
}

/// The lines `attach` printed of stream-a's session of [`STARTED`].
fn attached(s: &Scene) -> podstage_core::error::Result<Vec<String>> {
    let mut got = Vec::new();
    play::attach(
        &s.ctx,
        &sid("stream-a"),
        STARTED,
        &mut |l| got.push(l.msg.clone()),
        &|| true,
    )?;
    Ok(got)
}

#[test]
fn test_attach_follows_the_journal_until_the_session_stops() {
    covers!("F-CLI-21a");
    let s = scene();
    s.running("stream-a", Surface::Podstage, 1);
    let read = |from: &str| {
        [
            "-o".to_owned(),
            "json".into(),
            "--no-pager".into(),
            from.to_owned(),
        ]
    };
    let run = s.w.run();
    run.on("journalctl", read("--since=@1799999900"))
        .once()
        .ok(&[
            entry("stream-a", "c1", "\"one\""),
            entry("stream-a", "c2", "\"two\""),
        ]
        .concat());
    // The session stops while its last lines are written: they still go out.
    let pod = s.pod.clone();
    run.on("journalctl", read("--after-cursor=c2"))
        .once()
        .answer_with(move |_| {
            pod.remove_container("podstage-session-stream-a");
            Outcome::Ran {
                status: 0,
                out: entry("stream-a", "c3", "\"three\""),
                err: String::new(),
                truncated: false,
            }
        });
    run.on("journalctl", read("--after-cursor=c3"))
        .once()
        .ok(&entry("stream-a", "c4", "\"four\""));
    assert_eq!(attached(&s).unwrap(), ["one", "two", "three", "four"]);
    assert_eq!(
        journal_calls(&s)[0],
        "journalctl -o json --no-pager --since=@1799999900 \
         CONTAINER_NAME=podstage-session-stream-a"
    );
    assert_eq!(journal_calls(&s).len(), 3);
}

#[test]
fn test_attach_ends_with_its_start_and_reports_a_silent_journal() {
    covers!("F-CLI-21a");
    let s = scene();
    s.running("stream-a", Surface::Podstage, 1);
    // Another start of the sandbox is not the session followed.
    let mut record = state::load(&s.ctx, &sid("stream-a")).unwrap().unwrap();
    record.started = STARTED + 5;
    state::save(&s.ctx, &sid("stream-a"), &record).unwrap();
    s.w.run()
        .on("journalctl", [] as [&str; 0])
        .once()
        .ok(&entry("stream-a", "c1", "\"one\""));
    assert_eq!(attached(&s).unwrap(), ["one"]);
    // podman silent: the follow goes on; the journal silent is an error.
    record.started = STARTED;
    state::save(&s.ctx, &sid("stream-a"), &record).unwrap();
    s.w.run().on("podman", ["container", "inspect"]).no_answer();
    s.w.run().on("journalctl", [] as [&str; 0]).once().ok("");
    s.w.run().on("journalctl", [] as [&str; 0]).no_answer();
    assert_eq!(attached(&s).unwrap_err().code, Code::NoAnswer);
    assert!(journal_calls(&s).len() >= 3);
}

#[test]
fn test_attach_ends_on_an_interrupt_and_when_the_container_of_an_unreadable_state_is_gone() {
    covers!("F-CLI-21a");
    let s = scene();
    s.running("stream-a", Surface::Podstage, 1);
    // The interrupt kills the read it arrives in: the follow ends with Ok.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = stop.clone();
    s.w.run()
        .on("journalctl", [] as [&str; 0])
        .once()
        .answer_with(move |_| {
            seen.store(true, std::sync::atomic::Ordering::SeqCst);
            Outcome::Ran {
                status: 137,
                out: String::new(),
                err: String::new(),
                truncated: false,
            }
        });
    let mut got = Vec::new();
    play::attach(
        &s.ctx,
        &sid("stream-a"),
        STARTED,
        &mut |l| got.push(l.msg.clone()),
        &|| !stop.load(std::sync::atomic::Ordering::SeqCst),
    )
    .unwrap();
    assert!(got.is_empty());
    assert_eq!(journal_calls(&s).len(), 1);

    // A state that does not read: the container's name decides, and its
    // end ends the follow.
    let file = s.ctx.paths.session_dir(&sid("stream-a")).join("state.json");
    std::fs::write(&file, b"{").unwrap();
    s.pod.remove_container("podstage-session-stream-a");
    s.w.run()
        .on("journalctl", [] as [&str; 0])
        .once()
        .ok(&entry("stream-a", "c1", "\"last\""));
    assert_eq!(attached(&s).unwrap(), ["last"]);
    assert_eq!(journal_calls(&s).len(), 2);
}
