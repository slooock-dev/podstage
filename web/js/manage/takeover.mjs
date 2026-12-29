// Games page dialogs for what a game shares with its source: Update from
// source (what the source holds now against the entry, field by field,
// and Apply) and the text editor of one own copy. The host holds every
// rule: the source is read in a checks job and written only through the
// game save's rules (a maintenance job); an own copy is read and written
// only as the host allows. Host strings reach the page as text nodes.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus } from "../focus.mjs";
import { t, tk } from "../i18n.mjs";
import { confirmQuestion, sourceName } from "./addgames.mjs";
import { diffLines, jobConfirm, noteKey } from "./games_model.mjs";
import { ask, closeDialog, openDialog } from "./shell.mjs";
import { enc, follow, jobRefusal, refusal, sizeText } from "./util.mjs";

function baseName(path) {
  return (path || "").split("/").pop();
}

// Update from source of game g: reads the source (a checks job) and shows
// each changed field; Apply writes them (a maintenance job) and asks each
// question the save asks, from the job's extra. A prefix the source names
// differently is a notice, never a change. While a job runs the dialog
// cannot be left (Cancel disabled, so Escape does nothing). Resolves true
// after Apply, false otherwise.
export function openSourceDiff(g) {
  return new Promise((resolve) => {
    let layer = null;
    let applied = false;
    const note = el("p", { class: "muted", role: "status" },
      t("Reading {source} …", { source: sourceName(g.source) }));
    const rows = el("div", { class: "m-panel m-sub-card m-wrap", hidden: true });
    const notice = el("div", { class: "m-panel", hidden: true });
    const apply = el("button", { type: "button", class: "primary", "data-focus": true, hidden: true,
      "data-key": "apply", "data-action": "games.source_apply", onclick: () => run(true) }, t("Apply"));
    const close = el("button", { type: "button", "data-focus": true, "data-back": true,
      onclick: () => done() }, t("Close"));

    function done() {
      closeDialog(layer);
      resolve(applied);
    }

    function busy(on) {
      apply.disabled = on;
      close.disabled = on;
    }

    function show(result) {
      const lines = diffLines(result.changes, t);
      rows.replaceChildren(...lines.map((line) => el("p", { class: "mono" }, line)));
      rows.hidden = !lines.length;
      note.textContent = lines.length ? t("Changed at the source:") : t("Nothing changed at the source.");
      const pn = result.prefix_note;
      notice.hidden = !pn;
      if (pn) {
        notice.replaceChildren(el("p", { class: "warn" }, t("The source now names another prefix. Nothing changes here: Detach from the desktop or switch the prefix to move it.")),
          el("p", { class: "muted" }, tk(noteKey(pn.note, tk))));
      }
      apply.hidden = !lines.length;
      close.textContent = lines.length ? t("Cancel") : t("Close");
      if (lines.length) focus(apply);
    }

    async function run(write, confirm = []) {
      busy(true);
      let job;
      try {
        const res = write
          ? await api.post(`games/${enc(g.id)}/update-from-source/apply`, { confirm })
          : await api.post(`games/${enc(g.id)}/update-from-source`);
        if (write) note.textContent = t("Applying …");
        job = await follow(res.job);
      } catch (err) {
        note.textContent = refusal(err);
        busy(false);
        return;
      }
      busy(false);
      if (job.state === "done") {
        if (!write) {
          show(job.result);
          return;
        }
        applied = true;
        done();
        return;
      }
      const asks = jobConfirm(job);
      if (!asks) {
        // no_source, source_gone, source_unreadable: the host's English
        // text; a code with a sentence (conversion_unsaved) says that.
        note.textContent = jobRefusal(job);
        if (!write) rows.hidden = true;
        return;
      }
      for (const code of asks.codes) {
        const [title, text] = confirmQuestion(code, asks.extra, g.name);
        if (await ask(title, [text], [[t("Yes"), "yes", true, { "data-key": "confirm-yes" }]]) !== "yes") return;
      }
      run(true, [...confirm, ...asks.codes]);
    }

    layer = openDialog([
      el("h2", {}, t("Update from source: {name}", { name: g.name })),
      note, rows, notice,
      el("div", { class: "m-actions" }, apply, close)]);
    layer.node.querySelector(".m-dialog-box").classList.add("m-dialog-wide");
    focus(close);
    run(false);
  });
}

function ownRefusal(err, name, max) {
  if (err && err.code === "too_large") {
    return t("{name} is larger than {size}: edit it on the host.", { name, size: sizeText(max) });
  }
  if (err && err.code === "not_text") return t("{name} is no text file: edit it on the host.", { name });
  return refusal(err);
}

// The text editor of own file host of game gameId. Resolves with the
// file's new state after Save, null on Cancel or when the host refuses the
// read (said through onError). max mirrors games.OWN_TEXT_MAX for that
// message.
export async function openOwnEditor({ sandbox, gameId, host, max, onError }) {
  const name = baseName(host);
  let file;
  try {
    file = await api.get(`sandboxes/${enc(sandbox)}/games/${enc(gameId)}/own-file?path=${enc(host)}`);
  } catch (err) {
    onError(ownRefusal(err, name, max));
    return null;
  }
  return new Promise((resolve) => {
    let layer = null;
    let saving = false;
    const text = el("textarea", { rows: "18", "data-focus": true, spellcheck: "false",
      class: "mono m-own-text", "aria-label": name });
    // A textarea hands back LF for every line break: Save sends the file's
    // own (file.newline) and the host restores it, else a CRLF file turns
    // LF without a word.
    text.value = file.text;
    const errors = el("div", { class: "error", role: "alert" });

    function done(value) {
      closeDialog(layer);
      resolve(value);
    }

    async function save() {
      if (saving) return;
      saving = true;
      errors.replaceChildren();
      try {
        done(await api.post(`sandboxes/${enc(sandbox)}/games/${enc(gameId)}/own-file`,
          { path: host, text: text.value, newline: file.newline }));
      } catch (err) {
        errors.replaceChildren(el("p", {}, ownRefusal(err, name, file.max)));
      }
      saving = false;
    }

    layer = openDialog([
      el("h2", {}, name),
      el("p", { class: "mono m-wrap muted" }, file.path),
      file.source === "desktop"
        ? el("p", { class: "muted" }, t("Desktop file. Save creates this sandbox's copy."))
        : null,
      text,
      el("p", { class: "muted" }, t("Applies at the next session start.")),
      errors,
      el("div", { class: "m-actions" },
        el("button", { type: "button", class: "primary", "data-focus": true, "data-action": "games.own_edit",
          onclick: () => save() }, t("Save")),
        el("button", { type: "button", "data-focus": true, "data-back": true, onclick: () => done(null) },
          t("Cancel")))]);
    layer.node.querySelector(".m-dialog-box").classList.add("m-dialog-wide");
    focus(text);
  });
}
