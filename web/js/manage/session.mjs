// Sessions page: the sandbox, its state with Start and Stop, the game, the
// stream, preview and load, and the stream settings of the sandbox. The tab
// row (session_tabs.mjs) always shows. Its first tab is the standard sandbox:
// the one stored, else one that runs, else the first; only the sandbox choice
// on that tab moves it. "+" shows the same view for another sandbox without a
// session.
//
// GET state every POLL_MS while the page is shown. The page is built once
// per mount and patched in place: a rebuild would drop the focus and the
// digits of a field being typed in. A field holding the focus is never
// overwritten from the host. The sandbox profiles (GET sandboxes) are read
// again whenever the state's config revision moves, so a change from
// another surface shows within one poll. Names from the host (sandbox,
// game, job log) reach the page as text nodes only.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { codeText, surfaceText, t } from "../i18n.mjs";
import { drawPreview } from "../preview.mjs";
import { foreignSessions, sessionJob, sessionOf, surfaceRow } from "../play_state.mjs";
import {
  desktopLines, inputValues, noticeLines, previewText, qualityHint, qualityValues, streamValues,
} from "../session_lines.mjs";
import { tabRow } from "./session_tabs.mjs";
import { every, registerPage } from "./shell.mjs";
import { sentences, startSession } from "./startgate.mjs";
import { button, enc, field, playJobRefusal, playRefusal, sessionBusy } from "./util.mjs";

const POLL_MS = 2000;
const PREVIEW_MS = 5000;
const SELECTED_KEY = "podstage.manage.sandbox";
// The sandbox of a tray link (askedPage in app.mjs), shown once.
const LINKED_KEY = "podstage.manage.show";

const ui = {
  content: null,
  state: null,
  list: new Map(),
  rev: null,
  name: "",
  standard: "",
  busy: "",
  error: "",
  jobLine: "",
  pollError: "",
  hint: "",
  hintError: false,
  f: null,
  preview: { etag: "", sandbox: "" },
};

function session() {
  return sessionOf(ui.state, ui.name);
}

// Sessions this version can address: the tabs.
function running() {
  return ((ui.state && ui.state.sessions) || []).filter((s) => !s.foreign && s.sandbox
    && s.kind !== "runtime");
}

function profile() {
  return ui.list.get(ui.name) || null;
}

function lastLine(job) {
  const log = (job && job.log) || [];
  return (job && job.progress && job.progress.text) || log[log.length - 1] || "";
}

function errorText(err) {
  if (err && err.status === 0) return t("The host does not answer.");
  if (err && err.code === "busy" && !sessionBusy(err)) {
    return t("Another start or stop is running on the host. Try again when it ends.");
  }
  if (err && err.code === "blocked" && err.blockers.length) return sentences(err.blockers);
  return playRefusal(err);
}

// -- controls ------------------------------------------------------------------

function info(caption, node) {
  return el("div", { class: "m-field" }, el("span", { class: "m-caption" }, caption), node);
}

function card(title, ...children) {
  return el("section", { class: "card m-card" }, el("h2", {}, title), ...children);
}

function number(action, min, max, save) {
  return el("input", { type: "number", min, max, step: "1", inputmode: "numeric", "data-focus": true,
    ...action, onchange: save });
}

// Sets a field from the host unless the user is in it.
function setValue(node, value) {
  if (document.activeElement !== node) node.value = String(value);
}

function build() {
  const f = {};
  f.tabs = tabRow({ pick: (name) => choose(name), add: () => addSession() });
  f.select = el("select", { "data-focus": true, "data-action": "session.pick",
    "aria-label": t("Sandbox"), onchange: () => pick(f.select.value) });
  f.start = button(t("Start"), "primary", () => start(), { "data-action": "session.start" });
  f.stop = button(t("Stop"), "danger", () => stop(), { "data-action": "session.stop" });
  f.check = button(t("Check again"), "", () => checkAgain(), { "data-action": "session.check_again" });
  f.state = el("p", { class: "m-state" });
  f.detail = el("p", { class: "m-detail", role: "status" });
  f.foreign = el("div", { class: "m-panel", hidden: true });
  f.warning = el("p", { class: "warn", hidden: true });
  f.hostDown = el("p", { class: "warn m-host-down", hidden: true }, t("The stream host is not running."));
  f.qualityHint = el("p", { class: "warn", hidden: true });
  f.notices = el("div", { class: "m-panel" });
  f.limit = el("p", { class: "muted", hidden: true });
  f.game = el("span");
  f.resolution = el("span", { class: "mono" });
  f.values = {};
  const rows = [["device", t("Device")], ["frameRate", t("Frame rate")], ["codec", t("Codec")],
    ["fps", t("Stream FPS")], ["bitrate", t("Bitrate")], ["encode", t("Encode time")], ["roundTrip", t("Round trip")],
    ["loss", t("Loss")], ["mouseKeyboard", t("Mouse and keyboard")]].map(([key, caption]) => {
    f.values[key] = el("span", { class: "mono m-wrap" });
    const row = info(caption, f.values[key]);
    row.hidden = true;
    return row;
  });
  f.surface = el("select", { "data-focus": true, "data-action": "session.surface",
    onchange: () => patch({ surface: f.surface.value }, t("Stop the session to switch the surface.")) },
    ["bigpicture", "podstage"].map((v) => el("option", { value: v }, surfaceText(v))));
  f.surfaceField = field(t("Surface"), f.surface);

  f.interval = number({ "data-action": "session.preview_interval" }, 0, 300,
    () => patch({ preview_interval_s: Number.parseInt(f.interval.value, 10) }));
  f.fec = number({ "data-action": "session.fec_percent" }, -1, 100,
    () => patch({ fec_percent: Number.parseInt(f.fec.value, 10) }));
  f.grace = number({ "data-action": "session.disconnect_grace" }, 0, 240,
    () => patch({ disconnect_grace_min: Number.parseInt(f.grace.value, 10) }));
  f.hint = el("p", { class: "muted m-hint", role: "status" });
  f.canvas = el("canvas", { class: "m-preview-img", width: "1280", height: "800", hidden: true });
  f.previewMsg = el("p", { class: "muted", hidden: true });
  f.previewBox = el("div", { class: "m-preview", hidden: true }, f.canvas, f.previewMsg);

  f.fps = el("span", { class: "mono" });
  f.encoder = el("span", { class: "mono" });
  f.encoderRow = info(t("Encoder sessions"), f.encoder);
  f.load = {};
  for (const key of ["gpu", "vram", "cpu", "ram"]) {
    f.load[key] = { bar: el("meter", { min: "0", max: "100", value: "0" }), text: el("span", { class: "mono" }) };
  }

  const sessionCard = card(t("Session"),
    el("div", { class: "m-row" }, f.select, f.start, f.stop, f.check),
    f.state, f.detail, f.hostDown, f.qualityHint, f.warning, f.notices, f.limit,
    el("div", { class: "m-grid" },
      info(t("Game"), f.game), info(t("Resolution"), f.resolution), rows, f.surfaceField));
  const previewCard = card(t("Preview"),
    el("div", { class: "m-row" }, field(t("Refresh every"), f.interval, "s")),
    f.previewBox);
  const perfCard = card(t("Performance"),
    el("div", { class: "m-grid" },
      info("FPS", f.fps),
      ["gpu", "vram", "cpu", "ram"].map((key) =>
        info(key.toUpperCase(), el("span", { class: "m-meter" }, f.load[key].bar, f.load[key].text))),
      f.encoderRow));
  const streamCard = card(t("Stream"),
    el("div", { class: "m-row" },
      field(t("Error correction"), f.fec, "%"),
      field(t("Keep without client"), f.grace, t(" min"))),
    f.hint);
  f.empty = el("p", { class: "placeholder", hidden: true }, t("No sandbox yet."));
  f.page = el("div", { class: "m-cards", hidden: true }, f.tabs.node, sessionCard,
    el("div", { class: "m-pair" }, previewCard, perfCard), streamCard);
  ui.f = f;
  return [el("h1", {}, t("Sessions")), f.foreign, f.empty, f.page];
}

// -- loading -------------------------------------------------------------------

async function loadList() {
  const res = await api.get("sandboxes");
  ui.list = new Map(res.sandboxes.map((sb) => [sb.name, sb]));
}

function storedName() {
  try {
    return localStorage.getItem(SELECTED_KEY);
  } catch {
    return null;
  }
}

function takeLinked() {
  try {
    const name = sessionStorage.getItem(LINKED_KEY);
    sessionStorage.removeItem(LINKED_KEY);
    return name;
  } catch {
    return null;
  }
}

// The stored choice, else a running sandbox, else the first.
function pickStandard() {
  const saved = storedName();
  if (saved && ui.list.has(saved)) return saved;
  const s = running().find((x) => ui.list.has(x.sandbox));
  return s ? s.sandbox : ui.list.keys().next().value || "";
}

async function refresh() {
  try {
    ui.state = await api.get("state");
    if (ui.state.config_rev !== ui.rev) {
      await loadList();
      ui.rev = ui.state.config_rev;
      if (!ui.list.has(ui.standard)) ui.standard = pickStandard();
      const linked = takeLinked();
      const name = linked && ui.list.has(linked) ? linked
        : ui.list.has(ui.name) ? ui.name : ui.standard;
      if (name !== ui.name) {
        ui.name = name;
        forget();
      }
      loadFields();
    }
    ui.pollError = "";
  } catch (err) {
    ui.pollError = err.status === 503 ? "" : errorText(err);
  }
  update();
  if (ui.f.canvas.hidden) loadPreview();
}

function choose(name) {
  if (!ui.list.has(name) || name === ui.name) return;
  ui.name = name;
  forget();
  loadFields();
  update();
  loadPreview();
}

// The sandbox list: on the first tab it chooses the standard sandbox, behind
// "+" only the sandbox shown.
function pick(name) {
  if (ui.name === ui.standard && ui.list.has(name)) {
    ui.standard = name;
    try {
      localStorage.setItem(SELECTED_KEY, name);
    } catch {
      // Storage disabled: the choice lasts for this page.
    }
  }
  choose(name);
}

// Drops what the page showed for the previous sandbox.
function forget() {
  ui.error = "";
  ui.hint = "";
  ui.preview.etag = "";
}

function loadFields() {
  const f = ui.f;
  const sb = profile();
  if (!sb) return;
  setValue(f.surface, sb.surface);
  setValue(f.interval, sb.preview_interval_s);
  setValue(f.fec, sb.fec_percent);
  setValue(f.grace, sb.disconnect_grace_min);
}

// -- tabs ----------------------------------------------------------------------

// The sandboxes "+" offers: not the standard one, without a session.
function freeSandboxes() {
  return Array.from(ui.list.keys()).filter((n) => n !== ui.standard && !sessionOf(ui.state, n));
}

// The running sandboxes with a tab of their own.
function otherTabs() {
  return running().map((s) => s.sandbox).filter((n) => n !== ui.standard);
}

function addRefusal(free) {
  const limits = ui.state && ui.state.limits;
  if (limits && limits.running >= limits.max_sessions) return codeText("max_sessions");
  return free.length ? "" : t("No other sandbox is free.");
}

function addSession() {
  const free = freeSandboxes();
  if (!free.includes(ui.name)) choose(free[0]);
}

// The tabs and the sandbox list of the shown one.
function updateTabs() {
  const f = ui.f;
  const free = freeSandboxes();
  const others = otherTabs();
  f.tabs.update([ui.standard, ...others], ui.name, addRefusal(free));
  // Another session's tab is its sandbox: no list there.
  f.select.hidden = others.includes(ui.name);
  const names = ui.name === ui.standard ? Array.from(ui.list.keys()) : free;
  const have = Array.from(f.select.options).map((o) => o.value);
  if (names.join("\n") !== have.join("\n")) {
    f.select.replaceChildren(...names.map((n) => el("option", { value: n }, n)));
  }
  f.select.value = ui.name;
}

// -- state ---------------------------------------------------------------------

function stateLine() {
  const job = sessionJob(ui.state, ui.name);
  const s = session();
  if (ui.busy === "start" || (job && job.kind !== "play.stop")) return [t("starting …"), "warn"];
  if (ui.busy === "stop" || job) return [t("stopping …"), "warn"];
  if (s && s.status === "no_answer") return [t("no answer"), "error"];
  if (s && s.status === "reserved") return [t("starting …"), "warn"];
  if (s) return [`${t("● running")} | ${s.sandbox}`, "ok"];
  if (ui.error) return [t("Error"), "error"];
  return [t("○ stopped"), "muted"];
}

// The selected sandbox's gates no answer clears, shown before a start is tried.
function openGates() {
  const sb = ((ui.state && ui.state.sandboxes) || []).find((x) => x.name === ui.name);
  return sb && sb.status === "blocked" ? sb.blockers.filter((b) => !b.answers.length) : [];
}

function setLoad(key, pct, label) {
  const row = ui.f.load[key];
  const value = pct === null || pct === undefined ? null : Math.max(0, Math.min(100, pct));
  row.bar.value = value === null ? 0 : value;
  row.bar.hidden = value === null;
  row.text.textContent = label || "-";
}

function ratio(used, total) {
  return used === null || used === undefined || !total ? null : (used * 100) / total;
}

function updatePerf(s) {
  const f = ui.f;
  const perf = s && s.perf;
  if (!perf) f.fps.textContent = "-";
  else if (perf.fps) f.fps.textContent = `${Math.round(perf.fps)} fps`;
  // Without Steam only an X window can be measured, not a Wayland one.
  else f.fps.textContent = s.surface === "podstage" ? t("not measured") : t("no new frames");
  const load = (ui.state && ui.state.host && ui.state.host.load) || {};
  const gpu = load.gpu || {};
  const mb = (used, total) => (ratio(used, total) === null ? "" : `${used} / ${total} MB`);
  setLoad("gpu", gpu.percent, gpu.percent === null || gpu.percent === undefined ? "" : `${Math.round(gpu.percent)} %`);
  setLoad("vram", ratio(gpu.vram_used_mb, gpu.vram_total_mb), mb(gpu.vram_used_mb, gpu.vram_total_mb));
  setLoad("cpu", load.cpu_percent, load.cpu_percent === null || load.cpu_percent === undefined ? ""
    : `${Math.round(load.cpu_percent)} %`);
  setLoad("ram", ratio(load.ram_used_mb, load.ram_total_mb), mb(load.ram_used_mb, load.ram_total_mb));
  const n = gpu.encoder_sessions;
  f.encoderRow.hidden = n === null || n === undefined;
  f.encoder.textContent = f.encoderRow.hidden ? "" : String(n);
}

function updateForeign() {
  const f = ui.f;
  const old = foreignSessions(ui.state);
  f.foreign.hidden = !old.length;
  f.foreign.replaceChildren(...old.map((s) => el("p", { class: "warn" },
    t("A session of an older version is running. Stop it with: {command}",
      { command: `podman stop ${s.container}` }))));
}

function line(node, text) {
  node.hidden = !text;
  node.textContent = text;
}

function updateNotices(s) {
  const f = ui.f;
  f.hostDown.hidden = !ui.state || ui.state.host.up;
  const values = { ...streamValues(s), ...qualityValues(s && s.quality), ...inputValues(ui.state, s) };
  for (const [key, node] of Object.entries(f.values)) {
    node.parentElement.hidden = !values[key];
    node.textContent = values[key];
  }
  line(f.qualityHint, qualityHint(s && s.quality));
  line(f.warning, desktopLines(s).join(" "));
  f.notices.replaceChildren(...noticeLines(s).map((text) => el("p", { class: "warn" }, text)));
  const limits = ui.state && ui.state.limits;
  f.limit.hidden = !limits || ui.list.size < 2;
  if (limits) f.limit.textContent = t("{n} of {max} sessions", { n: limits.running, max: limits.max_sessions });
}

function update() {
  const f = ui.f;
  if (!f) return;
  const sb = profile();
  // Also without a sandbox: an older version's session is why none starts.
  updateForeign();
  f.page.hidden = !sb;
  if (!sb) {
    f.empty.hidden = !ui.state && !ui.pollError;
    f.empty.textContent = ui.pollError || t("No sandbox yet.");
    return;
  }
  f.empty.hidden = true;
  updateTabs();
  const s = session();
  const job = sessionJob(ui.state, ui.name);
  const busy = Boolean(ui.busy) || Boolean(job);
  const [label, tone] = stateLine();
  f.state.textContent = label;
  f.state.className = `m-state ${tone}`;
  const gates = s || busy ? [] : openGates();
  const detail = ui.pollError || ui.error || ui.jobLine || lastLine(job) || sentences(gates);
  f.detail.textContent = detail;
  f.detail.className = `m-detail ${ui.pollError || ui.error ? "error" : "muted"}`;
  f.start.disabled = busy || Boolean(s);
  f.stop.disabled = busy || !s;
  f.check.disabled = busy || Boolean(s);
  f.check.hidden = !gates.length;

  f.game.textContent = !s ? "-" : s.game ? s.game.name
    : s.surface === "podstage" ? "podstage" : t("Big Picture / menu");
  f.resolution.textContent = resolutionText(sb, s);
  const surface = surfaceRow(sb, s);
  f.surfaceField.hidden = !surface.shown;
  if (document.activeElement !== f.surface) f.surface.value = surface.value;
  f.surface.disabled = surface.locked;
  f.surface.title = surface.locked ? t("Stop the session to switch the surface.") : "";
  f.hint.textContent = ui.hint || t("Saved settings apply at the next session start.");
  f.hint.className = `m-hint ${ui.hint && ui.hintError ? "error" : "muted"}`;
  updateNotices(s);
  updatePerf(s);
  if (!s || s.preview !== "ready") showPreviewMessage(previewText(s));
}

// A stream's mode is what runs. A sandbox that follows its client has a
// resolution of its own only as the fallback for a client that sends none.
function resolutionText(sb, s) {
  const mode = s && s.stream && s.stream.mode;
  if (mode) return `${mode.width}x${mode.height}`;
  if (sb.dynamic_resolution) {
    return sb.resolution && sb.resolution !== "ask"
      ? t("follows the device, otherwise {resolution}", { resolution: sb.resolution })
      : t("follows the device");
  }
  if (s && s.resolution) return s.resolution;
  return sb.resolution === "ask" ? t("chosen at start") : sb.resolution;
}

// -- saving --------------------------------------------------------------------

function hint(text, error) {
  ui.hint = text;
  ui.hintError = Boolean(error);
  update();
}

// PATCH the selected sandbox. A refusal shows and the fields go back to the
// saved values.
async function patch(body, lockedText) {
  const name = ui.name;
  try {
    const sb = await api.patch(`sandboxes/${enc(name)}`, body);
    ui.list.set(name, { ...ui.list.get(name), ...sb });
    hint(t("Saved. Applies at the next session start."));
  } catch (err) {
    if (name !== ui.name) return;
    const text = err.code === "invalid" && Object.keys(err.fields).length
      ? t("Not saved: {msg}", { msg: Object.values(err.fields).join("; ") })
      : err.code === "session_running" && lockedText ? lockedText : errorText(err);
    loadFields();
    hint(text, true);
  }
}

// -- start and stop ------------------------------------------------------------

async function follow(id) {
  const final = await api.job(id, (job) => {
    ui.jobLine = lastLine(job) || ui.jobLine;
    update();
  });
  ui.jobLine = "";
  return final;
}

function jobError(final, fallback) {
  if (final.state === "blocked" && final.blockers && final.blockers.length) return sentences(final.blockers);
  return playJobRefusal(final) || fallback;
}

async function start() {
  const name = ui.name;
  if (!name || ui.busy) return;
  // "ask" holds the buttons while a question is open; the state line says
  // "starting" only once the start is sent.
  ui.busy = "ask";
  ui.error = "";
  update();
  try {
    const res = await startSession(name, () => {
      ui.busy = "start";
      ui.jobLine = t("Starting container (provisioning + podman) …");
      update();
    });
    if (res && res.error) ui.error = res.error;
    if (res && res.job) {
      const final = await follow(res.job);
      if (final.state !== "done") ui.error = jobError(final, t("The session did not start."));
    }
  } catch (err) {
    ui.error = errorText(err);
  } finally {
    ui.busy = "";
    ui.jobLine = "";
    await refresh();
  }
}

async function checkAgain() {
  const name = ui.name;
  if (!name || ui.busy) return;
  ui.error = "";
  try {
    const { blockers } = await api.post("session/check", { sandbox: name });
    ui.error = blockers.map((b) => codeText(b.code, b.detail)).join(" ");
  } catch (err) {
    ui.error = errorText(err);
  }
  await refresh();
}

// since: a session started after the one shown keeps running.
async function stop() {
  const name = ui.name;
  const s = session();
  if (!name || !s || ui.busy) return;
  ui.busy = "stop";
  ui.error = "";
  update();
  try {
    const res = await api.post("session/stop", s.since === null ? { sandbox: name }
      : { sandbox: name, since: s.since });
    const final = await follow(res.job);
    if (final.state !== "done") ui.error = jobError(final, t("The session did not stop."));
  } catch (err) {
    ui.error = errorText(err);
  } finally {
    ui.busy = "";
    await refresh();
  }
}

// -- preview -------------------------------------------------------------------

function showPreviewMessage(text) {
  const f = ui.f;
  ui.preview.etag = "";
  f.canvas.hidden = true;
  f.previewMsg.hidden = !text;
  f.previewMsg.textContent = text;
  f.previewBox.hidden = !text;
}

async function loadPreview() {
  const f = ui.f;
  const s = f && session();
  if (!s || s.preview !== "ready" || !ui.content.isConnected) return;
  const name = ui.name;
  const p = ui.preview;
  if (p.sandbox !== name) {
    p.sandbox = name;
    p.etag = "";
  }
  const got = await drawPreview(p, name, f.canvas, () => name === ui.name);
  if (got === "none") {
    showPreviewMessage(t("waiting for preview …"));
  } else if (got === "drawn") {
    f.canvas.hidden = false;
    f.previewMsg.hidden = true;
    f.previewBox.hidden = false;
  }
}

// -- mount ---------------------------------------------------------------------

function mount(content) {
  Object.assign(ui, { content, state: null, rev: null, busy: "", error: "", jobLine: "",
    pollError: "", hint: "", preview: { etag: "", sandbox: "" } });
  content.append(...build());
  every(content, POLL_MS, refresh);
  every(content, PREVIEW_MS, loadPreview);
}

registerPage("session", mount);
