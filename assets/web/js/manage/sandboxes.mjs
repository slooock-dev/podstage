// Sandboxes page: the desktop Sandboxes page in the browser. One row per
// sandbox with login state, pairings and sizes on demand; new, edit (rename
// included), delete, clear overlay and the streamed Steam login, which
// switches to Play's session screen. The visible Steam login on the host's
// screen is offered only while web/status reports a display; it runs as a
// session job until that Steam closes, and the host's desktop Steam is
// closed only after the page asked.
//
// GET state every POLL_MS; GET sandboxes again when the config revision or
// the running session moves, and every LIST_MS for the login state (files
// in the sandbox, no config change). The list is rebuilt only when what it
// shows changed, and the focused control is found again by its data-key.
//
// Every rule is the host's (sandboxes.save_sandbox, delete_sandbox,
// clear_overlay): the page sends values and shows the field messages.
// Delete, clear overlay and size measurement are maintenance jobs; the page
// follows each one. Deleting the data asks for the sandbox name typed out,
// as the desktop dialog does. Names and paths from the host reach the page
// as text nodes only.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { deliberate, focus, focusables } from "../focus.mjs";
import { blockerText, t } from "../i18n.mjs";
import { loginOnPlay } from "../play.mjs";
import { RESOLUTION_PRESETS } from "../play_state.mjs";
import { ask, closeDialog, every, openDialog, registerPage } from "./shell.mjs";
import { BACKENDS } from "./session.mjs";

const POLL_MS = 2000;
const LIST_MS = 10000;
// Mirrors sandboxes.NAME_MAX and the port base range.
const NAME_MAX = 64;
const PORT_MIN = 1024;
const PORT_MAX = 64000;
const ASK = "ask";
const CUSTOM = "custom";
// Requests of one host login; each after an answered question.
const HOST_LOGIN_ROUNDS = 3;

const ui = {
  content: null,
  ctx: null,
  list: [],
  state: null,
  rev: null,
  sessionKey: "",
  listedAt: 0,
  // name -> {home, overlay}; "measuring" while a job runs.
  sizes: new Map(),
  // name -> job kind this page started and still follows.
  busy: new Map(),
  // The sandbox whose host login this page started and follows, "" for none.
  // Apart from busy: the maintenance lane stays free while that Steam runs.
  hostLogin: "",
  message: "",
  error: false,
  pollError: "",
  sig: "",
  // web/status's display: the host login can open a window on the host.
  display: false,
  f: null,
};

function enc(name) {
  return encodeURIComponent(name);
}

function session() {
  return (ui.state && ui.state.session) || {};
}

function maintenanceJob() {
  return ((ui.state && ui.state.jobs) || []).find((j) => j.lane === "maintenance"
    && j.state === "running") || null;
}

// The host runs one session job at a time: a start, stop or host login.
function sessionLaneJob() {
  return ((ui.state && ui.state.jobs) || []).find((j) => j.lane === "session"
    && j.state === "running") || null;
}

// The desktop table's units.
function fmtSize(bytes) {
  if (bytes === null || bytes === undefined) return "–";
  const gib = bytes / 2 ** 30;
  return gib >= 1 ? `${gib.toFixed(1)} GiB` : `${Math.round(bytes / 2 ** 20)} MiB`;
}

function loginLabel(login) {
  if (login === "logged_in") return t("✓ logged in");
  if (login === "bootstrapped") return t("✗ no login");
  return t("empty");
}

function resolutionLabel(sb) {
  if (sb.dynamic_resolution) return t("Client (auto)");
  if (sb.resolution === ASK) return t("Pick at startup");
  return sb.resolution;
}

function jobLabel(kind) {
  switch (kind) {
    case "delete": return t("deleting …");
    case "clear_overlay": return t("clearing overlay …");
    case "sizes": return t("measuring …");
    case "host_login": return t("Steam open on the host …");
    default: return kind;
  }
}

function say(text, error) {
  ui.message = text;
  ui.error = Boolean(error);
  update();
}

// Not the catalog's sandbox_steam_open sentence: that one speaks of a stream.
function sandboxSteamOpenText() {
  return t("This sandbox's Steam is open on the host. Close it first.");
}

// The sentence for a refused request or a host that does not answer.
function refusal(err) {
  if (err && err.status === 0) return t("The host does not answer.");
  if (err && err.code === "session_running") return t("Stop the running session first.");
  if (err && err.code === "sandbox_steam_open") return sandboxSteamOpenText();
  if (err && err.code === "busy") {
    return t("Another maintenance job is running on the host. Try again when it ends.");
  }
  return String((err && (err.detail || err.message)) || err);
}

// -- controls ------------------------------------------------------------------

function button(text, cls, key, onclick) {
  return el("button", { type: "button", class: cls || null, "data-focus": true, "data-key": key,
    onclick }, text);
}

function field(caption, ...controls) {
  return el("label", { class: "m-field" }, el("span", { class: "m-caption" }, caption), ...controls);
}

function fact(caption, value, cls) {
  return el("div", { class: "m-field" }, el("span", { class: "m-caption" }, caption),
    el("span", { class: cls || null }, value));
}

// -- list ----------------------------------------------------------------------

function row(sb) {
  const name = sb.name;
  const mine = ui.busy.get(name);
  const job = maintenanceJob();
  const lane = sessionLaneJob();
  const hostJob = job && job.sandbox === name ? job.kind : "";
  const loginJob = (lane && lane.sandbox === name && lane.kind === "host_login")
    || ui.hostLogin === name ? "host_login" : "";
  const working = mine || hostJob || loginJob;
  const laneBusy = Boolean(job) || ui.busy.size > 0;
  const sizes = ui.sizes.get(name);
  const measured = sizes && sizes !== "measuring" ? sizes : null;
  // A name holds no ":" (validate_client_name).
  const key = (action) => `${name}:${action}`;

  const head = el("div", { class: "m-row" },
    el("h2", { class: "m-sb-name" }, name),
    sb.running ? el("span", { class: "ok" }, t("● running")) : null,
    working ? el("span", { class: "warn" }, jobLabel(working)) : null);
  const facts = el("div", { class: "m-sb-facts" },
    fact(t("Backend"), sb.backend, "mono"),
    fact(t("Resolution"), resolutionLabel(sb), "mono"),
    fact(t("Port"), String(sb.sunshine_port_base), "mono"),
    fact(t("Login"), loginLabel(sb.login)),
    fact(t("Pairings"), sb.paired.length ? sb.paired.join(", ") : "–"),
    fact(t("Size"), sizes === "measuring" ? t("measuring …") : fmtSize(measured && measured.home),
      "mono"),
    fact(t("Overlay"), sizes === "measuring" ? "" : fmtSize(measured && measured.overlay), "mono"));
  const edit = button(t("Edit …"), "", key("edit"), () => openEditor(sb));
  const login = button(t("Steam login (streamed)"), "primary", key("login"), () => streamedLogin(name));
  const hostLoginButton = ui.display ? button(t("Steam login (opens on the host's screen)"), "",
    key("host-login"), () => hostLogin(sb)) : null;
  const measureButton = button(t("Measure"), "", key("sizes"), () => measure(name));
  const overlay = button(t("Clear overlay …"), "", key("overlay"), () => clearOverlay(sb));
  const del = button(t("Delete …"), "danger", key("delete"), () => openDelete(sb));
  // A session whose owner is unknown may mount any sandbox directory.
  const s = session();
  const inUse = sb.running || (Boolean(s.running) && !s.sandbox);
  edit.disabled = Boolean(working);
  login.disabled = sb.running || Boolean(working);
  if (hostLoginButton) hostLoginButton.disabled = sb.running || Boolean(working) || Boolean(lane);
  measureButton.disabled = laneBusy;
  // The host refuses both while this sandbox's Steam is open on the host.
  overlay.disabled = laneBusy || inUse || Boolean(loginJob);
  del.disabled = laneBusy || inUse || Boolean(loginJob);
  return el("section", { class: "card m-card m-sb" }, head, facts,
    el("div", { class: "m-actions" }, edit, login, hostLoginButton, measureButton, overlay, del));
}

function signature() {
  const s = session();
  return JSON.stringify([ui.list, Array.from(ui.sizes), Array.from(ui.busy), ui.hostLogin,
    maintenanceJob(), sessionLaneJob(), Boolean(s.running), s.sandbox || "", ui.display,
    ui.pollError]);
}

// Rebuilds the rows when what they show changed; the focused control is
// found again by its key, else the next control after the removed row.
function renderList() {
  const f = ui.f;
  const sig = signature();
  if (sig === ui.sig) return;
  ui.sig = sig;
  const active = document.activeElement;
  const hadFocus = f.rows.contains(active);
  const key = hadFocus ? active.dataset.key : null;
  f.rows.replaceChildren(...ui.list.map(row));
  f.empty.hidden = ui.list.length > 0 || !ui.state;
  if (!hadFocus) return;
  const again = focusables(f.rows).find((n) => n.dataset.key === key);
  focus(again || focusables(f.rows)[0] || f.add);
}

// The key of the focused control, so a dialog can give the focus back to
// it after the list was rebuilt underneath (the shell's own return needs
// the very node).
function opener() {
  const node = document.activeElement;
  return (node && node.dataset && node.dataset.key) || null;
}

// Focuses the control with key, else the first row control or New; only
// while nothing else holds the focus.
function refocus(key) {
  const active = document.activeElement;
  if (!ui.f || (active && active !== document.body)) return;
  const items = focusables(ui.f.rows);
  focus(items.find((n) => n.dataset.key === key) || items[0] || ui.f.add);
}

function afterClose(layer, key) {
  layer.cleanup.push(() => setTimeout(() => refocus(key), 0));
}

function update() {
  const f = ui.f;
  if (!f) return;
  f.status.textContent = ui.pollError || ui.message;
  f.status.className = `m-detail ${ui.pollError || ui.error ? "error" : "muted"}`;
  renderList();
}

async function loadList() {
  ui.list = await api.get("sandboxes");
  ui.listedAt = Date.now();
  const names = new Set(ui.list.map((sb) => sb.name));
  for (const name of Array.from(ui.sizes.keys())) {
    if (!names.has(name)) ui.sizes.delete(name);
  }
}

async function refresh() {
  try {
    ui.state = await api.get("state");
    const s = session();
    const sessionKey = `${Boolean(s.running)}:${s.sandbox || ""}`;
    if (ui.state.config_rev !== ui.rev || sessionKey !== ui.sessionKey
        || Date.now() - ui.listedAt >= LIST_MS) {
      await loadList();
      ui.rev = ui.state.config_rev;
      ui.sessionKey = sessionKey;
    }
    ui.pollError = "";
  } catch (err) {
    ui.pollError = err.status === 503 ? "" : refusal(err);
  }
  update();
}

// -- jobs ----------------------------------------------------------------------

// Submits a maintenance job and follows it. Resolves with the final job,
// null when the request was refused (the refusal is said).
async function runJob(name, kind, request) {
  let res;
  ui.busy.set(name, kind);
  update();
  try {
    res = await request();
  } catch (err) {
    ui.busy.delete(name);
    say(refusal(err), true);
    return null;
  }
  try {
    return await api.job(res.job);
  } catch (err) {
    say(refusal(err), true);
    return null;
  } finally {
    ui.busy.delete(name);
    if (ui.content && ui.content.isConnected) await refresh();
  }
}

async function measure(name) {
  ui.sizes.set(name, "measuring");
  const job = await runJob(name, "sizes", () => api.get(`sandboxes/${enc(name)}/sizes`));
  if (job && job.state === "done") ui.sizes.set(name, job.result);
  else ui.sizes.delete(name);
  if (job && job.state !== "done") say(t("Error: {msg}", { msg: job.error }), true);
  update();
}

async function clearOverlay(sb) {
  const name = sb.name;
  const from = opener();
  const sizes = ui.sizes.get(name);
  const size = sizes && sizes !== "measuring" ? sizes.overlay : null;
  const choice = await ask(t("Clear overlay?"), [
    t("Discard '{name}'s overlay ({size})? Session game updates are lost and re-apply. Host libraries and HOME stay.",
      { name, size: fmtSize(size) }),
  ], [[t("Clear"), "clear", true]]);
  refocus(from);
  if (choice !== "clear") return;
  const job = await runJob(name, "clear_overlay",
    () => api.post(`sandboxes/${enc(name)}/clear-overlay`));
  if (!job) return;
  ui.sizes.delete(name);
  if (job.state === "done") say(t("Overlay of '{name}' cleared.", { name }));
  else say(t("Error: {msg}", { msg: job.error }), true);
}

function streamedLogin(name) {
  if (!ui.ctx) return;
  loginOnPlay(name);
  ui.ctx.setMode("play");
}

function gateText(blockers) {
  return blockers.map((b) => (b.code === "sandbox_steam_open" ? sandboxSteamOpenText()
    : blockerText(b.code, b.detail))).join(" ");
}

function hostLoginRefusal(err) {
  if (err && err.code === "no_display") {
    return t("The web service has no display to open Steam on. Use the streamed login.");
  }
  if (err && err.code === "busy") {
    return t("Another start or stop is running on the host. Try again when it ends.");
  }
  return refusal(err);
}

// Sends the host login, answering desktop_steam (close the desktop Steam,
// once or always for remote starts) after asking; any other gate ends it
// with its sentence. Resolves with the job id, null when refused or
// cancelled.
async function submitHostLogin(name, from) {
  const answers = {};
  for (let round = 0; round < HOST_LOGIN_ROUNDS; round += 1) {
    try {
      return (await api.post(`sandboxes/${enc(name)}/host-login`, answers)).job;
    } catch (err) {
      if (!err || err.code !== "blocked") throw err;
      const fixed = err.blockers.filter((b) => !b.overridable);
      const open = err.blockers.find((b) => b.code === "desktop_steam");
      if (fixed.length || !open) {
        say(gateText(fixed.length ? fixed : err.blockers), true);
        return null;
      }
      const close = await ask(name, [t("Steam is running on the host.")],
        [[t("Close desktop Steam and open"), "once", true], [t("Always close"), "always", false]]);
      refocus(from);
      if (!close) return null;
      answers.confirm_desktop_steam = true;
      if (close === "always") answers.always_close_desktop_steam = true;
    }
  }
  say(t("The start gates kept changing. Try again."), true);
  return null;
}

async function hostLogin(sb) {
  const name = sb.name;
  const from = opener();
  const go = await ask(t("Steam login on the host"), [
    t("Steam opens on the host's screen ({home}). Log in, confirm Steam Guard, quit Steam.",
      { home: sb.home_dir }),
    t("Stopping the web service closes it."),
  ], [[t("Open Steam"), true, true]]);
  refocus(from);
  if (!go) return;
  ui.hostLogin = name;
  update();
  try {
    const id = await submitHostLogin(name, from);
    if (!id) return;
    say(t("Log in on the host's screen, then quit Steam."));
    const job = await api.job(id);
    if (job.state === "blocked") {
      say(gateText(job.blockers || []), true);
    } else if (job.state !== "done") {
      say(t("Error: {msg}", { msg: job.error }), true);
    } else {
      await loadList();
      const now = ui.list.find((x) => x.name === name);
      say(now && now.login !== "none"
        ? t("'{name}' is set up. Start the session on the 'Session' page.", { name })
        : t("Steam closed, but no login was found."), !(now && now.login !== "none"));
    }
  } catch (err) {
    say(hostLoginRefusal(err), true);
  } finally {
    ui.hostLogin = "";
    if (ui.content && ui.content.isConnected) await refresh();
  }
}

// -- delete --------------------------------------------------------------------

function openDelete(sb) {
  const name = sb.name;
  const from = opener();
  const sizes = ui.sizes.get(name);
  const size = sizes && sizes !== "measuring" ? sizes.home : null;
  const radio = (value, checked, text) => el("label", { class: "m-check" },
    el("input", { type: "radio", name: "delete-kind", value, checked, "data-focus": true,
      onchange: sync }), text);
  const keep = radio("keep", true, t("Remove only the profile (keep sandbox data)"));
  const data = radio("data", false,
    t("Delete profile AND sandbox data: {home} ({size})", { home: sb.home_dir, size: fmtSize(size) }));
  const typed = el("input", { type: "text", autocomplete: "off", spellcheck: "false",
    "data-focus": true, placeholder: t("Type '{name}' to confirm", { name }),
    "aria-label": t("Type '{name}' to confirm", { name }), oninput: sync, hidden: true });
  const warn = el("p", { class: "muted", hidden: true }, t("Deletes the Steam login, settings and saves."));
  const go = deliberate(el("button", { type: "submit", class: "danger", "data-focus": true }, t("Delete")));
  let layer = null;

  function withData() {
    return data.querySelector("input").checked;
  }

  function sync() {
    typed.hidden = !withData();
    warn.hidden = !withData();
    go.disabled = withData() && typed.value !== name;
  }

  const form = el("form", { class: "m-form", onsubmit: (event) => {
    event.preventDefault();
    if (go.disabled) return;
    const deleteData = withData();
    closeDialog(layer);
    remove(name, deleteData, sb.home_dir);
  } },
  keep, data, typed,
  warn,
  el("div", { class: "m-actions" }, go,
    el("button", { type: "button", "data-focus": true, "data-back": true,
      onclick: () => closeDialog(layer) }, t("Cancel"))));
  layer = openDialog([el("h2", {}, t("Delete '{name}'", { name })), form]);
  afterClose(layer, from);
  sync();
}

async function remove(name, deleteData, home) {
  if (deleteData) say(t("Deleting {home} …", { home }));
  const job = await runJob(name, "delete",
    () => api.del(`sandboxes/${enc(name)}`, { delete_data: deleteData }));
  if (!job) return;
  if (job.state !== "done") {
    say(t("Error: {msg}", { msg: job.error }), true);
    return;
  }
  ui.sizes.delete(name);
  const result = job.result || {};
  say(result.data_deleted ? t("Deleted profile and sandbox data of '{name}'.", { name })
    : t("Profile '{name}' removed (sandbox data kept at {home}).", { name, home: result.home || "" }));
}

// -- editor --------------------------------------------------------------------

function fieldLabel(key) {
  switch (key) {
    case "name": return t("Name");
    case "resolution": return t("Resolution");
    case "dynamic_resolution": return t("Follow the client's resolution");
    case "sunshine_port_base": return t("Moonlight port");
    case "backend": return t("Backend");
    case "moonshine_keyboard_layout": return t("Keyboard");
    case "moonshine_keyboard_variant": return t("Keyboard variant");
    case "app_ids": return t("Games in this sandbox");
    case "extra_mounts": return t("Extra mounts");
    case "library_rw": return t("Host library");
    default: return key;
  }
}

function games(sb, library) {
  const selected = new Set((sb && sb.app_ids) || []);
  const all = el("input", { type: "checkbox", "data-focus": true, checked: !selected.size });
  const filter = el("input", { type: "text", autocomplete: "off", spellcheck: "false",
    "data-focus": true, placeholder: t("Filter games …"), "aria-label": t("Filter games …") });
  const count = el("p", { class: "muted" });
  const boxes = library.map((g) => el("input", { type: "checkbox", "data-focus": true,
    value: String(g.appid), checked: !selected.size || selected.has(g.appid) }));
  const items = library.map((g, i) => el("label", { class: "m-check m-game" }, boxes[i],
    `${g.name}   (${g.appid})`));

  function counted() {
    if (all.checked) {
      count.textContent = t("All {total} games included.", { total: library.length });
    } else {
      const n = boxes.filter((b) => b.checked).length;
      count.textContent = t("{n} of {total} games selected.", { n, total: library.length });
    }
  }
  all.addEventListener("change", () => {
    if (all.checked) for (const b of boxes) b.checked = true;
    counted();
  });
  for (const b of boxes) {
    b.addEventListener("change", () => {
      all.checked = false;
      counted();
    });
  }
  filter.addEventListener("input", () => {
    const needle = filter.value.toLowerCase();
    items.forEach((item, i) => {
      item.hidden = !library[i].name.toLowerCase().includes(needle);
    });
  });

  const box = el("div", { class: "m-field", role: "group", "aria-label": t("Games in this sandbox") },
    el("span", { class: "m-caption" }, t("Games in this sandbox")));
  if (!library.length) {
    box.append(el("p", { class: "muted" },
      t("No installed games found. Log in to the sandbox's Steam first.")));
    return { node: box, value: () => undefined };
  }
  counted();
  box.append(el("label", { class: "m-check" }, all,
    t("Include every installed game (and any you add later)")),
  filter, el("div", { class: "m-games" }, items), count);
  // Ids the host no longer lists stay selected: the list cannot show them.
  const known = new Set(library.map((g) => g.appid));
  const hidden = Array.from(selected).filter((id) => !known.has(id));
  return {
    node: box,
    value: () => (all.checked ? [] : boxes.filter((b) => b.checked).map((b) => Number(b.value))
      .concat(hidden)),
  };
}

async function openEditor(sb) {
  const from = opener();
  let library = [];
  try {
    library = await api.get("steam/library");
  } catch (err) {
    if (err.status === 0) {
      say(refusal(err), true);
      return;
    }
  }
  // Bases of removed sandboxes: Moonlight may still hold their host at
  // that port (sandboxes.port_base_retired). Without the list no warning.
  let retired = [];
  try {
    retired = (await api.get("settings")).retired_port_bases || [];
  } catch (_err) {
    retired = [];
  }
  // The sandbox being edited; null until a new one is created.
  let original = sb ? sb.name : null;
  const name = el("input", { type: "text", maxlength: String(NAME_MAX), autocomplete: "off",
    spellcheck: "false", "data-focus": true, required: true,
    placeholder: t("e.g. deck, laptop, livingroom") });
  if (sb) name.title = t("Renaming keeps the directory and pairings.");
  name.value = sb ? sb.name : "";

  const presets = Object.keys(RESOLUTION_PRESETS);
  const resolution = el("select", { "data-focus": true },
    presets.map((p) => el("option", { value: p }, p)),
    el("option", { value: ASK }, t("Pick at startup")),
    el("option", { value: CUSTOM }, t("custom")));
  const custom = el("input", { type: "text", autocomplete: "off", spellcheck: "false",
    "data-focus": true, placeholder: t("WidthxHeight@Hz, e.g. 1920x1080@60"),
    "aria-label": t("custom") });
  const current = sb ? sb.resolution : "deck";
  if (presets.includes(current) || current === ASK) {
    resolution.value = current;
  } else {
    resolution.value = CUSTOM;
    custom.value = current;
  }
  const dynamic = el("input", { type: "checkbox", "data-focus": true,
    checked: sb ? sb.dynamic_resolution : true });

  const port = el("input", { type: "number", min: String(PORT_MIN), max: String(PORT_MAX), step: "1",
    inputmode: "numeric", "data-focus": true, placeholder: sb ? "" : t("automatic") });
  if (sb) port.value = String(sb.sunshine_port_base);
  const portNote = el("p", { class: "muted", hidden: true },
    t("A removed sandbox used this port. If pairing fails, delete its old host in Moonlight."));
  const syncPort = () => {
    portNote.hidden = port.value.trim() === "" || !retired.includes(Number(port.value));
  };
  port.addEventListener("input", syncPort);
  syncPort();

  const backend = el("select", { "data-focus": true },
    BACKENDS.map(([value, label]) => el("option", { value }, label)));
  backend.value = sb ? sb.backend : BACKENDS[0][0];
  const backendNote = el("p", { class: "muted" });
  const kbLayout = el("input", { type: "text", maxlength: "64", autocomplete: "off",
    spellcheck: "false", "data-focus": true, placeholder: "de", "aria-label": t("Keyboard") });
  kbLayout.value = sb ? sb.moonshine_keyboard_layout || "" : "";
  const kbVariant = el("input", { type: "text", maxlength: "64", autocomplete: "off",
    spellcheck: "false", "data-focus": true, placeholder: t("variant, e.g. nodeadkeys"),
    "aria-label": t("Keyboard variant") });
  kbVariant.value = sb ? sb.moonshine_keyboard_variant || "" : "";
  const keyboard = el("div", { class: "m-field", role: "group", "aria-label": t("Keyboard") },
    el("span", { class: "m-caption" }, t("Keyboard")), kbLayout, kbVariant);

  const gamePick = games(sb, library);
  const mounts = el("textarea", { rows: "3", "data-focus": true, spellcheck: "false",
    placeholder: "/path/to/games\n/path/to/launcher:rw", "aria-label": t("Extra mounts") });
  mounts.value = sb ? (sb.extra_mounts || []).join("\n") : "";
  const libraryRw = el("input", { type: "checkbox", "data-focus": true,
    checked: sb ? sb.library_rw : false });

  const errors = el("div", { class: "error", role: "alert" });
  const title = el("h2", {}, sb ? t("Edit profile") : t("New profile"));
  let layer = null;

  function sync() {
    custom.hidden = resolution.value !== CUSTOM;
    const asking = resolution.value === ASK;
    dynamic.disabled = asking;
    if (asking) dynamic.checked = false;
    const moonshine = backend.value === "moonshine";
    keyboard.hidden = !moonshine;
    backendNote.textContent = moonshine ? t("Needs Vulkan Video encode (RTX, RDNA2+, Arc) and its image (Setup).") : "";
  }
  resolution.addEventListener("change", sync);
  backend.addEventListener("change", sync);

  function showErrors(err) {
    if (err && err.code === "invalid" && Object.keys(err.fields).length) {
      errors.replaceChildren(...Object.entries(err.fields).map(([key, msg]) =>
        el("p", {}, t("Not saved: {msg}", { msg: `${fieldLabel(key)}: ${msg}` }))));
    } else {
      errors.replaceChildren(el("p", {}, refusal(err)));
    }
  }

  function values() {
    const out = {
      name: name.value.trim(),
      resolution: resolution.value === CUSTOM ? custom.value.trim() : resolution.value,
      dynamic_resolution: dynamic.checked,
      backend: backend.value,
      moonshine_keyboard_layout: kbLayout.value.trim(),
      moonshine_keyboard_variant: kbVariant.value.trim(),
      extra_mounts: mounts.value.split("\n").map((line) => line.trim()).filter(Boolean),
      library_rw: libraryRw.checked,
    };
    const appIds = gamePick.value();
    if (appIds !== undefined) out.app_ids = appIds;
    if (port.value.trim() !== "") out.sunshine_port_base = Number(port.value);
    return out;
  }

  // POST takes name, backend and resolution only; the rest goes through
  // PATCH. When that PATCH is refused the sandbox exists with defaults and
  // this dialog goes on editing it; Cancel then deletes it again (profile
  // only: a fresh sandbox has no directory yet).
  let createdHere = false;
  let patched = false;
  let saving = false;
  async function save() {
    if (saving) return;
    saving = true;
    errors.replaceChildren();
    const data = values();
    try {
      if (original === null) {
        await api.post("sandboxes", { name: data.name, backend: data.backend,
          resolution: data.resolution });
        original = data.name;
        createdHere = true;
        title.textContent = t("Edit profile");
      }
      await api.patch(`sandboxes/${enc(original)}`, data);
      patched = true;
    } catch (err) {
      showErrors(err);
      if (createdHere) refresh();
      return;
    } finally {
      saving = false;
    }
    closeDialog(layer);
    say(createdHere ? t("Sandbox {name} created.", { name: data.name }) : t("Profile '{name}' saved.", { name: data.name }));
    await refresh();
  }

  async function cancel() {
    closeDialog(layer);
    if (!createdHere || patched) return;
    const made = original;
    const job = await runJob(made, "delete",
      () => api.del(`sandboxes/${enc(made)}`, { delete_data: false }));
    if (job && job.state === "done") say(t("Sandbox {name} discarded.", { name: made }));
    else if (job) say(t("Error: {msg}", { msg: job.error }), true);
  }

  const form = el("form", { class: "m-form", onsubmit: (event) => {
    event.preventDefault();
    save();
  } },
  field(t("Name"), name),
  field(t("Resolution"), resolution),
  custom,
  el("label", { class: "m-check" }, dynamic, t("Follow the client's resolution")),
  field(t("Moonlight port"), port),
  portNote,
  field(t("Backend"), backend),
  backendNote,
  keyboard,
  gamePick.node,
  field(t("Extra mounts"), mounts),
  el("p", { class: "muted" }, t("One folder per line, read-only overlay; ':rw' to write.")),
  el("label", { class: "m-check" }, libraryRw, t("Write game updates to the host library")),
  errors,
  el("div", { class: "m-actions" },
    el("button", { type: "submit", class: "primary", "data-focus": true }, t("Save")),
    el("button", { type: "button", "data-focus": true, "data-back": true, onclick: cancel },
      t("Cancel"))));
  sync();
  layer = openDialog([title, form]);
  afterClose(layer, from);
}

// -- mount ---------------------------------------------------------------------

function mount(content, ctx) {
  ui.content = content;
  ui.ctx = ctx;
  ui.state = null;
  ui.rev = null;
  ui.sessionKey = "";
  ui.listedAt = 0;
  ui.list = [];
  ui.message = "";
  ui.error = false;
  ui.pollError = "";
  ui.sig = "";
  ui.display = false;
  ui.hostLogin = "";
  const f = {};
  f.add = el("button", { type: "button", class: "primary", "data-focus": true, "data-key": "new",
    onclick: () => openEditor(null) }, t("New …"));
  f.status = el("p", { class: "m-detail muted", role: "status" });
  f.empty = el("p", { class: "placeholder", hidden: true }, t("No sandbox yet."));
  f.rows = el("div", { class: "m-cards" });
  ui.f = f;
  content.append(
    el("div", { class: "m-row" }, el("h1", { class: "m-grow" }, t("Sandboxes")), f.add),
    f.status, f.empty, f.rows);
  every(content, POLL_MS, refresh);
  api.get("web/status").then((st) => {
    ui.display = Boolean(st && st.display);
    update();
  }, () => {});
}

registerPage("sandboxes", mount);
