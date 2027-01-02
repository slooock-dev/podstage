//! Which Steam runs on the host right now: the desktop's, or the one of a
//! sandbox HOME. Read only, over `/proc` through [`Procs`].
//!
//! What counts. A process is a Steam helper when its process name (`comm`)
//! is `steamwebhelper` or the last part of its argument 0 is: a helper
//! that rewrites its command line into one string still has its name. For
//! [`desktop_steam_open`] and [`sandbox_steam_open`] the name `steam` (the
//! client) counts as well. A process that ended and waits for its parent
//! counts for none.
//! Names match whole: a shell with the word in its arguments is none.
//! Only processes of the own user count; another user's Steam is neither
//! the desktop's nor a sandbox's, and its unreadable fields never make
//! an answer uncertain.
//!
//! A process belongs to the sandbox HOME `h` when a path in its command
//! line (an argument, or a piece of it after `=` or `:`; in a command line
//! joined into one string also after a blank) or its environment's `HOME`
//! is `h` or below it. `h` is compared as configured
//! and as resolved once; nothing a process supplies is resolved, which
//! could block on a stale mount. A configured HOME that is empty, `/` or
//! relative matches nothing. Command lines and environments are bytes,
//! never decoded.
//!
//! A session container's Steam shows in the host's `/proc` too. It is told
//! by the container HOME [`CONTAINER_HOME`] in its command line or
//! environment, and is neither the desktop's nor a sandbox's host Steam.
//! Silent consequence: a desktop user whose own HOME is `/home/player` is
//! never seen, and both facts answer `No` for their Steam.
//! The pid namespace plays no part: a Flatpak Steam runs in one of its own
//! and is the desktop's.
//!
//! Unknown is not "no". A process whose owner, or, of the own user, whose
//! command line, environment or name cannot be read, so that it may be the
//! one asked for,
//! makes the answer [`Fact::Unknown`] unless another process settles it
//! with `Yes`. A process that is gone is skipped. A caller that guards a
//! destructive step treats `Unknown` as `Yes` ([`Fact::possible`]).
//!
//! Not seen: a podstage that cannot see the desktop's processes (another
//! pid namespace without `--pid=host`) reads `No`.

use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::run::Ctx;
use crate::steam::Fact;
use crate::steam::libraries::find_steam_root;
use crate::steam::login::{self, Account};
use crate::sys::{ProcRead, Procs};

const HELPER: &[u8] = b"steamwebhelper";
const CLIENT: &[u8] = b"steam";

/// The HOME inside a session container: the session container binds every
/// sandbox HOME at this path, and a process naming it is a container's.
/// A desktop user with this very HOME is taken for a container and not seen.
pub use crate::config::SANDBOX_HOME as CONTAINER_HOME;

/// The forms in which the sandbox HOMEs may show up in a process.
struct Homes {
    /// Each valid home as configured and as resolved, without trailing `/`.
    forms: Vec<Vec<u8>>,
}

impl Homes {
    fn new(homes: &[PathBuf]) -> Homes {
        let mut forms: Vec<Vec<u8>> = Vec::new();
        for home in homes.iter().filter(|h| valid_home(h)) {
            let resolved = home.canonicalize().ok();
            for path in std::iter::once(home).chain(resolved.as_ref()) {
                let form = trim_slashes(path.as_os_str().as_bytes()).to_vec();
                if !form.is_empty() && !forms.contains(&form) {
                    forms.push(form);
                }
            }
        }
        Homes { forms }
    }
}

/// A HOME that can be told from every other folder: absolute, not `/`.
fn valid_home(home: &Path) -> bool {
    home.is_absolute() && !trim_slashes(home.as_os_str().as_bytes()).is_empty()
}

fn trim_slashes(bytes: &[u8]) -> &[u8] {
    let end = bytes.iter().rposition(|b| *b != b'/').map_or(0, |i| i + 1);
    &bytes[..end]
}

/// Whether the absolute path `value` is `root` or below it, as written.
fn under(value: &[u8], root: &[u8]) -> bool {
    let value = trim_slashes(value);
    value == root || (value.starts_with(root) && value[root.len()..].starts_with(b"/"))
}

/// Whether a path in the command line is `root` or below it: `root` stands
/// where an argument starts or after `=` or `:`, and ends the argument or
/// is followed by `/` or `:`. A command line joined into one string (a
/// single argument, as a Chromium helper rewrites it) also separates paths
/// by blanks; in a NUL-separated one a blank belongs to the path, so a HOME
/// with a blank in it matches in both forms.
fn cmdline_names(argv: &[Vec<u8>], roots: &[&[u8]]) -> bool {
    let joined = argv.len() == 1;
    let before = |b: u8| matches!(b, b'=' | b':') || (joined && b == b' ');
    let after = |b: u8| matches!(b, b'/' | b':') || (joined && b == b' ');
    argv.iter().any(|arg| {
        roots.iter().any(|root| {
            !root.is_empty()
                && arg.windows(root.len()).enumerate().any(|(at, w)| {
                    w == *root
                        && (at == 0 || before(arg[at - 1]))
                        && arg.get(at + root.len()).is_none_or(|b| after(*b))
                })
        })
    })
}

/// Whether the environment's `HOME` is absolute and under one of `roots`.
fn environ_names(env: &[(Vec<u8>, Vec<u8>)], roots: &[&[u8]]) -> bool {
    env.iter().any(|(k, v)| {
        k == b"HOME" && v.starts_with(b"/") && roots.iter().any(|root| under(v, root))
    })
}

/// What one process is, as far as it can be read.
enum Seen {
    /// Not a Steam helper, gone, another user's, or a container's.
    Skip,
    /// Belongs to a sandbox HOME of the list.
    Of,
    /// Names no sandbox HOME and no container; may be the desktop's.
    /// `certain` is false when the command line or environment could not be
    /// read.
    Unnamed { certain: bool },
    /// Its owner, or what it is, could not be read.
    Blind,
}

/// Reads one process. `names` are the process names that make it a Steam
/// helper.
fn see(ctx: &Ctx, pid: u32, names: &[&[u8]], homes: &Homes) -> Seen {
    match ctx.procs.uid(pid) {
        ProcRead::Gone => return Seen::Skip,
        ProcRead::Found(uid) if uid != ctx.procs.own_uid() => return Seen::Skip,
        ProcRead::Found(_) => {}
        ProcRead::Unknown => return Seen::Blind,
    }
    let name = match ctx.procs.stat(pid) {
        ProcRead::Found(stat) if stat.state == b'Z' => return Seen::Skip,
        ProcRead::Found(stat) => Some(stat.name),
        ProcRead::Gone => return Seen::Skip,
        ProcRead::Unknown => None,
    };
    let named_by_comm = name.as_deref().is_some_and(|n| names.contains(&n));
    let argv = match ctx.procs.cmdline(pid) {
        ProcRead::Found(argv) => Some(argv),
        ProcRead::Gone => return Seen::Skip,
        ProcRead::Unknown => None,
    };
    let named_by_arg0 = argv.as_ref().is_some_and(|argv| {
        argv.first()
            .is_some_and(|a0| names.contains(&a0.rsplit(|b| *b == b'/').next().unwrap_or_default()))
    });
    if !named_by_comm && !named_by_arg0 {
        // Neither source says helper; one that could not be read might.
        return if name.is_none() || argv.is_none() {
            Seen::Blind
        } else {
            Seen::Skip
        };
    }
    let sandboxes: Vec<&[u8]> = homes.forms.iter().map(Vec::as_slice).collect();
    let container = [CONTAINER_HOME.as_bytes()];
    if argv
        .as_deref()
        .is_some_and(|a| cmdline_names(a, &sandboxes))
    {
        return Seen::Of;
    }
    match ctx.procs.environ(pid) {
        ProcRead::Gone => Seen::Skip,
        ProcRead::Found(env) if environ_names(&env, &sandboxes) => Seen::Of,
        ProcRead::Found(env) => {
            if environ_names(&env, &container)
                || argv
                    .as_deref()
                    .is_some_and(|a| cmdline_names(a, &container))
            {
                Seen::Skip
            } else {
                Seen::Unnamed {
                    certain: argv.is_some(),
                }
            }
        }
        ProcRead::Unknown => {
            if argv
                .as_deref()
                .is_some_and(|a| cmdline_names(a, &container))
            {
                Seen::Skip
            } else {
                Seen::Unnamed { certain: false }
            }
        }
    }
}

/// Every process read, or None when `/proc` cannot be listed.
fn scan(ctx: &Ctx, names: &[&[u8]], homes: &Homes) -> Option<Vec<Seen>> {
    let pids = match ctx.procs.pids() {
        Ok(pids) => pids,
        Err(e) => {
            log::warn!("cannot list the processes: {}", e.detail);
            return None;
        }
    };
    Some(
        pids.into_iter()
            .map(|pid| see(ctx, pid, names, homes))
            .collect(),
    )
}

/// Whether the desktop's Steam runs: a `steamwebhelper` of the own user that
/// belongs to none of `sandbox_homes` (every configured sandbox HOME, not
/// only the one in question) and names no container HOME. `Unknown` when no
/// such process was seen and some process could not be read as above, or
/// `/proc` cannot be listed.
pub fn desktop_steam_running(ctx: &Ctx, sandbox_homes: &[PathBuf]) -> Fact {
    desktops(ctx, &[HELPER], sandbox_homes)
}

/// [`desktop_steam_running`] for who writes the desktop's manifests: the
/// client reads them before its first helper is up and writes them after
/// the last one is gone.
pub fn desktop_steam_open(ctx: &Ctx, sandbox_homes: &[PathBuf]) -> Fact {
    desktops(ctx, &[HELPER, CLIENT], sandbox_homes)
}

fn desktops(ctx: &Ctx, names: &[&[u8]], sandbox_homes: &[PathBuf]) -> Fact {
    let Some(seen) = scan(ctx, names, &Homes::new(sandbox_homes)) else {
        return Fact::Unknown;
    };
    let mut undecided = false;
    for s in &seen {
        match s {
            Seen::Unnamed { certain: true } => return Fact::Yes,
            Seen::Unnamed { certain: false } | Seen::Blind => undecided = true,
            Seen::Of | Seen::Skip => {}
        }
    }
    if undecided { Fact::Unknown } else { Fact::No }
}

/// The account the running desktop Steam is logged in as, from its Steam
/// root's `loginusers.vdf`: the `MostRecent` account, else the only one
/// ([`login::strict_active`]). None when desktop Steam is not known to run
/// (`No` or `Unknown`), has no Steam root, the file cannot be read, or no
/// account is the one. None is "not known": a caller takes it as "not the
/// same account", as every unknown case of the reference does.
pub fn desktop_account(ctx: &Ctx, sandbox_homes: &[PathBuf]) -> Option<Account> {
    if desktop_steam_running(ctx, sandbox_homes) != Fact::Yes {
        return None;
    }
    let root = find_steam_root(ctx.paths.home.as_deref()?).ok()??;
    login::desktop_active(&root)
}

/// Whether a Steam (`steamwebhelper` or `steam`) of the own user belongs to
/// the sandbox HOME `home`. A Steam of another sandbox, the desktop's, a
/// container's and another user's are not. `Unknown` as in
/// [`desktop_steam_running`], and for a `home` that is empty, `/` or
/// relative: it cannot be told from other folders.
pub fn sandbox_steam_open(ctx: &Ctx, home: &Path) -> Fact {
    if !valid_home(home) {
        return Fact::Unknown;
    }
    let Some(seen) = scan(ctx, &[HELPER, CLIENT], &Homes::new(&[home.to_path_buf()])) else {
        return Fact::Unknown;
    };
    let mut undecided = false;
    for s in &seen {
        match s {
            Seen::Of => return Fact::Yes,
            Seen::Unnamed { certain: false } | Seen::Blind => undecided = true,
            Seen::Unnamed { certain: true } | Seen::Skip => {}
        }
    }
    if undecided { Fact::Unknown } else { Fact::No }
}

/// Whether any Steam (`steamwebhelper` or `steam`) runs, whatever its HOME
/// and user: what a session container asks about itself. By the process
/// name alone. `Unknown` when one could not be read, or `/proc` cannot be
/// listed.
pub fn any_steam(procs: &dyn Procs) -> Fact {
    let pids = match procs.pids() {
        Ok(pids) => pids,
        Err(e) => {
            log::warn!("cannot list the processes: {}", e.detail);
            return Fact::Unknown;
        }
    };
    let mut undecided = false;
    for pid in pids {
        match procs.stat(pid) {
            ProcRead::Found(stat) if [HELPER, CLIENT].contains(&&*stat.name) => return Fact::Yes,
            ProcRead::Unknown => undecided = true,
            ProcRead::Found(_) | ProcRead::Gone => {}
        }
    }
    if undecided { Fact::Unknown } else { Fact::No }
}
