//! The operations of the game file routes: one function per route of the
//! contract, the game looked up in the named sandbox, the contract's
//! objects in and out.

mod game_support;

#[path = "game_files/fix.rs"]
mod fix;

use std::any::type_name;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::config;
use podstage_core::error::Result;
use podstage_core::games::art::Served;
use podstage_core::games::own;
use podstage_core::ops::fs as host_fs;
use podstage_core::ops::game_files as ops;
use podstage_core::run::{Caller, Ctx};
use podstage_proto::api::{
    ArtQuery, ArtStored, Empty, FsListing, FsQuery, GamePatch, Mo2Query, Mo2Starts, OwnAdd,
    OwnFile, OwnPath, OwnSource, OwnText, OwnWrite,
};
use podstage_proto::{Code, DeviceId, GameId, Sid};
use podstage_testkit::covers;
use serde_json::Value;

use fix::*;
use game_support::sid;

/// The fixture with the folder above its game as the one game folder: a
/// device reads and names paths inside the game folders only.
fn fix() -> Fix {
    let f = fix::fix();
    game_dirs(&f, &[f.folder.parent().unwrap()]);
    f
}

fn device() -> Caller {
    Caller::Device(DeviceId::parse("0a1b2c3d").unwrap())
}

fn id(s: &str) -> GameId {
    GameId::parse(s).unwrap()
}

const MO2_INI: &str = "[General]\nselected_profile=Default\n\
[customExecutables]\n1\\title=Example Game\n1\\binary=C:/example.exe\n2\\title=Demo Racer\n";

/// `ModOrganizer.exe` with an ini beside it in `dir`.
fn instance(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("ModOrganizer.ini"), MO2_INI).unwrap();
    let exe = dir.join("ModOrganizer.exe");
    fs::write(&exe, "MZ").unwrap();
    exe
}

fn mo2(
    f: &Fix,
    caller: Caller,
    sandbox: &str,
    target: &str,
    args: Option<&str>,
) -> Result<Mo2Starts> {
    let req = Mo2Query {
        target: target.to_owned(),
        args: args.map(str::to_owned),
    };
    ops::mo2_starts(&f.ctx, caller, &sid(sandbox), req)
}

fn titles(starts: &Mo2Starts) -> Option<(Vec<&str>, &str)> {
    starts.mo2.as_ref().map(|m| {
        (
            m.titles.iter().map(String::as_str).collect(),
            m.start.as_str(),
        )
    })
}

/// The last part of a type's name: `OwnText`, `&[u8]`.
fn short<T: ?Sized>() -> String {
    let name = type_name::<T>();
    let (refs, path) = name.split_at(name.find(|c| c != '&').unwrap_or(0));
    format!("{refs}{}", path.rsplit("::").next().unwrap_or(path))
}

/// The path parameters, request and answer of an operation, read from its
/// signature; one helper per parameter shape.
type Shape = (&'static [&'static str], String, String);

fn plain<Q, R>(_: fn(&Ctx, Caller, Q) -> Result<R>) -> Shape {
    (&[], short::<Q>(), short::<R>())
}

fn of_game<Q, R>(_: fn(&Ctx, Caller, &GameId, Q) -> Result<R>) -> Shape {
    (&["game"], short::<Q>(), short::<R>())
}

fn of_slot<Q, R>(_: fn(&Ctx, Caller, &GameId, &str, Q) -> Result<R>) -> Shape {
    (&["game", "slot"], short::<Q>(), short::<R>())
}

fn of_sandbox<Q, R>(_: fn(&Ctx, Caller, &Sid, Q) -> Result<R>) -> Shape {
    (&["sid"], short::<Q>(), short::<R>())
}

fn of_sandbox_game<Q, R>(_: fn(&Ctx, Caller, &Sid, &GameId, Q) -> Result<R>) -> Shape {
    (&["sid", "game"], short::<Q>(), short::<R>())
}

#[test]
fn test_each_game_file_route_has_one_ops_function() {
    covers!("F-GAC-07", "F-GAC-08", "F-GAC-09", "F-GAC-10");
    let ops_of: Vec<(&str, Shape)> = vec![
        ("games.art", of_slot(ops::art)),
        ("games.art_store", of_slot(ops::art_store)),
        ("games.art_discard", of_game(ops::art_discard)),
        ("games.mo2", of_sandbox(ops::mo2_starts)),
        ("games.own_add", of_sandbox(ops::own_add)),
        ("games.own_reset", of_sandbox_game(ops::own_reset)),
        ("games.own_read", of_sandbox_game(ops::own_read)),
        ("games.own_write", of_sandbox_game(ops::own_write)),
        ("games.fs", plain(host_fs::list)),
    ];
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/client-v2.json");
    let contract: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let area: Vec<&Value> = contract["routes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| {
            let id = r["id"].as_str().unwrap();
            ["games.art", "games.mo2", "games.own_", "games.fs"]
                .iter()
                .any(|p| id.starts_with(p))
        })
        .collect();
    let ids: Vec<&str> = area.iter().map(|r| r["id"].as_str().unwrap()).collect();
    let mut want: Vec<&str> = ops_of.iter().map(|(id, _)| *id).collect();
    want.sort_unstable();
    let mut have = ids.clone();
    have.sort_unstable();
    assert_eq!(have, want, "every route of the area has one function");
    for route in area {
        let id = route["id"].as_str().unwrap();
        let (params, req, res) = &ops_of.iter().find(|(i, _)| *i == id).unwrap().1;
        let path = route["path"].as_str().unwrap();
        let in_path: Vec<&str> = path
            .split('/')
            .filter_map(|s| s.strip_prefix('{')?.strip_suffix('}'))
            .collect();
        assert_eq!(&in_path, params, "{id}");
        // A picture body comes as bytes, a picture answer as `Served`.
        let want_req = match (route["request"].as_str(), route["body"].as_str()) {
            (Some(name), _) => name,
            (None, Some("image")) => "&[u8]",
            (None, _) => "()",
        };
        let want_res = match (route["response"].as_str(), route["media"].as_str()) {
            (Some(name), _) => name,
            (None, Some("image")) => "Served",
            (None, _) => "()",
        };
        assert_eq!((req.as_str(), res.as_str()), (want_req, want_res), "{id}");
    }
    // The answers of the media routes are these types.
    let _: fn(&Ctx, Caller, &GameId, &str, ArtQuery) -> Result<Served> = ops::art;
    let _: fn(&Ctx, Caller, &GameId, &str, &[u8]) -> Result<ArtStored> = ops::art_store;
    let _: fn(&Ctx, Caller, FsQuery) -> Result<FsListing> = host_fs::list;
}

#[test]
fn test_ops_refuse_a_game_not_shown_in_the_sandbox() {
    covers!("F-GAC-07", "F-GAC-09", "F-GAC-10");
    let f = fix();
    fs::write(f.host(), "a=1\n").unwrap();
    config::update(&f.ctx, |c| {
        c.sandboxes[1].hidden_games = vec![f.game.id.clone()];
        Ok(())
    })
    .unwrap();
    let path = || OwnPath {
        path: f.host().to_str().unwrap().to_owned(),
    };
    // Shown in stream-a: read, written, reset.
    let game = f.game.id.clone();
    assert!(ops::own_read(&f.ctx, Caller::Local, &f.a, &game, path()).is_ok());
    let not_found = |r: Result<()>| assert_eq!(r.unwrap_err().code, Code::NotFound);
    for (sandbox, game) in [
        (f.b.clone(), game.clone()),
        (sid("stream-c"), game.clone()),
        (f.a.clone(), id("demo-racer")),
    ] {
        let write = OwnWrite {
            path: path().path,
            text: "b=2\n".into(),
            newline: None,
        };
        not_found(ops::own_read(&f.ctx, device(), &sandbox, &game, path()).map(drop));
        not_found(ops::own_write(&f.ctx, device(), &sandbox, &game, write).map(drop));
        not_found(ops::own_reset(&f.ctx, device(), &sandbox, &game, path()).map(drop));
        not_found(ops::own_path(&f.ctx, device(), &sandbox, &game, path()).map(drop));
        let add = OwnAdd {
            original_id: Some(game.as_str().to_owned()),
            game: GamePatch::default(),
            path: f.folder.join("other.ini").to_str().unwrap().to_owned(),
        };
        not_found(ops::own_add(&f.ctx, device(), &sandbox, add).map(drop));
    }
    // Nothing was written for the hidden game.
    assert!(!f.copy(&f.b).exists());
    let target = f.folder.join("mo2/ModOrganizer.exe");
    not_found(mo2(&f, device(), "stream-c", target.to_str().unwrap(), None).map(drop));
    // The artwork routes take the global list.
    let unknown = id("demo-racer");
    not_found(ops::art(&f.ctx, device(), &unknown, "grid", ArtQuery::default()).map(drop));
    not_found(ops::art_store(&f.ctx, device(), &unknown, "grid", &png(b"x")).map(drop));
    not_found(ops::art_discard(&f.ctx, device(), &unknown, Empty {}).map(drop));
    assert!(ops::art_store(&f.ctx, device(), &game, "grid", &png(b"x")).is_ok());
}

#[test]
fn test_mo2_starts_refuses_a_target_outside_the_roots_for_a_device() {
    covers!("F-GAC-10", "R-GAM-19");
    let f = fix();
    let outside = instance(&f.world.root().join("elsewhere/mo2"));
    let outside = outside.to_str().unwrap();
    let both = (vec!["Example Game", "Demo Racer"], "Demo Racer");
    let args = Some("-p Default \"moshortcut://:Demo Racer\"");
    let e = mo2(&f, device(), "stream-a", outside, args).unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_str()),
        (Code::Forbidden, "the path may not be listed")
    );
    f.no_path(&e);
    // The local caller names any path outside the fence.
    let local = mo2(&f, Caller::Local, "stream-a", outside, args).unwrap();
    assert_eq!(titles(&local), Some(both.clone()));
    // Inside a root a device reads it; `~` is the host home.
    instance(&f.folder.join("mo2"));
    let home = mo2(
        &f,
        device(),
        "stream-a",
        "~/games/example/mo2/ModOrganizer.exe",
        args,
    );
    assert_eq!(titles(&home.unwrap()), Some(both.clone()));
    // A target a game of the sandbox names is judged by the fence alone.
    config::update(&f.ctx, |c| {
        c.games[0].target = outside.to_owned();
        c.sandboxes[1].hidden_games = vec![c.games[0].id.clone()];
        Ok(())
    })
    .unwrap();
    let saved = mo2(&f, device(), "stream-a", outside, None).unwrap();
    assert_eq!(titles(&saved), Some((both.0.clone(), "")));
    let hidden = mo2(&f, device(), "stream-b", outside, None).unwrap_err();
    assert_eq!(hidden.code, Code::Forbidden);
    // A sandbox HOME and this program's folders are read for nobody.
    let data = &f.ctx.paths.data_dir;
    for (dir, text) in [
        (
            data.join("homes/stream-a/mo2"),
            "the path lies in a sandbox HOME",
        ),
        (data.join("own/mo2"), "the start file may not be read"),
    ] {
        let exe = instance(&dir);
        let e = mo2(&f, Caller::Local, "stream-a", exe.to_str().unwrap(), None).unwrap_err();
        assert_eq!((e.code, e.detail.as_str()), (Code::Forbidden, text));
        let e = mo2(&f, device(), "stream-a", exe.to_str().unwrap(), None).unwrap_err();
        assert_eq!(
            (e.code, e.detail.as_str()),
            (Code::Forbidden, "the path may not be listed")
        );
    }
    // The shared prefixes stay open to the local caller.
    let prefix = instance(&f.ctx.paths.games_dir().join("example-game/prefix/mo2"));
    let local = mo2(
        &f,
        Caller::Local,
        "stream-a",
        prefix.to_str().unwrap(),
        None,
    )
    .unwrap();
    assert!(local.mo2.is_some());
    // A control character is a field error.
    for (target, args, key) in [
        ("/x/ModOrganizer.exe\n", None, "target"),
        (outside, Some("-p \u{7}"), "args"),
    ] {
        let e = mo2(&f, Caller::Local, "stream-a", target, args).unwrap_err();
        assert_eq!(field_keys(&e), [key]);
    }
}

#[test]
fn test_a_target_that_is_not_mo2_answers_null() {
    covers!("F-GAC-10");
    let f = fix();
    let no_ini = f.folder.join("bare");
    fs::create_dir_all(&no_ini).unwrap();
    fs::write(no_ini.join("ModOrganizer.exe"), "MZ").unwrap();
    let broken = instance(&f.folder.join("broken"));
    fs::write(broken.with_file_name("ModOrganizer.ini"), "no section\n").unwrap();
    fs::create_dir_all(f.folder.join("dir/ModOrganizer.exe")).unwrap();
    let other = f.world.root().join("elsewhere/Other.exe");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "MZ").unwrap();
    let real = instance(&f.folder.join("real"));
    // A link of that name to another name, both inside a root.
    let named = instance(&f.folder.join("named"));
    fs::rename(&named, named.with_file_name("Other.exe")).unwrap();
    let link = f.folder.join("named/link/ModOrganizer.exe");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    fs::write(link.with_file_name("ModOrganizer.ini"), MO2_INI).unwrap();
    symlink(named.with_file_name("Other.exe"), &link).unwrap();
    let mut cases: Vec<String> = [
        "",
        "   ",
        "relative/ModOrganizer.exe",
        "ModOrganizer.exe",
        "/",
    ]
    .map(str::to_owned)
    .to_vec();
    for p in [
        other,
        no_ini.join("ModOrganizer.exe"),
        broken,
        f.folder.join("dir/ModOrganizer.exe"),
        f.folder.join("missing/ModOrganizer.exe"),
        real.with_file_name("Other.exe"),
        link,
    ] {
        cases.push(p.to_str().unwrap().to_owned());
    }
    for caller in [Caller::Local, device()] {
        for target in &cases {
            let starts = mo2(&f, caller.clone(), "stream-a", target, Some("-x")).unwrap();
            assert_eq!(starts, Mo2Starts { mo2: None }, "{target:?}");
        }
    }
    // The same instance under its own name answers.
    let found = mo2(&f, device(), "stream-a", real.to_str().unwrap(), None).unwrap();
    assert!(found.mo2.is_some());
}

#[test]
fn test_own_ops_answer_the_contract_objects() {
    covers!("F-GAC-09", "R-GAM-16", "R-GAM-17");
    let f = fix();
    fs::write(f.host(), "a=1\r\n").unwrap();
    let game = f.game.id.clone();
    let tilde = "~/games/example/settings.ini";
    let path = || OwnPath {
        path: tilde.to_owned(),
    };
    let read = ops::own_read(&f.ctx, device(), &f.a, &game, path()).unwrap();
    assert_eq!(
        read,
        OwnText {
            path: tilde.into(),
            host: f.host().to_str().unwrap().into(),
            text: "a=1\r\n".into(),
            size: 5,
            source: OwnSource::Desktop,
            max: own::TEXT_MAX,
            newline: "\r\n".into(),
        }
    );
    // `newline` "" and absent write the text as sent; a line break turns it.
    for (newline, written) in [
        (Some(""), "b=2\n"),
        (None, "b=2\n"),
        (Some("\r\n"), "b=2\r\n"),
    ] {
        let req = OwnWrite {
            path: tilde.into(),
            text: "b=2\n".into(),
            newline: newline.map(str::to_owned),
        };
        let file = ops::own_write(&f.ctx, device(), &f.a, &game, req).unwrap();
        assert_eq!(fs::read_to_string(f.copy(&f.a)).unwrap(), written);
        assert_eq!(
            file,
            OwnFile {
                path: tilde.into(),
                host: f.host().to_str().unwrap().into(),
                copy: f.copy(&f.a).to_str().unwrap().into(),
                copied: true,
                desktop_missing: false,
                not_regular: false,
                live: true,
            }
        );
    }
    let reset = ops::own_reset(&f.ctx, device(), &f.a, &game, path()).unwrap();
    assert!(reset.copied && reset.live);
    assert_eq!(fs::read_to_string(f.copy(&f.a)).unwrap(), "a=1\r\n");
}

#[test]
fn test_art_ops_check_the_game_and_serve_by_the_listing_rule() {
    covers!("F-GAC-07", "R-GAM-18");
    let f = fix();
    let game = f.game.id.clone();
    let stored = ops::art_store(&f.ctx, device(), &game, "grid", &png(b"one")).unwrap();
    let staged = f.art_dir().join("_shared/staged/example-game-grid.png");
    assert_eq!(stored.path, staged.to_str().unwrap());
    let e = ops::art_store(&f.ctx, device(), &game, "banner", &png(b"one")).unwrap_err();
    assert_eq!(field_keys(&e), ["slot"]);
    assert_eq!(
        ops::art_discard(&f.ctx, device(), &game, Empty {}).unwrap(),
        Empty {}
    );
    assert!(!staged.exists());

    // Every caller is served by a device's listing rule.
    let pics = f.world.root().join("home/pics");
    fs::create_dir_all(&pics).unwrap();
    fs::write(pics.join("a.png"), png(b"two")).unwrap();
    let elsewhere = f.outside().join("b.png");
    fs::write(&elsewhere, png(b"three")).unwrap();
    for (picture, served) in [(pics.join("a.png"), true), (elsewhere, false)] {
        config::update(&f.ctx, |c| {
            c.games[0].art.grid = picture.to_str().unwrap().to_owned();
            Ok(())
        })
        .unwrap();
        for caller in [Caller::Local, device()] {
            let got = ops::art(&f.ctx, caller, &game, "grid", ArtQuery::default());
            match served {
                true => assert_eq!(got.unwrap().data, png(b"two")),
                false => assert_eq!(got.unwrap_err().code, Code::NotFound),
            }
        }
    }
    // An artwork folder a link takes elsewhere is the program's fault.
    fs::remove_dir_all(f.art_dir().join("_shared")).unwrap();
    symlink(f.outside(), f.art_dir().join("_shared")).unwrap();
    for e in [
        ops::art_store(&f.ctx, device(), &game, "grid", &png(b"x")).unwrap_err(),
        ops::art_discard(&f.ctx, device(), &game, Empty {}).unwrap_err(),
    ] {
        assert_eq!(e.code, Code::Internal, "{e}");
    }
}

/// `own list` reads a game hidden in the sandbox; only copying refuses it.
#[test]
fn test_own_list_and_path() {
    covers!("F-GCL-08", "F-GAC-09");
    let f = fix();
    fs::write(f.host(), "a=1\n").unwrap();
    let game = f.game.id.clone();
    let req = OwnPath {
        path: f.host().to_str().unwrap().to_owned(),
    };
    let out = ops::own_path(&f.ctx, Caller::Local, &f.a, &game, req).unwrap();
    assert!(out.copied);
    assert_eq!(fs::read_to_string(out.copy).unwrap(), "a=1\n");
    config::update(&f.ctx, |c| {
        c.sandboxes[1].hidden_games = vec![game.clone()];
        Ok(())
    })
    .unwrap();
    let list = ops::own_list(&f.ctx, Caller::Local, &f.b, &game).unwrap();
    assert_eq!(list.len(), 1);
    assert!(!list[0].copied);
}
