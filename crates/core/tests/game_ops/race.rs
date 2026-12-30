//! A write against a config another writer changed after the request read
//! it (R-GAM-25): the merge, its checks and the write run on the entry the
//! config lock holds.

use std::cell::Cell;
use std::fs;

use podstage_core::config::PrefixMode;
use podstage_core::fsx::failpoint;
use podstage_core::ops::games;
use podstage_proto::api;
use podstage_testkit::covers;
use serde_json::json;

use super::common::*;

/// The config text of `games` beside the two sandboxes.
fn text_of(f: &Fix, games: &str) -> String {
    let now = config_text(f);
    f.write_config(games);
    let text = config_text(f);
    fs::write(f.w.paths().config_file(), now).unwrap();
    text
}

/// Writes `text` as the config at the first walk a write makes, which is
/// before its config lock: a switch commit between the request and the
/// write.
fn commit_at_first_walk(f: &Fix, text: String) {
    let path = f.w.paths().config_file();
    let done = Cell::new(false);
    failpoint::set_hook(move |name, _| {
        if name == "walk" && !done.replace(true) {
            fs::write(&path, &text).unwrap();
        }
    });
}

#[test]
fn test_a_save_merges_into_the_entry_a_switch_committed_meanwhile() {
    covers!("R-GAM-25", "F-GAC-03");
    let f = fix(EXAMPLE);
    let id = gid("example-game");
    let committed = text_of(&f, &EXAMPLE.replace("\"parallel\"", "\"shared\""));
    let picture = json!({"grid": "/srv/pictures/grid.png"});

    commit_at_first_walk(&f, committed.clone());
    let req = patch(json!({"args": "-dx11", "art": picture}));
    let saved = games::save(&f.ctx(), local(), &id, req);
    failpoint::clear_hook();
    let saved = saved.unwrap();
    assert_eq!(saved.game.prefix_mode, api::PrefixMode::Shared);
    let g = raw(&f, "example-game");
    assert_eq!(
        (g.prefix_mode, g.args.as_str()),
        (PrefixMode::Shared, "-dx11")
    );

    // A save that names the mode it read is judged against the fresh one.
    f.write_config(EXAMPLE);
    commit_at_first_walk(&f, committed);
    let req = patch(json!({"prefix_mode": "parallel", "art": picture}));
    let e = games::save(&f.ctx(), local(), &id, req);
    failpoint::clear_hook();
    let e = e.unwrap_err();
    assert!(fields(&e).get("prefix_mode").is_some(), "{e:?}");
    assert_eq!(raw(&f, "example-game").prefix_mode, PrefixMode::Shared);
}
