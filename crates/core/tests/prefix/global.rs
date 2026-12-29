//! A switch reads the config and its journal only under the global lock:
//! a call that waited for the lock plans from the world its last holder
//! left, and no journal is rewritten while another process holds it.

use std::fs;
use std::sync::mpsc;
use std::time::Duration;

use podstage_core::fsx::failpoint;
use podstage_core::locks::{self, Mode};
use podstage_proto::Code;
use podstage_testkit::covers;
use serde_json::json;

use crate::support::*;

#[test]
fn test_a_switch_plans_from_the_world_under_the_global_lock() {
    covers!("R-PFX-04", "R-PFX-02");
    let f = fix(EXAMPLE);
    make_prefix(&f.p("stream-a", "example-game"), "from stream-a");
    make_prefix(&f.p("stream-b", "example-game"), "from stream-b");
    age(&f.p("stream-b", "example-game"));
    // While this call waits for the global lock, another switch of the
    // game ends: the game runs on its shared prefix now.
    let file = f.w.paths().config_file();
    let before = fs::read_to_string(&file).unwrap();
    let after = before.replace("\"parallel\"", "\"shared\"");
    failpoint::set_hook(move |name, _| {
        if name == "prefix global" {
            fs::write(&file, &after).unwrap();
        }
    });
    let got = to_shared_of(&f, "example-game");
    failpoint::disarm();
    let e = got.unwrap_err();
    assert_eq!(e.code, Code::NotSwitchable, "{e:?}");
    assert_eq!(
        marker(&f.p("stream-a", "example-game")).as_deref(),
        Some("from stream-a")
    );
    assert_eq!(
        marker(&f.p("stream-b", "example-game")).as_deref(),
        Some("from stream-b")
    );
    assert!(!exists(&f.s("example-game")));
    assert!(!exists(&f.game_dir("example-game").join("switch.json")));
}

#[test]
fn test_no_journal_is_rewritten_while_another_process_holds_the_global_lock() {
    covers!("R-PFX-04", "R-PFX-07");
    let f = fix(&EXAMPLE.replace("\"parallel\"", "\"shared\""));
    make_prefix(&f.s("example-game"), "shared");
    // A to_shared killed after its config write: its journal is at commit.
    let appid = f.game("example-game").appid();
    let root = format!("/home/player/.local/share/Steam/steamapps/compatdata/{appid}/pfx");
    f.plant(
        "example-game",
        &json!({
            "op": "to_shared", "game": "example-game", "sandbox": "", "source": "",
            "method": "empty", "step": "commit", "stamp": "20270115T080000Z",
            "replaced": "", "vault_replaced": "", "others": {}, "kept": {}, "kept_why": {},
            "vaults": {}, "roots": {"stream-a": root, "stream-b": root},
            "new_root": f.s("example-game").join("pfx").to_str().unwrap(),
            "pin": "GE-Proton9-20", "kind": "proton", "count": 0,
            "at": "2027-01-15T08:00:00+00:00"
        }),
    );
    let journal = f.game_dir("example-game").join("switch.json");
    let planted = fs::read(&journal).unwrap();
    // Another process holds the global lock (a session start).
    let ctx = f.ctx();
    let (tx, rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let guard = locks::global(&ctx, Mode::Shared, Duration::from_secs(1)).unwrap();
        tx.send(()).unwrap();
        done_rx.recv().unwrap();
        drop(guard);
    });
    rx.recv().unwrap();
    let shared = to_shared_of(&f, "example-game");
    done_tx.send(()).unwrap();
    holder.join().unwrap();
    assert_eq!(shared.unwrap_err().code, Code::SessionRunning);
    assert_eq!(fs::read(&journal).unwrap(), planted, "the journal changed");
    // Free: the same switch, run again, marks the change done.
    to_shared_of(&f, "example-game").unwrap();
    assert_eq!(f.switch_json("example-game")["step"], "done");
}
