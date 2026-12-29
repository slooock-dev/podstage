//! Opening the web UI in the browser: `xdg-open` as a transient unit of the
//! user manager, the address never printed by the run's description.

use podstage_core::setup::browser::{self, Opened};
use podstage_testkit::{World, covers};

const URL: &str = "http://127.0.0.1:47900/local?t=00ff";

#[test]
fn test_open_runs_xdg_open_through_the_user_manager() {
    covers!("R-LOC-08");
    let w = World::new();
    w.run().on("systemd-run", ["--user"]).once().ok("");
    w.run()
        .on("systemd-run", ["--user"])
        .once()
        .ran(1, "", "Failed to connect to bus");
    w.run().on("systemd-run", ["--user"]).once().no_answer();
    let ctx = w.ctx();
    assert_eq!(browser::open(&ctx, URL), Opened::Started);
    let call = &w.run().calls()[0];
    assert_eq!(
        call.args,
        [
            "--user",
            "--collect",
            "--quiet",
            "--description=podstage open",
            "--",
            "xdg-open",
            URL,
        ]
    );
    // The ticket is a secret argument: no line built from the run holds it.
    assert!(!call.display().contains("t=00ff"), "{}", call.display());
    assert!(!format!("{call:?}").contains("t=00ff"), "{call:?}");
    for _ in 0..2 {
        let Opened::NotStarted(why) = browser::open(&ctx, URL) else {
            panic!("a failed systemd-run started nothing");
        };
        assert!(!why.contains("t=00ff"), "{why}");
    }
}

#[test]
fn test_open_without_systemd_run_starts_nothing() {
    covers!("R-LOC-08");
    let w = World::new();
    w.run().on("systemd-run", [""; 0]).not_found();
    assert_eq!(
        browser::open(&w.ctx(), URL),
        Opened::NotStarted("systemd-run is not installed".to_owned())
    );
}
