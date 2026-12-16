// Setup page: the desktop Setup page in the browser. The doctor by group
// with its fixes, image build and cleanup, the app settings, experimental
// features, the sandbox location, the update check, uninstall, and the
// state of the web service in place of the desktop's autostart and menu
// switches.
//
// The host never runs a root step for this page: a root fix answers with
// its commands, which the page shows as text to copy (never runs them), and
// a ufw fix run by hand is recorded with "Mark as applied". Fix all runs the
// other fixes as one job and shows the root ones' commands the same way. Switching the
// web service off is left to the desktop app and the CLI: it would end this
// page. Doctor details, commands, paths and job output are host text and
// reach the page as text nodes only.
//
// Uninstall schedules the removal on the host and answers with its root
// commands; the page keeps them on screen and asks the host nothing more,
// the removal deletes the device store this page signs in with.
//
// GET state every POLL_MS: a maintenance job (an image build from any
// device) shows with its progress, and a moved config revision reloads the
// settings. The doctor runs as a job on load, after every job this page
// started and on Re-check. The update check runs only on its button.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { t } from "../i18n.mjs";
import { ask, every, registerPage } from "./shell.mjs";
import { BACKENDS } from "./session.mjs";

const POLL_MS = 2000;
// Mirror the host's ranges (setup.GUIDE_HOLD_MAX, WEB_PORT_MIN/MAX) and the
// desktop's guide hold minimum while on.
const GUIDE_MIN = 200;
const GUIDE_MAX = 10000;
const GUIDE_DEFAULT = 2000;
const PORT_MIN = 1024;
const PORT_MAX = 65535;
const IMAGE_CHECKS = { image: "sunshine", "moonshine image": "moonshine" };
const UFW_CHECKS = ["mdns firewall", "stream firewall", "web firewall"];
// Rewrites and restarts the unit serving this page: the host refuses it
// from here, the row offers no button.
const WEB_ENABLE_FIX = "podstage web enable";
const GLYPH = { OK: ["●", "ok"], WARN: ["▲", "warn"], FAIL: ["✖", "error"], INFO: ["○", "muted"] };
const RELEASES = "https://github.com/";

const ui = {
  content: null,
  state: null,
  rev: null,
  settings: null,
  groups: null,
  checking: false,
  // Kind of the job this page started and follows, "" for none.
  busy: "",
  // The build progress shown: {job id, local start time, progress}.
  build: null,
  checksSig: "",
  message: "",
  error: false,
  pollError: "",
  f: null,
  // The answer that scheduled the uninstall: kept across page changes, the
  // host stops answering once the removal runs.
  removed: null,
};

function experimentalLabel(key) {
  switch (key) {
    case "hdr": return t("HDR stream");
    case "gamepad_ds5": return t("DualSense pad (gyro)");
    case "gamepad_reconnect": return t("Gamepad reconnect");
    default: return key;
  }
}

function experimentalHint(key) {
  switch (key) {
    case "hdr": return t("Compositor HDR; stream HDR unverified.");
    case "gamepad_ds5": return t("sunshine only. For PlayStation controllers.");
    case "gamepad_reconnect": return t("sunshine only.");
    default: return "";
  }
}

function groupLabel(group) {
  if (group === "host") return t("Host");
  if (group === "streaming") return t("Streaming");
  if (group === "web") return t("Web service");
  const backend = BACKENDS.find(([value]) => value === group);
  return t("{name} backend", { name: backend ? backend[1] : group });
}

function say(text, error) {
  ui.message = text;
  ui.error = Boolean(error);
  update();
}

function refusal(err) {
  if (err && err.status === 0) return t("The host does not answer.");
  if (err && err.code === "session_running") return t("Stop the running session first.");
  if (err && err.code === "uninstall_scheduled") return t("The uninstall is already scheduled.");
  if (err && err.code === "busy") {
    return t("Another maintenance job is running on the host. Try again when it ends.");
  }
  return String((err && (err.detail || err.message)) || err);
}

function maintenanceJob() {
  return ((ui.state && ui.state.jobs) || []).find((j) => j.lane === "maintenance"
    && j.state === "running") || null;
}

function laneBusy() {
  return Boolean(ui.busy) || Boolean(maintenanceJob());
}

// -- controls ------------------------------------------------------------------

function button(text, cls, key, onclick) {
  return el("button", { type: "button", class: cls || null, "data-focus": true, "data-key": key,
    onclick }, text);
}

function card(title, ...children) {
  return el("section", { class: "card m-card" }, el("h2", {}, title), ...children);
}

function muted(text) {
  return el("p", { class: "m-detail muted" }, text);
}

function check(text, onchange) {
  const box = el("input", { type: "checkbox", "data-focus": true, onchange });
  return { box, node: el("label", { class: "m-check" }, box, text) };
}

// Commands as text in a read-only box with Copy. The page never runs them.
function commandBox(commands) {
  const area = el("textarea", { class: "m-commands", readonly: true, spellcheck: "false",
    rows: String(Math.min(Math.max(commands.length, 2), 8)), "data-focus": true,
    "aria-label": t("Run as root on the host:") });
  area.value = commands.join("\n");
  const note = el("span", { class: "muted", role: "status" });
  const copy = el("button", { type: "button", "data-focus": true, onclick: async () => {
    try {
      if (!navigator.clipboard || !window.isSecureContext) throw new Error("no clipboard");
      await navigator.clipboard.writeText(area.value);
      note.textContent = t("Copied.");
    } catch {
      area.focus();
      area.select();
      note.textContent = t("Selected. Copy with Ctrl+C.");
    }
  } }, t("Copy"));
  return { area, node: el("div", { class: "m-panel" }, area, el("div", { class: "m-row" }, copy, note)) };
}

// -- checks --------------------------------------------------------------------

function fixButtons(c) {
  if (c.status === "OK") return [];
  const key = (action) => `${c.name}:${action}`;
  if (c.name in IMAGE_CHECKS) {
    return [button(t("Build image"), "", key("build"), () => buildImage(IMAGE_CHECKS[c.name]))];
  }
  if (c.name === "stale images") {
    return [button(t("Clean up"), "", key("prune"), () => prune())];
  }
  if (c.status === "INFO" || !c.fix || c.fix === WEB_ENABLE_FIX) return [];
  // Shown whatever runs on the host: nothing runs until the user does.
  if (c.root) return [button(t("Show commands"), "", key("commands"), () => showCommands(c))];
  return [button(t("Fix"), "", key("fix"), () => runFix(c))];
}

function checkRow(c) {
  const [glyph, cls] = GLYPH[c.status] || GLYPH.INFO;
  const buttons = fixButtons(c);
  for (const b of buttons) b.disabled = laneBusy() && !b.dataset.key.endsWith(":commands");
  return el("div", { class: "m-check-row" },
    el("span", { class: cls, "aria-hidden": "true" }, glyph),
    el("span", { class: "m-check-name" }, c.name),
    el("span", { class: "muted m-check-detail" }, c.detail),
    buttons.length ? el("span", { class: "m-actions" }, buttons) : null);
}

function headline() {
  if (ui.checking && !ui.groups) return t("checking …");
  const all = (ui.groups || []).flatMap((g) => g.checks);
  const fails = all.filter((c) => c.status === "FAIL").length;
  const warns = all.filter((c) => c.status === "WARN").length;
  if (fails) return t("{fails} blocker(s), {warns} warning(s). Fix top to bottom.", { fails, warns });
  if (warns) return t("Ready, {warns} warning(s).", { warns });
  return t("All set ✓");
}

// Rebuilds the rows when what they show changed; the focused control is
// found again by its key.
function renderChecks() {
  const f = ui.f;
  f.headline.textContent = ui.checking ? t("checking …") : headline();
  f.recheck.disabled = ui.checking;
  // Shown with two or more fixes Fix all handles, like the desktop.
  const all = (ui.groups || []).flatMap((g) => g.checks);
  f.fixAll.hidden = all.filter((c) => c.fix_all).length < 2;
  f.fixAll.disabled = ui.checking || laneBusy();
  const sig = JSON.stringify([ui.groups, laneBusy()]);
  if (sig === ui.checksSig) return;
  ui.checksSig = sig;
  const active = document.activeElement;
  const hadFocus = f.checks.contains(active);
  const key = hadFocus ? active.dataset.key : null;
  f.checks.replaceChildren(...(ui.groups || []).map((g) => el("div", { class: "m-group" },
    el("h3", { class: "m-group-title" }, groupLabel(g.group)),
    g.checks.map(checkRow))));
  if (!hadFocus) return;
  const again = focusables(f.checks).find((n) => n.dataset.key === key);
  focus(again || f.recheck);
}

async function runChecks() {
  if (ui.checking) return;
  ui.checking = true;
  renderChecks();
  try {
    const res = await api.get("doctor");
    const job = await api.job(res.job);
    if (job.state === "done") ui.groups = job.result;
    else say(t("Check failed: {msg}", { msg: job.error }), true);
  } catch (err) {
    say(t("Check failed: {msg}", { msg: refusal(err) }), true);
  } finally {
    ui.checking = false;
    if (ui.f) renderChecks();
  }
}

// Submits a maintenance job and follows it; onUpdate sees each poll.
// Resolves with the final job, null when refused. Re-checks afterwards.
async function runJob(kind, request, onUpdate) {
  ui.busy = kind;
  update();
  let job = null;
  let id = "";
  try {
    const res = await request();
    id = res.job;
    job = await api.job(id, onUpdate);
  } catch (err) {
    say(refusal(err), true);
  } finally {
    ui.busy = "";
    ui.build = null;
    // The last state poll may still list the job as running.
    if (ui.state) ui.state.jobs = (ui.state.jobs || []).filter((j) => j.id !== id);
    update();
  }
  runChecks();
  return job;
}

function jobError(job) {
  say(t("Error: {msg}", { msg: job.error }), true);
}

async function buildImage(backend) {
  say(t("{label} running …", { label: t("Build image") }));
  const job = await runJob("build", () => api.post("image/build", { backend }), (j) => {
    if (j.progress) showBuild(j);
  });
  if (!job) return;
  if (job.state === "done") say(t("Image built."));
  else jobError(job);
}

async function prune() {
  const job = await runJob("prune", () => api.post("image/prune"));
  if (!job) return;
  if (job.state !== "done") {
    jobError(job);
    return;
  }
  const r = job.result || {};
  say(r.count ? t("Removed {n} superseded image(s), {gb} GB.", { n: r.count, gb: (r.freed / 1e9).toFixed(1) })
    : t("No superseded images."));
}

async function runFix(c) {
  say(t("{label} running …", { label: c.name }));
  let res;
  try {
    res = await api.post("doctor/fix", { check: c.name });
  } catch (err) {
    say(refusal(err), true);
    return;
  }
  if (res.commands) {
    showCommands(c, res.commands);
    return;
  }
  const job = await runJob("fix", () => Promise.resolve(res));
  if (!job) return;
  if (job.state === "done") say(t("Done."));
  else jobError(job);
}

// Every fix that needs no root runs on the host as one job; the root ones
// come back as commands to copy.
async function fixAll() {
  say(t("{label} running …", { label: t("Fix all") }));
  const job = await runJob("fix_all", () => api.post("doctor/fix-all"));
  if (!job) return;
  if (job.state !== "done") {
    jobError(job);
    return;
  }
  const r = job.result;
  const failed = Object.keys(r.failed);
  let text = t("Fixed {n}.", { n: r.done.length });
  if (failed.length) text += ` ${t("Failed: {names}.", { names: failed.join(", ") })}`;
  say(text, failed.length > 0);
  if (!r.root.length) return;
  const ufw = r.root.filter((item) => item.commands.some((line) => line.startsWith("sudo ufw")))
    .flatMap((item) => item.checks).filter((name) => UFW_CHECKS.includes(name));
  openCommands(r.root.flatMap((item) => item.checks), r.root.flatMap((item) => item.commands),
    ufw, false);
}

// The root commands of c, as text to copy; "Mark as applied" for a ufw fix.
async function showCommands(c, known) {
  let commands = known;
  if (!commands) {
    say(t("{label} running …", { label: c.name }));
    try {
      commands = (await api.post("doctor/fix", { check: c.name, show: true })).commands;
    } catch (err) {
      say(refusal(err), true);
      return;
    }
  }
  // No root fix any more: the re-check shows the current state.
  if (!commands || !commands.length) {
    say("");
    runChecks();
    return;
  }
  const ufw = UFW_CHECKS.includes(c.name) && commands.some((line) => line.startsWith("sudo ufw"))
    ? [c.name] : [];
  openCommands([c.name], commands, ufw, true);
}

// Commands to copy for the checks named; "Mark as applied" records the ufw
// checks among them. clear: drop the status line (Fix all keeps its result).
function openCommands(names, commands, ufw, clear) {
  const f = ui.f;
  if (!f) return;
  const box = commandBox(commands);
  const actions = [];
  if (ufw.length) {
    actions.push(button(t("Mark as applied"), "", "applied", async () => {
      try {
        for (const check of ufw) await api.post("doctor/applied", { check });
      } catch (err) {
        say(refusal(err), true);
        return;
      }
      closeCommands();
      say(t("Recorded as applied."));
      runChecks();
    }));
  }
  actions.push(button(t("Re-check"), "", "commands-recheck", () => {
    closeCommands();
    runChecks();
  }));
  actions.push(button(t("Close"), "", "commands-close", closeCommands));
  f.commands.replaceChildren(
    el("p", { class: "m-state" }, `${names.join(", ")}: ${t("Run as root on the host:")}`),
    box.node, el("div", { class: "m-actions" }, actions));
  f.commands.hidden = false;
  if (clear) say("");
  focus(box.area);
}

function closeCommands() {
  const f = ui.f;
  if (!f) return;
  const had = f.commands.contains(document.activeElement);
  f.commands.hidden = true;
  f.commands.replaceChildren();
  if (had) focus(f.recheck);
}

// -- build progress -------------------------------------------------------------

function showBuild(job) {
  if (!ui.build || ui.build.id !== job.id) ui.build = { id: job.id, since: Date.now(), progress: null };
  ui.build.progress = job.progress;
  renderBuild();
}

function renderBuild() {
  const f = ui.f;
  const b = ui.build;
  f.progressRow.hidden = !b;
  if (!b) return;
  const p = b.progress || {};
  f.progress.value = Number(p.fraction) || 0;
  f.progressText.textContent = p.image ? t("Building {image} | step {n}/{total} | {what}",
    { image: p.image, n: p.index, total: p.total, what: p.text }) : "";
  const secs = Math.floor((Date.now() - b.since) / 1000);
  f.progressTime.textContent = `${Math.floor(secs / 60)}:${String(secs % 60).padStart(2, "0")}`;
}

// -- settings --------------------------------------------------------------------

// Resolves with the host's answer, null when refused (the refusal is said).
async function patchSettings(patch) {
  try {
    const res = await api.patch("settings", patch);
    ui.settings = res;
    return res;
  } catch (err) {
    if (err.code === "invalid" && Object.keys(err.fields).length) {
      say(Object.entries(err.fields).map(([k, v]) => t("Not saved: {msg}", { msg: `${k}: ${v}` }))
        .join(" "), true);
    } else {
      say(refusal(err), true);
    }
    return null;
  } finally {
    fillSettings();
  }
}

function toggle(key) {
  return (event) => patchSettings({ [key]: event.target.checked });
}

// Writes the host's values into every control that does not hold the
// focus: a field being edited keeps what is typed.
function fillSettings() {
  const f = ui.f;
  const s = ui.settings;
  if (!f || !s) return;
  const set = (node, fn) => {
    if (document.activeElement !== node) fn();
  };
  for (const key of ["close_desktop_steam", "close_desktop_steam_remote", "preview_keep_last", "mouse_keyboard", "perf_metrics"]) {
    set(f.bools[key], () => { f.bools[key].checked = Boolean(s[key]); });
  }
  set(f.guide, () => { f.guide.checked = s.guide_hold_ms > 0; });
  set(f.guideMs, () => {
    f.guideMs.value = String(s.guide_hold_ms || f.guideMs.value || GUIDE_DEFAULT);
  });
  f.guideMs.disabled = !(s.guide_hold_ms > 0);
  f.bools.close_desktop_steam_remote.disabled = !s.close_desktop_steam;
  f.closeSteamHint.hidden = Boolean(s.close_desktop_steam);
  for (const [key, box] of Object.entries(f.experimental)) {
    set(box, () => { box.checked = Boolean(s.experimental[key]); });
  }
  set(f.lang, () => { f.lang.value = s.language; });
  set(f.requests, () => { f.requests.checked = s.web.access_requests !== false; });
  set(f.bind, () => { f.bind.value = s.web.bind; });
  set(f.port, () => { f.port.value = String(s.web.port); });
  f.homeRoot.textContent = s.home_root;
}

async function loadSettings() {
  ui.settings = await api.get("settings");
  fillSettings();
}

async function guideChanged() {
  const f = ui.f;
  const ms = Math.min(Math.max(Number(f.guideMs.value) || GUIDE_DEFAULT, GUIDE_MIN), GUIDE_MAX);
  await patchSettings({ guide_hold_ms: f.guide.checked ? ms : 0 });
}

// The host checks the range and a clash with a sandbox's ports.
async function saveWeb() {
  const f = ui.f;
  const res = await patchSettings({ web: { bind: f.bind.value, port: Number(f.port.value) } });
  if (!res) return;
  say(res.restart.length ? t("Saved. Applies after a restart of the web service.") : t("Saved."));
}

// -- web service -------------------------------------------------------------------

async function loadWebStatus() {
  const f = ui.f;
  let st;
  try {
    st = await api.get("web/status");
  } catch (err) {
    f.webState.textContent = t("Web service: {e}", { e: refusal(err) });
    return;
  }
  let text;
  if (st.enabled === null) text = t("Not decided.");
  else if (!st.enabled) text = t("Off.");
  else if (st.active) text = t("Running.");
  else text = t("On, but not running. The web checks above say why.");
  f.webState.textContent = text;
  f.webUrl.textContent = st.url || "";
  f.webUrl.hidden = !st.url;
}

// -- sandbox location ----------------------------------------------------------------

async function moveHomeRoot() {
  const f = ui.f;
  const path = f.newRoot.value.trim();
  if (!path) return;
  const choice = await ask(t("Move sandboxes?"),
    [t("Move every sandbox to {path}?", { path })], [[t("Move"), "move", true]]);
  focus(f.move);
  if (choice !== "move") return;
  const before = ui.settings ? ui.settings.home_root : "";
  const job = await runJob("home_root", () => api.post("settings/home-root", { path }));
  if (!job) return;
  if (job.state !== "done") {
    jobError(job);
    return;
  }
  f.newRoot.value = "";
  await loadSettings().catch(() => {});
  say(job.result === before ? t("Sandbox location unchanged.")
    : t("Sandboxes moved to {path}.", { path: job.result }));
}

// -- update check ----------------------------------------------------------------------

async function checkUpdate() {
  const f = ui.f;
  f.update.disabled = true;
  f.release.hidden = true;
  f.updateStatus.textContent = t("checking …");
  try {
    const info = await api.post("update");
    let msg;
    if (!info.is_newer) {
      msg = t("podstage {current} is up to date.", { current: info.current });
    } else {
      msg = t("Version {latest} is available (installed: {current}).",
        { latest: info.latest, current: info.current });
      if (info.mentions_image_rebuild) msg += ` ${t("The release notes mention an image rebuild.")}`;
      // Only a GitHub page becomes a link; any other value stays text.
      if (typeof info.url === "string" && info.url.startsWith(RELEASES)) {
        f.release.href = info.url;
        f.release.hidden = false;
      }
    }
    f.updateStatus.textContent = msg;
  } catch (err) {
    f.updateStatus.textContent = t("Update check failed: {msg}", { msg: refusal(err) });
  } finally {
    f.update.disabled = false;
  }
}

// -- uninstall ---------------------------------------------------------------------------

async function uninstall() {
  const f = ui.f;
  let inventory;
  try {
    inventory = await api.get("uninstall");
  } catch (err) {
    say(refusal(err), true);
    return;
  }
  const present = inventory.filter((a) => a.present
    && (a.key !== "sandboxes" || f.rmSandboxes.checked));
  if (!present.length) {
    say(t("Nothing to remove."));
    return;
  }
  const shared = f.rmShared.checked;
  const lines = present.map((a) => `• ${a.label}${a.detail ? `: ${a.detail}` : ""}`
    + (a.shared && !shared ? `  ${t("(shared, kept)")}` : ""));
  const choice = await ask(t("Remove podstage?"), [t("This removes:"), ...lines],
    [[t("Uninstall"), "go", true]]);
  focus(f.uninstall);
  if (choice !== "go") return;
  let res;
  f.uninstall.disabled = true;
  try {
    res = await api.post("uninstall", { sandboxes: f.rmSandboxes.checked, shared });
  } catch (err) {
    f.uninstall.disabled = laneBusy();
    say(refusal(err), true);
    return;
  }
  // From here the device store goes: a 401 must not take the commands
  // off the screen.
  api.keepPage();
  ui.removed = res;
  const area = showRemoved();
  say("");
  focus(area || f.rmSandboxes);
}

// The answer that scheduled the uninstall. Its commands are all there is:
// the page asks the host nothing more.
function showRemoved() {
  const f = ui.f;
  const r = ui.removed;
  let area = null;
  const parts = [el("p", {}, t("The removal starts on the host in {s} s and ends this page. Its log: journalctl --user -u {unit}",
    { s: r.delay_s, unit: r.unit }))];
  if (r.commands.length) {
    const box = commandBox(r.commands.map((line) => `sudo ${line}`));
    area = box.area;
    parts.push(el("p", { class: "m-state" }, t("Then run as root on the host:")), box.node);
  }
  f.uninstallResult.replaceChildren(...parts);
  f.uninstall.disabled = true;
  return area;
}

// -- page ------------------------------------------------------------------------------

function update() {
  const f = ui.f;
  if (!f) return;
  f.status.textContent = ui.pollError || ui.message;
  f.status.className = `m-detail ${ui.pollError || ui.error ? "error" : "muted"}`;
  const busy = laneBusy();
  f.move.disabled = busy;
  f.uninstall.disabled = busy || Boolean(ui.removed);
  const job = maintenanceJob();
  if (job && job.kind === "build" && job.progress) showBuild(job);
  else if (!job && ui.busy !== "build") ui.build = null;
  renderBuild();
  renderChecks();
}

async function refresh() {
  if (ui.removed) return;
  try {
    ui.state = await api.get("state");
    ui.pollError = "";
    if (ui.state.config_rev !== ui.rev) {
      ui.rev = ui.state.config_rev;
      await loadSettings();
      await loadWebStatus();
    }
  } catch (err) {
    ui.pollError = err.status === 503 ? "" : refusal(err);
  }
  update();
}

function mount(content) {
  ui.content = content;
  Object.assign(ui, { state: null, rev: null, settings: null, groups: null, checking: false,
    busy: "", build: null, checksSig: "", message: "", error: false, pollError: "" });
  const f = {};
  ui.f = f;
  f.status = el("p", { class: "m-detail muted", role: "status" });

  f.headline = el("p", { class: "m-state m-grow" }, t("checking …"));
  f.recheck = button(t("Re-check"), "", "recheck", () => runChecks());
  f.fixAll = button(t("Fix all"), "", "fix-all", () => fixAll());
  f.fixAll.hidden = true;
  f.checks = el("div", { class: "m-panel" });
  f.commands = el("div", { class: "m-panel m-commands-panel", hidden: true });
  f.progress = el("progress", { max: "1", value: "0" });
  f.progressText = el("span", { class: "muted m-grow m-ellipsis" });
  f.progressTime = el("span", { class: "muted mono" });
  f.progressRow = el("div", { class: "m-row", hidden: true }, f.progress, f.progressText, f.progressTime);
  const checks = card(t("Preflight checks"),
    el("div", { class: "m-row" }, f.headline, f.fixAll, f.recheck), f.checks, f.commands,
    f.progressRow);

  f.homeRoot = el("p", { class: "m-detail mono" });
  f.newRoot = el("input", { type: "text", autocomplete: "off", spellcheck: "false", "data-focus": true,
    placeholder: t("New location (absolute path)"), "aria-label": t("New location (absolute path)") });
  f.move = button(t("Move …"), "", "move", () => moveHomeRoot());
  f.move.title = t("Moves the existing sandboxes.");
  const location = card(t("Sandbox location"),
    f.homeRoot, el("div", { class: "m-row" }, f.newRoot, f.move));

  f.webState = el("p", { class: "m-state" }, t("checking …"));
  f.webUrl = el("p", { class: "m-detail mono" });
  f.bind = el("select", { "data-focus": true, "aria-label": t("Listen on") },
    el("option", { value: "lan" }, t("Network")),
    el("option", { value: "127.0.0.1" }, t("This computer only")));
  f.port = el("input", { type: "number", min: String(PORT_MIN), max: String(PORT_MAX), step: "1",
    inputmode: "numeric", "data-focus": true, "aria-label": t("Port") });
  const requests = check(t("Allow access requests"),
    (event) => patchSettings({ web: { access_requests: event.target.checked } }));
  f.requests = requests.box;
  const web = card(t("Web service"),
    muted(t("LAN devices sign in with a one-time code.")),
    f.webState, f.webUrl,
    el("div", { class: "m-row" },
      el("label", { class: "m-field" }, el("span", { class: "m-caption" }, t("Listen on")), f.bind),
      el("label", { class: "m-field" }, el("span", { class: "m-caption" }, t("Port")), f.port),
      button(t("Save"), "", "web-save", () => saveWeb())),
    requests.node,
    muted(t("Lets a device ask for access without a code; you allow or deny each request.")));

  f.bools = {};
  const boolRow = (key, text, tip, ...hints) => {
    const c = check(text, toggle(key));
    if (tip) c.node.title = tip;
    // A dependent switch sits under its parent, indented.
    if (key === "close_desktop_steam_remote") c.node.classList.add("m-indent");
    f.bools[key] = c.box;
    const notes = hints.map(muted);
    // Shown only while the switch is off (fillSettings).
    if (key === "close_desktop_steam") f.closeSteamHint = notes[0];
    return [c.node, ...notes];
  };
  const guide = check(t("Hold Select to press Guide"), () => guideChanged());
  f.guide = guide.box;
  f.guideMs = el("input", { type: "number", min: String(GUIDE_MIN), max: String(GUIDE_MAX), step: "100",
    inputmode: "numeric", "data-focus": true, "aria-label": t("Hold Select to press Guide"),
    onchange: () => guideChanged() });
  const streaming = card(t("Streaming"),
    boolRow("close_desktop_steam", t("Close the desktop Steam when a session starts"), "",
      t("Off: turn off \"Guide Button Focuses Steam\" in desktop Steam.")),
    boolRow("close_desktop_steam_remote", t("Also for remote starts, without asking")),
    boolRow("preview_keep_last", t("Keep the last preview frame during static scenes"), "",
      t("Off: hidden 45 s after the last frame.")),
    boolRow("mouse_keyboard", t("Mouse and keyboard input (sunshine)"),
      t("Off for controller-only clients.")),
    boolRow("perf_metrics", t("Performance metrics (FPS)"), "",
      t("Needs gamescope 3.16+.")),
    el("div", { class: "m-row" }, guide.node, f.guideMs, el("span", { class: "muted" }, "ms")),
    muted(t("For clients that cannot send Guide, such as a Steam Deck.")),
    muted(t("Applies at the next session start.")));

  f.experimental = {};
  f.experimentalBox = el("div", { class: "m-panel" });
  const experimental = card(t("Experimental features"),
    muted(t("Needs a current runtime image.")),
    f.experimentalBox);

  f.lang = el("select", { "data-focus": true, "aria-label": t("Language"),
    onchange: () => patchSettings({ language: f.lang.value }) },
  el("option", { value: "auto" }, t("Automatic (system)")),
  el("option", { value: "en" }, "English"),
  el("option", { value: "de" }, "Deutsch"));
  const language = card(t("Language"), el("div", { class: "m-row" }, f.lang),
    muted(t("Applies after a reload; desktop app after a restart.")));

  f.updateStatus = el("p", { class: "m-detail muted", role: "status" },
    t("Installed: {current}", { current: (ui.ctx && ui.ctx.hello && ui.ctx.hello.version) || "" }));
  f.update = button(t("Check for updates"), "", "update", () => checkUpdate());
  f.release = el("a", { href: RELEASES, target: "_blank", rel: "noopener noreferrer", hidden: true,
    "data-focus": true }, t("Open release page"));
  const updates = card(t("Updates"),
    f.updateStatus, el("div", { class: "m-row" }, f.update, f.release));

  const rmSandboxes = check(t("Also delete sandboxes (Steam logins, saves)"), null);
  rmSandboxes.box.checked = true;
  const rmShared = check(t("Also remove shared pieces (mDNS service, NVIDIA CDI spec)"), null);
  f.rmSandboxes = rmSandboxes.box;
  f.rmShared = rmShared.box;
  f.uninstall = button(t("Uninstall …"), "danger", "uninstall", () => uninstall());
  f.uninstallResult = el("div", { class: "m-panel" });
  const remove = card(t("Remove podstage"),
    rmSandboxes.node, rmShared.node, el("div", { class: "m-actions" }, f.uninstall), f.uninstallResult);
  if (ui.removed) showRemoved();

  content.append(el("div", { class: "m-row" }, el("h1", { class: "m-grow" }, t("Setup"))), f.status,
    el("div", { class: "m-cards" }, checks, location, web, streaming, experimental, language,
      updates, remove));

  loadSettings().then(() => {
    for (const key of Object.keys(ui.settings.experimental)) {
      const c = check(experimentalLabel(key), (event) =>
        patchSettings({ experimental: { [key]: event.target.checked } }));
      f.experimental[key] = c.box;
      f.experimentalBox.append(c.node);
      const hint = experimentalHint(key);
      if (hint) f.experimentalBox.append(muted(hint));
    }
    fillSettings();
  }).catch((err) => say(refusal(err), true));
  loadWebStatus();
  runChecks();
  every(content, POLL_MS, refresh);
  // The elapsed clock moves between progress updates: one build step can
  // run for minutes.
  const clock = setInterval(() => {
    if (!content.isConnected) clearInterval(clock);
    else if (ui.build) renderBuild();
  }, 1000);
}

registerPage("setup", (content, ctx) => {
  ui.ctx = ctx;
  mount(content);
});
