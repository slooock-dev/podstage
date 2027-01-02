// The Add games dialog: one check list over every registered source, the
// data removed games left behind, and the questions a game write asks
// (withQuestions).
//
// A source's rows come from POST game-sources/{source}, a checks job (it
// reads databases and walks folders); one runs at a time, the dialog
// queues them. The host rebuilds every entry from the row's ref: the page
// sends which candidate, the prefix choice and the save choice, never the
// entry (POST games/batch, a maintenance job). A Wine-runner row lists its
// save folders; the ticked ones go as their host paths, which the host
// matches against what it finds again. Rows that are listed
// already or cannot be added are greyed. A scan row names its start file
// and kind below the name, as a choice when its folder holds several (the
// ref then names the chosen one), and the links its start would miss in a
// session across the row. Host strings reach the page as
// text nodes; the English note pieces of a source are translated where the
// catalog has them.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { codeText, t, tk } from "../i18n.mjs";
import { pickPath } from "./filepicker.mjs";
import { BY_HAND, SOURCES, batchItems, confirmCodes, defaultPick, noteKey, rowNoteKey, sourceLabelKey, sourceRows,
  startKindKey, switchesSandboxes, withStart } from "./games_model.mjs";
import { ask, closeDialog, openDialog } from "./shell.mjs";
import { jobRefusal, prefixLabel, refusal, sizeText } from "./util.mjs";

const JOB_DONE = "done";

// -- questions -----------------------------------------------------------------

// [title, text] of a question a 409 confirm_needed names. extra: the
// error body (autostart_from_name, sandboxes).
export function confirmQuestion(code, extra, name) {
  switch (code) {
    case "new_shortcut_id":
      return [t("New shortcut id"), t("Steam then sees a new game: play time and Steam Input layout reset; prefix and saves move along. Save anyway?")];
    case "autostart_moves":
      return [t("Start with the session"), t("'{other}' starts with the session now. Start '{name}' instead?",
        { other: (extra && extra.autostart_from_name) || "", name })];
    case "library_rw":
      return [t("Switch to library_rw"), t("The desktop's official Proton prefix is used in place. Switch {sandboxes} to library_rw?",
        { sandboxes: ((extra && extra.sandboxes) || []).join(", ") })];
    default:
      return [code, code];
  }
}

// Sends request(confirm) and asks each question a 409 confirm_needed
// names; resolves with the answer, null when a question was declined.
// Other refusals are thrown, keep_sync_needed too: its two answers are
// not a confirm (the prefix switch asks it). given: codes answered Yes
// beforehand.
export async function withQuestions(request, name, given = []) {
  const confirm = [...given];
  for (;;) {
    try {
      return await request(confirm);
    } catch (err) {
      const codes = confirmCodes(err);
      if (!codes) throw err;
      for (const code of codes) {
        const [title, text] = confirmQuestion(code, err.extra, name);
        const yes = await ask(title, [text], [[t("Yes"), "yes", true, { "data-key": "confirm-yes" }]]);
        if (yes !== "yes") return null;
        confirm.push(code);
      }
    }
  }
}

// The editor's name of a source (sourceLabelKey with editor true): the
// dialog's label without " …"; "" is By hand.
export function sourceName(name) {
  return t(sourceLabelKey(name, true));
}

// What a leftover id still holds.
function leftoverLine(g) {
  return [g.prefix_bytes === null ? "" : t("prefix {size}", { size: sizeText(g.prefix_bytes) }),
    g.snapshots ? t("{n} snapshots", { n: g.snapshots }) : "",
    g.vaults ? t("{n} vaults", { n: g.vaults }) : "",
    g.own_files ? t("{n} own copies", { n: g.own_files }) : "",
    g.backups ? t("{n} backups", { n: g.backups }) : ""].filter(Boolean).join(", ");
}

// -- rows ----------------------------------------------------------------------

function sourceLabel(name, count) {
  const label = t(sourceLabelKey(name));
  return count === null ? label : `${label} (${count})`;
}

export function rowNote(row, local) {
  return rowNoteKey(row, tk, local).map(tk).join("; ");
}

function kindName(row) {
  return t(startKindKey(row.start_kind));
}

// The line below a scan row's name: its start file and kind, and that a
// row the scan lists is a desktop shortcut. Null for a row without a start
// file (the record sources, an older host) and for one with a choice.
function startLine(row) {
  if (!row.start_file || row.start_choices) return null;
  const rest = [row.start_kind ? kindName(row) : "",
    row.source === "desktop-steam" ? t("from Desktop Steam") : ""].filter(Boolean);
  return el("span", { class: "m-add-start muted" }, el("span", { class: "mono" }, row.start_file),
    rest.map((text) => ` · ${text}`));
}

// The start files of a scan row's folder, across the row; choose(target)
// takes one. Null for a row without start_choices.
function startChoice(row, choose) {
  if (!row.start_choices) return null;
  const select = el("select", { class: "m-add-choice", "data-focus": true, "data-key": `start:${row.name}`,
    "aria-label": t("Start file"), disabled: Boolean(row.blocked) || row.pick.added },
  row.start_choices.map((c) => el("option", { value: c.target }, `${c.start_file} · ${kindName(c)}`)));
  select.value = row.ref.target;
  select.addEventListener("change", () => choose(select.value));
  return select;
}

let warnIds = 0;

// What the start of the row would miss in a session, a sentence each; null
// without one.
function warnLines(row) {
  const warnings = row.warnings || [];
  if (!warnings.length) return null;
  warnIds += 1;
  return el("div", { class: "m-add-warn warn", id: `m-add-warn-${warnIds}` },
    warnings.map((w) => el("p", {}, tk(noteKey(w, tk)))));
}

// A skip or a batch note: its own note in this page's language, else the
// host's text (error details are English).
function outcomeText(entry) {
  return entry.note ? tk(noteKey(entry.note, tk)) : entry.detail || entry.code;
}

// -- dialog --------------------------------------------------------------------

// Opens the dialog. onByHand(leftover): By hand … or Attach on leftover data
// (the dialog closes first);
// onAdded(text): after a batch that added games, with the line the page
// shows; the dialog stays open while a row has an outcome to read.
// local: the host's own session; a device reads the scan's folders only.
export function openAddGames({ local, onByHand, onAdded }) {
  let layer = null;
  let selected = SOURCES[0];
  let busy = false;
  let dirs = [];
  let queue = Promise.resolve();
  // The scan's folders (settings game_dirs); a scan read waits for them.
  let ready = Promise.resolve();
  // source -> {rows, error, loading}
  const lists = new Map();
  const nav = el("div", { class: "m-add-sources", role: "group", "aria-label": t("Source") });
  const folders = el("div", { class: "m-row", hidden: true });
  const note = el("p", { class: "muted", role: "status" });
  const prefixHead = el("span", {});
  const head = el("div", { class: "m-add-row m-add-head muted" },
    el("span", {}), el("span", {}, t("Game")), el("span", {}, t("Runs with")),
    prefixHead, el("span", {}, t("Note")));
  const list = el("div", { class: "m-add-list" });
  const addButton = el("button", { type: "button", class: "primary", "data-focus": true, "data-key": "add-batch",
    "data-action": "games.add_batch", onclick: () => add() });
  const leftover = el("div", { class: "m-panel", hidden: true });
  const cancel = el("button", { type: "button", "data-focus": true, "data-back": true,
    onclick: () => closeDialog(layer) }, t("Cancel"));

  function counts() {
    const out = {};
    for (const [name, l] of lists) if (l.rows) out[name] = l.rows.length;
    return out;
  }

  function renderNav() {
    const active = document.activeElement;
    const key = nav.contains(active) ? active.dataset.key : null;
    nav.replaceChildren(...sourceRows(SOURCES, counts()).map(([name, , count]) => el("button", {
      type: "button", class: "m-add-source", "data-focus": true, "data-key": `source:${name}`,
      "aria-pressed": name === selected ? "true" : "false",
      onclick: () => pick(name), ...(name === BY_HAND
        ? { "data-action": "games.add_manual" } : { "data-action": "games.source_list" }),
    }, sourceLabel(name, count))));
    if (key) focus(focusables(nav).find((n) => n.dataset.key === key) || null);
  }

  function checked() {
    const l = lists.get(selected);
    return l && l.rows ? l.rows.filter((r) => r.pick.checked) : [];
  }

  function count() {
    const n = checked().length;
    addButton.textContent = n === 1 ? t("Add 1 game") : t("Add {n} games", { n });
    addButton.disabled = n === 0 || busy;
  }

  // Takes another start file of a scan row: what it shows follows, and a
  // start file listed already cannot stay ticked.
  function choose(r, target) {
    Object.assign(r, withStart(r, target));
    Object.assign(r.pick, { prefix: r.prefix, checked: r.pick.checked && !r.duplicate,
      result: "", failed: false });
    renderList();
    focus(focusables(list).find((n) => n.dataset.key === `start:${r.name}`) || null);
  }

  function renderRow(r) {
    const usable = !r.blocked && !r.duplicate;
    const warn = warnLines(r);
    const check = el("input", { type: "checkbox", "data-focus": true, "aria-label": r.name,
      "aria-describedby": warn && warn.id, disabled: !usable || r.pick.added });
    // The label around the box is the touch target (40 px).
    const checkLabel = el("label", { class: "m-add-check" }, check);
    check.checked = r.pick.checked;
    check.addEventListener("change", () => {
      r.pick.checked = check.checked;
      count();
    });
    let prefix;
    if (r.prefix_choices.length > 1) {
      // In place a row may switch sandboxes to library_rw: a device leaves
      // that choice to the host.
      const hostOnly = (m) => m === "desktop" && !local && switchesSandboxes(r);
      prefix = el("select", { "data-focus": true, "aria-label": t("Prefix"), disabled: !usable },
        r.prefix_choices.map((m) => el("option", { value: m, disabled: hostOnly(m) }, prefixLabel(m))));
      prefix.value = r.pick.prefix;
      prefix.addEventListener("change", () => {
        r.pick.prefix = prefix.value;
        renderList();
      });
    } else {
      // A Linux game has no prefix: the cell stays empty.
      prefix = el("span", {}, r.prefix_choices.length ? prefixLabel(r.prefix_choices[0]) : "");
    }
    const saveRow = r.pick.prefix === "shared" ? renderSaves(r, usable) : null;
    const text = r.pick.result || rowNote(r, local);
    return el("div", { class: `m-add-row${usable ? "" : " muted"}${warn ? " m-add-warned" : ""}`, "data-key": `row:${r.name}` },
      checkLabel,
      el("span", { class: "m-add-name" }, r.name, startLine(r)),
      el("span", { class: "m-wrap" }, r.runs_with),
      prefix,
      el("span", { class: `m-wrap m-add-note${r.pick.failed ? " warn" : ""}` }, text),
      startChoice(r, (target) => choose(r, target)),
      warn,
      saveRow);
  }

  // The save folders to keep in sync: every one a Wine-runner row lists,
  // else the newest one the host found.
  function renderSaves(r, usable) {
    const box = (checked, change) => {
      const node = el("input", { type: "checkbox", "data-focus": true, disabled: !usable });
      node.checked = checked;
      node.addEventListener("change", () => change(node.checked));
      return node;
    };
    if (r.save_candidates.length) {
      return el("div", { class: "m-add-save m-add-saves" },
        el("span", { class: "m-caption" }, t("Save folders found")),
        el("span", { class: "muted m-wrap" }, t("Keep the ticked folders in sync with the desktop's prefix")),
        r.save_candidates.map((c) => el("label", { class: "m-check" },
          box(r.pick.saves.has(c.host), (on) => {
            if (on) r.pick.saves.add(c.host);
            else r.pick.saves.delete(c.host);
          }),
          el("span", { class: "m-wrap" }, c.rel),
          el("span", { class: "muted" }, sizeText(c.size)))));
    }
    return r.save_hint
      ? el("label", { class: "m-check m-add-save" },
        box(r.pick.save, (on) => { r.pick.save = on; }), t("Save folder found"),
        el("span", { class: "muted m-wrap" }, t("Keep {folder} in sync with the desktop's prefix",
          { folder: r.save_hint })))
      : null;
  }

  function renderList() {
    const l = lists.get(selected);
    folders.hidden = selected !== "scan";
    if (!l || l.loading) {
      note.textContent = t("Reading {source} …", { source: sourceName(selected) });
      list.replaceChildren();
      head.hidden = true;
    } else if (l.error) {
      note.textContent = l.error;
      list.replaceChildren();
      head.hidden = true;
    } else {
      note.textContent = l.rows.length ? ""
        : selected === "scan" && !dirs.length ? t("Add a folder that holds your games.")
          : t("No games found.");
      head.hidden = !l.rows.length;
      prefixHead.textContent = l.rows.some((r) => r.prefix_choices.length) ? t("Prefix") : "";
      list.replaceChildren(...l.rows.map(renderRow));
    }
    count();
  }

  // Lists source; queued behind the source read before (one checks job at
  // a time).
  function load(source) {
    const l = { rows: null, error: "", loading: true };
    lists.set(source, l);
    renderNav();
    if (source === selected) renderList();
    queue = queue.then(async () => {
      if (source === "scan") await ready;
      if (lists.get(source) !== l) return;
      const body = source === "scan" && dirs.length ? { dirs } : {};
      try {
        const res = await api.post(`game-sources/${encodeURIComponent(source)}`, body);
        const job = await api.job(res.job);
        if (job.state !== JOB_DONE) {
          l.error = t("Reading {name} failed: {msg}", { name: sourceName(source), msg: jobRefusal(job) });
        } else {
          l.rows = job.result.rows.map((r) => ({ ...r, pick: { checked: defaultPick(r),
            prefix: r.prefix, save: false, saves: new Set(), result: "", failed: false, added: false } }));
        }
      } catch (err) {
        l.error = t("Reading {name} failed: {msg}", { name: sourceName(source), msg: refusal(err) });
      }
      l.loading = false;
      if (lists.get(source) !== l || !layer.node.isConnected) return;
      renderNav();
      if (source === selected) renderList();
    });
    return queue;
  }

  async function pick(name) {
    if (name === BY_HAND) {
      if (checked().length && await ask(t("Add games"), [t("Leave the picked games out?")],
        [[t("Yes"), "yes", true]]) !== "yes") return;
      closeDialog(layer);
      onByHand(null);
      return;
    }
    selected = name;
    const l = lists.get(name);
    if (!l || (l.error && !l.loading)) load(name);
    renderNav();
    renderList();
  }

  // change(list) edits the list as the host has it now, so a folder added
  // elsewhere meanwhile stays.
  async function saveDirs(change) {
    try {
      const next = change((await api.get("settings")).app.game_dirs);
      dirs = (await api.patch("settings", { app: { game_dirs: next } })).app.game_dirs;
    } catch (err) {
      note.textContent = refusal(err);
      return;
    }
    renderFolders();
    load("scan");
  }

  function renderFolders() {
    // The game folders bound what a device may browse and name.
    if (!local) {
      folders.replaceChildren(el("span", { class: "m-caption" }, t("Folders:")),
        ...dirs.map((d) => el("span", { class: "mono" }, d)),
        el("p", { class: "muted" }, dirs.length ? codeText("local_only")
          : t("No game folders are set. Set them on the host to browse and add games.")));
      return;
    }
    folders.replaceChildren(el("span", { class: "m-caption" }, t("Folders:")),
      ...dirs.map((d) => el("button", { type: "button", "data-focus": true,
        "data-action": "games.scan_dir_remove",
        "aria-label": t("Remove folder {path}", { path: d }), title: t("Remove this folder from the scan"),
        onclick: () => saveDirs((now) => now.filter((x) => x !== d)) }, `${d}  ✕`)),
      el("button", { type: "button", "data-focus": true, "data-key": "add-folder",
        "data-action": "games.scan_dir_add", onclick: async () => {
          const path = await pickPath({ title: t("Folder with games"), kind: "dir",
            attrs: { "data-action": "games.scan_dir_browse" } });
          if (path && !dirs.includes(path)) saveDirs((now) => (now.includes(path) ? now : [...now, path]));
        } }, t("+ Folder")));
  }

  // Adds the checked rows of the shown source in one batch; the library_rw
  // question names the sandboxes and is asked once. Closes when every row
  // went in without a note or a warning, else shows each row's outcome: a
  // warning says what to do after the add.
  async function add() {
    const rows = checked();
    if (!rows.length || busy) return;
    const items = batchItems(rows);
    // A running batch cannot be left: Cancel is disabled, so Escape does
    // nothing either.
    busy = true;
    cancel.disabled = true;
    // The outcome is written to the rows listed now: no source or folder
    // change while the batch runs.
    nav.inert = list.inert = folders.inert = true;
    count();
    note.textContent = t("Adding …");
    let job = null;
    try {
      const res = await withQuestions((confirm) => api.post("games/batch", { items, confirm }), "");
      if (res === null) {
        note.textContent = t("Nothing added.");
      } else {
        job = await api.job(res.job, (j) => {
          const p = j.progress;
          if (p && p.text) note.textContent = t("Adding {i} of {n}: {text}", { i: p.index + 1, n: p.total, text: p.text });
        });
      }
    } catch (err) {
      note.textContent = refusal(err);
    }
    busy = false;
    cancel.disabled = false;
    nav.inert = list.inert = folders.inert = false;
    if (!job) {
      count();
      return;
    }
    if (job.state !== JOB_DONE) {
      note.textContent = jobRefusal(job);
      count();
      return;
    }
    const out = job.result;
    const skipped = new Map(out.skipped.map((s) => [s.index, s]));
    const addedIdx = new Set(out.added_items.map((x) => x.index));
    const notes = new Map();
    for (const n of out.notes) notes.set(n.index, [...(notes.get(n.index) || []), outcomeText(n)]);
    if (out.added_items.length) onAdded(out.added_items.length === 1
      ? t("1 game added.") : t("{n} games added.", { n: out.added_items.length }));
    const warned = rows.some((r) => (r.warnings || []).length);
    if (!skipped.size && !notes.size && !warned) {
      closeDialog(layer);
      return;
    }
    rows.forEach((r, i) => {
      const s = skipped.get(i);
      r.pick.checked = false;
      if (s) {
        r.pick.result = s.code === "duplicate" ? t("already added") : outcomeText(s);
      } else if (addedIdx.has(i)) {
        r.pick.added = true;
        r.pick.result = [t("added"), ...(notes.get(i) || [])].join("; ");
      }
      r.pick.failed = Boolean(s) || notes.has(i);
    });
    cancel.textContent = t("Close");
    // renderList clears the line above a list; the outcome goes after it.
    renderList();
    note.textContent = t("{added} added, {other} not added.", { added: out.added_items.length, other: skipped.size });
  }

  layer = openDialog([
    el("h2", {}, t("Add games")),
    el("div", { class: "m-add" }, nav,
      el("div", { class: "m-add-main" }, folders, note, head, list)),
    leftover,
    el("div", { class: "m-actions" }, addButton, cancel)]);
  layer.node.querySelector(".m-dialog-box").classList.add("m-dialog-wide", "m-dialog-add");
  api.get("games/leftover").then((res) => {
    leftover.hidden = !res.games.length;
    leftover.replaceChildren(el("h3", {}, t("Leftover data")),
      el("p", { class: "muted" }, t("Removed games left data behind. Attach brings it back to a new game.")),
      ...res.games.map((g) => el("div", { class: "m-row" },
        el("span", { class: "mono m-grow" }, g.id),
        el("span", { class: "muted" }, leftoverLine(g)),
        el("button", { type: "button", "data-focus": true, "data-action": "games.attach_leftover",
          "data-key": `leftover:${g.id}`, onclick: () => {
            closeDialog(layer);
            onByHand(g);
          } }, t("Attach")))));
  }).catch((err) => { note.textContent = refusal(err); });
  ready = api.get("settings").then((s) => {
    dirs = s.app.game_dirs;
    renderFolders();
  }).catch((err) => { note.textContent = refusal(err); });
  renderNav();
  for (const name of SOURCES) if (name !== "scan") load(name);
  renderList();
  focus(nav.querySelector("button"));
  return layer;
}
