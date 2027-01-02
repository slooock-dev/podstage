//! The doctor: whether this machine can run sessions, and for what it
//! finds, which fix. Every check only looks: it writes no file, creates no
//! folder, starts and stops nothing and changes no firewall. What a fix
//! does is not decided here; a check names it by id (`Check::fix`) and the
//! setup module runs it.
//!
//! A check is a function over [`Env`] that answers a [`Finding`]. Every
//! program it asks goes through `ctx.run`, with a timeout of at most
//! [`CALL_TIMEOUT_MAX`], and a check asks at most [`CHECK_CALLS_MAX`]
//! programs, so one check waits at most [`CHECK_BOUND`]; a silent program
//! ends in the answer "could not look", and a report of all checks waits
//! at most that bound per check.
//!
//! "Could not look" is never "fine". The contract has four words
//! (`ok`, `warn`, `fail`, `info`); a fact that could not be read is `warn`
//! whose detail starts with [`COULD_NOT_LOOK`], `info` for the optional
//! ones (ntsync, linger). A fix is never offered for what could not be
//! seen. Details are English technical text, never translated, and carry
//! neither the user's name nor a path below the home folder (shown as `~`)
//! nor a path inside a sandbox HOME.

use std::any::Any;
use std::cell::OnceCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::Code;
use podstage_proto::api::{CheckGroup, CheckStatus, DoctorCheck, DoctorReport};
use rustix::fs::{Access, access};

use crate::config::{self, Config};
use crate::error::{Error, Result};
use crate::run::{Cmd, Ctx, Outcome, Progress};

pub mod firewall;
mod fixes;
mod games;
mod head;
mod host;
mod image;
mod input;
mod library;
mod nvidia;
mod old;
mod table;

pub use fixes::{
    AVAHI_ENABLE, DESKTOP_REFRESH, FIREWALL_OPEN, Fix, IMAGE_BUILD, IMAGE_PRUNE, LINGER_ENABLE,
    NTSYNC_LOAD, NVIDIA_FETCH, OLD_IMAGES_REMOVE, OLD_UNIT_DISABLE, UDEV_INSTALL, UNIT_INSTALL,
};
pub use host::has_desktop;
pub(crate) use image::size_text;
pub(crate) use old::{OLD_UNIT, older_images};
pub use table::CHECKS;
mod web;

/// What a program the doctor asks itself may take.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// The longest wait for one program, a podman helper's included.
pub const CALL_TIMEOUT_MAX: Duration = Duration::from_secs(15);

/// The most programs one check asks.
pub const CHECK_CALLS_MAX: usize = 4;

/// The most one check waits: [`CHECK_CALLS_MAX`] calls of
/// [`CALL_TIMEOUT_MAX`].
pub const CHECK_BOUND: Duration = Duration::from_secs(60);

/// What stands for the login name in a path of a detail.
pub const LOGIN_MARK: &str = "<user>";

/// The longest program output shown in a detail.
pub const SAID_MAX: usize = 120;

/// The start of the detail of a fact that could not be read.
pub const COULD_NOT_LOOK: &str = "could not look: ";

/// What a check found. `fix`: the check's fix applies to this finding;
/// true by default for `warn` and `fail`, never for what could not be
/// looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub status: CheckStatus,
    pub detail: String,
    pub fix: bool,
}

impl Finding {
    pub fn ok(detail: impl Into<String>) -> Finding {
        Finding::of(CheckStatus::Ok, detail, false)
    }

    pub fn info(detail: impl Into<String>) -> Finding {
        Finding::of(CheckStatus::Info, detail, false)
    }

    pub fn warn(detail: impl Into<String>) -> Finding {
        Finding::of(CheckStatus::Warn, detail, true)
    }

    pub fn fail(detail: impl Into<String>) -> Finding {
        Finding::of(CheckStatus::Fail, detail, true)
    }

    /// A fact that could not be read: `warn`, no fix.
    pub fn unknown(what: impl AsRef<str>) -> Finding {
        Finding::of(
            CheckStatus::Warn,
            format!("{COULD_NOT_LOOK}{}", what.as_ref()),
            false,
        )
    }

    /// [`Finding::unknown`] of a fact nothing depends on: `info`.
    pub fn unknown_optional(what: impl AsRef<str>) -> Finding {
        Finding::of(
            CheckStatus::Info,
            format!("{COULD_NOT_LOOK}{}", what.as_ref()),
            false,
        )
    }

    /// The check's fix applies although the finding is not a failure.
    pub fn with_fix(mut self) -> Finding {
        self.fix = true;
        self
    }

    /// The check's fix does not apply to this finding.
    pub fn without_fix(mut self) -> Finding {
        self.fix = false;
        self
    }

    fn of(status: CheckStatus, detail: impl Into<String>, fix: bool) -> Finding {
        Finding {
            status,
            detail: detail.into(),
            fix,
        }
    }
}

/// One check of the table.
#[derive(Clone, Copy)]
pub struct Check {
    /// A lowercase kebab word, unique; what a fix request names.
    pub id: &'static str,
    /// What the row is called: a catalog key (`tr_key!`), shown translated.
    /// Progress lines carry the same key.
    pub name: &'static str,
    pub group: CheckGroup,
    pub run: fn(&Env) -> Finding,
    pub fix: Option<Fix>,
    /// The hosts it is for; a run on another one has no row and no
    /// progress line of it. None: every host.
    pub only: Option<fn(&Env) -> bool>,
}

/// One check's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub group: CheckGroup,
    pub name: String,
    pub status: CheckStatus,
    pub detail: String,
    pub fix: Option<Fix>,
}

/// Every row of one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub rows: Vec<Row>,
    /// Unix seconds when the run ended.
    pub finished: u64,
}

impl Report {
    /// Rows that failed.
    pub fn blockers(&self) -> usize {
        self.count(CheckStatus::Fail)
    }

    pub fn warnings(&self) -> usize {
        self.count(CheckStatus::Warn)
    }

    /// The exit status of `podstage doctor`: 1 for any failed row, else 0.
    pub fn exit_code(&self) -> i32 {
        i32::from(self.blockers() > 0)
    }

    /// The contract's report. Row and check hold the same fields:
    /// `fix` is the fix id, `fix_root` and `fix_all` its flags, all false
    /// without a fix; `fix_by_hand` is the check's, see [`fix_by_hand`].
    pub fn to_api(&self) -> DoctorReport {
        DoctorReport {
            checks: self.rows.iter().map(DoctorCheck::from).collect(),
            finished: self.finished,
        }
    }

    fn count(&self, status: CheckStatus) -> usize {
        self.rows.iter().filter(|r| r.status == status).count()
    }
}

impl From<&Row> for DoctorCheck {
    fn from(row: &Row) -> DoctorCheck {
        DoctorCheck {
            id: row.id.clone(),
            group: row.group,
            name: row.name.clone(),
            status: row.status,
            detail: row.detail.clone(),
            fix: row.fix.map(|f| f.id.to_owned()),
            fix_root: row.fix.is_some_and(|f| f.root),
            fix_all: row.fix.is_some_and(|f| f.all),
            fix_by_hand: fix_by_hand(&row.id),
        }
    }
}

/// Whether the fix of the check `id` may be marked done by hand
/// (`setup.applied` with the check id): the `by_hand` flag of the fix the
/// check table names for it. A property of the check, also while its row
/// offers no fix; false for an id no check has. The one source for the
/// row's flag and for what `setup::fix::applied` accepts.
pub fn fix_by_hand(id: &str) -> bool {
    CHECKS
        .iter()
        .find(|c| c.id == id)
        .and_then(|c| c.fix)
        .is_some_and(|f| f.by_hand)
}

/// Where the system's files are: `/` on a real machine, a temp tree in a
/// test. Everything outside podstage's own folders (`/etc`, `/dev`,
/// `/sys`) is looked up through it.
#[derive(Debug, Clone)]
pub struct Host {
    root: PathBuf,
}

impl Host {
    pub fn system() -> Host {
        Host { root: "/".into() }
    }

    pub fn under(root: &Path) -> Host {
        Host { root: root.into() }
    }

    /// The folder the system's files lie below.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `abs` (an absolute path such as `/etc/ufw/ufw.conf`) below the root.
    pub fn path(&self, abs: &str) -> PathBuf {
        self.root.join(abs.trim_start_matches('/'))
    }
}

/// What a check works on: the context, the system's files, and the config
/// as read once for the run.
pub struct Env<'a> {
    pub ctx: &'a Ctx,
    pub host: &'a Host,
    config: std::result::Result<Config, Code>,
    login: OnceCell<Option<String>>,
    device_gid: OnceCell<Result<Option<u32>>>,
}

/// LAN access as the config decides it.
pub(crate) enum Lan {
    /// No TCP listener: the text says why.
    Off(&'static str),
    /// The listener is on this port.
    On(u16),
}

impl<'a> Env<'a> {
    pub fn new(ctx: &'a Ctx, host: &'a Host) -> Env<'a> {
        let config = config::load(ctx).map_err(|e| {
            log::warn!("doctor: the config cannot be read: {e:?}");
            e.code
        });
        Env {
            ctx,
            host,
            config,
            login: OnceCell::new(),
            device_gid: OnceCell::new(),
        }
    }

    /// The config, or the finding of a check that cannot go on without it.
    pub(crate) fn config(&self) -> std::result::Result<&Config, Finding> {
        self.config.as_ref().map_err(|code| {
            Finding::unknown(format!("the config is not usable ({})", code.as_str()))
        })
    }

    pub(crate) fn lan(&self) -> std::result::Result<Lan, Finding> {
        let web = &self.config()?.web;
        Ok(match web.lan {
            None => Lan::Off("LAN access is not decided"),
            Some(false) => Lan::Off("LAN access is off"),
            Some(true) => Lan::On(web.port),
        })
    }

    /// Runs `program args` with [`CALL_TIMEOUT`].
    pub(crate) fn ask(&self, program: &str, args: &[&str]) -> Outcome {
        self.ctx
            .run
            .run(&Cmd::new(program).args(args).timeout(CALL_TIMEOUT))
    }

    /// The code of the config's failure, None when it is usable.
    pub(crate) fn config_code(&self) -> Option<Code> {
        self.config.as_ref().err().copied()
    }

    /// The login name, from `id -un`, asked once per run; None when it
    /// cannot be told. It is never shown: [`Env::show`] hides it.
    pub(crate) fn login(&self) -> Option<&str> {
        self.login
            .get_or_init(|| match self.ask("id", &["-un"]) {
                Outcome::Ran { status: 0, out, .. } => {
                    Some(out.trim().to_owned()).filter(|n| !n.is_empty())
                }
                _ => None,
            })
            .as_deref()
    }

    /// The host's number of the group a session opens its input devices
    /// with (`podman::group`), asked of podman once per run. `Ok(None)`:
    /// podman maps none for this user.
    pub(crate) fn device_gid(&self) -> &Result<Option<u32>> {
        self.device_gid
            .get_or_init(|| crate::podman::group::asked(self.ctx))
    }

    /// What a program said, for a detail: its first line only, at most
    /// [`SAID_MAX`] characters, the home folder in either spelling as `~`
    /// and the login as [`LOGIN_MARK`]. When the login is unknown and the
    /// line could carry it, the line is not shown.
    pub(crate) fn said(&self, text: &str) -> String {
        let mut line: String = text.lines().next().unwrap_or("").trim().to_owned();
        let home = self.ctx.paths.home.as_deref();
        let resolved = home.and_then(|h| std::fs::canonicalize(h).ok());
        for base in home.into_iter().chain(resolved.as_deref()) {
            let base = base.to_string_lossy();
            if !base.is_empty() && base != "/" {
                line = line.replace(base.as_ref(), "~");
            }
        }
        match self.login() {
            Some(login) => line = line.replace(login, LOGIN_MARK),
            None => return "no further text".to_owned(),
        }
        line.chars().take(SAID_MAX).collect()
    }

    /// `path` for a detail. The home folder is `~` in the spelling it is
    /// written and the one it resolves to; in a path outside it, a folder
    /// named like the login is [`LOGIN_MARK`], and when the login cannot
    /// be told only the last component is shown. A path below a sandbox's
    /// HOME is never passed here.
    pub(crate) fn show(&self, path: &Path) -> String {
        let home = self.ctx.paths.home.as_deref();
        let resolved = home.and_then(|h| std::fs::canonicalize(h).ok());
        for base in home.into_iter().chain(resolved.as_deref()) {
            if let Ok(rest) = path.strip_prefix(base) {
                return if rest.as_os_str().is_empty() {
                    "~".to_owned()
                } else {
                    format!("~/{}", rest.display())
                };
            }
        }
        let Some(login) = self.login() else {
            // The last component of the home may be the login.
            let last = path.file_name();
            let home_last = home.and_then(Path::file_name);
            return match last {
                Some(n) if Some(n) != home_last => n.to_string_lossy().into_owned(),
                _ => "...".to_owned(),
            };
        };
        let shown: Vec<String> = path
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .map(|c| if c == login { LOGIN_MARK.to_owned() } else { c })
            .collect();
        shown.join("/").replacen("//", "/", 1)
    }

    /// The name of this user's own user unit.
    pub(crate) fn unit_name(&self) -> String {
        self.ctx.paths.unit_name()
    }
}

/// Whether the real user may do `what` with `path`.
pub(crate) fn may(path: &Path, what: Access) -> bool {
    access(path, what).is_ok()
}

/// The finding for a podman helper that failed. Silence, a missing podman
/// and any other failure say what they are; none is "no image" or "no
/// sessions".
pub(crate) fn podman_trouble(e: &Error) -> Finding {
    match e.code {
        Code::NoAnswer => Finding::unknown("podman gave no answer"),
        Code::NotFound => Finding::unknown("podman is not installed"),
        _ => Finding::unknown("podman did not answer as expected"),
    }
}

/// Every check on this machine.
pub fn run_all(ctx: &Ctx, progress: &dyn Progress) -> Report {
    run_all_on(ctx, &Host::system(), progress)
}

/// [`run_all`] over `host`'s files.
pub fn run_all_on(ctx: &Ctx, host: &Host, progress: &dyn Progress) -> Report {
    run_checks_on(ctx, host, CHECKS, progress)
}

/// One check of this machine. `Code::NotFound` for an id no check has.
pub fn run(ctx: &Ctx, id: &str) -> Result<Row> {
    run_on(ctx, &Host::system(), id)
}

/// [`run`] over `host`'s files.
pub fn run_on(ctx: &Ctx, host: &Host, id: &str) -> Result<Row> {
    let check = CHECKS
        .iter()
        .find(|c| c.id == id)
        .ok_or_else(|| Error::new(Code::NotFound, "no such check"))?;
    Ok(row_of(check, &Env::new(ctx, host)))
}

/// `checks` in order but for those of another kind of host
/// ([`Check::only`]), one progress line (the check's name) before each. A
/// check that panics is a failed row "check crashed" and the run goes on;
/// the panic text goes to the log only.
pub fn run_checks_on(ctx: &Ctx, host: &Host, checks: &[Check], progress: &dyn Progress) -> Report {
    let env = Env::new(ctx, host);
    let mut rows = Vec::with_capacity(checks.len());
    for check in checks {
        if check.only.is_some_and(|only| !only(&env)) {
            continue;
        }
        progress.step(check.name);
        rows.push(row_of(check, &env));
    }
    let finished = ctx.unix_secs();
    Report { rows, finished }
}

fn row_of(check: &Check, env: &Env) -> Row {
    let found = catch_unwind(AssertUnwindSafe(|| (check.run)(env))).unwrap_or_else(|payload| {
        log::error!("check {} crashed: {}", check.id, panic_text(&*payload));
        Finding::fail("check crashed").without_fix()
    });
    // A fix is offered for what is not fine, never for what is.
    let fix = check
        .fix
        .filter(|_| found.fix && found.status != CheckStatus::Ok);
    Row {
        id: check.id.to_owned(),
        group: check.group,
        name: check.name.to_owned(),
        status: found.status,
        detail: found.detail,
        fix,
    }
}

fn panic_text(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no text".to_owned())
}
