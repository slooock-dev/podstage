//! Detach (F-GAC-12, R-GAM-11): a game in the desktop's prefix gets a copy
//! of it, the desktop's folder is only read, `desktop_appid` and `source`
//! stay; the batch's copy of a shared row (T-GAM-29); the backups a switch
//! left (F-GAC-14).

use podstage_core::config::PrefixMode;
use podstage_core::ops::games;
use podstage_proto::Code;
use podstage_proto::api::{
    BackupDelete, BackupQuery, BatchAdd, GameDelete, MoveHow, PrefixChange, PrefixMode as Mode,
};
use podstage_testkit::covers;
use serde_json::json;

use crate::common::*;
use crate::desk::*;

#[test]
fn test_detach_keeps_desktop_appid() {
    covers!("F-GAC-11", "F-GAC-12", "R-GAM-11", "T-GAM-29", "R-GAM-24");
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[example(), quest()]);
    d.started(EXAMPLE_ID);
    d.save(EXAMPLE_ID, "Saved Games/Example Game/slot1.sav");
    let ctx = f.ctx();
    let desk = d.compatdata(EXAMPLE_ID);
    let untouched = tree(&desk);

    // `save` goes only with a row copied from the desktop's prefix: refused
    // for the whole batch, nothing written.
    let before = config_text(&f);
    let items = [
        json!({"source": "desktop-steam", "ref": {"key": EXAMPLE_ID.to_string()},
               "prefix": "desktop", "save": true}),
        json!({"source": "desktop-steam", "ref": {"key": QUEST_ID.to_string()}, "save": true}),
    ];
    for item in items {
        let req: BatchAdd = serde_json::from_value(json!({ "items": [item] })).unwrap();
        let e = games::batch_add(&ctx, local(), req, &Quiet).unwrap_err();
        assert!(fields(&e).get("items[0].save").is_some(), "{e:?}");
    }
    assert_eq!(config_text(&f), before);

    // A shared row on a desktop prefix: added in place, then copied; the
    // save folder found there becomes a pair.
    let req: BatchAdd = serde_json::from_value(json!({"items": [
        {"source": "desktop-steam", "ref": {"key": EXAMPLE_ID.to_string()}, "prefix": "shared", "save": true}
    ]}))
    .unwrap();
    let res = games::batch_add(&ctx, local(), req, &Quiet).unwrap();
    assert!(res.skipped.is_empty(), "{res:?}");
    let id = res.added_items[0].id.clone();
    let g = raw(&f, id.as_str());
    assert_eq!(g.prefix_mode, PrefixMode::Shared);
    assert_eq!(g.prefix_path, "");
    assert_eq!(g.desktop_appid, EXAMPLE_ID);
    assert_eq!(g.source, "desktop-steam");
    assert_eq!(g.compat_tool, "GE-Proton9-20");
    assert_eq!(
        res.pinned.get(id.as_str()).map(String::as_str),
        Some("GE-Proton9-20")
    );
    assert_eq!(marker(&f.s(id.as_str())).as_deref(), Some("desktop"));
    assert_eq!(tree(&desk), untouched, "the desktop's folder is only read");
    assert_eq!(g.saves.len(), 1, "{res:?}");
    assert!(
        g.saves[0]
            .host
            .ends_with("pfx/drive_c/users/steamuser/Saved Games/Example Game"),
        "{:?}",
        g.saves[0]
    );

    // Detach of a game added in place.
    let f = fix("");
    let mut d = Desk::new(&f);
    d.set(&[example()]);
    d.started(EXAMPLE_ID);
    let ctx = f.ctx();
    let desk = d.compatdata(EXAMPLE_ID);
    let untouched = tree(&desk);
    let res = games::batch_add(
        &ctx,
        local(),
        batch(&[(EXAMPLE_ID, "desktop")], &[]),
        &Quiet,
    )
    .unwrap();
    let id = res.added_items[0].id.clone();
    games::check_detach(&ctx, local(), &id).unwrap();
    let report = games::detach(&ctx, local(), &id, &Quiet).unwrap();
    assert_eq!(report.moved.len(), 1, "{report:?}");
    assert_eq!(report.moved[0].how, MoveHow::Detach);
    assert_eq!(report.game.prefix_mode, Mode::Shared);
    let g = raw(&f, id.as_str());
    assert_eq!(g.prefix_mode, PrefixMode::Shared);
    assert_eq!(g.prefix_path, "");
    assert_eq!(g.desktop_appid, EXAMPLE_ID);
    assert_eq!(g.source, "desktop-steam");
    assert_eq!(g.source_ref, EXAMPLE_ID.to_string());
    assert_eq!(marker(&f.s(id.as_str())).as_deref(), Some("desktop"));
    assert_eq!(tree(&desk), untouched);

    // No longer in place: refused before the job.
    let e = games::check_detach(&ctx, local(), &id).unwrap_err();
    assert_eq!(e.code, Code::NotInPlace, "{e:?}");
    let e = games::detach(&ctx, local(), &id, &Quiet).unwrap_err();
    assert_eq!(e.code, Code::NotInPlace);
    let e = games::check_detach(&ctx, local(), &gid("nothing")).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
}

#[test]
fn test_backups_list_and_delete() {
    covers!("F-GAC-14");
    let f = fix(EXAMPLE);
    make_prefix(&f.p("stream-a", "example-game"), "from stream-a");
    make_prefix(&f.p("stream-b", "example-game"), "from stream-b");
    let ctx = f.ctx();
    let id = gid("example-game");
    let change = PrefixChange {
        mode: Mode::Shared,
        from_sandbox: Some(sid("stream-a")),
        keep_sync: None,
    };
    games::set_prefix(&ctx, local(), &id, change, &Quiet).unwrap();
    let b = f.p("stream-b", "example-game");

    let list = games::backups(&ctx, local(), &id, BackupQuery::default())
        .unwrap()
        .backups;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0].index, 0);
    assert_eq!(list[0].path, b.display().to_string());
    assert_eq!(list[0].sandbox, Some(sid("stream-b")));
    let measured = games::backups(&ctx, local(), &id, BackupQuery { measure: true })
        .unwrap()
        .backups;
    assert!(measured[0].size.unwrap() > 0, "{measured:?}");

    // Without the folder the caller saw: refused, whatever stands there.
    let e = games::delete_backup(&ctx, local(), &id, 0, BackupDelete::default()).unwrap_err();
    assert_eq!(e.code, Code::Invalid, "{e:?}");
    assert!(exists(&b));
    // Another folder than the caller saw is refused; the one it saw goes.
    let other = BackupDelete {
        path: "/srv/other".into(),
    };
    let e = games::delete_backup(&ctx, local(), &id, 0, other).unwrap_err();
    assert_eq!(e.code, Code::BackupChanged);
    let seen = BackupDelete {
        path: b.display().to_string(),
    };
    let gone = games::delete_backup(&ctx, local(), &id, 0, seen).unwrap();
    assert_eq!(gone.path, b.display().to_string());
    assert!(!exists(&b));
    assert!(
        games::backups(&ctx, local(), &id, BackupQuery::default())
            .unwrap()
            .backups
            .is_empty()
    );

    // A removed game is known while its list exists.
    games::delete(&ctx, local(), &id, GameDelete::default()).unwrap();
    let list = games::backups(&ctx, local(), &id, BackupQuery::default()).unwrap();
    assert!(list.backups.is_empty());

    // A game that never had a list is unknown.
    let e = games::backups(&ctx, local(), &gid("nothing"), BackupQuery::default()).unwrap_err();
    assert_eq!(e.code, Code::NotFound);
}
