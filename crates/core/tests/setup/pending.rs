//! The pending root lines: which line a reported output takes, and that a
//! line handed out again for the same items keeps its nonce.

use std::fs;

use podstage_core::doctor::{FIREWALL_OPEN, Report, UDEV_INSTALL};
use podstage_core::run::{Caller, Ctx};
use podstage_core::setup::fix;
use podstage_proto::Code;
use podstage_proto::api::AppliedRequest;
use podstage_proto::api::CheckStatus::Warn;
use podstage_testkit::{World, covers};

use super::{ctx, group, host, report, row};

const CONFIG: &str = "schema = 1\n\n[[sandbox]]\nname = \"stream-a\"\nport_base = 47989\n";

fn world() -> World {
    let w = World::new();
    w.config(CONFIG);
    group(&w);
    w.run().on("firewall-cmd", ["--state"]).ok("running\n");
    w.run().on("firewall-cmd", ["--list-ports"]).ok("\n");
    w.run()
        .on("firewall-cmd", ["--query-service=mdns"])
        .ran(1, "no\n", "");
    w
}

fn rows(ids: &[&str]) -> Report {
    report(
        ids.iter()
            .map(|id| {
                let fix = if *id == "udev-rules" {
                    UDEV_INSTALL
                } else {
                    FIREWALL_OPEN
                };
                row(id, fix, Warn)
            })
            .collect(),
    )
}

/// Hands out the root line of `ids` through fix all; returns its nonce.
fn hand_out(w: &World, ctx: &Ctx, ids: &[&str]) -> String {
    let all = fix::all_of(ctx, &host(w), Caller::Local, &rows(ids)).unwrap();
    nonce(&all.root_shell.unwrap())
}

fn nonce(line: &str) -> String {
    let start = line.find("@@podstage-fix-").unwrap() + "@@podstage-fix-".len();
    line[start..start + 8].to_owned()
}

fn report_output(
    w: &World,
    ctx: &Ctx,
    output: &str,
) -> podstage_core::error::Result<(Vec<String>, Vec<String>)> {
    fix::applied(
        ctx,
        &host(w),
        &AppliedRequest {
            check: None,
            output: Some(output.to_owned()),
        },
    )
    .map(|a| (a.done, a.failed))
}

/// The nonces pending now, oldest first.
fn pending(ctx: &Ctx) -> Vec<String> {
    let path = ctx.paths.state_dir().join("root-lines.json");
    let lines: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    lines
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["nonce"].as_str().unwrap().to_owned())
        .collect()
}

fn ok_line(n: &str) -> String {
    format!("done\n@@podstage-fix-{n} 0 0\n")
}

#[test]
fn test_a_late_report_takes_its_own_line_after_newer_ones() {
    covers!("R-SET-04", "T-SET-01");
    let w = world();
    let ctx = ctx(&w);
    let a = hand_out(&w, &ctx, &["udev-rules"]);
    let b = hand_out(&w, &ctx, &["stream-firewall"]);
    let c = hand_out(&w, &ctx, &["mdns-firewall"]);
    assert_eq!(pending(&ctx), [a.clone(), b.clone(), c.clone()]);
    let taken = report_output(&w, &ctx, &ok_line(&a)).unwrap();
    assert_eq!(taken, (vec!["udev-rules".to_owned()], vec![]));
    assert_eq!(pending(&ctx), [b.clone(), c.clone()]);
    let taken = report_output(&w, &ctx, &ok_line(&b)).unwrap();
    assert_eq!(taken, (vec!["stream-firewall".to_owned()], vec![]));
    assert_eq!(pending(&ctx), [c]);
}

#[test]
fn test_the_same_output_twice_takes_one_line_once() {
    covers!("R-SET-04", "T-SET-01");
    let w = world();
    let ctx = ctx(&w);
    let a = hand_out(&w, &ctx, &["udev-rules"]);
    let b = hand_out(&w, &ctx, &["stream-firewall"]);
    let output = ok_line(&a);
    assert_eq!(report_output(&w, &ctx, &output).unwrap().0, ["udev-rules"]);
    // The line is taken; its output again names no pending line and takes
    // nothing, not the newest.
    let again = report_output(&w, &ctx, &output).unwrap_err();
    assert_eq!(again.code, Code::Invalid);
    assert!(again.extra["fields"]["output"].is_string(), "{again:?}");
    assert_eq!(pending(&ctx), [b]);
}

#[test]
fn test_foreign_text_takes_the_newest_only_without_any_marker() {
    covers!("R-SET-04", "T-SET-01");
    let w = world();
    let ctx = ctx(&w);
    let a = hand_out(&w, &ctx, &["udev-rules"]);
    let b = hand_out(&w, &ctx, &["stream-firewall"]);
    // A marker of a nonce nobody handed out: nothing is taken.
    let foreign = "@@podstage-fix-0bad0bad 0 0\n";
    let refused = report_output(&w, &ctx, foreign).unwrap_err();
    assert_eq!(refused.code, Code::Invalid);
    assert_eq!(pending(&ctx), [a.clone(), b.clone()]);
    // No marker at all: a dismissed prompt, the newest line failed. A line
    // that only looks like a marker (no 8 hex digits) is text.
    let dismissed = "Error executing command as another user: Not authorized\n\
                     @@podstage-fix-zz 0 0\n";
    let taken = report_output(&w, &ctx, dismissed).unwrap();
    assert_eq!(taken, (vec![], vec!["stream-firewall".to_owned()]));
    assert_eq!(pending(&ctx), [a]);
}

#[test]
fn test_a_plan_read_between_fix_and_applied_keeps_the_line() {
    covers!("R-SET-04", "F-SET-03");
    let w = world();
    let ctx = ctx(&w);
    let ids = ["udev-rules", "stream-firewall"];
    let handed = hand_out(&w, &ctx, &ids);
    // The setup page reads its plan again: the same items, the same line.
    let plan = fix::setup_plan(&ctx, &host(&w), &rows(&ids)).unwrap();
    assert_eq!(nonce(&plan.root_shell.unwrap()), handed);
    assert_eq!(hand_out(&w, &ctx, &ids), handed);
    assert_eq!(pending(&ctx), std::slice::from_ref(&handed));
    // Other items are another line, handed out after it.
    let other = hand_out(&w, &ctx, &["mdns-firewall"]);
    assert_ne!(other, handed);
    let output = format!("@@podstage-fix-{handed} 0 0\n@@podstage-fix-{handed} 1 0\n");
    let taken = report_output(&w, &ctx, &output).unwrap();
    assert_eq!(
        taken,
        (
            vec!["udev-rules".to_owned(), "stream-firewall".into()],
            vec![]
        )
    );
    assert_eq!(pending(&ctx), [other]);
}
