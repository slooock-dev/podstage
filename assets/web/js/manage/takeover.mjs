// Games page dialogs for what the desktop owns: the takeover of a desktop
// Steam non-Steam shortcut (the shortcut list and a preview of the entry
// the game editor fills in; the scan's direct takeover with the questions
// a game save asks) and the text editor of one own copy. The host holds
// every rule: the preview is a checks job (it walks the game folder for
// artwork), the takeover a game save, an own copy is read and written only
// as the host allows. Host strings reach the page as text nodes.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus } from "../focus.mjs";
import { t } from "../i18n.mjs";
import { ask, closeDialog, openDialog } from "./shell.mjs";

function enc(name) {
  return encodeURIComponent(name);
}

function problem(err) {
  if (err && err.status === 0) return t("The host does not answer.");
  if (err && err.code === "busy") return t("The host is busy with another check. Try again when it ends.");
  return String((err && (err.detail || err.message)) || err);
}

function baseName(path) {
  return (path || "").split("/").pop();
}

function sizeText(n) {
  for (const unit of ["B", "KB", "MB", "GB"]) {
    if (n < 1024 || unit === "GB") return unit === "B" ? `${n} B` : `${n.toFixed(1)} ${unit}`;
    n /= 1024;
  }
  return "";
}

// [title, text] of a question a 409 confirm_needed names.
export function confirmQuestion(code, extra, name) {
  switch (code) {
    case "new_shortcut_id":
      return [t("New shortcut id"), t("With this change Steam sees a new game: play time and the Steam Input layout start over, the Proton prefix with the saves moves along. Save anyway?")];
    case "autostart_moves":
      return [t("Start with the session"), t("'{other}' starts with the session now. Start '{name}' instead?",
        { other: extra.autostart_from || "", name })];
    case "library_rw":
      return [t("Take over from the desktop"), t("This game uses an official Proton. Switch this sandbox to library_rw?")];
    default:
      return [code, code];
  }
}

// Sends request(confirm) and asks each question a 409 confirm_needed
// names; resolves with the answer, null when a question was declined.
// Other refusals are thrown. given: codes answered Yes beforehand.
export async function withQuestions(request, name, given = []) {
  const confirm = [...given];
  for (;;) {
    try {
      return await request(confirm);
    } catch (err) {
      if (err.code !== "confirm_needed" || !err.confirm.length) throw err;
      for (const code of err.confirm) {
        const [title, text] = confirmQuestion(code, err.extra, name);
        const yes = await ask(title, [text], [[t("Yes"), "yes", true]]);
        if (yes !== "yes") return null;
        confirm.push(code);
      }
    }
  }
}

// Takes desktop shortcut appid over into sandbox at once (the scan): a new
// game, or game gameId refilled. body: {name}. Resolves as withQuestions.
export function takeOver(sandbox, appid, gameId, body, name, given = []) {
  return withQuestions((confirm) => api.post(
    `sandboxes/${enc(sandbox)}/desktop-shortcuts/${appid}/takeover`,
    { ...body, game: gameId || "", confirm }), name, given);
}

// The State column of a shortcut, as the desktop dialog shows it.
export function stateText(item) {
  switch (item.state) {
    case "ready": return item.needs_library_rw ? t("ready, needs library_rw") : t("ready");
    case "no_prefix": return t("never started on the desktop");
    case "tool_missing": return t("compat tool {tool} not installed", { tool: item.tool || t("(none set)") });
    case "taken": return t("already taken over");
    default: return item.reason || item.state;
  }
}

// What a ready preview shares with the desktop, how it starts, its own copies.
function summary(p) {
  const g = p.entry;
  const folders = g.mounts.map((m) => m.replace(/:rw$/, ""));
  const out = [folders.length === 1
    ? t("Shared with the desktop: folder {folder}, prefix {prefix}", { folder: folders[0], prefix: g.shared_prefix })
    : t("Shared with the desktop: folders {folders}, prefix {prefix}",
      { folders: folders.join(", "), prefix: g.shared_prefix })];
  if (!p.mo2) {
    out.push(t("Compat tool: {tool}  Starts: {start}", { tool: g.compat_tool, start: baseName(g.target) }));
  } else if (p.start) {
    out.push(t("Compat tool: {tool}  Starts: {start} (through MO2)", { tool: g.compat_tool, start: p.start }));
  } else {
    out.push(t("Compat tool: {tool}  Starts: the MO2 window", { tool: g.compat_tool }));
  }
  if (g.own_files.length) {
    out.push(t("Own copy in this sandbox: {files}", { files: g.own_files.map(baseName).join(", ") }));
  }
  return out;
}

// The takeover dialog. gameId: the edited game the takeover refills (""
// a new one); target: its start file, whose shortcuts come first. Writes
// nothing: resolves with the ready preview ({entry, needs_library_rw, ...})
// the editor fills in and its Save writes, null on Cancel.
export function openTakeover({ sandbox, gameId = "", target = "" }) {
  return new Promise((resolve) => {
    let layer = null;
    let items = [];
    let chosen = null;
    let preview = null;
    let token = 0;
    const base = `sandboxes/${enc(sandbox)}/desktop-shortcuts`;
    const list = el("div", { class: "m-pick-list" });
    const footer = el("p", { class: "muted", role: "status" }, t("Reading the desktop shortcuts …"));
    const detail = el("div", { class: "m-panel m-sub-card m-wrap" });
    const take = el("button", { type: "button", class: "primary", "data-focus": true, disabled: true,
      onclick: () => apply() }, t("Take over"));
    const cancel = el("button", { type: "button", "data-focus": true, "data-back": true,
      onclick: () => done(null) }, t("Cancel"));

    function done(value) {
      token += 1;
      closeDialog(layer);
      resolve(value);
    }

    function renderRows() {
      list.replaceChildren(...items.map((item) => el("button", {
        type: "button", class: `m-pick-item m-takeover-row${item === chosen ? " m-selected" : ""}`,
        "data-focus": true, title: item.reason || item.exe, onclick: () => pick(item),
      },
      el("span", { class: "m-takeover-name" }, item.name),
      el("span", { class: "mono m-ellipsis" }, item.exe),
      el("span", { class: "muted" }, item.tool || t("(none set)")),
      el("span", { class: item.state === "ready" ? "" : "warn" }, stateText(item)))));
    }

    async function load() {
      const q = new URLSearchParams({ game: gameId, target });
      let found;
      try {
        found = await api.get(`${base}?${q}`);
      } catch (err) {
        footer.textContent = t("Reading the desktop shortcuts failed: {msg}", { msg: problem(err) });
        return;
      }
      items = found.items;
      renderRows();
      if (found.reason) footer.textContent = found.reason;
      else if (found.other === 1) footer.textContent = t("1 other shortcut is not a Windows game.");
      else if (found.other) footer.textContent = t("{n} other shortcuts are not Windows games.", { n: found.other });
      else if (!items.length) footer.textContent = t("No desktop shortcut starts a Windows game.");
      else footer.textContent = "";
      if (!items.length) {
        detail.replaceChildren(el("p", {}, t("Nothing to take over.")));
        focus(cancel);
        return;
      }
      const first = items.find((i) => i.state === "ready") || items[0];
      pick(first);
      focus(list.children[items.indexOf(first)]);
    }

    async function pick(item) {
      chosen = item;
      preview = null;
      take.disabled = true;
      renderRows();
      token += 1;
      const mine = token;
      detail.replaceChildren(el("p", { class: "muted" }, t("Reading {name} …", { name: item.name })));
      let job;
      try {
        const res = await api.post(`${base}/${item.appid}/preview`, { game: gameId });
        job = await api.job(res.job);
      } catch (err) {
        if (mine === token) {
          detail.replaceChildren(el("p", {}, t("Reading {name} failed: {msg}", { name: item.name, msg: problem(err) })));
        }
        return;
      }
      if (mine !== token) return;
      if (job.state !== "done") {
        detail.replaceChildren(el("p", {}, t("Reading {name} failed: {msg}", { name: item.name, msg: job.error })));
        return;
      }
      preview = job.result;
      renderPreview(preview);
      take.disabled = preview.state !== "ready";
    }

    function renderPreview(p) {
      if (p.state !== "ready") {
        // Core text, English, as the desktop shows it.
        detail.replaceChildren(...p.lines.map((line) => el("p", { class: "warn" }, line)));
        return;
      }
      // replaceChildren would show a null as text: el() skips it.
      detail.replaceChildren(el("div", { class: "m-group" },
        el("h3", {}, p.entry.name),
        summary(p).map((line) => el("p", {}, line)),
        p.lines.slice(1).map((line) => el("p", { class: "muted" }, line)),
        p.needs_library_rw ? el("p", {}, t("Take over also switches this sandbox to library_rw.")) : null,
        el("p", { class: "warn" }, t("Never run it on both sides at once. podstage checks at session start."))));
    }

    function apply() {
      if (preview && preview.state === "ready") done(preview);
    }

    layer = openDialog([
      el("h2", {}, t("Take over from the desktop")),
      el("p", { class: "muted" }, t("Non-Steam shortcuts of the desktop's Steam that start a Windows game. The sandbox uses the game folder and the Wine prefix in place.")),
      list, footer, detail,
      el("div", { class: "m-actions" }, take, cancel)]);
    layer.node.querySelector(".m-dialog-box").classList.add("m-dialog-wide");
    load();
  });
}

function ownRefusal(err, name, max) {
  if (err && err.code === "too_large") {
    return t("{name} is larger than {size}: edit it on the host.", { name, size: sizeText(max) });
  }
  if (err && err.code === "not_text") return t("{name} is no text file: edit it on the host.", { name });
  return problem(err);
}

// The text editor of own file host of game gameId. Resolves with the
// file's new state after Save, null on Cancel or when the host refuses the
// read (said through onError). max mirrors games.OWN_TEXT_MAX for that
// message.
export async function openOwnEditor({ sandbox, gameId, host, max, onError }) {
  const name = baseName(host);
  const url = `sandboxes/${enc(sandbox)}/games/${enc(gameId)}/own-file`;
  let file;
  try {
    file = await api.get(`${url}?${new URLSearchParams({ path: host })}`);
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
        done(await api.post(url, { path: host, text: text.value, newline: file.newline }));
      } catch (err) {
        errors.replaceChildren(el("p", {}, ownRefusal(err, name, file.max)));
      }
      saving = false;
    }

    layer = openDialog([
      el("h2", {}, name),
      el("p", { class: "mono m-wrap muted" }, file.path),
      file.source === "desktop"
        ? el("p", { class: "muted" }, t("Not copied yet: Save makes this sandbox's copy from this text; the desktop file stays."))
        : null,
      text,
      el("p", { class: "muted" }, t("Up to {size}; edit a larger file on the host. Changes apply at the next session start.",
        { size: sizeText(file.max) })),
      errors,
      el("div", { class: "m-actions" },
        el("button", { type: "button", class: "primary", "data-focus": true, onclick: () => save() }, t("Save")),
        el("button", { type: "button", "data-focus": true, "data-back": true, onclick: () => done(null) },
          t("Cancel")))]);
    layer.node.querySelector(".m-dialog-box").classList.add("m-dialog-wide");
    focus(text);
  });
}
