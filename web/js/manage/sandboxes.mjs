// Sandboxes page: one row per sandbox with login state and sizes on demand;
// new (over an existing folder too), edit, rename, delete, clear overlay
// and, in a local session, the Steam sign-in window on the host.
//
// GET state every POLL_MS; GET sandboxes again when the config revision or
// the running sessions move, and every LIST_MS for the login state (files
// in the sandbox, no config change). The list is rebuilt only when what it
// shows changed, and the focused control is found again by its data-key. A
// failed read keeps the rows.
//
// Every rule is the host's: the page sends values and shows the refusals.
// Delete, clear overlay, size measurement and the sign-in are jobs the page
// follows. Deleting the data asks for the sandbox name typed out. Names and
// paths from the host reach the page as text nodes only.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { deliberate, focus, focusables } from "../focus.mjs";
import { t } from "../i18n.mjs";
import { sessionOf } from "../play_state.mjs";
import { openEditor, openRename } from "./sandbox_editor.mjs";
import { sentences } from "./startgate.mjs";
import { ask, closeDialog, every, openDialog, registerPage } from "./shell.mjs";
import { button, enc, jobRefusal, refusal as hostRefusal, sessionBusy } from "./util.mjs";

const POLL_MS = 2000;
const LIST_MS = 10000;
const ASK = "ask";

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
  message: "",
  error: false,
  pollError: "",
  sig: "",
  f: null,
};

function maintenanceJob() {
  return ((ui.state && ui.state.jobs) || []).find((j) => j.lane === "maintenance"
    && j.state === "running") || null;
}

function sessionJobOf(name) {
  return ((ui.state && ui.state.jobs) || []).find((j) => j.state === "running"
    && j.lane === `session:${name}`) || null;
}

function fmtSize(bytes) {
  if (bytes === null || bytes === undefined) return "-";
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
  return sb.resolution === ASK ? t("Pick at startup") : sb.resolution;
}

function jobLabel(kind) {
  switch (kind) {
    case "sandboxes.delete": return t("deleting …");
    case "sandboxes.clear_overlay": return t("clearing overlay …");
    case "sandboxes.sizes_run": return t("measuring …");
    case "sandboxes.host_login_run": return t("Steam open on the host …");
    default: return kind;
  }
}

function say(text, error) {
  ui.message = text;
  ui.error = Boolean(error);
  update();
}

// The sentence for a refused request or a host that does not answer.
function refusal(err) {
  if (err && err.status === 0) return t("The host does not answer.");
  if (err && err.code === "session_running") return t("Stop the running session first.");
  if (err && err.code === "sandbox_steam_open") return t("This sandbox's Steam is open on the host. Close it first.");
  if (err && err.code === "busy" && !sessionBusy(err)) {
    return t("Another maintenance job is running on the host. Try again when it ends.");
  }
  return hostRefusal(err);
}

function fact(caption, value, cls) {
  return el("div", { class: "m-field" }, el("span", { class: "m-caption" }, caption),
    el("span", { class: cls || null }, value));
}

// -- list ----------------------------------------------------------------------

function row(sb) {
  const name = sb.name;
  const job = maintenanceJob();
  const lane = sessionJobOf(name);
  const working = ui.busy.get(name) || (job && job.sandbox === name ? job.kind : "")
    || (lane && lane.kind === "sandboxes.host_login_run" ? lane.kind : "");
  const laneBusy = Boolean(job) || ui.busy.size > 0;
  const sizes = ui.sizes.get(name);
  const measured = sizes && sizes !== "measuring" ? sizes : null;
  const running = sb.running || Boolean(sessionOf(ui.state, name));
  // A name holds no ":" (validate_client_name).
  const key = (action) => `${name}:${action}`;

  const head = el("div", { class: "m-row" },
    el("h2", { class: "m-sb-name" }, name),
    running ? el("span", { class: "ok" }, t("● running")) : null,
    working ? el("span", { class: "warn" }, jobLabel(working)) : null);
  const facts = el("div", { class: "m-sb-facts" },
    fact(t("Resolution"), resolutionLabel(sb), "mono"),
    fact(t("Port"), String(sb.port_base), "mono"),
    fact(t("Login"), sb.steam ? loginLabel(sb.login) : t("without Steam")),
    fact(t("Folder"), sb.home_dir, "mono m-wrap"),
    fact(t("Games"), sb.apps.length ? String(sb.apps.length) : t("all"), "mono"),
    fact(t("Extra mounts"), sb.extra_mounts.length ? sb.extra_mounts.join(", ") : "-", "mono m-wrap"),
    fact(t("Keyboard"), [sb.keyboard_layout, sb.keyboard_variant].filter(Boolean).join(" ") || "-"),
    fact(t("Host library"), sb.library_rw ? t("written") : t("read only")),
    fact(t("Size"), sizes === "measuring" ? t("measuring …") : fmtSize(measured && measured.home), "mono"),
    fact(t("Overlay"), sizes === "measuring" ? "" : fmtSize(measured && measured.overlay), "mono"));

  const edit = button(t("Edit …"), "", () => editor(sb),
    { "data-action": "sandboxes.edit", "data-key": key("edit") });
  const rename = button(t("Rename …"), "", () => openRename({ sb, done }),
    { "data-action": "sandboxes.rename", "data-key": key("rename") });
  const hostLogin = ui.ctx.local && sb.steam ? button(t("Steam login (opens on the host's screen)"), "",
    () => login(sb), { "data-action": "sandboxes.host_login", "data-key": key("host-login") }) : null;
  const measureButton = button(t("Measure"), "", () => measure(name),
    { "data-action": "sandboxes.measure", "data-key": key("sizes") });
  const overlay = button(t("Clear overlay …"), "", () => clearOverlay(sb),
    { "data-action": "sandboxes.clear_overlay", "data-key": key("overlay") });
  const del = button(t("Delete …"), "danger", () => openDelete(sb),
    { "data-action": "sandboxes.delete", "data-key": key("delete") });
  const busyHere = Boolean(working);
  edit.disabled = busyHere;
  rename.disabled = busyHere || running;
  if (hostLogin) hostLogin.disabled = running || busyHere || Boolean(lane);
  measureButton.disabled = laneBusy;
  overlay.disabled = laneBusy || running || busyHere;
  del.disabled = laneBusy || running || busyHere;
  return el("section", { class: "card m-card m-sb" }, head, facts,
    el("div", { class: "m-actions" }, edit, rename, hostLogin, measureButton, overlay, del));
}

// Rebuilds the rows when what they show changed; the focused control is
// found again by its key, else the next control after the removed row.
function renderList() {
  const f = ui.f;
  const sig = JSON.stringify([ui.list, Array.from(ui.sizes), Array.from(ui.busy),
    ui.state && ui.state.jobs, ui.state && ui.state.sessions]);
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

// The key of the focused control, so a dialog gives the focus back to it
// after the list was rebuilt underneath.
function opener() {
  const node = document.activeElement;
  return (node && node.dataset && node.dataset.key) || null;
}

function refocus(key) {
  const active = document.activeElement;
  if (!ui.f || (active && active !== document.body)) return;
  const items = focusables(ui.f.rows);
  focus(items.find((n) => n.dataset.key === key) || items[0] || ui.f.add);
}

function update() {
  const f = ui.f;
  if (!f) return;
  f.status.textContent = ui.pollError || ui.message;
  f.status.className = `m-detail ${ui.pollError || ui.error ? "error" : "muted"}`;
  renderList();
}

async function loadList() {
  ui.list = (await api.get("sandboxes")).sandboxes;
  ui.listedAt = Date.now();
  const names = new Set(ui.list.map((sb) => sb.name));
  for (const name of Array.from(ui.sizes.keys())) {
    if (!names.has(name)) ui.sizes.delete(name);
  }
}

async function refresh() {
  try {
    ui.state = await api.get("state");
    const sessionKey = ui.state.sessions.map((s) => s.sandbox).join(",");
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

async function done(text, error) {
  say(text, error);
  await refresh();
}

function editor(sb) {
  const from = opener() || "new";
  openEditor({ sb, local: ui.ctx.local, running: Boolean(sb && sessionOf(ui.state, sb.name)), done,
    onClose: () => setTimeout(() => refocus(from), 0) });
}

// -- jobs ----------------------------------------------------------------------

// Submits a job of a sandbox and follows it. Resolves with the final job,
// null when the request was refused (the refusal is said).
async function runJob(name, kind, request, onText) {
  let res;
  ui.busy.set(name, kind);
  update();
  try {
    res = await request();
    return await api.job(res.job, (job) => {
      if (onText && job.progress && job.progress.text) onText(job.progress.text);
    });
  } catch (err) {
    say(refusal(err), true);
    return null;
  } finally {
    ui.busy.delete(name);
    if (ui.content && ui.content.isConnected) await refresh();
  }
}

function failed(job) {
  if (job.state === "blocked" && job.blockers.length) return say(sentences(job.blockers), true);
  return say(t("Error: {msg}", { msg: jobRefusal(job) }), true);
}

async function measure(name) {
  ui.sizes.set(name, "measuring");
  const job = await runJob(name, "sandboxes.sizes_run", () => api.post(`sandboxes/${enc(name)}/sizes`));
  if (job && job.state === "done") ui.sizes.set(name, job.result);
  else ui.sizes.delete(name);
  if (job && job.state !== "done") failed(job);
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
  ], [[t("Clear"), "clear", true, { "data-key": "clear-yes" }]]);
  refocus(from);
  if (choice !== "clear") return;
  const job = await runJob(name, "sandboxes.clear_overlay",
    () => api.post(`sandboxes/${enc(name)}/clear-overlay`));
  if (!job) return;
  ui.sizes.delete(name);
  if (job.state === "done") say(t("Overlay of '{name}' cleared.", { name }));
  else failed(job);
}

async function login(sb) {
  const name = sb.name;
  const from = opener();
  const go = await ask(t("Steam login on the host"), [
    t("Steam opens on the host's screen ({home}). Log in, confirm Steam Guard, quit Steam.",
      { home: sb.home_dir }),
  ], [[t("Open Steam"), "yes", true, { "data-key": "host-login-yes" }]]);
  refocus(from);
  if (go !== "yes") return;
  const hint = t("Steam is open on the host: close Steam when you are signed in.");
  say(hint);
  const job = await runJob(name, "sandboxes.host_login_run",
    () => api.post(`sandboxes/${enc(name)}/host-login/run`),
    (text) => say(`${hint} ${text}`));
  if (!job) return;
  if (job.state !== "done") {
    failed(job);
    return;
  }
  const ok = job.result.login === "logged_in";
  say(ok ? t("'{name}' is set up. Start the session on the 'Sessions' page.", { name })
    : t("Steam closed, but no login was found."), !ok);
}

// -- delete --------------------------------------------------------------------

function openDelete(sb) {
  const name = sb.name;
  const from = opener();
  const sizes = ui.sizes.get(name);
  const size = sizes && sizes !== "measuring" ? sizes.home : null;
  const radio = (value, checked, text) => el("label", { class: "m-check" },
    el("input", { type: "radio", name: "delete-kind", value, checked, "data-focus": true,
      onchange: () => sync() }), text);
  const keep = radio("keep", true, t("Remove only the profile (keep sandbox data)"));
  const data = radio("data", false,
    t("Delete profile AND sandbox data: {home} ({size})", { home: sb.home_dir, size: fmtSize(size) }));
  const typed = el("input", { type: "text", autocomplete: "off", spellcheck: "false",
    "data-focus": true, placeholder: t("Type '{name}' to confirm", { name }),
    "aria-label": t("Type '{name}' to confirm", { name }), oninput: () => sync(), hidden: true });
  const warn = el("p", { class: "muted", hidden: true }, t("Deletes the Steam login, settings and saves."));
  const go = deliberate(el("button", { type: "submit", class: "danger", "data-focus": true,
    "data-action": "sandboxes.delete" }, t("Delete")));
  let layer = null;
  const withData = () => data.querySelector("input").checked;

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
  keep, data, typed, warn,
  el("div", { class: "m-actions" }, go,
    button(t("Cancel"), "", () => closeDialog(layer), { "data-back": true })));
  layer = openDialog([el("h2", {}, t("Delete '{name}'", { name })), form]);
  layer.cleanup.push(() => setTimeout(() => refocus(from), 0));
  sync();
}

async function remove(name, deleteData, home) {
  if (deleteData) say(t("Deleting {home} …", { home }));
  const job = await runJob(name, "sandboxes.delete",
    () => api.del(`sandboxes/${enc(name)}`, { delete_data: deleteData }));
  if (!job) return;
  if (job.state !== "done") {
    failed(job);
    return;
  }
  ui.sizes.delete(name);
  const result = job.result || {};
  say(result.data_deleted ? t("Deleted profile and sandbox data of '{name}'.", { name })
    : t("Profile '{name}' removed (sandbox data kept at {home}).", { name, home: result.home || "" }));
}

// -- mount ---------------------------------------------------------------------

function mount(content, ctx) {
  Object.assign(ui, { content, ctx, state: null, rev: null, sessionKey: "", listedAt: 0, list: [],
    message: "", error: false, pollError: "", sig: "" });
  const f = {};
  f.add = button(t("New …"), "primary", () => editor(null),
    { "data-action": "sandboxes.add", "data-key": "new" });
  f.status = el("p", { class: "m-detail muted", role: "status" });
  f.empty = el("p", { class: "placeholder", hidden: true }, t("No sandbox yet."));
  f.rows = el("div", { class: "m-cards" });
  ui.f = f;
  content.append(
    el("div", { class: "m-row" }, el("h1", { class: "m-grow" }, t("Sandboxes")), f.add),
    f.status, f.empty, f.rows);
  every(content, POLL_MS, refresh);
}

registerPage("sandboxes", mount);
