// The source and prefix card of the game editor, with the switch between
// Shared and Parallel, Detach and leaving a desktop prefix, and the backups
// the switches left. Every move is the host's job; the page follows it. An
// action that rewrites the game on the host reopens the editor, so the
// editor asks before unsaved edits are lost (discardOk).

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { t } from "../i18n.mjs";
import { sourceName, withQuestions } from "./addgames.mjs";
import {
  backupWhy, keepSyncAsked, keepSyncQuestion, prefixRows, sharedChoices,
} from "./games_model.mjs";
import { ask } from "./shell.mjs";
import {
  button, enc, fieldErrors, field, follow, JOB_DONE, jobRefusal, prefixLabel, refusal, runJob, sizeText,
} from "./util.mjs";

// running(on): the editor cannot be left while a job runs, and no switch or
// backup delete starts another. reopen(text):
// the editor on the game as it is then.
export function createPrefix({ g, isNew, discardOk, unsaved, running: lockEditor, reopen }) {
  const note = el("p", { class: "muted", role: "status" });
  const card = el("div", { class: "m-panel m-sub-card", "data-key": "prefix-card" });
  const backups = el("div", { class: "m-panel m-sub-card", hidden: true });

  function running(on) {
    lockEditor(on);
    for (const node of [card, backups]) {
      for (const control of node.querySelectorAll("input, button")) control.disabled = on;
    }
    // A radio the host refuses stays disabled.
    if (!on) render();
  }

  function render() {
    card.hidden = isNew;
    if (card.hidden) return;
    const rows = prefixRows(g);
    const group = `prefix-${g.id}`;
    const radios = rows.map(([mode, enabled, reason]) => {
      const radio = el("input", { type: "radio", name: group, value: mode, "data-focus": true,
        "data-action": "games.prefix_switch", checked: mode === g.prefix_mode, disabled: !enabled });
      radio.addEventListener("change", () => { if (radio.checked) switchPrefix(mode); });
      return el("label", { class: "m-check", title: reason || null }, radio, prefixLabel(mode),
        reason ? el("span", { class: "muted" }, t(reason)) : null);
    });
    const desktop = g.prefix_mode === "desktop";
    // replaceChildren would show a null as text: el() skips it.
    card.replaceChildren(el("div", { class: "m-panel" },
      el("h3", {}, t("Source and prefix")),
      field(t("Source"), el("span", {}, sourceName(g.source || ""))),
      rows.length ? el("div", { class: "m-panel", role: "radiogroup", "aria-label": t("Prefix") }, radios) : null,
      desktop && g.prefix_shown
        ? el("p", { class: "mono muted m-wrap", title: g.prefix_path }, g.prefix_shown) : null,
      desktop ? el("p", { class: "muted" },
        t("Leaving the desktop prefix gives: {mode}", { mode: prefixLabel(g.prefix_base) })) : null,
      desktop ? el("div", { class: "m-actions" },
        button(t("Detach from the desktop"), "", detach, { "data-key": "detach", "data-action": "games.detach" }),
        button(t("Leave the desktop prefix"), "", leave, { "data-key": "leave-desktop", "data-action": "games.save" }))
        : null,
      desktop ? el("p", { class: "warn" }, t("Never run it on both sides at once.")) : null,
      note));
  }

  // The desktop's prefix stays on the desktop; the game takes its base mode.
  async function leave() {
    if (!await discardOk()) return;
    try {
      const res = await withQuestions((confirm) => api.patch(`games/${enc(g.id)}`,
        { prefix_mode: g.prefix_base, confirm }), g.name);
      if (res === null) return;
    } catch (err) {
      note.textContent = fieldErrors(err).join(" ");
      return;
    }
    reopen(t("Saved. Applied at the next session start."));
  }

  async function switchPrefix(mode) {
    if (!await discardOk()) {
      render();
      return;
    }
    const body = { mode };
    if (mode === "shared") {
      // Always asked, also with one sandbox: no click moves a prefix unasked.
      const pick = await ask(t("Switch to Shared"), [
        t("{name} gets one prefix for every sandbox. Take it from:", { name: g.name }),
        t("The other sandboxes' prefixes are kept as backups.")],
      sharedChoices(g).map(([key, value], i) => [value ? key : t(key), value, i === 0]));
      if (pick === null) {
        render();
        return;
      }
      if (pick) body.from_sandbox = pick;
    } else if (!keepSyncAsked(g)) {
      // At most one sandbox shows it: nothing to sync between.
      body.keep_sync = true;
      const yes = await ask(t("Switch to Parallel"), [
        t("Every sandbox gets its own prefix for {name}.", { name: g.name })], [[t("Switch"), "yes", true]]);
      if (yes !== "yes") {
        render();
        return;
      }
    }
    running(true);
    let job = null;
    for (;;) {
      try {
        const res = await api.post(`games/${enc(g.id)}/prefix`, body);
        note.textContent = t("Switching the prefix …");
        job = await follow(res.job, (text) => { note.textContent = text; });
        break;
      } catch (err) {
        if (keepSyncQuestion(err, body)) {
          const keep = await ask(t("Parallel"), [t("Keep syncing saves between the sandboxes?")],
            [[t("Yes"), "yes", false], [t("No"), "no", true]]);
          if (keep) {
            body.keep_sync = keep === "yes";
            continue;
          }
          note.textContent = "";
          running(false);
          return;
        }
        note.textContent = refusal(err);
        running(false);
        render();
        return;
      }
    }
    running(false);
    if (job.state !== JOB_DONE) {
      note.textContent = jobRefusal(job);
      render();
      return;
    }
    reopen(job.result.summary.join(" ") || t("Prefix switched."));
  }

  async function detach() {
    if (!await discardOk()) return;
    const yes = await ask(t("Detach from the desktop"), [
      t("Copy the desktop's prefix of {name} once and run it from that copy? The desktop's folder stays as it is.",
        { name: g.name })], [[t("Detach from the desktop"), "yes", true]]);
    if (yes !== "yes") return;
    running(true);
    const job = await runJob(() => api.post(`games/${enc(g.id)}/detach`),
      (msg) => { note.textContent = msg; }, (text) => { note.textContent = text; });
    running(false);
    if (!job) return;
    if (job.state !== JOB_DONE) {
      note.textContent = jobRefusal(job);
      return;
    }
    reopen(job.result.summary.join(" ") || t("Detached."));
  }

  // Sizes walk every folder: only on demand.
  async function loadBackups(measure = false, shownNote = "") {
    if (isNew || !g.backups) return;
    let list;
    try {
      list = (await (measure ? api.get(`games/${enc(g.id)}/backups?measure=true`)
        : api.get(`games/${enc(g.id)}/backups`))).backups;
    } catch (err) {
      backups.hidden = false;
      backups.replaceChildren(el("h3", {}, t("Backups")), el("p", { class: "error" }, refusal(err)));
      return;
    }
    backups.hidden = !list.length;
    const status = el("p", { class: "muted", role: "status" }, shownNote);
    const measureButton = button(t("Measure"), "", async () => {
      measureButton.disabled = true;
      status.textContent = t("measuring …");
      await loadBackups(true);
    }, { "data-action": "games.backups_measure" });
    backups.replaceChildren(
      el("div", { class: "m-row" }, el("h3", { class: "m-grow" }, t("Backups")), measureButton),
      el("p", { class: "muted" }, t("Prefixes a switch left in place. Nothing uses them.")),
      ...list.map((b) => backupRow(b, status)), status);
  }

  function backupRow(b, status) {
    const del = button(t("Delete backup"), "danger", async () => {
      const dirty = unsaved();
      if (!await discardOk()) return;
      const yes = await ask(t("Delete backup"), [b.shown, t("Delete this backup for good? Nothing runs from it.")],
        [[t("Delete backup"), "yes", true]]);
      if (yes !== "yes") return;
      running(true);
      // The folder listed here travels along: another one at the index by
      // now (the list shifted) is refused, not deleted.
      const job = await runJob(() => api.del(`games/${enc(g.id)}/backups/${b.index}`, { path: b.path }),
        (msg) => { status.textContent = msg; });
      running(false);
      if (!job) return;
      if (job.state !== JOB_DONE) {
        status.textContent = jobRefusal(job);
        // The list is stale: show the current one with the reason kept.
        if (job.code === "backup_changed") await loadBackups(false, jobRefusal(job));
        return;
      }
      if (dirty) {
        reopen();
        return;
      }
      await loadBackups();
    }, { "data-action": "games.backup_delete", "data-key": "delete-backup" });
    return el("div", { class: "m-own-row m-backup-row" },
      el("span", { class: "mono m-ellipsis", title: b.shown }, b.shown),
      el("span", { class: "muted" }, [b.sandbox, t(backupWhy(b.why)), b.measured ? sizeText(b.size) : ""]
        .filter(Boolean).join(", ")),
      del);
  }

  return { card, backups, render, loadBackups };
}
