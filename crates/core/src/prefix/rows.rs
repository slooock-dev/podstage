//! The rows of the journal rule (R-PFX-07, session files contract): each
//! path field of a journal is accepted only when it equals, as text, a
//! folder the host computes for that game and field from the config as
//! it is now. No value read from the file is resolved; a value in another
//! spelling equals no folder. [`check`] serves the steps of a switch that
//! is not finished; [`proof`] and [`carry_asides`] the readers of a
//! finished journal, which take an entry only when it passes its row and
//! compare a sandbox's folders by value for any sandbox of the config.

use std::fmt;
use std::path::{Path, PathBuf};

use podstage_proto::session_files::{JournalOp, MoveMethod, Ordered, SwitchFile};

use super::folders::{World, aside_of, roots_of, u_of};
use crate::games::model::{Game, Kind, PrefixMode};

/// The first row a journal fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fail {
    pub field: &'static str,
    pub why: String,
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "has no valid '{}': {}", self.field, self.why)
    }
}

fn fail(field: &'static str, why: impl Into<String>) -> Fail {
    Fail {
        field,
        why: why.into(),
    }
}

fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// D: the desktop folder the entry names, walked through the fence of a
/// switch ([`World::walk`]): its real path. None for a game not in the
/// desktop's prefix; Err why it may not be used.
pub(crate) fn desktop_folder(
    world: &World,
    game: &Game,
) -> std::result::Result<Option<PathBuf>, String> {
    let Some(host) = game.prefix().host_folder() else {
        return Ok(None);
    };
    if game.prefix().mode() != PrefixMode::Desktop || host.owned() {
        return Ok(None);
    }
    world.walk(&game.id, host.path()).map(Some)
}

/// The tool name rule: not empty, no `/`, not `.` or `..`.
pub(crate) fn tool_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('/') && name != "." && name != ".."
}

/// `text` is a copy's folder of the game folder `dir`:
/// `prefix.partial-<8 digits>T<12 digits>Z`, one level deep.
pub(crate) fn partial_name(text: &str, dir: &Path) -> bool {
    let Some(name) = Path::new(text)
        .strip_prefix(dir)
        .ok()
        .and_then(|rest| rest.to_str())
        .and_then(|rest| rest.strip_prefix("prefix.partial-"))
    else {
        return false;
    };
    let b = name.as_bytes();
    b.len() == 22
        && b[8] == b'T'
        && b[21] == b'Z'
        && b[..8].iter().chain(&b[9..21]).all(u8::is_ascii_digit)
}

/// A key of a map must be a sandbox of the config; the value is checked
/// by `admits` with that sandbox's HOME.
fn per_sandbox(
    world: &World,
    field: &'static str,
    map: Option<&Ordered<String>>,
    admits: impl Fn(&str, &Path, &str) -> bool,
) -> Result<(), Fail> {
    for (key, value) in map.map(|m| m.0.as_slice()).unwrap_or_default() {
        let place = world
            .place(key)
            .ok_or_else(|| fail(field, format!("{key} is no sandbox of the config")))?;
        if !admits(key, &place.home, value) {
            return Err(fail(
                field,
                format!("the value for {key} is no folder of this game"),
            ));
        }
    }
    Ok(())
}

/// P(n) or, for umu, U(n) of the sandbox at `home`, as text.
fn own_or_umu(world: &World, game: &Game, home: &Path, value: &str) -> bool {
    world.p(home, game).is_some_and(|p| text(&p) == value)
        || (game.kind == Kind::Umu && u_of(home, game).is_some_and(|u| text(&u) == value))
}

/// The rows of switch.json, for a step of a switch that is not finished.
pub(crate) fn check(j: &SwitchFile, world: &World, game: &Game) -> Result<(), Fail> {
    if !["proton", "native", "umu"].contains(&j.kind.as_str()) {
        return Err(fail("kind", "is no kind of game"));
    }
    match j.op {
        JournalOp::ToShared | JournalOp::Detach => moves(j, world, game),
        JournalOp::ToParallel => {
            if j.sandbox.is_some() {
                return Err(fail("sandbox", "a to_parallel names none"));
            }
            if j.source.is_some() {
                return Err(fail("source", "a to_parallel names none"));
            }
            if j.method.is_some_and(|m| m != MoveMethod::Empty) {
                return Err(fail("method", "a to_parallel moves no prefix"));
            }
            for (key, value) in j.aside.as_ref().map(|m| m.0.as_slice()).unwrap_or_default() {
                let admitted = world
                    .places
                    .iter()
                    .filter_map(|p| world.p(&p.home, game))
                    .any(|p| text(&p) == *key && text(&aside_of(&p, &j.stamp)) == *value);
                if !admitted {
                    return Err(fail(
                        "aside",
                        format!("{key} is no own prefix of this game"),
                    ));
                }
            }
            Ok(())
        }
        JournalOp::Carry => Err(fail("op", "a carry is never resumed")),
    }
}

fn moves(j: &SwitchFile, world: &World, game: &Game) -> Result<(), Fail> {
    let detach = j.op == JournalOp::Detach;
    let sandbox = j
        .sandbox
        .as_deref()
        .ok_or_else(|| fail("sandbox", "missing"))?;
    let method = j.method.ok_or_else(|| fail("method", "missing"))?;
    let source = j
        .source
        .as_deref()
        .ok_or_else(|| fail("source", "missing"))?;
    if detach {
        if !sandbox.is_empty() {
            return Err(fail("sandbox", "a detach names none"));
        }
        if method == MoveMethod::Rename {
            return Err(fail(
                "method",
                "a detach copies, it never moves the desktop's folder",
            ));
        }
        let d = desktop_folder(world, game)
            .map_err(|why| fail("source", format!("the desktop's folder {why}")))?
            .ok_or_else(|| fail("source", "the game runs in no desktop prefix"))?;
        if text(&d) != source {
            return Err(fail("source", "is not the desktop folder the config names"));
        }
    } else {
        if sandbox.is_empty() != source.is_empty()
            || source.is_empty() != (method == MoveMethod::Empty)
        {
            return Err(fail(
                "source",
                "an empty start names no source, a move names one",
            ));
        }
        if !sandbox.is_empty() {
            let place = world
                .place(sandbox)
                .ok_or_else(|| fail("sandbox", format!("{sandbox} is no sandbox of the config")))?;
            if !own_or_umu(world, game, &place.home, source) {
                return Err(fail("source", "is no own prefix of this game"));
            }
        }
    }
    let stamp = &j.stamp;
    let replaced = j.replaced.as_deref().unwrap_or_default();
    if !replaced.is_empty() && replaced != text(&world.replaced(&game.id, stamp)) {
        return Err(fail(
            "replaced",
            "is not prefix.replaced-T beside the shared prefix",
        ));
    }
    let vault_replaced = j.vault_replaced.as_deref().unwrap_or_default();
    if !vault_replaced.is_empty() && vault_replaced != text(&world.vault_replaced(&game.id, stamp))
    {
        return Err(fail(
            "vault_replaced",
            "is not <game>.replaced-T beside the shared vault",
        ));
    }
    per_sandbox(world, "others", j.others.as_ref(), |_, home, v| {
        own_or_umu(world, game, home, v)
    })?;
    per_sandbox(world, "kept", j.kept.as_ref(), |_, home, v| {
        u_of(home, game).is_some_and(|u| text(&u) == v)
    })?;
    per_sandbox(world, "vaults", j.vaults.as_ref(), |n, _, v| {
        text(&world.v(n, &game.id)) == v
    })?;
    per_sandbox(world, "roots", j.roots.as_ref(), |_, home, v| {
        if detach {
            game.prefix().root() == Some(v)
        } else {
            roots_of(world, home, game).iter().any(|r| r == v)
        }
    })?;
    if j.new_root.as_deref() != Some(world.new_root(&game.id).as_str()) {
        return Err(fail("new_root", "is not the shared prefix's root"));
    }
    let pin = j.pin.as_deref().unwrap_or_default();
    if !pin.is_empty() && !tool_name(pin) && pin != game.compat_tool.trim() {
        return Err(fail("pin", "is no tool name and not the entry's own tool"));
    }
    match (&j.state_from, detach) {
        (None, _) => {}
        (Some(s), true)
            if s.is_empty()
                || j.vaults
                    .as_ref()
                    .is_some_and(|v| v.0.iter().any(|(k, _)| k == s)) => {}
        _ => return Err(fail("state_from", "names no vault of this change")),
    }
    for [old, new] in j.own.as_deref().unwrap_or_default() {
        if !own_pair(world, game, old, new) {
            return Err(fail(
                "own",
                "names a file outside the own copies of this game",
            ));
        }
    }
    Ok(())
}

/// Two files directly in one O(n), each named `<12 hex digits>-<name>`.
fn own_pair(world: &World, game: &Game, old: &str, new: &str) -> bool {
    world.places.iter().any(|p| {
        let dir = world
            .data
            .join("own")
            .join(p.sid.as_str())
            .join(game.id.as_str());
        [old, new].iter().all(|f| {
            let path = Path::new(f);
            path.parent() == Some(dir.as_path())
                && path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                    let b = n.as_bytes();
                    b.len() > 13 && b[12] == b'-' && b[..12].iter().all(|c| c.is_ascii_hexdigit())
                })
        })
    })
}

/// The values of a finished journal that prove a deletion: `others`, the
/// `source` of any change but a detach, each equal to P(n) or U(n) of any
/// sandbox of the config (the sandbox key is not compared), and the
/// `aside` values whose pair passes its row. An entry that fails is
/// logged and skipped.
pub(crate) fn proof(j: &SwitchFile, world: &World, game: &Game) -> Vec<String> {
    let any = |v: &str| {
        world
            .places
            .iter()
            .any(|p| own_or_umu(world, game, &p.home, v))
    };
    let mut out = Vec::new();
    let mut values: Vec<&str> = j
        .others
        .iter()
        .flat_map(|m| m.0.iter().map(|(_, v)| v.as_str()))
        .collect();
    if j.op != JournalOp::Detach
        && let Some(s) = j.source.as_deref().filter(|s| !s.is_empty())
    {
        values.push(s);
    }
    for v in values {
        if any(v) {
            out.push(v.to_owned());
        } else {
            log::warn!(
                "{}: a journal names {v}, no folder of the game; it proves nothing",
                game.id
            );
        }
    }
    out.extend(carry_asides(j, world, game).into_iter().map(|(_, v)| v));
    out
}

/// The `aside` pairs of a finished to_parallel or carry journal whose key
/// is P(n) of any sandbox and whose value is that key's aside name with
/// the journal's stamp.
pub(crate) fn carry_asides(j: &SwitchFile, world: &World, game: &Game) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (key, value) in j.aside.iter().flat_map(|m| m.0.iter()) {
        let ok = world
            .places
            .iter()
            .filter_map(|p| world.p(&p.home, game))
            .any(|p| text(&p) == *key && text(&aside_of(&p, &j.stamp)) == *value);
        if ok {
            out.push((key.clone(), value.clone()));
        } else {
            log::warn!(
                "{}: a journal sets {key} aside as {value}, no folder of the game; skipped",
                game.id
            );
        }
    }
    out
}
