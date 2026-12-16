// Games page: the desktop Games page in the browser. A cover grid of the
// chosen sandbox's non-Steam games with kind, status and the markers for a
// game taken over from the desktop and for a save conflict; an editor per
// game (start file, MO2 start, folders, environment, artwork, own copies
// with their text editor, shared prefix with Detach, save folders and their
// sync); the takeover of desktop shortcuts (takeover.mjs), the folder scan
// and copying between sandboxes.
//
// Every rule is the host's (games.save_game and the other game actions):
// the editor sends the fields it changed, so a field it does not show (a
// takeover's desktop mark) keeps its value, and answers each question a
// 409 confirm_needed names. Host strings reach the document as text nodes;
// covers load from the art route, which serves only files the config
// references. Folders and files on the host are chosen through the picker
// (GET /api/v1/fs).

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { gameKindText, gameStatusText, t } from "../i18n.mjs";
import { loginOnPlay } from "../play.mjs";
import { pickPath } from "./filepicker.mjs";
import { ask, closeDialog, every, openDialog, registerPage } from "./shell.mjs";
import { confirmQuestion, openOwnEditor, openTakeover, stateText, takeOver, withQuestions } from "./takeover.mjs";

const POLL_MS = 2000;
const LIST_MS = 10000;
const JOB_DONE = "done";
const KINDS = ["proton", "umu", "native"];
const SLOTS = ["grid", "wide", "hero", "logo", "icon"];
const IMAGES = [".png", ".jpg", ".jpeg"];
// Mirrors games.NAME_MAX.
const NAME_MAX = 128;
// Mirrors games.ART_UPLOAD_MAX: the upload route's own body cap.
const UPLOAD_MAX = 16 * 1024 * 1024;
// Mirrors games.OWN_TEXT_MAX: the largest own copy edited here.
const OWN_TEXT_MAX = 500 * 1024;
// The MO2 start list follows a typed start file after this pause.
const MO2_DELAY_MS = 400;

const ui = {
  content: null,
  ctx: null,
  sandboxes: [],
  sandbox: "",
  games: [],
  state: null,
  rev: null,
  listedAt: 0,
  message: "",
  error: false,
  pollError: "",
  sig: "",
  f: null,
};

function enc(name) {
  return encodeURIComponent(name);
}

function gamesPath(sandbox, rest) {
  return `sandboxes/${enc(sandbox)}/games${rest || ""}`;
}

function current() {
  return ui.sandboxes.find((sb) => sb.name === ui.sandbox) || null;
}

function say(text, error) {
  ui.message = text;
  ui.error = Boolean(error);
  update();
}

function refusal(err) {
  if (err && err.status === 0) return t("The host does not answer.");
  if (err && err.code === "busy") return t("The host is busy with another check. Try again when it ends.");
  return String((err && (err.detail || err.message)) || err);
}

function fieldErrors(err) {
  if (err && err.code === "invalid" && Object.keys(err.fields).length) {
    return Object.entries(err.fields).map(([key, msg]) =>
      t("Not saved: {msg}", { msg: `${fieldLabel(key)}: ${msg}` }));
  }
  return [refusal(err)];
}

function fieldLabel(key) {
  switch (key) {
    case "name": return t("Name");
    case "kind": return t("Kind");
    case "target": return t("Start file");
    case "args": return t("Arguments");
    case "workdir": return t("Working folder");
    case "env": return t("Environment");
    case "mounts": return t("Folders in the session");
    case "art": return t("Artwork");
    case "saves": return t("Saves");
    case "host_lock": return t("Warn if this runs on the desktop");
    case "mo2_start": return t("Starts");
    default: return key;
  }
}

// Local time: the clock alone today, else date and clock.
function when(ts) {
  if (!ts) return t("never");
  const d = new Date(ts * 1000);
  const now = new Date();
  const pad = (n) => String(n).padStart(2, "0");
  const clock = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if (d.toDateString() === now.toDateString()) return clock;
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${clock}`;
}

function sizeText(n) {
  for (const unit of ["B", "KB", "MB", "GB"]) {
    if (n < 1024 || unit === "GB") return unit === "B" ? `${n} B` : `${n.toFixed(1)} ${unit}`;
    n /= 1024;
  }
  return "";
}

function artUrl(sandbox, g, slot) {
  // The stored path in the query keeps a changed picture from the cache.
  return `/api/v1/${gamesPath(sandbox, `/${enc(g.id)}/art/${slot}`)}?v=${enc(g.art[slot] || "")}`;
}

// Submits a checks job and follows it; resolves with the job, null when it
// was refused (said through onError).
async function runJob(request, onError) {
  let res;
  try {
    res = await request();
  } catch (err) {
    onError(refusal(err));
    return null;
  }
  try {
    return await api.job(res.job);
  } catch (err) {
    onError(refusal(err));
    return null;
  }
}

// -- list ----------------------------------------------------------------------

function cover(g) {
  if (g.art_slots.includes("grid")) {
    return el("img", { class: "m-cover-img", alt: "", src: artUrl(ui.sandbox, g, "grid") });
  }
  return el("span", { class: "m-cover-name" }, g.name);
}

function tile(g) {
  const conflict = g.saves_status === "conflict";
  const attention = g.status === "path_missing" || conflict || g.problems.length > 0;
  return el("button", {
    type: "button", class: `m-tile${attention ? " warn" : ""}`, "data-focus": true, "data-key": g.id,
    title: g.target, onclick: () => openEditor(g),
  },
  el("span", { class: "m-cover" }, cover(g),
    g.desktop ? el("span", { class: "m-badge" }, t("Desktop")) : null,
    conflict ? el("span", { class: "m-badge warn", title: t("Saves differ: open the game to choose.") }, t("● Conflict")) : null),
  el("span", { class: "m-tile-name" }, g.name),
  el("span", { class: "m-tile-sub muted" }, `${gameKindText(g.kind)} | ${gameStatusText(g.status)}`));
}

function signature() {
  return JSON.stringify([ui.sandbox, ui.games, ui.sandboxes.map((sb) => [sb.name, sb.login]),
    ui.pollError, ui.f.filter.value]);
}

function renderList() {
  const f = ui.f;
  const sig = signature();
  if (sig === ui.sig) return;
  ui.sig = sig;
  const names = ui.sandboxes.map((sb) => sb.name);
  if (Array.from(f.sandbox.options).map((o) => o.value).join("\n") !== names.join("\n")) {
    f.sandbox.replaceChildren(...names.map((n) => el("option", { value: n }, n)));
  }
  f.sandbox.value = ui.sandbox;
  const sb = current();
  f.banner.hidden = !sb || sb.login === "logged_in";
  const needle = f.filter.value.trim().toLowerCase();
  const shown = ui.games.filter((g) => !needle || g.name.toLowerCase().includes(needle));
  const attention = ui.games.filter((g) => g.status === "path_missing"
    || g.saves_status === "conflict").length;
  f.count.textContent = attention
    ? t("{n} games | {k} need attention", { n: ui.games.length, k: attention })
    : t("{n} games", { n: ui.games.length });
  const active = document.activeElement;
  const hadFocus = f.grid.contains(active);
  const key = hadFocus ? active.dataset.key : null;
  f.grid.replaceChildren(...shown.map(tile));
  const others = ui.sandboxes.filter((s) => s.name !== ui.sandbox && s.games && s.games.length);
  f.copyFrom.hidden = !others.length;
  f.empty.hidden = !sb || ui.games.length > 0;
  f.library.hidden = !sb || ui.games.length === 0;
  f.noSandbox.hidden = Boolean(sb) || !ui.state;
  for (const b of [f.add, f.scan, f.takeover]) b.disabled = !sb;
  if (!hadFocus) return;
  const again = focusables(f.grid).find((n) => n.dataset.key === key);
  focus(again || focusables(f.grid)[0] || f.add);
}

function update() {
  const f = ui.f;
  if (!f) return;
  f.status.textContent = ui.pollError || ui.message;
  f.status.className = `m-detail ${ui.pollError || ui.error ? "error" : "muted"}`;
  renderList();
}

async function loadGames() {
  ui.sandboxes = await api.get("sandboxes");
  if (!ui.sandboxes.some((sb) => sb.name === ui.sandbox)) {
    ui.sandbox = ui.sandboxes.length ? ui.sandboxes[0].name : "";
  }
  ui.games = ui.sandbox ? await api.get(gamesPath(ui.sandbox)) : [];
  ui.listedAt = Date.now();
}

async function refresh(force) {
  try {
    ui.state = await api.get("state");
    if (force || ui.state.config_rev !== ui.rev || Date.now() - ui.listedAt >= LIST_MS) {
      await loadGames();
      ui.rev = ui.state.config_rev;
    }
    ui.pollError = "";
  } catch (err) {
    ui.pollError = err.status === 503 ? "" : refusal(err);
  }
  update();
}

// -- save with questions -------------------------------------------------------

// Sends data (POST for a new game, PATCH for gameId) and asks each
// question a 409 confirm_needed names; resolves with the answer, null when
// a question was declined. Other refusals are thrown.
function saveWithQuestions(sandbox, gameId, data, name, given) {
  return withQuestions((confirm) => (gameId === null
    ? api.post(gamesPath(sandbox), { ...data, confirm })
    : api.patch(gamesPath(sandbox, `/${enc(gameId)}`), { ...data, confirm })), name, given);
}

// The header's takeover: a new game's editor, filled from the shortcut;
// its Save writes, as the desktop's Add game with Take over.
async function takeoverNew() {
  if (!ui.sandbox) return;
  const preview = await openTakeover({ sandbox: ui.sandbox });
  if (preview) openEditor(null, preview);
}

// -- editor --------------------------------------------------------------------

function button(text, cls, onclick, attrs) {
  return el("button", { type: "button", class: cls || null, "data-focus": true, onclick, ...attrs }, text);
}

function field(caption, ...controls) {
  return el("label", { class: "m-field" }, el("span", { class: "m-caption" }, caption), ...controls);
}

function textInput(value, attrs) {
  const node = el("input", { type: "text", autocomplete: "off", spellcheck: "false", "data-focus": true,
    ...attrs });
  node.value = value || "";
  return node;
}

function envText(env) {
  return Object.entries(env || {}).map(([k, v]) => `${k}=${v}`).join("\n");
}

function parseEnv(text) {
  const out = {};
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const i = trimmed.indexOf("=");
    if (i < 0) out[trimmed] = "";
    else out[trimmed.slice(0, i).trim()] = trimmed.slice(i + 1);
  }
  return out;
}

function lines(text) {
  return text.split("\n").map((line) => line.trim()).filter(Boolean);
}

// The picture's type by its magic bytes, "" for neither PNG nor JPEG. A
// browser may report no type for a renamed file; the host decides the same
// way.
async function imageType(file) {
  const head = new Uint8Array(await file.slice(0, 8).arrayBuffer());
  const png = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
  if (png.every((b, i) => head[i] === b)) return "image/png";
  if (head[0] === 0xff && head[1] === 0xd8 && head[2] === 0xff) return "image/jpeg";
  return "";
}

function slotLabel(slot) {
  switch (slot) {
    case "grid": return t("Cover 2:3");
    case "wide": return t("Wide 92:43");
    case "hero": return t("Hero 96:31");
    case "logo": return t("Logo");
    case "icon": return t("Icon");
    default: return slot;
  }
}

function ownState(o) {
  if (o.not_regular) return [t("not applied, a link or a folder on the desktop"), "warn"];
  if (o.desktop_missing) return [t("gone on the desktop"), "warn"];
  if (o.copied) return [t("changed {date}", { date: when(o.copied) }), "muted"];
  return [t("not copied yet"), "muted"];
}

function snapshotText(s, sandbox) {
  if (!s.side) return s.name;
  const side = s.side === "host" ? t("Host") : sandbox;
  if (s.held) return t("{side}, kept for the open conflict", { side });
  if (s.reason === "conflict") return t("{side}, at a conflict", { side });
  if (s.reason === "sync") return t("{side}, before it was overwritten", { side });
  if (s.reason === "restore") return t("{side}, before a restore", { side });
  return `${side}, ${s.reason}`;
}

// The game editor; orig null adds a game. filled: a takeover preview
// (openTakeover) the form starts filled with.
function openEditor(orig, filled = null) {
  const sandbox = ui.sandbox;
  const isNew = orig === null;
  const g = orig || { id: "", name: "", kind: "proton", target: "", args: "", workdir: "", env: {},
    compat_tool: "", prefix: "", mounts: [], art: {}, host_lock: "", autostart: false, saves: [],
    shared_prefix: "", desktop_appid: 0, own_files: [], own: [], art_slots: [], mo2: null,
    problems: [], status: "" };
  const from = document.activeElement && document.activeElement.dataset
    ? document.activeElement.dataset.key : null;
  let layer = null;
  // Fields without a control of their own; a takeover fills them.
  let sharedPrefix = g.shared_prefix || "";
  let desktopAppid = g.desktop_appid || 0;
  let keptSaves = g.saves;
  // Answered Yes while filling: Save sends it confirmed (the desktop's
  // library_rw_pending).
  let libraryRwPending = false;
  const art = { ...g.art };
  let ownFiles = [...g.own_files];

  const name = textInput(g.name, { maxlength: String(NAME_MAX), required: true });
  const kind = el("select", { "data-focus": true },
    KINDS.map((k) => el("option", { value: k }, gameKindText(k))));
  kind.value = g.kind;
  const target = textInput(g.target, { "aria-label": t("Start file") });
  const browseTarget = button(t("Browse …"), "", async () => {
    const path = await pickPath({ title: t("Start file"), kind: "file", start: dirOf(target.value) });
    if (path) {
      target.value = path;
      if (!name.value.trim()) name.value = path.split("/").slice(-2, -1)[0] || "";
      sync();
      followMo2();
    }
  });
  const args = textInput(g.args, { "aria-label": t("Arguments") });

  // MO2's starts for the start file as typed: the host reads its ini.
  const mo2 = el("select", { "data-focus": true, "aria-label": t("Starts") });
  let mo2Now = null;
  let mo2Timer = 0;
  let mo2Asked = 0;
  function renderMo2(info) {
    mo2Now = info;
    if (!info) {
      mo2.replaceChildren();
      return;
    }
    const titles = [...info.titles];
    if (info.start && !titles.includes(info.start)) titles.unshift(info.start);
    mo2.replaceChildren(...titles.map((title) => el("option", { value: title }, title)),
      el("option", { value: "" }, t("MO2 window")));
    mo2.value = info.start;
  }
  async function loadMo2() {
    mo2Asked += 1;
    const mine = mo2Asked;
    const q = new URLSearchParams({ target: target.value.trim(), args: args.value });
    let info = null;
    try {
      info = (await api.get(`sandboxes/${enc(sandbox)}/mo2?${q}`)).mo2;
    } catch {
      info = null;
    }
    if (mine !== mo2Asked) return;
    renderMo2(info);
    sync();
  }
  function followMo2() {
    clearTimeout(mo2Timer);
    mo2Timer = setTimeout(loadMo2, MO2_DELAY_MS);
  }
  renderMo2(g.mo2);
  target.addEventListener("input", followMo2);
  args.addEventListener("change", followMo2);
  const mo2Field = field(t("Starts"), mo2);

  const workdir = textInput(g.workdir, { "aria-label": t("Working folder"), placeholder: t("folder of the start file") });
  const browseWorkdir = button(t("Browse …"), "", async () => {
    const path = await pickPath({ title: t("Working folder"), kind: "dir", start: workdir.value || dirOf(target.value) });
    if (path) workdir.value = path;
  });
  const tool = textInput(g.compat_tool, { "aria-label": t("Compat tool"), placeholder: t("Sandbox default") });
  const toolField = field(t("Compat tool"), tool);
  const takeoverNote = el("p", { class: "muted", role: "status", hidden: true });
  const takeoverField = el("div", { class: "m-panel" },
    el("div", { class: "m-actions" }, button(t("Take over from the desktop …"), "", async () => {
      const preview = await openTakeover({ sandbox, gameId: isNew ? "" : g.id, target: target.value.trim() });
      if (preview) fill(preview);
    })),
    takeoverNote);
  const prefix = textInput(g.prefix, { "aria-label": t("Wine prefix") });
  const browsePrefix = button(t("Browse …"), "", async () => {
    const path = await pickPath({ title: t("Wine prefix"), kind: "dir", start: prefix.value });
    if (path) prefix.value = path;
  });
  const prefixField = el("div", { class: "m-field" }, el("span", { class: "m-caption" }, t("Wine prefix")),
    el("div", { class: "m-row" }, prefix, browsePrefix));

  const env = el("textarea", { rows: "3", "data-focus": true, spellcheck: "false",
    placeholder: "DXVK_HUD=fps", "aria-label": t("Environment") });
  env.value = envText(g.env);
  const mounts = el("textarea", { rows: "3", "data-focus": true, spellcheck: "false",
    placeholder: "/opt/games/example\n/opt/games/example/data:rw", "aria-label": t("Folders in the session") });
  mounts.value = (g.mounts || []).join("\n");
  const addFolder = button(t("Add folder …"), "", async () => {
    const path = await pickPath({ title: t("Add folder …"), kind: "dir", start: dirOf(target.value) });
    if (path) mounts.value = [...lines(mounts.value), path].join("\n");
  });
  const lock = textInput(g.host_lock, { "aria-label": t("Warn if this runs on the desktop"),
    placeholder: t("process pattern (regex), e.g. [g]ame[.]exe") });
  const autostart = el("input", { type: "checkbox", "data-focus": true, checked: g.autostart });

  // takeover: shared prefix and own copies
  const sharedPath = el("span", { class: "mono m-wrap" }, sharedPrefix);
  const shared = el("div", { class: "m-panel m-sub-card" },
    el("h3", {}, t("Taken over from the desktop")),
    el("div", { class: "m-field" }, el("span", { class: "m-caption" }, t("Shared prefix")),
      sharedPath,
      el("span", { class: "muted" }, t("(the desktop's, used in place)"))),
    el("p", { class: "warn" }, t("Never run it on both sides at once.")),
    el("div", { class: "m-actions" }, button(t("Detach"), "", async () => {
      const yes = await ask(t("Detach the shared prefix"),
        [t("The sandbox then starts an empty prefix of its own.")], [[t("Detach"), "yes", true]]);
      if (yes !== "yes") return;
      // The host drops the desktop mark with the prefix.
      sharedPrefix = "";
      desktopAppid = g.desktop_appid || 0;
      sync();
    })));
  const ownRows = el("div", { class: "m-panel" });
  // The host checks the file against the form as it stands (the desktop's
  // Add file); Save stores the list.
  const addOwn = button(t("Add file …"), "", async () => {
    const path = await pickPath({ title: t("Add file …"), kind: "file", start: dirOf(target.value) });
    if (!path) return;
    try {
      const res = await api.post(gamesPath(sandbox, "/own-add"),
        { id: isNew ? "" : g.id, game: values(), path });
      ownFiles = [...ownFiles, res.line];
      errors.replaceChildren();
      renderOwn();
    } catch (err) {
      errors.replaceChildren(el("p", {}, err && err.code === "invalid" && err.fields.path
        ? err.fields.path : refusal(err)));
    }
  }, { "data-key": "own-add" });
  const own = el("div", { class: "m-panel m-sub-card" },
    el("h3", {}, t("Own copies in this sandbox")), ownRows,
    el("div", { class: "m-actions" }, addOwn),
    el("p", { class: "muted" }, t("Used instead of the desktop files from the next session start.")));

  // A folder the session shares live, as the form stands: the umu prefix,
  // the shared prefix or a :rw folder (games.game_mount_rows). Only a file
  // in one gets an own copy, so the panel shows with one or with a file
  // listed, like the desktop's.
  function sharesLive() {
    return (kind.value === "umu" && Boolean(prefix.value.trim())) || Boolean(sharedPrefix)
      || lines(mounts.value).some((line) => line.endsWith(":rw"));
  }

  function showOwn() {
    own.hidden = !ownFiles.length && !sharesLive();
  }

  function renderOwn() {
    const states = new Map((g.own || []).map((o) => [o.path, o]));
    ownRows.replaceChildren(...ownFiles.map((line) => {
      const o = states.get(line) || (g.own || []).find((x) => x.host === line) || null;
      const [text, cls] = o ? ownState(o) : [t("Save the game first"), "muted"];
      const reset = button(t("Reset from desktop"), "", async () => {
        const yes = await ask(t("Reset from desktop"), [t("Copy the desktop's {name} over this sandbox's copy? The sandbox's changes to it are lost.",
          { name: line.split("/").pop() })], [[t("Reset"), "yes", true]]);
        if (yes !== "yes") return;
        try {
          const state = await api.post(gamesPath(sandbox, `/${enc(g.id)}/own-reset`), { path: o.host });
          g.own = g.own.map((x) => (x.host === state.host ? state : x));
          renderOwn();
        } catch (err) {
          errors.replaceChildren(el("p", {}, refusal(err)));
        }
      });
      reset.disabled = !o || !o.live || o.desktop_missing || o.not_regular;
      const edit = button(t("Edit"), "", async () => {
        const state = await openOwnEditor({ sandbox, gameId: g.id, host: o.host, max: OWN_TEXT_MAX,
          onError: (msg) => errors.replaceChildren(el("p", {}, msg)) });
        if (!state) return;
        g.own = g.own.map((x) => (x.host === state.host ? state : x));
        renderOwn();
      });
      edit.disabled = !o || !o.live || o.not_regular || (!o.copied && o.desktop_missing);
      const drop = button("✕", "", async () => {
        const yes = await ask(t("Remove own copy"), [t("Remove {name} from the own copies? Save deletes this sandbox's copy; the desktop file stays.",
          { name: line.split("/").pop() })], [[t("Remove"), "yes", true]]);
        if (yes !== "yes") return;
        ownFiles = ownFiles.filter((x) => x !== line);
        renderOwn();
      }, { "aria-label": t("Remove own copy"), title: t("Remove own copy") });
      return el("div", { class: "m-own-row" },
        el("span", { class: "mono m-ellipsis", title: o ? o.host : line }, line),
        el("span", { class: cls }, text), edit, reset, drop);
    }));
    showOwn();
  }

  // artwork
  const artRows = el("div", { class: "m-panel" });
  const fileInput = el("input", { type: "file", accept: "image/png,image/jpeg", hidden: true });
  let uploadSlot = "";
  // Slots holding an upload: the host stages it, Save stores it, Cancel
  // leaves the stored picture as it was. uploaded: an upload happened in
  // this editor, so closing without Save has staged files to drop even
  // when Clear or Pick took the slot back.
  const staged = new Set();
  let uploaded = false;
  fileInput.addEventListener("change", async () => {
    const file = fileInput.files && fileInput.files[0];
    fileInput.value = "";
    if (!file || !uploadSlot) return;
    if (file.size > UPLOAD_MAX) {
      errors.replaceChildren(el("p", {}, t("This picture is larger than {size}.",
        { size: sizeText(UPLOAD_MAX) })));
      return;
    }
    try {
      const type = await imageType(file);
      if (!type) {
        errors.replaceChildren(el("p", {}, t("This file is no PNG or JPEG picture.")));
        return;
      }
      const res = await api.upload(gamesPath(sandbox, `/${enc(g.id)}/art/${uploadSlot}`), file, type);
      art[uploadSlot] = res.path;
      staged.add(uploadSlot);
      uploaded = true;
      renderArt();
    } catch (err) {
      errors.replaceChildren(...fieldErrors(err).map((msg) => el("p", {}, msg)));
    }
  });

  function renderArt() {
    artRows.replaceChildren(...SLOTS.map((slot) => {
      const path = art[slot] || "";
      const served = !isNew && path === (g.art[slot] || "") && g.art_slots.includes(slot);
      const upload = button(t("Upload …"), "", () => {
        uploadSlot = slot;
        fileInput.click();
      });
      upload.disabled = isNew;
      upload.title = isNew ? t("Save the game first") : t("Up to {size}", { size: sizeText(UPLOAD_MAX) });
      const pick = button(t("Pick …"), "", async () => {
        const chosen = await pickPath({ title: slotLabel(slot), kind: "file", accept: IMAGES,
          start: dirOf(path || target.value) });
        if (chosen) {
          art[slot] = chosen;
          staged.delete(slot);
          renderArt();
        }
      });
      const clearArt = button(t("Clear"), "", () => {
        delete art[slot];
        staged.delete(slot);
        renderArt();
      });
      clearArt.disabled = !path;
      return el("div", { class: "m-art-row" },
        el("span", { class: "m-caption" }, slotLabel(slot)),
        served ? el("img", { class: "m-art-thumb", alt: "", src: artUrl(sandbox, g, slot) })
          : el("span", { class: "m-art-thumb" }),
        staged.has(slot)
          ? el("span", { class: "muted m-ellipsis", title: path },
            t("Uploaded, stored with Save"))
          : el("span", { class: "mono m-ellipsis", title: path }, path || t("none")),
        upload, pick, clearArt);
    }));
  }

  // save folders
  const pairRows = el("div", { class: "m-panel" });
  let pairs = (g.saves || []).map((p) => ({ host: p.host || "", sandbox: p.sandbox || "" }));
  let selectedPair = -1;
  const addPair = button(t("Add folder pair"), "", () => {
    pairs.push({ host: "", sandbox: "" });
    selectedPair = pairs.length - 1;
    renderPairs();
  });
  const findSaves = button(t("Find save folder …"), "", () => openSaveScan());
  const savesLocked = el("p", { class: "muted" }, t("Shared prefix: the saves are the desktop's, no sync."));
  const savesState = el("div", { class: "m-panel" });

  function renderPairs() {
    pairRows.replaceChildren(...pairs.map((pair, i) => {
      const host = textInput(pair.host, { "aria-label": t("Host folder"), placeholder: t("Host folder") });
      const inside = textInput(pair.sandbox, { "aria-label": t("Path in the session"),
        placeholder: t("derived from the host folder") });
      host.addEventListener("input", () => { pair.host = host.value; });
      inside.addEventListener("input", () => { pair.sandbox = inside.value; });
      for (const node of [host, inside]) node.addEventListener("focus", () => { selectedPair = i; });
      const browse = button(t("Browse …"), "", async () => {
        const path = await pickPath({ title: t("Save folder on the host"), kind: "dir", start: pair.host });
        if (path) {
          pair.host = path;
          host.value = path;
        }
      });
      const drop = button("✕", "", () => {
        pairs = pairs.filter((p) => p !== pair);
        selectedPair = -1;
        renderPairs();
      }, { "aria-label": t("Remove folder pair"), title: t("Remove folder pair") });
      return el("div", { class: `m-pair-row${i === selectedPair ? " m-selected" : ""}` },
        el("div", { class: "m-row" }, host, browse, drop), inside);
    }));
  }

  async function loadSaves() {
    if (isNew || !g.saves.length) {
      savesState.replaceChildren();
      return;
    }
    let st;
    try {
      st = await api.get(gamesPath(sandbox, `/${enc(g.id)}/saves`));
    } catch (err) {
      savesState.replaceChildren(el("p", { class: "error" }, refusal(err)));
      return;
    }
    renderSavesState(st);
  }

  async function savesAction(action, arg) {
    savesState.querySelectorAll("button").forEach((b) => { b.disabled = true; });
    let msg = "";
    try {
      msg = (await api.post(gamesPath(sandbox, `/${enc(g.id)}/saves`), { action, arg })).message;
    } catch (err) {
      msg = refusal(err);
    }
    await loadSaves();
    if (msg) savesState.append(el("p", { class: "muted" }, msg));
  }

  function renderSavesState(st) {
    const out = [];
    const sideName = (side) => (side === "host" ? t("host") : sandbox);
    if (st.status === "conflict") {
      const cs = Object.values(st.conflicts || {});
      const hostT = Math.max(0, ...cs.map((c) => c.host_mtime || 0));
      const sbT = Math.max(0, ...cs.map((c) => c.sandbox_mtime || 0));
      out.push(el("p", { class: "warn" }, t("● Conflict")),
        el("p", {}, t("Saves differ: host {host} | {sandbox} {time}",
          { host: when(hostT), sandbox, time: when(sbT) })));
      if (st.pending_resolution) {
        out.push(el("p", { class: "muted" }, t("Keeping {side} at the next session start.",
          { side: sideName(st.pending_resolution) })));
      }
      out.push(el("div", { class: "m-actions" },
        button(t("Keep host"), "", () => savesAction("resolve", "host")),
        button(t("Keep {sandbox}", { sandbox }), "", () => savesAction("resolve", "sandbox"))));
    } else if (st.status === "synced") {
      out.push(el("p", { class: "ok" }, t("Synced {time}", { time: when(st.last_sync) })));
    } else {
      out.push(el("p", { class: "muted" }, t("Not synced yet")));
    }
    if (st.pending_resolution && st.status !== "conflict") {
      out.push(el("p", { class: "muted" }, t("Pending: keep {side} at the next session start",
        { side: sideName(st.pending_resolution) })));
    }
    const running = st.running;
    if (running && running.failed_at) {
      out.push(el("p", { class: "warn" }, t("The sync after the game ended failed: {error}",
        { error: running.error || "" })));
    } else if (running) {
      out.push(el("p", { class: "muted" }, t("Running in the session since {time}", { time: when(running.since) })));
    }
    st.pairs.forEach((p, i) => {
      if (p.missing === "create") {
        out.push(el("p", { class: "muted" }, t("Save folder {n}: {path} is created at the next session start",
          { n: i + 1, path: p.host })));
      } else if (p.missing === "pending") {
        out.push(el("p", { class: "muted" }, t("Pending: save folder {n} waits for its Wine prefix on the host (no drive_c yet)",
          { n: i + 1 })));
      } else if (p.missing) {
        out.push(el("p", { class: "warn" }, t("Save folder {n}: {path} {reason}", { n: i + 1, path: p.host, reason: p.reason })));
      }
    });
    for (const problem of st.problems) out.push(el("p", { class: "warn" }, problem));
    out.push(el("div", { class: "m-actions" }, button(t("Sync now"), "", () => savesAction("sync", ""))));
    if (st.snapshots.length) {
      out.push(el("h3", {}, t("Snapshots")));
      for (const s of st.snapshots) {
        const restore = button(t("Restore"), "", async () => {
          const target = s.side === "host" ? t("host") : sandbox;
          const yes = await ask(t("Restore snapshot"), [t("Restore the snapshot of {when} into {side}? The current state there goes into a snapshot first.",
            { when: when(s.when), side: target })], [[t("Restore"), "yes", true]]);
          if (yes === "yes") savesAction("restore", s.name);
        });
        restore.disabled = !s.side;
        out.push(el("div", { class: "m-row" },
          el("span", { class: "m-snap-when", title: s.name }, s.when ? when(s.when) : s.name),
          el("span", { class: "muted m-grow" }, snapshotText(s, sandbox)), restore));
      }
    }
    savesState.replaceChildren(...out);
  }

  // save folder search
  function openSaveScan() {
    let scanLayer = null;
    const prefixPick = el("select", { "data-focus": true, "aria-label": t("Prefix to scan") },
      el("option", { value: "" }, t("This game's prefix")));
    const other = button(t("Other prefix …"), "", async () => {
      const path = await pickPath({ title: t("Wine prefix"), kind: "dir" });
      if (!path) return;
      prefixPick.append(el("option", { value: path }, path));
      prefixPick.value = path;
      scan();
    });
    const note = el("p", { class: "muted", role: "status" });
    const rows = el("div", { class: "m-pick-list" });

    async function scan() {
      note.textContent = t("Scanning …");
      rows.replaceChildren();
      const job = await runJob(() => api.post(gamesPath(sandbox, `/${enc(g.id)}/save-candidates`),
        { prefix: prefixPick.value }), (msg) => { note.textContent = msg; });
      if (!job) return;
      if (job.state !== JOB_DONE) {
        note.textContent = t("Scan failed: {msg}", { msg: job.error });
        return;
      }
      const found = job.result;
      note.textContent = found.length ? "" : (prefixPick.value
        ? t("No folder with files in this prefix's user folders.")
        : t("No Wine prefix yet, the first start creates it. Use Other prefix … or set the folders by hand."));
      rows.replaceChildren(...found.map((c) => button(
        `${c.rel}   ${c.files} | ${sizeText(c.size)} | ${when(c.newest)}`, "m-pick-item", () => {
          let pair = selectedPair >= 0 ? pairs[selectedPair] : null;
          if (!pair) {
            pair = { host: "", sandbox: "" };
            pairs.push(pair);
            selectedPair = pairs.length - 1;
          }
          if (c.host) pair.host = c.host;
          pair.sandbox = c.sandbox;
          renderPairs();
          closeDialog(scanLayer);
        })));
    }

    prefixPick.addEventListener("change", scan);
    scanLayer = openDialog([
      el("h2", {}, t("Find save folder: {name}", { name: g.name || g.id })),
      el("div", { class: "m-row" }, prefixPick, other),
      note, rows,
      el("div", { class: "m-actions" }, el("button", { type: "button", "data-focus": true, "data-back": true,
        onclick: () => closeDialog(scanLayer) }, t("Cancel")))]);
    scanLayer.node.querySelector(".m-dialog-box").classList.add("m-dialog-wide");
    scan();
  }

  const errors = el("div", { class: "error", role: "alert" });
  const problems = el("div", { class: "m-panel" }, g.problems.map((p) => el("p", { class: "warn" }, p)));

  function sync() {
    const k = kind.value;
    toolField.hidden = k !== "proton";
    prefixField.hidden = k !== "umu";
    const sharedOn = Boolean(sharedPrefix);
    sharedPath.textContent = sharedPrefix;
    shared.hidden = !sharedOn;
    mo2Field.hidden = !mo2Now || k !== "proton";
    takeoverField.hidden = k !== "proton";
    const locked = sharedOn && k === "proton";
    savesLocked.hidden = !locked;
    for (const node of [pairRows, addPair, findSaves]) node.hidden = locked;
    findSaves.disabled = k === "native" || isNew;
    showOwn();
  }
  kind.addEventListener("change", sync);
  target.addEventListener("input", sync);
  prefix.addEventListener("input", showOwn);
  mounts.addEventListener("input", showOwn);

  // Fills the form from a takeover preview: every field but autostart (the
  // form's stays), as the desktop's apply_takeover. Nothing is written
  // until Save. An official Proton asks for library_rw first; No fills
  // nothing.
  async function fill(preview) {
    const e = preview.entry;
    if (preview.needs_library_rw) {
      const [title, text] = confirmQuestion("library_rw", {}, e.name);
      if (await ask(title, [text], [[t("Yes"), "yes", true]]) !== "yes") {
        showTakeoverNote(t("Not taken over: an overlay sandbox cannot share an official Proton prefix."));
        return;
      }
    }
    libraryRwPending = preview.needs_library_rw;
    name.value = e.name;
    kind.value = e.kind;
    target.value = e.target;
    args.value = e.args;
    workdir.value = e.workdir;
    tool.value = e.compat_tool;
    prefix.value = e.prefix;
    env.value = envText(e.env);
    mounts.value = e.mounts.join("\n");
    lock.value = e.host_lock;
    for (const slot of Object.keys(art)) delete art[slot];
    Object.assign(art, e.art);
    staged.clear();
    ownFiles = [...e.own_files];
    pairs = e.saves.map((p) => ({ host: p.host || "", sandbox: p.sandbox || "" }));
    keptSaves = e.saves;
    selectedPair = -1;
    sharedPrefix = e.shared_prefix;
    desktopAppid = e.desktop_appid;
    renderOwn();
    renderArt();
    renderPairs();
    sync();
    loadMo2();
    showTakeoverNote(libraryRwPending
      ? t("Filled from the desktop shortcut. Save keeps it and switches this sandbox to library_rw.")
      : t("Filled from the desktop shortcut. Save keeps it."));
  }

  function showTakeoverNote(text) {
    takeoverNote.textContent = text;
    takeoverNote.hidden = !text;
  }

  function values() {
    const k = kind.value;
    const out = {
      name: name.value.trim(),
      kind: k,
      target: target.value.trim(),
      args: args.value.trim(),
      workdir: workdir.value.trim(),
      compat_tool: k === "proton" ? tool.value.trim() : "",
      prefix: k === "umu" ? prefix.value.trim() : "",
      env: parseEnv(env.value),
      mounts: lines(mounts.value),
      host_lock: lock.value.trim(),
      autostart: autostart.checked,
      art: { ...art },
      own_files: ownFiles,
    };
    // A shared prefix locks the pairs: the saves are the desktop's.
    out.saves = !savesLocked.hidden ? keptSaves : pairs.filter((p) => p.host.trim() || p.sandbox.trim())
      .map((p) => (p.sandbox.trim() ? { host: p.host.trim(), sandbox: p.sandbox.trim() }
        : { host: p.host.trim() }));
    out.shared_prefix = sharedPrefix;
    out.desktop_appid = desktopAppid;
    if (!mo2Field.hidden && mo2.value !== mo2Now.start) out.mo2_start = mo2.value;
    return out;
  }

  // Only what changed: a field the page does not show keeps its value.
  function changed(data) {
    if (isNew) return data;
    const out = {};
    for (const [key, value] of Object.entries(data)) {
      if (key === "mo2_start" || JSON.stringify(value) !== JSON.stringify(g[key])) out[key] = value;
    }
    return out;
  }

  let saving = false;
  let saved = false;
  async function save() {
    if (saving) return;
    saving = true;
    errors.replaceChildren();
    const data = values();
    if (!data.name || !data.target) {
      errors.replaceChildren(el("p", {}, t("A game needs a name and a start file.")));
      saving = false;
      return;
    }
    let res;
    try {
      res = await saveWithQuestions(sandbox, isNew ? null : g.id, changed(data), data.name,
        libraryRwPending ? ["library_rw"] : []);
    } catch (err) {
      errors.replaceChildren(...fieldErrors(err).map((msg) => el("p", {}, msg)));
      return;
    } finally {
      saving = false;
    }
    if (res === null) return;
    saved = true;
    closeDialog(layer);
    const notes = [t("Saved. Applied at the next session start.")];
    if (res.library_rw) notes.push(t("This sandbox now writes game updates to the host library (library_rw)."));
    for (const msg of res.own_errors || []) notes.push(msg);
    say(notes.join(" "), Boolean((res.own_errors || []).length));
    await refresh(true);
  }

  async function remove() {
    const yes = await ask(t("Remove game"), [t("Remove '{name}' from this sandbox? Game files stay.",
      { name: g.name })], [[t("Remove"), "yes", true]]);
    if (yes !== "yes") return;
    try {
      const res = await api.del(gamesPath(sandbox, `/${enc(g.id)}`));
      closeDialog(layer);
      say(res.own_error ? res.own_error : t("'{name}' removed.", { name: g.name }), Boolean(res.own_error));
    } catch (err) {
      errors.replaceChildren(el("p", {}, refusal(err)));
      return;
    }
    await refresh(true);
  }

  async function copyTo() {
    const others = ui.sandboxes.filter((s) => s.name !== sandbox);
    if (!others.length) {
      errors.replaceChildren(el("p", {}, t("There is no other sandbox.")));
      return;
    }
    const to = await ask(t("Copy to sandbox"), [t("Copy '{name}' to:", { name: g.name })],
      others.map((s, i) => [s.name, s.name, i === 0]));
    if (!to) return;
    await copyGames(sandbox, [g.id], to);
  }

  const status = g.status ? el("p", { class: "muted" }, gameStatusText(g.status)) : null;
  const form = el("form", { class: "m-form", onsubmit: (event) => {
    event.preventDefault();
    save();
  } },
  status,
  field(t("Name"), name),
  field(t("Kind"), kind),
  el("div", { class: "m-field" }, el("span", { class: "m-caption" }, t("Start file")),
    el("div", { class: "m-row" }, target, browseTarget)),
  field(t("Arguments"), args),
  mo2Field,
  el("div", { class: "m-field" }, el("span", { class: "m-caption" }, t("Working folder")),
    el("div", { class: "m-row" }, workdir, browseWorkdir)),
  toolField,
  takeoverField,
  prefixField,
  el("label", { class: "m-check" }, autostart, t("Start with the session")),
  problems,
  shared,
  own,
  el("h3", {}, t("Folders in the session")),
  mounts,
  el("p", { class: "muted" }, t("Start file, working folder and prefix are mounted already. One folder per line; ':rw' to write.")),
  el("div", { class: "m-actions" }, addFolder),
  field(t("Environment"), env),
  field(t("Warn if this runs on the desktop"), lock),
  el("h3", {}, t("Artwork")),
  artRows,
  fileInput,
  el("h3", {}, t("Saves")),
  savesLocked,
  pairRows,
  el("div", { class: "m-actions" }, addPair, findSaves),
  savesState,
  errors,
  el("div", { class: "m-actions" },
    el("button", { type: "submit", class: "primary", "data-focus": true }, t("Save")),
    isNew ? null : button(t("Copy to sandbox …"), "", copyTo),
    isNew ? null : button(t("Remove"), "danger", remove),
    el("button", { type: "button", "data-focus": true, "data-back": true,
      onclick: () => closeDialog(layer) }, t("Cancel"))));

  renderOwn();
  renderArt();
  renderPairs();
  sync();
  layer = openDialog([el("h2", {}, isNew ? t("Add game") : g.name), form]);
  layer.node.querySelector(".m-dialog-box").classList.add("m-dialog-wide");
  layer.cleanup.push(() => setTimeout(() => refocus(from), 0));
  // Closed without Save: the host drops the uploads staged for this editor.
  layer.cleanup.push(() => {
    clearTimeout(mo2Timer);
    if (!saved && uploaded) api.del(gamesPath(sandbox, `/${enc(g.id)}/art`)).catch(() => {});
  });
  loadSaves();
  if (filled) fill(filled);
}

function dirOf(path) {
  const p = (path || "").trim();
  const i = p.lastIndexOf("/");
  return i > 0 ? p.slice(0, i) : "";
}

function refocus(key) {
  const active = document.activeElement;
  if (!ui.f || (active && active !== document.body)) return;
  const items = focusables(ui.f.grid);
  focus(items.find((n) => n.dataset.key === key) || items[0] || ui.f.add);
}

// -- copy ----------------------------------------------------------------------

async function copyGames(src, ids, to) {
  let res;
  try {
    res = await api.post(gamesPath(src, "/copy"), { ids, to });
  } catch (err) {
    say(refusal(err), true);
    return;
  }
  const notes = [];
  if (res.copied.length) notes.push(t("{n} game(s) copied to {sandbox}.", { n: res.copied.length, sandbox: to }));
  const refused = res.skipped.filter((s) => s.code === "library_rw").map((s) => s.id);
  if (refused.length) {
    notes.push(t("Not copied: {names}. An overlay sandbox cannot share an official Proton prefix; switch {sandbox} to library_rw first.",
      { names: refused.join(", "), sandbox: to }));
  }
  for (const s of res.skipped.filter((x) => x.code !== "library_rw")) notes.push(s.detail);
  say(notes.join(" "), res.skipped.length > 0);
  await refresh(true);
}

async function copyFrom() {
  const others = ui.sandboxes.filter((s) => s.name !== ui.sandbox && s.games && s.games.length);
  if (!others.length) return;
  const src = others.length === 1 ? others[0].name
    : await ask(t("Copy games"), [t("Copy from:")], others.map((s, i) => [s.name, s.name, i === 0]));
  if (!src) return;
  const from = ui.sandboxes.find((s) => s.name === src);
  await copyGames(src, from.games.map((g) => g.id), ui.sandbox);
}

// -- scan ----------------------------------------------------------------------

function scanHint(s) {
  if (s.present) return t("Already in this sandbox");
  if (s.ignored) return t("Nothing to start found");
  const parts = [];
  if (s.cover) parts.push(t("Cover in folder"));
  if (s.more_exe) parts.push(t("{n} more exe", { n: s.more_exe }));
  if (s.linux_build) parts.push(t("Also a Linux build here"));
  if (s.installer) parts.push(t("Looks like an installer"));
  return parts.join(" | ");
}

// A row matched to a desktop shortcut: its state, or the takeover when the
// row starts with the shortcut's exe (the host lists it first).
function desktopHint(desk) {
  if (desk.state !== "ready") return t("Desktop shortcut: {state}", { state: stateText(desk) });
  return desk.needs_library_rw ? t("Desktop shortcut: take over (needs library_rw)")
    : t("Desktop shortcut: take over");
}

async function openScan() {
  const sandbox = ui.sandbox;
  let layer = null;
  let dirs = [];
  let found = [];
  let busy = false;
  const chips = el("div", { class: "m-row" });
  const note = el("p", { class: "muted", role: "status" });
  const rows = el("div", { class: "m-scan" });
  const showIgnored = el("input", { type: "checkbox", "data-focus": true });
  const addButton = el("button", { type: "button", class: "primary", "data-focus": true, onclick: () => add() });
  let picks = [];

  async function saveDirs(next) {
    try {
      dirs = (await api.patch("settings", { game_dirs: next })).game_dirs;
    } catch (err) {
      note.textContent = refusal(err);
      return;
    }
    renderChips();
    scan();
  }

  function renderChips() {
    chips.replaceChildren(el("span", { class: "m-caption" }, t("Folders:")),
      ...dirs.map((d) => button(`${d}  ✕`, "", () => saveDirs(dirs.filter((x) => x !== d)),
        { "aria-label": t("Remove folder {path}", { path: d }), title: t("Remove this folder from the scan") })),
      button(t("+ Folder"), "", async () => {
        const path = await pickPath({ title: t("Folder with games"), kind: "dir" });
        if (path && !dirs.includes(path)) saveDirs([...dirs, path]);
      }));
  }

  function count() {
    const n = picks.filter((p) => p.check.checked).length;
    addButton.textContent = t("Add {n} game(s)", { n });
    addButton.disabled = n === 0 || busy;
  }

  function renderRows() {
    picks = [];
    const shown = found.filter((s) => showIgnored.checked || !s.ignored);
    rows.replaceChildren(...shown.map((s) => {
      const usable = !s.present && !s.ignored;
      const desk = usable ? s.desktop : null;
      const ready = Boolean(desk) && desk.state === "ready";
      // A refused takeover starts unchecked: checked, it is a plain entry.
      const check = el("input", { type: "checkbox", "data-focus": true,
        checked: usable && (desk ? ready : !s.installer),
        disabled: !usable, "aria-label": s.name, onchange: count });
      const nameInput = textInput(ready ? desk.name : s.name,
        { maxlength: String(NAME_MAX), "aria-label": t("Name"), disabled: !usable });
      const start = el("select", { "data-focus": true, "aria-label": t("Starts with"), disabled: !usable },
        s.candidates.map((c, i) => el("option", { value: String(i) }, c.label)));
      const kind = el("select", { "data-focus": true, "aria-label": t("Kind"), disabled: !usable },
        KINDS.map((k) => el("option", { value: k }, gameKindText(k))));
      const hint = el("span", { class: "muted m-scan-hint" });
      const pick = { s, check, nameInput, start, kind, hint, takes: () => ready && start.value === "0" };
      function show() {
        if (s.candidates.length) kind.value = s.candidates[Number(start.value)].kind;
        // A takeover runs the shortcut's Proton: its kind is fixed.
        kind.disabled = !usable || pick.takes();
        hint.textContent = desk && (!ready || pick.takes()) ? desktopHint(desk) : scanHint(s);
      }
      start.addEventListener("change", show);
      show();
      if (usable) picks.push(pick);
      return el("div", { class: `m-scan-row${usable ? "" : " muted"}` }, check, nameInput, start, kind, hint);
    }));
    count();
  }

  async function scan() {
    if (!dirs.length) {
      found = [];
      renderRows();
      note.textContent = t("Add a folder that holds your games.");
      return;
    }
    note.textContent = t("Scanning …");
    busy = true;
    count();
    const job = await runJob(() => api.post("games/scan", { dirs, sandbox }),
      (msg) => { note.textContent = msg; });
    busy = false;
    if (!job) {
      count();
      return;
    }
    if (job.state !== JOB_DONE) {
      note.textContent = t("Scan failed: {msg}", { msg: job.error });
      count();
      return;
    }
    found = job.result;
    note.textContent = t("{n} folder(s) found.", { n: found.length });
    renderRows();
  }

  // Adds the checked rows. Takeovers of an official Proton ask for
  // library_rw once; No unchecks those rows and adds nothing, as the
  // desktop scan.
  async function add() {
    const chosen = picks.filter((p) => p.check.checked);
    const takes = chosen.filter((p) => p.takes());
    const label = (p) => p.nameInput.value.trim() || p.s.desktop.name;
    const need = takes.filter((p) => p.s.desktop.needs_library_rw);
    if (need.length) {
      const yes = await ask(t("Take over from the desktop"), [
        t("Official Proton: {names}. Switch this sandbox to library_rw?", { names: need.map(label).join(", ") })],
      [[t("Yes"), "yes", true]]);
      if (yes !== "yes") {
        for (const p of need) {
          p.check.checked = false;
          p.hint.textContent = t("Not taken over: an overlay sandbox cannot share an official Proton prefix.");
        }
        count();
        return;
      }
    }
    if (takes.length) {
      const names = takes.map(label).join(", ");
      const yes = await ask(t("Take over from the desktop"), [
        t("{names} use the desktop's game folder and Wine prefix in place.", { names }),
        t("Never run it on both sides at once.")],
      [[t("Take over"), "yes", true]]);
      if (yes !== "yes") return;
    }
    busy = true;
    count();
    let added = 0;
    const failed = [];
    for (const p of chosen) {
      const cand = p.s.candidates[Number(p.start.value)];
      const data = { ...cand.entry, name: p.nameInput.value.trim() || p.s.name, kind: p.kind.value };
      try {
        const res = p.takes()
          ? await takeOver(sandbox, p.s.desktop.appid, "", { name: data.name }, data.name,
            need.length ? ["library_rw"] : [])
          : await api.post(gamesPath(sandbox), data);
        if (res === null) continue;
        added += 1;
        p.check.checked = false;
        p.check.disabled = true;
      } catch (err) {
        failed.push(`${data.name}: ${fieldErrors(err).join(" ")}`);
      }
    }
    busy = false;
    count();
    if (!failed.length) {
      closeDialog(layer);
      say(t("{n} game(s) added.", { n: added }));
      await refresh(true);
      return;
    }
    note.textContent = [t("{n} game(s) added.", { n: added }), ...failed].join(" ");
    await refresh(true);
  }

  showIgnored.addEventListener("change", renderRows);
  layer = openDialog([
    el("h2", {}, t("Scan folders")),
    chips,
    rows,
    note,
    el("div", { class: "m-actions" },
      el("label", { class: "m-check" }, showIgnored, t("Show ignored")),
      button(t("Select all"), "", () => { for (const p of picks) p.check.checked = true; count(); }),
      button(t("Select none"), "", () => { for (const p of picks) p.check.checked = false; count(); }),
      addButton,
      el("button", { type: "button", "data-focus": true, "data-back": true, onclick: () => closeDialog(layer) },
        t("Cancel")))]);
  layer.node.querySelector(".m-dialog-box").classList.add("m-dialog-wide");
  try {
    dirs = (await api.get("settings")).game_dirs;
  } catch (err) {
    note.textContent = refusal(err);
  }
  renderChips();
  scan();
}

// -- mount ---------------------------------------------------------------------

function streamedLogin() {
  if (!ui.ctx || !ui.sandbox) return;
  loginOnPlay(ui.sandbox);
  ui.ctx.setMode("play");
}

function mount(content, ctx) {
  ui.content = content;
  ui.ctx = ctx;
  ui.state = null;
  ui.rev = null;
  ui.listedAt = 0;
  ui.games = [];
  ui.message = "";
  ui.error = false;
  ui.pollError = "";
  ui.sig = "";
  const f = {};
  f.sandbox = el("select", { "data-focus": true, "aria-label": t("Sandbox"), onchange: () => {
    ui.sandbox = f.sandbox.value;
    ui.message = "";
    refresh(true);
  } });
  f.add = button(t("Add game …"), "", () => openEditor(null), { "data-key": "add" });
  f.takeover = button(t("Take over from the desktop …"), "", () => takeoverNew(), { "data-key": "takeover" });
  f.scan = button(t("Scan folders …"), "primary", () => openScan(), { "data-key": "scan" });
  f.copyFrom = button(t("Copy from …"), "", () => copyFrom(), { "data-key": "copy-from" });
  f.banner = el("div", { class: "card m-row m-banner", hidden: true },
    el("p", { class: "warn m-grow" }, t("No Steam login yet. Games appear after the first login.")),
    button(t("Streamed login"), "", streamedLogin));
  f.status = el("p", { class: "m-detail muted", role: "status" });
  f.filter = el("input", { type: "text", autocomplete: "off", spellcheck: "false", "data-focus": true,
    placeholder: t("Filter"), "aria-label": t("Filter"), oninput: () => renderList() });
  f.count = el("span", { class: "muted" });
  f.grid = el("div", { class: "m-covers" });
  f.library = el("div", { class: "m-panel", hidden: true },
    el("div", { class: "m-row" }, f.filter, f.count), f.grid);
  f.empty = el("div", { class: "card m-panel", hidden: true },
    el("h2", {}, t("No non-Steam games in this sandbox yet")));
  f.noSandbox = el("p", { class: "placeholder", hidden: true }, t("No sandbox yet."));
  ui.f = f;
  content.append(
    el("div", { class: "m-row" }, el("h1", { class: "m-grow" }, t("Non-Steam games")),
      f.sandbox, f.copyFrom, f.takeover, f.add, f.scan),
    f.banner, f.status, f.noSandbox, f.empty, f.library);
  every(content, POLL_MS, () => refresh(false));
}

registerPage("games", mount);
