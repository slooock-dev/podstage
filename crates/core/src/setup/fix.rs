//! The fixes the doctor names: one at a time ([`plan`], [`run`]), every
//! one of a doctor run ([`all`]), the plan of `podstage setup`
//! ([`setup_plan`]) and the report of a root line's output ([`applied`]).
//!
//! What a fix does comes from a doctor run made here and from the state of
//! the machine, never from the caller's text: a check id picks the row, the
//! row picks the fix. A user part runs here; a root part comes back as one
//! line (`shell`) that is kept as pending until its output is reported, or
//! as a [`Staged`] line for `elevate::run` ([`staged`]). A device never
//! runs the fixes that rewrite the service's own unit or the host's menu
//! and autostart entries.

use std::collections::BTreeMap;
use std::path::PathBuf;

use podstage_proto::Code;
use podstage_proto::api::{
    Applied, AppliedRequest, CheckStatus, FixAll, FixPlan, FixResult, RootItem, SetupPlan,
};

use super::elevate::Staged;
use super::pending::{self, Item, Opened};
use super::{invalid, record, shell, steps};
use crate::doctor::firewall;
use crate::doctor::{self, CHECKS, Fix, Host, Report, Row, UDEV_INSTALL};
use crate::error::{Error, Result};
use crate::run::{Caller, Ctx, Progress, Silent};

/// The reason in `FixAll.skipped` of a fix a device may not run.
pub const SKIP_OWN_UNIT: &str = "own_unit";
/// The reason in `FixAll.skipped` of a fix that runs on its own only.
pub const SKIP_SINGLE: &str = "single";

/// One root item: the checks it fixes and its steps.
struct Root {
    checks: Vec<String>,
    steps: Vec<Vec<String>>,
    opened: Option<Opened>,
    staged: Vec<(String, PathBuf)>,
}

/// The fix of the check `id` as the table names it. `Code::Invalid` for an
/// id no check has.
fn table_fix(id: &str) -> Result<Option<Fix>> {
    CHECKS
        .iter()
        .find(|c| c.id == id)
        .map(|c| c.fix)
        .ok_or_else(|| invalid("check", format!("{id} is no check")))
}

/// The row of `id` now, and its fix. `Code::NothingToFix` when the check
/// is fine or offers no fix for what it found.
fn current(ctx: &Ctx, host: &Host, id: &str) -> Result<(Row, Fix)> {
    table_fix(id)?;
    let row = doctor::run_on(ctx, host, id)?;
    match row.fix {
        Some(fix) => Ok((row, fix)),
        None => Err(Error::new(
            Code::NothingToFix,
            format!("{id}: nothing to fix ({})", row.detail),
        )),
    }
}

fn refuse_device(caller: &Caller, fix: Fix) -> Result<()> {
    if matches!(caller, Caller::Device(_)) && steps::own_unit(fix) {
        return Err(Error::new(
            Code::OwnUnit,
            "a device does not rewrite the service's unit or the host's entries",
        ));
    }
    Ok(())
}

/// The refusals [`run`] makes before anything changes, for a caller that
/// runs the fix later: `Code::OwnUnit`, `Code::Invalid`, `Code::NothingToFix`.
pub fn check(ctx: &Ctx, host: &Host, caller: &Caller, check: &str) -> Result<()> {
    if let Some(fix) = table_fix(check)? {
        refuse_device(caller, fix)?;
    }
    current(ctx, host, check).map(|_| ())
}

/// The commands of the fix of `check`; runs nothing but listings. A root
/// fix comes with its line, which is kept as pending.
pub fn plan(ctx: &Ctx, host: &Host, check: &str) -> Result<FixPlan> {
    let (row, fix) = current(ctx, host, check)?;
    if fix.root {
        let root = root_item(ctx, host, vec![row.id.clone()], fix)?;
        let commands = shell::sudo(&root.steps);
        let root_shell = register(ctx, host, &[root])?.map(Staged::into_line);
        Ok(FixPlan {
            check: row.id,
            commands,
            root: true,
            root_shell,
        })
    } else {
        Ok(FixPlan {
            check: row.id,
            commands: steps::user_commands(ctx, fix),
            root: false,
            root_shell: None,
        })
    }
}

/// Runs the user part of the fix of `check`, or returns its root line.
/// `Code::OwnUnit` for a device asking for the unit or the entries,
/// `Code::FixFailed` (`Code::BuildFailed` for the image) when it failed.
pub fn run(
    ctx: &Ctx,
    host: &Host,
    caller: Caller,
    check: &str,
    progress: &dyn Progress,
) -> Result<FixResult> {
    if let Some(fix) = table_fix(check)? {
        refuse_device(&caller, fix)?;
    }
    let (row, fix) = current(ctx, host, check)?;
    if fix.root {
        let root = root_item(ctx, host, vec![row.id.clone()], fix)?;
        let root_shell = register(ctx, host, &[root])?.map(Staged::into_line);
        return Ok(FixResult {
            check: row.id,
            done: false,
            output: String::new(),
            root_shell,
        });
    }
    let output = steps::run_user(ctx, host, &caller, fix, progress)?;
    Ok(FixResult {
        check: row.id,
        done: true,
        output,
        root_shell: None,
    })
}

/// A doctor run, then [`all_of`] over it.
pub fn all(ctx: &Ctx, host: &Host, caller: Caller, progress: &dyn Progress) -> Result<FixAll> {
    let report = doctor::run_all_on(ctx, host, progress);
    all_of(ctx, host, caller, &report)
}

/// The rows of `report` that fix all takes: warn or fail, with a fix.
/// Returns the user rows and the root rows in report order, and the rows
/// skipped with their reason: a fix that is not for fix all (images, the
/// older version, optional host parts), and for a device the unit and the
/// entries.
fn split<'a>(
    report: &'a Report,
    caller: &Caller,
) -> (Vec<&'a Row>, Vec<&'a Row>, BTreeMap<String, String>) {
    let (mut user, mut root, mut skipped) = (Vec::new(), Vec::new(), BTreeMap::new());
    for row in &report.rows {
        let Some(fix) = row.fix else { continue };
        if !matches!(row.status, CheckStatus::Warn | CheckStatus::Fail) {
            continue;
        }
        if !fix.all {
            skipped.insert(row.id.clone(), SKIP_SINGLE.to_owned());
        } else if matches!(caller, Caller::Device(_)) && steps::own_unit(fix) {
            skipped.insert(row.id.clone(), SKIP_OWN_UNIT.to_owned());
        } else if fix.root {
            root.push(row);
        } else {
            user.push(row);
        }
    }
    (user, root, skipped)
}

/// Every fix of `report`'s warn and fail rows that fix all takes: the user
/// parts run here first, in report order; the root parts come back as one
/// line. The udev checks share one root item. A root fix that has nothing
/// to do by now counts as done. Fixes of the older version are never part
/// of it (their fixes are single).
pub fn all_of(ctx: &Ctx, host: &Host, caller: Caller, report: &Report) -> Result<FixAll> {
    let (user, root_rows, skipped) = split(report, &caller);
    let mut done = Vec::new();
    let mut failed = BTreeMap::new();
    for row in user {
        let Some(fix) = row.fix else { continue };
        // Fix all's user fixes are short: no progress lines.
        match steps::run_user(ctx, host, &caller, fix, &Silent) {
            Ok(_) => done.push(row.id.clone()),
            Err(e) => {
                failed.insert(row.id.clone(), e.detail);
            }
        }
    }
    let items = root_items(ctx, host, &root_rows, &mut done, &mut failed);
    let root = items
        .iter()
        .map(|r| RootItem {
            checks: r.checks.clone(),
            commands: shell::sudo(&r.steps),
        })
        .collect();
    let root_shell = register(ctx, host, &items)?.map(Staged::into_line);
    Ok(FixAll {
        done,
        failed,
        skipped,
        root,
        root_shell,
    })
}

/// What `podstage setup` does for `report`: the root items of fix all with
/// their staged files and commands (the udev install first), then the
/// commands of the user parts. Runs nothing but staging and listings.
pub fn setup_plan(ctx: &Ctx, host: &Host, report: &Report) -> Result<SetupPlan> {
    let (user, root_rows, _) = split(report, &Caller::Local);
    let (mut done, mut failed) = (Vec::new(), BTreeMap::new());
    let items = root_items(ctx, host, &root_rows, &mut done, &mut failed);
    for (check, why) in &failed {
        log::warn!("setup plan: {check}: {why}");
    }
    let mut commands: Vec<String> = items.iter().flat_map(|r| shell::sudo(&r.steps)).collect();
    for row in user {
        if let Some(fix) = row.fix {
            commands.extend(steps::user_commands(ctx, fix));
        }
    }
    let staged = items
        .iter()
        .flat_map(|r| r.staged.iter())
        .map(|(role, path)| (role.clone(), path.to_string_lossy().into_owned()))
        .collect();
    let root_shell = register(ctx, host, &items)?.map(Staged::into_line);
    Ok(SetupPlan {
        checks: report.to_api().checks,
        staged,
        commands,
        root_shell,
        finished: report.finished,
    })
}

/// The root items of `rows`: one for every udev row, then one per row.
/// A row whose item cannot be built is failed with the reason; one with
/// nothing left to do is done.
fn root_items(
    ctx: &Ctx,
    host: &Host,
    rows: &[&Row],
    done: &mut Vec<String>,
    failed: &mut BTreeMap<String, String>,
) -> Vec<Root> {
    let mut items = Vec::new();
    let udev: Vec<String> = rows
        .iter()
        .filter(|r| r.fix == Some(UDEV_INSTALL))
        .map(|r| r.id.clone())
        .collect();
    let mut wanted: Vec<(Vec<String>, Fix)> = Vec::new();
    if !udev.is_empty() {
        wanted.push((udev, UDEV_INSTALL));
    }
    for row in rows {
        match row.fix {
            Some(fix) if fix != UDEV_INSTALL => wanted.push((vec![row.id.clone()], fix)),
            _ => {}
        }
    }
    for (checks, fix) in wanted {
        match root_item(ctx, host, checks.clone(), fix) {
            Ok(item) => items.push(item),
            Err(e) if e.code == Code::NothingToFix => done.extend(checks),
            Err(e) => {
                for check in checks {
                    failed.insert(check, e.detail.clone());
                }
            }
        }
    }
    items
}

fn root_item(ctx: &Ctx, host: &Host, checks: Vec<String>, fix: Fix) -> Result<Root> {
    let first = checks.first().cloned().unwrap_or_default();
    let work = steps::root(ctx, host, &first, fix)?;
    Ok(Root {
        checks,
        steps: work.steps,
        opened: work.opened,
        staged: work.staged,
    })
}

/// One line for `items`, kept as pending (`pending::register`: the same
/// items as a pending line keep its nonce, so every function here hands out
/// the same text for them). None without items.
fn register(ctx: &Ctx, host: &Host, items: &[Root]) -> Result<Option<Staged>> {
    if items.is_empty() {
        return Ok(None);
    }
    let kept = items
        .iter()
        .map(|r| Item {
            checks: r.checks.clone(),
            firewall: r.opened.clone(),
        })
        .collect();
    let nonce = pending::register(ctx, kept)?;
    let chains: Vec<String> = items.iter().map(|r| shell::chain(&r.steps)).collect();
    let line = shell::script(&chains, &nonce);
    Ok(Some(Staged::fix(host, nonce, line, items.len())))
}

/// The refusals of [`staged`] for `check` that come before a job runs:
/// `Code::Invalid` for an id no check has and for a check whose fix runs
/// without root, then `Code::NothingToFix` when it is fine now (a doctor
/// run of that check). Without a check, none.
pub fn check_staged(ctx: &Ctx, host: &Host, check: Option<&str>) -> Result<()> {
    match check {
        Some(id) => root_row(ctx, host, id).map(drop),
        None => Ok(()),
    }
}

/// The row of `id` now and its fix, which runs as root ([`check_staged`]).
fn root_row(ctx: &Ctx, host: &Host, id: &str) -> Result<(Row, Fix)> {
    let user_fix = || {
        invalid(
            "check",
            format!("the fix of {id} runs without root; setup.fix runs it"),
        )
    };
    if table_fix(id)?.is_some_and(|fix| !fix.root) {
        return Err(user_fix());
    }
    let (row, fix) = current(ctx, host, id)?;
    if !fix.root {
        return Err(user_fix());
    }
    Ok((row, fix))
}

/// The root line of the fix of `check`, or without one of fix all's root
/// items over a new doctor run ([`staged_of`]), staged for `elevate::run`
/// and kept as pending: the line `plan`, `run`, `all` and `setup_plan`
/// hand out for the same items. Refuses as [`check_staged`];
/// `Code::NothingToFix` when no root item is due.
pub fn staged(
    ctx: &Ctx,
    host: &Host,
    check: Option<&str>,
    progress: &dyn Progress,
) -> Result<Staged> {
    let Some(id) = check else {
        let report = doctor::run_all_on(ctx, host, progress);
        return staged_of(ctx, host, &report);
    };
    let (row, fix) = root_row(ctx, host, id)?;
    let item = root_item(ctx, host, vec![row.id], fix)?;
    register(ctx, host, &[item])?.ok_or_else(|| nothing_due(id))
}

/// The root items fix all takes from `report`, as one staged line. A row
/// whose item cannot be built is left out with its reason logged, as in
/// [`setup_plan`]; one with nothing left to do is left out.
/// `Code::NothingToFix` when no item is left.
pub fn staged_of(ctx: &Ctx, host: &Host, report: &Report) -> Result<Staged> {
    let (_, root_rows, _) = split(report, &Caller::Local);
    let (mut done, mut failed) = (Vec::new(), BTreeMap::new());
    let items = root_items(ctx, host, &root_rows, &mut done, &mut failed);
    for (check, why) in &failed {
        log::warn!("root fixes: {check} left out: {why}");
    }
    register(ctx, host, &items)?.ok_or_else(|| nothing_due("fix all"))
}

fn nothing_due(what: &str) -> Error {
    Error::new(Code::NothingToFix, format!("{what}: no root fix is due"))
}

/// Takes in what a root part did. With `output` (what a root line printed):
/// its markers map each item of the pending line it belongs to to done or
/// failed, and a ufw item that went through is recorded. With `check` (a
/// check whose fix may be marked by hand, `doctor::fix_by_hand`: today the
/// firewall checks): marked done, and what the firewall lacks for it, or
/// does not say, recorded as opened. Exactly one of both; `Code::Invalid` otherwise, and for a
/// check whose fix is not marked by hand.
pub fn applied(ctx: &Ctx, host: &Host, req: &AppliedRequest) -> Result<Applied> {
    match (&req.check, &req.output) {
        (Some(check), None) => {
            if !doctor::fix_by_hand(check) {
                return Err(invalid(
                    "check",
                    format!("{check} is no check whose fix is marked by hand"),
                ));
            }
            match firewall::gaps_on(ctx, host, check) {
                Ok(gaps) if gaps.unread || firewall::ufw_on(host) => {
                    record::add(ctx, check, &gaps)?
                }
                Ok(_) => {}
                Err(e) if e.code == Code::NothingToFix => {}
                Err(e) => return Err(e),
            }
            Ok(Applied {
                done: vec![check.clone()],
                failed: Vec::new(),
            })
        }
        (None, Some(output)) => {
            let mut applied = Applied {
                done: Vec::new(),
                failed: Vec::new(),
            };
            let Some(line) = pending::take(ctx, output)? else {
                return Ok(applied);
            };
            let results = shell::outcomes(output, &line.nonce, line.items.len());
            for (item, result) in line.items.iter().zip(results) {
                if result.is_err() {
                    applied.failed.extend(item.checks.iter().cloned());
                    continue;
                }
                applied.done.extend(item.checks.iter().cloned());
                if let Some(opened) = &item.firewall
                    && (opened.unread || opened.ufw && firewall::ufw_on(host))
                {
                    for check in &item.checks {
                        record::add(ctx, check, &opened.gaps())?;
                    }
                }
            }
            Ok(applied)
        }
        _ => Err(invalid("output", "give exactly one of check and output")),
    }
}
