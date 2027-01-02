//! The uninstall: what this install put on the host, found by its own
//! names and labels, listed for a request ([`inventory`]) and then removed
//! ([`run`]); the service hands it to a transient unit ([`hand_off`]).
//!
//! Nothing is removed while a job or a start under way may use it: the
//! hand-off and the run apply the same guards first (`guard`). The run
//! then stops every session through the session's own stop and refuses
//! when one does not stop; it repeats the session probes and stops the
//! unit under the jobs hold (`locks::while_no_job`), so no job begins
//! between the two.
//! Removed by the user part, in this order, once every session stopped:
//! the unit (it could start a session while the
//! rest goes, and the companion goes with it), the head container (it
//! serves Moonlight and holds the session image), the host files (the
//! identity, the encoder probe and the stream page's certificate in
//! `data_dir/host`, NVIDIA's fetched graphics part, and the head's socket
//! folder), the sandboxes when asked (every one the person
//! confirmed is checked first, a refusal of any removes nothing; then each
//! goes through `sandbox::delete` with its guards), the session images of
//! this instance with the switch of the session LAN, which runs on one of
//! them, the menu and autostart entries of this install and the icon.
//! Nothing is followed through a link. The root part (the udev rule and
//! the modules file, the firewall ports the record names, mDNS when
//! asked) is planned before anything is removed and returned as one line
//! for the caller to run.
//!
//! Kept, always: the data folder (sandbox homes, overlays, vaults, own
//! copies, the record, the staged files) and the config. Both are shared
//! with the version before this one and with every other instance, so a
//! recursive delete there would take another install's data; the
//! inventory lists them as kept and the run leaves them. An entry of
//! another install stays, and the icon with it. The static seat rule of
//! the version before is not this version's and stays. The host-wide parts
//! (rules, firewall, `data_dir/host`) belong to the default instance: an
//! instance lists them as kept for it and its uninstall leaves them.
//!
//! Every part is a row of the contract ([`items`]): its state (removed,
//! kept, not looked at) for the request's options ([`items::gated`]) and,
//! for the last two, the reason as an enum whose sentence is a catalog key
//! ([`why_text`]). The run removes exactly the rows the inventory of its
//! request answers as removed. A detail is data only: a front end that
//! showed a sentence there under "removes" would present a kept part as
//! removed.

mod guard;
mod handoff;
mod images;
mod items;
mod root;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use podstage_proto::api::{
    UninstallInventory, UninstallItem, UninstallKey, UninstallRequest, UninstallState, UninstallWhy,
};
use podstage_proto::{Code, Sid};

use self::guard::Live;
pub use self::handoff::{check_root, hand_off, root_run, staged};
use self::images::Images;
pub use self::items::why_text;
use self::items::{
    CONFIG, DATA, DESKTOP, HEAD, HOST, IMAGES, SANDBOXES, UNIT, kept_as, naming, shown,
};
use self::root::RootPart;
use super::{desktop, shell, unit};
use crate::config;
use crate::doctor::Host;
use crate::error::{Error, Result};
use crate::fsx::Folder;
use crate::locks;
use crate::ops;
use crate::podman::calls;
use crate::podman::nvidia;
use crate::run::{Ctx, Progress};
use crate::sandbox;

/// The rows of one request, and what the root part and the run need.
#[derive(Debug, Clone)]
pub struct Inventory {
    items: Vec<UninstallItem>,
    root: RootPart,
    images: Images,
    /// The entry files and the icon the desktop row removes.
    desktop: Vec<PathBuf>,
    /// The folders the removed host row names.
    host: Vec<PathBuf>,
}

/// The host-wide part of an uninstall as the host holds it now.
#[derive(Debug, Clone)]
pub struct Root(RootPart);

impl Root {
    /// Asks the firewall and looks at the rule files; changes nothing.
    pub fn find(ctx: &Ctx, host: &Host) -> Root {
        Root(RootPart::find(ctx, host))
    }

    /// The root steps of `req`, read from its rows; no `sudo` in them.
    pub fn steps(&self, req: &UninstallRequest) -> Vec<Vec<String>> {
        self.0.steps(&items::gated(self.0.items(), req))
    }
}

/// What [`run`] did, as rows of the inventory of its request: the root
/// part as commands and as one line (None when there is none), `removed`
/// the rows that went (the root part's rows go with that line, which the
/// caller runs after), `left` every present row that stays, kept with its
/// reason (an option off, another install's piece, a failed removal) or
/// not looked at. An absent part is in neither. `gone`: confirmed sandboxes
/// that are none any more.
#[derive(Debug, Clone, PartialEq)]
pub struct Removed {
    pub root: Vec<String>,
    pub root_shell: Option<String>,
    pub removed: Vec<UninstallItem>,
    pub left: Vec<UninstallItem>,
    pub gone: Vec<String>,
}

/// The refusal of a held files lock with what holds it and what to do: on
/// the service's path the root part has run by now, and this line is all
/// the journal says. Another error passes as it is.
fn lock_held(mut e: Error) -> Error {
    if e.code == Code::Busy {
        "another podstage copy is writing the unit or the menu entries (a start, setup \
         or a settings change); nothing of the user part was removed, run the uninstall \
         again once it ended"
            .clone_into(&mut e.detail);
    }
    e
}

/// The data folder and the config, kept when they exist: both are shared
/// with the version before this one and with every other instance.
fn kept_folders(ctx: &Ctx) -> [UninstallItem; 2] {
    let (data, config_dir) = (&ctx.paths.data_dir, &ctx.paths.config_dir);
    let shared = UninstallWhy::SharedFolder;
    [
        DATA.kept(data.exists(), shared, shown(data)),
        CONFIG.kept(config_dir.exists(), shared, shown(config_dir)),
    ]
}

/// The host files: `data_dir/host` (identity, encoder probe, the stream
/// page's certificate) and NVIDIA's fetched graphics part, shared by every
/// instance and removed by the default one's uninstall, and this
/// instance's head socket folder. The removed row, and the folders it
/// names that are there; the graphics part with its size.
fn host_items(ctx: &Ctx) -> (Vec<UninstallItem>, Vec<PathBuf>) {
    let there = |p: &Path| fs::symlink_metadata(p).is_ok();
    let host = ctx.paths.host_dir();
    let graphics = nvidia::folder(&ctx.paths);
    let socket = ctx.paths.head_socket().parent().map(Path::to_path_buf);
    let mut rows = Vec::new();
    let mut going: Vec<PathBuf> = socket.into_iter().filter(|p| there(p)).collect();
    if ctx.paths.instance.is_empty() {
        if there(&host) {
            going.insert(0, host);
        }
        if there(&graphics) {
            going.push(graphics.clone());
        }
    } else {
        let why = UninstallWhy::DefaultInstance;
        rows.push(HOST.kept(there(&host), why, shown(&host)));
        if there(&graphics) {
            rows.push(HOST.kept(true, why, sized(&graphics)));
        }
    }
    let names: Vec<String> = going
        .iter()
        .map(|p| if *p == graphics { sized(p) } else { shown(p) })
        .collect();
    rows.insert(0, HOST.removed(!going.is_empty(), names.join(", ")));
    (rows, going)
}

/// `path` with the size of what it holds.
fn sized(path: &Path) -> String {
    let size = crate::doctor::size_text(nvidia::size(path));
    format!("{} ({size})", shown(path))
}

/// The sandboxes the config lists; unread when it cannot be read: they
/// may be there, and the guards refuse on that config.
fn sandboxes_item(ctx: &Ctx) -> UninstallItem {
    match config::load(ctx) {
        Ok(cfg) => {
            let sids: Vec<&str> = cfg.sandboxes.iter().map(|s| s.name.as_str()).collect();
            naming(&SANDBOXES.removed(!sids.is_empty(), String::new()), &sids)
        }
        Err(e) => {
            log::warn!("the sandboxes are not looked at: {e}");
            let file = shown(&ctx.paths.config_file());
            SANDBOXES.unread(UninstallWhy::FileUnreadable, file)
        }
    }
}

/// Looks at what this install put on the host and answers each part for
/// `req`. Asks the firewall and podman; changes nothing. `Code::NoAnswer`
/// when podman is missing or does not answer for the images (an image
/// that cannot be seen is no image gone), `Code::Internal` when it fails.
pub fn inventory(ctx: &Ctx, host: &Host, req: &UninstallRequest) -> Result<Inventory> {
    let root = RootPart::find(ctx, host);
    let images = images::images(ctx)?;
    let head = calls::head(ctx)?;
    let unit_path = unit::path(&ctx.paths)?;
    let sweep = desktop::sweep(&ctx.paths);
    let (host_rows, host_files) = host_items(ctx);
    let mut items = root.items();
    items.push(IMAGES.removed(!images.is_empty(), images.detail()));
    items.push(UNIT.removed(unit_path.exists(), shown(&unit_path)));
    items.push(HEAD.removed(head.is_some(), ctx.paths.head_container()));
    items.extend(host_rows);
    let entries: Vec<String> = sweep.remove.iter().map(|p| shown(p)).collect();
    items.push(DESKTOP.removed(!entries.is_empty(), entries.join(", ")));
    items.extend(
        sweep
            .kept
            .iter()
            .map(|(path, why)| DESKTOP.kept(true, *why, shown(path))),
    );
    items.push(sandboxes_item(ctx));
    items.extend(kept_folders(ctx));
    Ok(Inventory {
        items: items::gated(items, req),
        root,
        images,
        desktop: sweep.remove,
        host: host_files,
    })
}

impl Inventory {
    pub fn to_api(&self) -> UninstallInventory {
        UninstallInventory {
            items: self.items.clone(),
        }
    }

    /// The root steps of the rows; see [`Root::steps`].
    pub fn root_steps(&self) -> Vec<Vec<String>> {
        self.root.steps(&self.items)
    }

    /// The confirmed ids the sandboxes row names as absent.
    fn gone(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|r| r.key == UninstallKey::Sandboxes && !r.present)
            .flat_map(|r| r.sandboxes.iter().cloned())
            .collect()
    }
}

/// Holds the lock of the unit and the entries (`setup::files_lock`) from
/// the first look to the end: a start's takeover or a settings patch would
/// else write them back, silently. A holder is waited for 30 s, then the
/// run refuses with `Code::Busy` and nothing was removed by it.
///
/// Applies the hand-off's guards again (`guard::sessions`, and with
/// `sandboxes` `guard::sandboxes` of the confirmed ones), stops every
/// session (`guard::stop_sessions`), then removes exactly the rows of
/// `req`'s inventory in state removed; a refusal removes nothing.
///
/// The inventory (firewall, `podman images`) is read first, and the
/// confirmed sandboxes are checked with their sessions let pass. Then
/// every session stops through the session's own stop, with its final
/// save reconcile; one that does not stop, or whose reconcile failed,
/// refuses, naming its sandbox. The sandboxes are checked again, now
/// stopped. Then the jobs hold is taken (held: `Code::Busy`), the session
/// probes (`guard::idle`) repeat under it (a session started since
/// refuses), and it is kept until the unit is stopped. Each sandbox goes
/// through `sandbox::delete` with its data. A removal that fails leaves
/// its piece in `left`, kept for `failed` with the reason logged, and
/// nothing else removes it. While the unit stays (its stop failed) the
/// head and the host files stay too, and the host files stay while the
/// head does: the service would start the head again, with an identity
/// made anew.
pub fn run(
    ctx: &Ctx,
    host: &Host,
    req: &UninstallRequest,
    progress: &dyn Progress,
) -> Result<Removed> {
    let confirmed = guard::confirmed(req)?;
    let _files = super::files_lock(ctx).map_err(lock_held)?;
    guard::sessions(ctx, req, root::removes_rules(ctx, host), Live::Stops)?;
    let inventory = inventory(ctx, host, req)?;
    if let Some(ids) = confirmed {
        guard::sandboxes(ctx, ids, Live::Stops)?;
    }
    // A local caller's root part may have run before: of this run's part
    // nothing went.
    guard::stop_sessions(ctx, "nothing of the user part was removed")?;
    let sandboxes = match confirmed {
        Some(ids) => guard::sandboxes(ctx, ids, Live::Refuses)?,
        None => Vec::new(),
    };
    let steps = inventory.root_steps();
    let (mut going, left): (Vec<UninstallItem>, Vec<UninstallItem>) = inventory
        .items
        .iter()
        .filter(|r| r.present)
        .cloned()
        .partition(|r| r.state == UninstallState::Removed);
    going.sort_by_key(|r| order(r.key));
    let unit_goes = going.iter().any(|r| r.key == UninstallKey::Unit);
    let stop = || match unit_goes {
        true => unit::remove(ctx).map(drop),
        false => Ok(()),
    };
    let stopped =
        locks::while_no_job(ctx, || guard::idle(ctx), stop)?.ok_or_else(guard::job_runs)?;
    let mut done = Removed {
        root: shell::sudo(&steps),
        root_shell: (!steps.is_empty()).then(|| shell::chain(&steps)),
        removed: Vec::new(),
        left,
        gone: inventory.gone(),
    };
    // Why the head and the host files stay, once a step before them failed.
    let mut held: Option<&str> = stopped.is_err().then_some("the unit stays");
    for row in going {
        match row.key {
            // The root line removes them, run by the caller after this.
            UninstallKey::Udev | UninstallKey::Ports | UninstallKey::Mdns => done.removed.push(row),
            UninstallKey::Unit => match &stopped {
                Ok(()) => done.removed.push(row),
                Err(e) => {
                    log::warn!("the unit stays: {e}");
                    let detail = row.detail.clone();
                    done.left.push(kept_as(&row, UninstallWhy::Failed, detail));
                }
            },
            UninstallKey::Head | UninstallKey::Host if held.is_some() => {
                log::warn!("the {} stays: {}", row.label, held.unwrap_or_default());
                let detail = row.detail.clone();
                done.left.push(kept_as(&row, UninstallWhy::Failed, detail));
            }
            UninstallKey::Head => {
                if !remove_head(ctx, &row, &mut done) {
                    held = Some("the head container stays");
                }
            }
            UninstallKey::Host => remove_host(&inventory.host, &row, &mut done),
            UninstallKey::Sandboxes => remove_sandboxes(ctx, &sandboxes, &row, progress, &mut done),
            UninstallKey::Images => {
                // Every session has stopped; the switch of their LAN would
                // hold the image a few seconds longer. An image it still
                // holds is kept for `failed`.
                if let Err(e) = calls::remove_lan(ctx) {
                    log::warn!("the switch of the session LAN stays: {e}");
                }
                images::remove_images(ctx, &inventory.images, &row, &mut done);
            }
            UninstallKey::Desktop => remove_desktop(ctx, &inventory.desktop, &row, &mut done),
            // Kept always (`kept_folders`): a removed row of them would be
            // the inventory's defect, and the run still removes nothing.
            UninstallKey::Data | UninstallKey::Config | UninstallKey::Other(_) => {
                log::warn!("the {} is never removed", row.label);
                let detail = row.detail.clone();
                done.left.push(kept_as(&row, UninstallWhy::Failed, detail));
            }
        }
    }
    Ok(done)
}

/// The order of removal: the unit first (it could start a session while
/// the rest goes, and it would start the head again), then the head (its
/// container holds the session image, whose removal fails while it is
/// there), the host files the head used, the sandboxes, the images, the
/// entries; the root part runs after the user part.
fn order(key: UninstallKey) -> u8 {
    match key {
        UninstallKey::Unit => 0,
        UninstallKey::Head => 1,
        UninstallKey::Host => 2,
        UninstallKey::Sandboxes => 3,
        UninstallKey::Images => 4,
        UninstallKey::Desktop => 5,
        UninstallKey::Udev | UninstallKey::Ports | UninstallKey::Mdns => 6,
        UninstallKey::Data | UninstallKey::Config | UninstallKey::Other(_) => 7,
    }
}

/// Stops this instance's head (`ops::host::stop_head`) and removes what
/// is left of its container: `row` when it went, kept for `failed` when
/// podman did not stop or remove it. Whether it went.
fn remove_head(ctx: &Ctx, row: &UninstallItem, done: &mut Removed) -> bool {
    let gone = ops::host::stop_head(ctx).and_then(|_| match calls::head(ctx)? {
        None => Ok(()),
        Some(left) if left.live() => Err(Error::new(
            Code::Internal,
            format!("the head {} runs after its stop", left.id),
        )),
        Some(left) => calls::remove(ctx, &left.id).map(drop),
    });
    match gone {
        Ok(()) => {
            done.removed.push(row.clone());
            true
        }
        Err(e) => {
            log::warn!("the head container stays: {e}");
            done.left
                .push(kept_as(row, UninstallWhy::Failed, row.detail.clone()));
            false
        }
    }
}

/// Removes the host folders the inventory planned, links inside removed
/// as links: `row` with those that went, one that could not be removed
/// kept for `failed`. One gone by now counts as gone.
fn remove_host(folders: &[PathBuf], row: &UninstallItem, done: &mut Removed) {
    let mut went = Vec::new();
    for path in folders {
        match remove_tree(path) {
            Ok(()) => went.push(shown(path)),
            Err(e) => {
                log::warn!("{} stays: {e}", path.display());
                done.left
                    .push(kept_as(row, UninstallWhy::Failed, shown(path)));
            }
        }
    }
    if !went.is_empty() {
        done.removed.push(UninstallItem {
            detail: went.join(", "),
            ..row.clone()
        });
    }
}

/// `path` and everything below it, opened from its parent; nothing there
/// is no error.
fn remove_tree(path: &Path) -> io::Result<()> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no parent folder",
        ));
    };
    let removed = Folder::open_beneath(parent, &[], false).and_then(|f| f.remove_all(name));
    match removed {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Removes each checked sandbox with its data: `row` with the ones that
/// went, a failed one kept for `failed`. One gone by now is in neither.
fn remove_sandboxes(
    ctx: &Ctx,
    sids: &[Sid],
    row: &UninstallItem,
    progress: &dyn Progress,
    done: &mut Removed,
) {
    let mut went = Vec::new();
    for sid in sids {
        match sandbox::delete(ctx, sid, true, progress) {
            Ok(_) => went.push(sid.as_str()),
            Err(e) if e.code == Code::NotFound => {}
            Err(e) => {
                log::warn!("sandbox {sid} stays: {e}");
                let kept = kept_as(row, UninstallWhy::Failed, String::new());
                done.left.push(naming(&kept, &[sid.as_str()]));
            }
        }
    }
    if !went.is_empty() {
        done.removed.push(naming(row, &went));
    }
}

/// Removes the entry files and the icon the inventory planned: `row` with
/// the files that went, one that could not be removed kept for `failed`.
fn remove_desktop(ctx: &Ctx, files: &[PathBuf], row: &UninstallItem, done: &mut Removed) {
    let (went, failed) = desktop::remove_files(ctx, files);
    for (path, e) in failed {
        log::warn!("the desktop file stays: {e}");
        done.left
            .push(kept_as(row, UninstallWhy::Failed, shown(&path)));
    }
    if !went.is_empty() {
        let went: Vec<String> = went.iter().map(|p| shown(p)).collect();
        done.removed.push(UninstallItem {
            detail: went.join(", "),
            ..row.clone()
        });
    }
}

#[cfg(test)]
mod tests {
    use podstage_proto::Code;
    use podstage_testkit::covers;

    use super::{Error, lock_held};

    #[test]
    fn test_a_held_files_lock_says_nothing_was_removed_and_to_run_again() {
        covers!("F-SET-07");
        let held = Error::new(Code::Busy, "a file is locked").with("path", "/data/lock");
        let e = lock_held(held);
        assert_eq!(e.code, Code::Busy);
        assert_eq!(
            e.detail,
            "another podstage copy is writing the unit or the menu entries (a start, setup \
             or a settings change); nothing of the user part was removed, run the uninstall \
             again once it ended"
        );
        assert_eq!(e.extra["path"], "/data/lock");
    }
}
