//! pre and post for one name `N`, by what each side holds there (absent, a
//! file, a folder `N/x`, a link, a fifo) and what the agreed state holds
//! (`N`, nothing, `N/x`). Contents are equal where both sides hold one, and
//! `save.dat` is synced besides. Each row is pinned: a change to the rule
//! for names outside the sync shows here first.

use std::fs;
use std::path::Path;

use podstage_core::saves::engine::Ending;
use podstage_testkit::covers;

use super::bench::{Bench, Special, kind, link, put, said, special, synced};

const KINDS: [&str; 5] = ["absent", "file", "folder", "link", "fifo"];
const AGREED: [&str; 3] = ["N", "-", "N/x"];

fn make(dir: &Path, what: &str, outside: &Path) {
    match what {
        "file" => put(dir, "N", "h"),
        "folder" => put(dir, "N/x", "h"),
        "link" => link(dir, "N", outside),
        "fifo" => special(dir, "N", Special::Fifo),
        _ => {}
    }
}

/// What `dir` holds at `N` afterwards.
fn holds(dir: &Path) -> &'static str {
    match kind(&dir.join("N")) {
        "dir" if kind(&dir.join("N/x")) == "file" => "folder",
        "dir" => "empty folder",
        other => other,
    }
}

fn row(host: &str, sandbox: &str, agreed: &str, pre: bool) -> String {
    let b = Bench::new(1);
    let outside = b.root.join("outside");
    put(&outside, "o", "outside");
    let mut content = vec![("save.dat", "s")];
    if agreed != "-" {
        content.push((agreed, "h"));
    }
    synced(&b, &content);
    for side in [b.host(0), b.sandbox(0)] {
        let n = side.join("N");
        if n.is_dir() {
            fs::remove_dir_all(&n).unwrap();
        } else if n.exists() {
            fs::remove_file(&n).unwrap();
        }
    }
    make(&b.host(0), host, &outside);
    make(&b.sandbox(0), sandbox, &outside);
    let out = if pre {
        b.pre()
    } else {
        b.post(Ending::Returned)
    };
    let decision: Vec<&str> = said(&out)
        .into_iter()
        .filter(|l| !l.contains(" skipped ") && !l.contains(" forgot "))
        .map(|l| l.trim_start_matches("pair 0: "))
        .collect();
    let mut left: Vec<String> = b.agreed(0);
    left.retain(|rel| rel == "N" || rel.starts_with("N/"));
    assert_eq!(fs::read_to_string(outside.join("o")).unwrap(), "outside");
    format!(
        "{}; host {}, sandbox {}; agreed {}",
        decision.join(", "),
        holds(&b.host(0)),
        holds(&b.sandbox(0)),
        if left.is_empty() {
            "-".to_owned()
        } else {
            left.join(" ")
        }
    )
}

#[test]
fn test_one_name_by_kind_and_agreed_state() {
    covers!("R-SAV-02", "R-SAV-03", "R-SAV-07");
    let mut got = Vec::new();
    for agreed in AGREED {
        for host in KINDS {
            for sandbox in KINDS {
                got.push(format!(
                    "{host} | {sandbox} | {agreed} | pre: {} | post: {}",
                    row(host, sandbox, agreed, true),
                    row(host, sandbox, agreed, false)
                ));
            }
        }
    }
    let got = got.join("\n");
    assert!(got == TABLE.trim(), "the table is now:\n{got}");
}

const TABLE: &str = "
absent | absent | N | pre: both changed identically; host absent, sandbox absent; agreed - | post: both changed identically; host absent, sandbox absent; agreed -
absent | file | N | pre: host changed, host -> sandbox; host absent, sandbox absent; agreed - | post: sandbox unchanged, host changed; host absent, sandbox file; agreed N
absent | folder | N | pre: conflict, both sides changed; host absent, sandbox folder; agreed N | post: conflict, both sides changed, parallel play; host absent, sandbox folder; agreed N
absent | link | N | pre: unchanged; host absent, sandbox link; agreed - | post: sandbox unchanged; host absent, sandbox link; agreed -
absent | fifo | N | pre: unchanged; host absent, sandbox fifo; agreed - | post: sandbox unchanged; host absent, sandbox fifo; agreed -
file | absent | N | pre: sandbox changed, sandbox -> host; host absent, sandbox absent; agreed - | post: sandbox -> host; host absent, sandbox absent; agreed -
file | file | N | pre: unchanged; host file, sandbox file; agreed N | post: sandbox unchanged; host file, sandbox file; agreed N
file | folder | N | pre: sandbox changed, sandbox -> host; host folder, sandbox folder; agreed N/x | post: sandbox -> host; host folder, sandbox folder; agreed N/x
file | link | N | pre: unchanged; host file, sandbox link; agreed - | post: sandbox unchanged; host file, sandbox link; agreed -
file | fifo | N | pre: unchanged; host file, sandbox fifo; agreed - | post: sandbox unchanged; host file, sandbox fifo; agreed -
folder | absent | N | pre: conflict, both sides changed; host folder, sandbox absent; agreed N | post: conflict, both sides changed, parallel play; host folder, sandbox absent; agreed N
folder | file | N | pre: host changed, host -> sandbox; host folder, sandbox folder; agreed N/x | post: sandbox unchanged, host changed; host folder, sandbox file; agreed N
folder | folder | N | pre: both changed identically; host folder, sandbox folder; agreed N/x | post: both changed identically; host folder, sandbox folder; agreed N/x
folder | link | N | pre: unchanged; host folder, sandbox link; agreed - | post: sandbox unchanged; host folder, sandbox link; agreed -
folder | fifo | N | pre: unchanged; host folder, sandbox fifo; agreed - | post: sandbox unchanged; host folder, sandbox fifo; agreed -
link | absent | N | pre: unchanged; host link, sandbox absent; agreed - | post: sandbox unchanged; host link, sandbox absent; agreed -
link | file | N | pre: unchanged; host link, sandbox file; agreed - | post: sandbox unchanged; host link, sandbox file; agreed -
link | folder | N | pre: unchanged; host link, sandbox folder; agreed - | post: sandbox unchanged; host link, sandbox folder; agreed -
link | link | N | pre: unchanged; host link, sandbox link; agreed - | post: sandbox unchanged; host link, sandbox link; agreed -
link | fifo | N | pre: unchanged; host link, sandbox fifo; agreed - | post: sandbox unchanged; host link, sandbox fifo; agreed -
fifo | absent | N | pre: unchanged; host fifo, sandbox absent; agreed - | post: sandbox unchanged; host fifo, sandbox absent; agreed -
fifo | file | N | pre: unchanged; host fifo, sandbox file; agreed - | post: sandbox unchanged; host fifo, sandbox file; agreed -
fifo | folder | N | pre: unchanged; host fifo, sandbox folder; agreed - | post: sandbox unchanged; host fifo, sandbox folder; agreed -
fifo | link | N | pre: unchanged; host fifo, sandbox link; agreed - | post: sandbox unchanged; host fifo, sandbox link; agreed -
fifo | fifo | N | pre: unchanged; host fifo, sandbox fifo; agreed - | post: sandbox unchanged; host fifo, sandbox fifo; agreed -
absent | absent | - | pre: unchanged; host absent, sandbox absent; agreed - | post: sandbox unchanged; host absent, sandbox absent; agreed -
absent | file | - | pre: sandbox changed, sandbox -> host; host file, sandbox file; agreed N | post: sandbox -> host; host file, sandbox file; agreed N
absent | folder | - | pre: sandbox changed, sandbox -> host; host folder, sandbox folder; agreed N/x | post: sandbox -> host; host folder, sandbox folder; agreed N/x
absent | link | - | pre: unchanged; host absent, sandbox link; agreed - | post: sandbox unchanged; host absent, sandbox link; agreed -
absent | fifo | - | pre: unchanged; host absent, sandbox fifo; agreed - | post: sandbox unchanged; host absent, sandbox fifo; agreed -
file | absent | - | pre: host changed, host -> sandbox; host file, sandbox file; agreed N | post: sandbox unchanged, host changed; host file, sandbox absent; agreed -
file | file | - | pre: both changed identically; host file, sandbox file; agreed N | post: both changed identically; host file, sandbox file; agreed N
file | folder | - | pre: conflict, both sides changed; host file, sandbox folder; agreed - | post: conflict, both sides changed, parallel play; host file, sandbox folder; agreed -
file | link | - | pre: unchanged; host file, sandbox link; agreed - | post: sandbox unchanged; host file, sandbox link; agreed -
file | fifo | - | pre: unchanged; host file, sandbox fifo; agreed - | post: sandbox unchanged; host file, sandbox fifo; agreed -
folder | absent | - | pre: host changed, host -> sandbox; host folder, sandbox folder; agreed N/x | post: sandbox unchanged, host changed; host folder, sandbox absent; agreed -
folder | file | - | pre: conflict, both sides changed; host folder, sandbox file; agreed - | post: conflict, both sides changed, parallel play; host folder, sandbox file; agreed -
folder | folder | - | pre: both changed identically; host folder, sandbox folder; agreed N/x | post: both changed identically; host folder, sandbox folder; agreed N/x
folder | link | - | pre: unchanged; host folder, sandbox link; agreed - | post: sandbox unchanged; host folder, sandbox link; agreed -
folder | fifo | - | pre: unchanged; host folder, sandbox fifo; agreed - | post: sandbox unchanged; host folder, sandbox fifo; agreed -
link | absent | - | pre: unchanged; host link, sandbox absent; agreed - | post: sandbox unchanged; host link, sandbox absent; agreed -
link | file | - | pre: unchanged; host link, sandbox file; agreed - | post: sandbox unchanged; host link, sandbox file; agreed -
link | folder | - | pre: unchanged; host link, sandbox folder; agreed - | post: sandbox unchanged; host link, sandbox folder; agreed -
link | link | - | pre: unchanged; host link, sandbox link; agreed - | post: sandbox unchanged; host link, sandbox link; agreed -
link | fifo | - | pre: unchanged; host link, sandbox fifo; agreed - | post: sandbox unchanged; host link, sandbox fifo; agreed -
fifo | absent | - | pre: unchanged; host fifo, sandbox absent; agreed - | post: sandbox unchanged; host fifo, sandbox absent; agreed -
fifo | file | - | pre: unchanged; host fifo, sandbox file; agreed - | post: sandbox unchanged; host fifo, sandbox file; agreed -
fifo | folder | - | pre: unchanged; host fifo, sandbox folder; agreed - | post: sandbox unchanged; host fifo, sandbox folder; agreed -
fifo | link | - | pre: unchanged; host fifo, sandbox link; agreed - | post: sandbox unchanged; host fifo, sandbox link; agreed -
fifo | fifo | - | pre: unchanged; host fifo, sandbox fifo; agreed - | post: sandbox unchanged; host fifo, sandbox fifo; agreed -
absent | absent | N/x | pre: both changed identically; host absent, sandbox absent; agreed - | post: both changed identically; host absent, sandbox absent; agreed -
absent | file | N/x | pre: conflict, both sides changed; host absent, sandbox file; agreed N/x | post: conflict, both sides changed, parallel play; host absent, sandbox file; agreed N/x
absent | folder | N/x | pre: host changed, host -> sandbox; host absent, sandbox absent; agreed - | post: sandbox unchanged, host changed; host absent, sandbox folder; agreed N/x
absent | link | N/x | pre: unchanged; host absent, sandbox link; agreed - | post: sandbox unchanged; host absent, sandbox link; agreed -
absent | fifo | N/x | pre: unchanged; host absent, sandbox fifo; agreed - | post: sandbox unchanged; host absent, sandbox fifo; agreed -
file | absent | N/x | pre: conflict, both sides changed; host file, sandbox absent; agreed N/x | post: conflict, both sides changed, parallel play; host file, sandbox absent; agreed N/x
file | file | N/x | pre: both changed identically; host file, sandbox file; agreed N | post: both changed identically; host file, sandbox file; agreed N
file | folder | N/x | pre: host changed, host -> sandbox; host file, sandbox file; agreed N | post: sandbox unchanged, host changed; host file, sandbox folder; agreed N/x
file | link | N/x | pre: unchanged; host file, sandbox link; agreed - | post: sandbox unchanged; host file, sandbox link; agreed -
file | fifo | N/x | pre: unchanged; host file, sandbox fifo; agreed - | post: sandbox unchanged; host file, sandbox fifo; agreed -
folder | absent | N/x | pre: sandbox changed, sandbox -> host; host absent, sandbox absent; agreed - | post: sandbox -> host; host absent, sandbox absent; agreed -
folder | file | N/x | pre: sandbox changed, sandbox -> host; host file, sandbox file; agreed N | post: sandbox -> host; host file, sandbox file; agreed N
folder | folder | N/x | pre: unchanged; host folder, sandbox folder; agreed N/x | post: sandbox unchanged; host folder, sandbox folder; agreed N/x
folder | link | N/x | pre: unchanged; host folder, sandbox link; agreed - | post: sandbox unchanged; host folder, sandbox link; agreed -
folder | fifo | N/x | pre: unchanged; host folder, sandbox fifo; agreed - | post: sandbox unchanged; host folder, sandbox fifo; agreed -
link | absent | N/x | pre: unchanged; host link, sandbox absent; agreed - | post: sandbox unchanged; host link, sandbox absent; agreed -
link | file | N/x | pre: unchanged; host link, sandbox file; agreed - | post: sandbox unchanged; host link, sandbox file; agreed -
link | folder | N/x | pre: unchanged; host link, sandbox folder; agreed - | post: sandbox unchanged; host link, sandbox folder; agreed -
link | link | N/x | pre: unchanged; host link, sandbox link; agreed - | post: sandbox unchanged; host link, sandbox link; agreed -
link | fifo | N/x | pre: unchanged; host link, sandbox fifo; agreed - | post: sandbox unchanged; host link, sandbox fifo; agreed -
fifo | absent | N/x | pre: unchanged; host fifo, sandbox absent; agreed - | post: sandbox unchanged; host fifo, sandbox absent; agreed -
fifo | file | N/x | pre: unchanged; host fifo, sandbox file; agreed - | post: sandbox unchanged; host fifo, sandbox file; agreed -
fifo | folder | N/x | pre: unchanged; host fifo, sandbox folder; agreed - | post: sandbox unchanged; host fifo, sandbox folder; agreed -
fifo | link | N/x | pre: unchanged; host fifo, sandbox link; agreed - | post: sandbox unchanged; host fifo, sandbox link; agreed -
fifo | fifo | N/x | pre: unchanged; host fifo, sandbox fifo; agreed - | post: sandbox unchanged; host fifo, sandbox fifo; agreed -
";
