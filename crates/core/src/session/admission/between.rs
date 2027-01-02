//! The rules between a start and the sessions that run: the other
//! session, a writable library, one Steam account, one writable folder.

use super::*;

/// The rules between sessions (0.11 design 6.8).
pub(super) fn between_sessions(
    cfg: &Config,
    sid: &Sid,
    kind: Kind,
    running: &[SessionInfo],
    facts: &Facts,
    out: &mut Found,
) {
    let others: Vec<&SessionInfo> = running
        .iter()
        .filter(|s| s.counts() && &s.sid != sid)
        .collect();
    let foreign = matches!(facts.listing, Listing::Answered { foreign: true });
    other_session(sid, &others, foreign, out);
    let count = others.len() + usize::from(foreign);
    let max = cfg.host.max_sessions;
    if u64::try_from(count).unwrap_or(u64::MAX) >= u64::from(max) {
        out.add(
            Code::MaxSessions,
            format!("{count} sessions run or start; at most {max} run at once"),
            Vec::new(),
        );
    }
    // Steam alone works on the orders only while nobody plays: a session that
    // came between its look and this one goes first.
    if kind == Kind::Orders && count > 0 {
        out.add(Code::Busy, "another session runs or starts", Vec::new());
    }
    // The runtime session starts only while nothing runs (above), and one
    // that runs is `other_session` for every start: the rules between
    // sandboxes have nothing to add about it.
    if *sid != Sid::RUNTIME {
        let sandboxes: Vec<&SessionInfo> = others
            .iter()
            .copied()
            .filter(|s| s.sid != Sid::RUNTIME)
            .collect();
        library_rw(cfg, sid, &sandboxes, foreign, out);
        same_account(cfg, sid, kind, &sandboxes, facts, out);
        shared_rw_path(sid, &sandboxes, facts, out);
    }
    match &facts.listing {
        Listing::Answered { .. } => {}
        Listing::NoAnswer(detail) => out.add(
            Code::NoAnswer,
            format!("what runs is not known: {detail}"),
            Vec::new(),
        ),
        Listing::NotListed => out.add(
            Code::NoAnswer,
            "the running sessions were not listed, so what runs is not known",
            Vec::new(),
        ),
    }
    if facts.busy {
        out.add(
            Code::Busy,
            format!("another podstage process is starting or stopping {sid}"),
            Vec::new(),
        );
    }
    if let Some(own) = running.iter().find(|s| s.counts() && &s.sid == sid) {
        let detail = if own.reserved && own.running != Inspect::Running {
            format!("a start of {sid} is under way")
        } else {
            format!("{sid} runs already")
        };
        out.add(Code::Busy, detail, Vec::new());
    }
}

/// `other_session`: a session of an older install, or the runtime session.
fn other_session(sid: &Sid, others: &[&SessionInfo], foreign: bool, out: &mut Found) {
    if foreign {
        out.add(
            Code::OtherSession,
            format!(
                "a session of an older podstage install runs (container {OLD_CONTAINER}); stop it with that install first"
            ),
            Vec::new(),
        );
    }
    if others.iter().any(|s| s.sid == Sid::RUNTIME) {
        out.add(
            Code::OtherSession,
            "the runtime session runs; stop it first",
            Vec::new(),
        );
    }
    if *sid == Sid::RUNTIME && !others.is_empty() {
        out.add(
            Code::OtherSession,
            "sessions run; the runtime session starts only while none does",
            Vec::new(),
        );
    }
}

/// `library_rw_exclusive`: a session that writes the host libraries runs
/// alone. The other sessions mount them as overlay lower folders, which
/// must not change under them.
fn library_rw(cfg: &Config, sid: &Sid, others: &[&SessionInfo], foreign: bool, out: &mut Found) {
    let code = Code::LibraryRwExclusive;
    let anything = !others.is_empty() || foreign;
    match find(cfg, sid).map(|s| s.library_rw) {
        Some(true) if anything => out.add(
            code,
            format!("{sid} writes the host libraries (library_rw) and other sessions run"),
            Vec::new(),
        ),
        None if anything => out.add(
            code,
            format!("{sid} is not configured: whether it writes the host libraries is not known"),
            Vec::new(),
        ),
        _ => {}
    }
    // A running session by what it started with: read from the
    // config, a patch of `library_rw` during the session would let an
    // overlay session start on a library the running one writes directly.
    for other in others {
        let name = &other.sid;
        match other.started_with.as_ref().map(|w| w.library_rw) {
            Some(false) => {}
            Some(true) => out.add(
                code,
                format!("{name} runs and writes the host libraries (library_rw)"),
                Vec::new(),
            ),
            None => out.add(
                code,
                format!(
                    "{name} runs and its state names no start: whether it writes the host libraries is not known"
                ),
                Vec::new(),
            ),
        }
    }
}

/// Whether the start of `sid` runs Steam: a login does, a play start on
/// Big Picture of a sandbox with Steam does. One of a sandbox the config
/// does not know may.
fn starts_steam(cfg: &Config, sid: &Sid, kind: Kind, facts: &Facts) -> bool {
    find(cfg, sid)
        .is_none_or(|s| s.steam && (kind != Kind::Play || facts.surface == Surface::Bigpicture))
}

/// Whether a running session runs Steam. Unknown sandbox or surface: it may.
fn runs_steam(cfg: &Config, session: &SessionInfo) -> bool {
    let steam = find(cfg, &session.sid).is_none_or(|s| s.steam);
    steam
        && (session.kind.is_some_and(|k| k != Kind::Play)
            || session.surface != Some(Surface::Podstage))
}

/// `same_account`: unless allowed, two Steam sessions never run logged
/// into one account; Steam signs one of them out. A sandbox without a
/// login is skipped.
fn same_account(
    cfg: &Config,
    sid: &Sid,
    kind: Kind,
    others: &[&SessionInfo],
    facts: &Facts,
    out: &mut Found,
) {
    if cfg.host.same_account || !starts_steam(cfg, sid, kind, facts) {
        return;
    }
    let mine = facts.seats.get(sid).and_then(|s| s.accounts.as_deref());
    if mine.is_some_and(<[u64]>::is_empty) {
        return;
    }
    for other in others.iter().filter(|s| runs_steam(cfg, s)) {
        let name = &other.sid;
        let theirs = facts.seats.get(name).and_then(|s| s.accounts.as_deref());
        let detail = match (mine, theirs) {
            (_, Some([])) => continue,
            (Some(m), Some(t)) if m.iter().any(|a| t.contains(a)) => {
                format!("{name} runs Steam logged into the account of {sid}")
            }
            (Some(_), Some(_)) => continue,
            (None, _) => format!(
                "cannot tell whether {name} runs Steam with the account of {sid}: the login of {sid} cannot be read"
            ),
            (_, None) => format!(
                "cannot tell whether {name} runs Steam with the account of {sid}: the login of {name} cannot be read"
            ),
        };
        out.add(Code::SameAccount, detail, Vec::new());
    }
}

/// `shared_rw_path`: a folder one session writes is no folder of another,
/// equal or nested either way ([`overlap`]). The detail names no path: it
/// reaches devices, and a path holds the user's name. Game mounts of `sid`
/// nobody read refuse with `no_answer`, so a caller that forgets them is
/// refused at its first start. A running session is compared by the
/// folders it started with.
fn shared_rw_path(sid: &Sid, others: &[&SessionInfo], facts: &Facts, out: &mut Found) {
    let mine = folders(facts, sid);
    if matches!(mine, Folders::NotRead) {
        out.add(Code::NoAnswer, not_read(sid), Vec::new());
    }
    for other in others {
        let name = &other.sid;
        // As it started; none without a state or with folders that
        // could not be read then.
        let theirs = other.started_with.as_ref().and_then(|w| {
            w.writes.as_ref().map(|plain| Written {
                plain,
                prefixes: &w.prefixes,
            })
        });
        let detail = match (&mine, theirs) {
            (Folders::NotRead, _) => continue,
            (Folders::Known { plain, prefixes }, Some(t))
                if overlap(Written { plain, prefixes }, t) =>
            {
                format!("{sid} and {name} write a folder in common (a HOME or a writable mount)")
            }
            (Folders::Known { .. }, Some(_)) => continue,
            (Folders::Unreadable, _) => format!(
                "cannot tell whether {sid} and {name} write a folder in common: the folders of {sid} cannot be read"
            ),
            (Folders::Known { .. }, None) => format!(
                "cannot tell whether {sid} and {name} write a folder in common: the folders of {name} cannot be read"
            ),
        };
        out.add(Code::SharedRwPath, detail, Vec::new());
    }
}

fn not_read(sid: &Sid) -> String {
    format!("the writable game mounts of {sid} were not read")
}

/// Every folder the session of the sandbox that starts writes.
enum Folders {
    /// By a plain mount, and the prefix folders under their lock.
    Known {
        plain: Vec<PathBuf>,
        prefixes: Vec<PathBuf>,
    },
    /// Its HOME or a mount cannot be read, or the sandbox is unknown.
    Unreadable,
    /// Its game mounts were not read ([`GameWrites::NotRead`]).
    NotRead,
}

fn folders(facts: &Facts, sid: &Sid) -> Folders {
    let Some(seat) = facts.seats.get(sid) else {
        return Folders::Unreadable;
    };
    match (&seat.writes, &seat.games) {
        (_, GameWrites::NotRead) => Folders::NotRead,
        (None, GameWrites::Read(_)) => Folders::Unreadable,
        (Some(writes), GameWrites::Read(games)) => Folders::Known {
            plain: writes.iter().chain(&games.mounts).cloned().collect(),
            prefixes: games.prefixes.clone(),
        },
    }
}

/// The folders of one session, for [`overlap`].
#[derive(Clone, Copy)]
struct Written<'a> {
    plain: &'a [PathBuf],
    prefixes: &'a [PathBuf],
}

/// Whether two sessions write a folder in common: a path of one equals one
/// of the other or lies below it, compared by components. One prefix
/// folder both write is the exception: its one prefix lock lets a single
/// game at a time run in it. A plain mount writes without that lock, and
/// two prefix folders that nest have two locks: both refuse. Skipped for
/// more, two writers on one folder would start, silently.
fn overlap(a: Written<'_>, b: Written<'_>) -> bool {
    let nest = |x: &PathBuf, y: &PathBuf| x.starts_with(y) || y.starts_with(x);
    let any = |xs: &[PathBuf], ys: &[PathBuf]| xs.iter().any(|x| ys.iter().any(|y| nest(x, y)));
    any(a.plain, b.plain)
        || any(a.plain, b.prefixes)
        || any(a.prefixes, b.plain)
        || a.prefixes
            .iter()
            .any(|x| b.prefixes.iter().any(|y| x != y && nest(x, y)))
}
