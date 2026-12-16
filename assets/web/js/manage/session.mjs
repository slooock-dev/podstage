// Session page: the desktop Session page in the browser. Sandbox selector,
// state, Start, Stop, Pair, backend, stream name, preview, load and the
// stream quality knobs, plus gamepad reconnect and the sunshine web UI
// login.
//
// GET state every POLL_MS while the page is shown. The page is built once
// per mount and patched in place: a rebuild would drop the focus and the
// digits of a field being typed in. A field holding the focus is never
// overwritten from the host. The sandbox profiles (GET sandboxes) are read
// again whenever the state's config revision moves, so a change from the
// desktop app or another browser shows within one poll.
//
// Settings save through PATCH sandboxes/<name> when a field is left, as the
// desktop page does; "Apply live" pushes the encoder knobs to a running
// sunshine through POST sandboxes/<name>/quality. Names from the host
// (sandbox, game, device, job log) reach the page as text nodes only.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { blockerText, t } from "../i18n.mjs";
import { ACCOUNT_CHOICES, ANSWER_FOR, RESOLUTION_PRESETS, sessionJob } from "../play_state.mjs";
import { ask, closeDialog, every, openDialog, registerPage } from "./shell.mjs";

const POLL_MS = 2000;
const PREVIEW_MS = 5000;
// Until Moonlight's request reaches the host, pair answers pair_failed;
// within this window that means "not yet" (as on the Play PIN pad).
const PAIR_WINDOW_MS = 60000;
const PAIR_RETRY_MS = 2000;
const SELECTED_KEY = "podstage.manage.sandbox";
// Start gates this page answers with a question; any other is shown.
const ASKED = ["sandbox_steam_open", "resolution_needed", "host_lock", "desktop_steam",
  "desktop_steam_account"];
// Mirror backends.BACKENDS (name, label) and config.MOONSHINE_FEC_DEFAULT.
export const BACKENDS = [["sunshine", "sunshine"], ["moonshine", "moonshine"]];
const MOONSHINE_FEC_DEFAULT = 20;
const STREAM_NAME_MAX = 63;
// Check rounds of one start; each answers a question or follows a gate
// that came up between check and start.
const START_ROUNDS = 6;

function presetLabel(value) {
  switch (value) {
    case "1": return t("fastest encoding (default)");
    case "2": return t("faster");
    case "3": return t("fast");
    case "4": return t("balanced");
    case "5": return t("slow");
    case "6": return t("slower");
    default: return t("best quality");
  }
}

function twopassLabel(value) {
  switch (value) {
    case "disabled": return t("off");
    case "quarter_res": return t("quarter resolution (default)");
    default: return t("full resolution");
  }
}

function vaapiQualityLabel(value) {
  switch (value) {
    case "auto": return t("auto (default)");
    case "speed": return t("speed");
    case "balanced": return t("balanced");
    default: return t("quality");
  }
}

function vaapiRcLabel(value) {
  switch (value) {
    case "auto": return t("auto (default)");
    case "vbr": return t("variable bitrate");
    case "cbr": return t("constant bitrate");
    case "cqp": return t("constant quality (QP)");
    case "icq": return t("intelligent constant quality");
    case "qvbr": return t("quality-defined VBR");
    default: return t("average VBR");
  }
}

function gamepadLabel(value) {
  switch (value) {
    case "auto": return t("auto (client decides)");
    case "x360": return t("Xbox 360");
    case "xone": return t("Xbox One");
    case "xseries": return t("Xbox Series");
    case "ds4": return t("DualShock 4 (PS4)");
    case "ds5": return t("DualSense (PS5)");
    case "switch": return t("Switch Pro");
    default: return t("generic HID");
  }
}

const ui = {
  content: null,
  state: null,
  list: new Map(),
  rev: null,
  name: "",
  connect: null,
  busy: "",
  error: "",
  message: "",
  jobLine: "",
  pollError: "",
  // The quality card's last result; empty shows the backend's default line.
  hint: "",
  hintError: false,
  f: null,
  preview: { etag: "", sandbox: "" },
};

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function enc(name) {
  return encodeURIComponent(name);
}

function session() {
  return (ui.state && ui.state.session) || {};
}

function runningHere() {
  const s = session();
  return Boolean(s.running) && s.sandbox === ui.name;
}

function profile() {
  return ui.list.get(ui.name) || null;
}

function lastLine(job) {
  const log = (job && job.log) || [];
  return log.length ? log[log.length - 1] : "";
}

function errorText(err) {
  if (err && err.status === 0) return t("The host does not answer.");
  if (err && err.code === "busy") {
    return t("Another start or stop is running on the host. Try again when it ends.");
  }
  if (err && err.code === "blocked" && err.blockers.length) {
    return err.blockers.map((b) => blockerText(b.code, b.detail)).join(" ");
  }
  return String((err && (err.detail || err.message)) || err);
}

function savedError(err) {
  if (err && err.code === "invalid") {
    return t("Not saved: {msg}", { msg: Object.values(err.fields).join("; ") || err.detail });
  }
  return errorText(err);
}

// A running session job (start, login, stop) of any sandbox: the host
// runs one at a time, so Start and Stop wait for it.
function laneJob() {
  return ((ui.state && ui.state.jobs) || []).find((j) => j.lane === "session" && j.state === "running")
    || null;
}

// -- controls ------------------------------------------------------------------

function button(text, cls, onclick) {
  return el("button", { type: "button", class: cls || null, "data-focus": true, onclick }, text);
}

function select(options, onchange) {
  return el("select", { "data-focus": true, onchange },
    options.map(([value, text]) => el("option", { value }, text)));
}

function number(min, max, step, onchange) {
  return el("input", { type: "number", min, max, step, inputmode: "numeric", "data-focus": true, onchange });
}

function text(maxlength, onchange) {
  return el("input", { type: "text", maxlength, autocomplete: "off", spellcheck: "false",
    "data-focus": true, onchange });
}

function field(caption, ...controls) {
  return el("label", { class: "m-field" }, el("span", { class: "m-caption" }, caption), ...controls);
}

// Several controls under one caption: a label names only its first
// control, so each control carries its own aria-label.
function group(caption, ...controls) {
  return el("div", { class: "m-field", role: "group", "aria-label": caption },
    el("span", { class: "m-caption" }, caption), ...controls);
}

function info(caption, node) {
  return el("div", { class: "m-field" }, el("span", { class: "m-caption" }, caption), node);
}

function card(title, ...children) {
  return el("section", { class: "card m-card" }, el("h2", {}, title), ...children);
}

function meter() {
  return el("meter", { min: "0", max: "100", value: "0" });
}

// Sets a field from the host unless the user is in it.
function setValue(node, value) {
  if (document.activeElement === node) return;
  if (node.type === "checkbox") node.checked = Boolean(value);
  else node.value = String(value);
}

function build() {
  const f = {};
  f.select = select([], () => choose(f.select.value));
  f.select.setAttribute("aria-label", t("Sandbox"));
  f.start = button(t("Start"), "primary", () => start());
  f.stop = button(t("Stop"), "danger", () => stop());
  f.pair = button(t("Pair …"), "", () => openPair());
  f.reconnect = button(t("Reconnect gamepads"), "", () => reconnect());
  f.state = el("p", { class: "m-state" });
  f.detail = el("p", { class: "m-detail", role: "status" });
  f.game = el("span");
  f.resolution = el("span", { class: "mono" });
  f.backend = select(BACKENDS, () => patch({ backend: f.backend.value }));
  f.streamName = text(STREAM_NAME_MAX, saveStreamName);
  f.streamHint = el("span", { class: "error" });

  f.interval = number(0, 300, 1, () => {
    const value = Number.parseInt(f.interval.value, 10);
    patch({ preview_interval_s: Number.isNaN(value) ? -1 : value });
  });
  f.canvas = el("canvas", { class: "m-preview-img", width: "1280", height: "800", hidden: true });
  f.previewMsg = el("p", { class: "muted", hidden: true });
  // No empty box: shown with a frame or a message.
  f.previewBox = el("div", { class: "m-preview", hidden: true }, f.canvas, f.previewMsg);

  f.fps = el("span", { class: "mono" });
  // NVIDIA only, like the desktop row: the other drivers expose no count.
  f.nvencSessions = el("span", { class: "mono", "data-role": "nvenc-sessions" });
  f.nvencRow = info("NVENC", f.nvencSessions);
  f.nvencRow.hidden = true;
  f.load = {};
  for (const key of ["gpu", "vram", "cpu", "ram"]) {
    f.load[key] = { bar: meter(), text: el("span", { class: "mono" }) };
  }

  // sunshine: bitrate cap, encoder knobs (by GPU), gamepad pin.
  f.bitrate = number(0, 1000000, 1000, saveQuality);
  f.preset = select(["1", "2", "3", "4", "5", "6", "7"].map((v) => [v, `P${v} | ${presetLabel(v)}`]),
    saveQuality);
  f.twopass = select(["disabled", "quarter_res", "full_res"].map((v) => [v, twopassLabel(v)]), saveQuality);
  f.vbv = number(0, 400, 25, saveQuality);
  f.vaapiQuality = select(["auto", "speed", "balanced", "quality"].map((v) => [v, vaapiQualityLabel(v)]),
    saveQuality);
  f.vaapiRc = select(["auto", "vbr", "cbr", "cqp", "icq", "qvbr", "avbr"].map((v) => [v, vaapiRcLabel(v)]),
    saveQuality);
  f.vaapiStrict = el("input", { type: "checkbox", "data-focus": true, onchange: saveQuality });
  f.gamepad = select(["auto", "x360", "xone", "xseries", "ds4", "ds5", "switch", "generic"]
    .map((v) => [v, gamepadLabel(v)]), saveGamepad);
  f.apply = button(t("Apply live"), "", () => applyLive());
  f.login = button(t("Show web UI login"), "", () => toggleLogin());
  f.loginBox = el("div", { class: "m-login", hidden: true });
  f.nvenc = el("div", { class: "m-row" },
    field(t("NVENC preset"), f.preset), field("Two-Pass", f.twopass), field("VBV", f.vbv, "%"));
  f.vaapi = el("div", { class: "m-row" },
    field(t("VAAPI quality"), f.vaapiQuality), field(t("Rate control"), f.vaapiRc),
    el("label", { class: "m-check" }, f.vaapiStrict, t("Strict RC buffer")));
  f.sunshine = el("div", { class: "m-panel" },
    el("div", { class: "m-row" },
      field(t("Maximum bitrate"), f.bitrate, "Kbps"),
      el("span", { class: "muted" }, t("0: as Moonlight requests"))),
    f.nvenc, f.vaapi,
    el("div", { class: "m-row" }, field(t("Gamepad"), f.gamepad)));

  // moonshine: transport and keyboard, saved for the next start.
  f.fec = number(-1, 100, 1, saveMoonshine);
  f.fecNote = el("span", { class: "muted" },
    t("moonshine default ({pct} %)", { pct: MOONSHINE_FEC_DEFAULT }));
  f.grace = number(1, 240, 1, saveMoonshine);
  f.kbLayout = text(64, saveMoonshine);
  f.kbLayout.setAttribute("placeholder", "de");
  f.kbLayout.setAttribute("aria-label", t("Keyboard"));
  f.kbVariant = text(64, saveMoonshine);
  f.kbVariant.setAttribute("placeholder", t("variant, e.g. nodeadkeys"));
  f.kbVariant.setAttribute("aria-label", t("Keyboard variant"));
  f.moonshine = el("div", { class: "m-panel" },
    el("div", { class: "m-row" },
      field(t("Error correction"), f.fec, "%"), f.fecNote,
      field(t("Keep without client"), f.grace, t(" min"))),
    el("div", { class: "m-row" }, group(t("Keyboard"), f.kbLayout, f.kbVariant)));
  f.hint = el("p", { class: "muted m-hint", role: "status" });

  const sessionCard = card(t("Session"),
    el("div", { class: "m-row" }, f.select, f.start, f.stop, f.pair, f.reconnect),
    f.state, f.detail,
    el("div", { class: "m-grid" },
      info(t("Game"), f.game),
      info(t("Resolution"), f.resolution),
      field(t("Backend"), f.backend),
      el("div", { class: "m-row" }, field(t("Server name"), f.streamName), f.streamHint)));
  const previewCard = card(t("Preview"),
    el("div", { class: "m-row" }, field(t("Refresh every"), f.interval, "s")),
    f.previewBox);
  const perfCard = card(t("Performance"),
    el("div", { class: "m-grid" },
      info("FPS", f.fps),
      ["gpu", "vram", "cpu", "ram"].map((key) =>
        info(key.toUpperCase(), el("span", { class: "m-meter" }, f.load[key].bar, f.load[key].text))),
      f.nvencRow));
  const qualityCard = card(t("Stream quality"),
    f.sunshine, f.moonshine,
    el("div", { class: "m-row" }, f.hint, f.apply, f.login),
    f.loginBox);
  f.empty = el("p", { class: "placeholder", hidden: true }, t("No sandbox yet."));
  f.page = el("div", { class: "m-cards", hidden: true }, sessionCard,
    el("div", { class: "m-pair" }, previewCard, perfCard), qualityCard);
  ui.f = f;
  return [f.empty, f.page];
}

// -- loading -------------------------------------------------------------------

async function loadList() {
  const list = await api.get("sandboxes");
  ui.list = new Map(list.map((sb) => [sb.name, sb]));
}

async function loadConnect() {
  const name = ui.name;
  ui.connect = null;
  if (!name) return;
  try {
    const info = await api.get(`session/connect?sandbox=${enc(name)}`);
    if (name === ui.name) ui.connect = info;
  } catch {
    // The placeholder stays empty; the stream name still saves.
  }
}

function storedName() {
  try {
    return localStorage.getItem(SELECTED_KEY);
  } catch {
    return null;
  }
}

// The stored choice, else the streaming sandbox, else the first.
function pickName() {
  if (ui.list.has(ui.name)) return ui.name;
  const saved = storedName();
  if (saved && ui.list.has(saved)) return saved;
  const s = session();
  if (s.running && ui.list.has(s.sandbox)) return s.sandbox;
  return ui.list.keys().next().value || "";
}

async function refresh() {
  try {
    ui.state = await api.get("state");
    if (ui.state.config_rev !== ui.rev) {
      await loadList();
      ui.rev = ui.state.config_rev;
      const name = pickName();
      if (name !== ui.name) {
        ui.name = name;
        forget();
        await loadConnect();
      }
      fillSandboxes();
      loadFields();
    }
    ui.pollError = "";
  } catch (err) {
    // 503: the state is locked for a moment; the next poll answers.
    ui.pollError = err.status === 503 ? "" : errorText(err);
  }
  update();
  // The first frame of a session that started since the last poll.
  if (runningHere() && ui.f.canvas.hidden) loadPreview();
}

async function choose(name) {
  if (!ui.list.has(name) || name === ui.name) return;
  ui.name = name;
  try {
    localStorage.setItem(SELECTED_KEY, name);
  } catch {
    // Storage disabled: the choice lasts for this page.
  }
  forget();
  loadFields();
  update();
  await loadConnect();
  loadFields();
  loadPreview();
}

// Drops what the page showed for the previous sandbox.
function forget() {
  ui.error = "";
  ui.message = "";
  ui.hint = "";
  ui.f.streamHint.textContent = "";
  hideLogin();
}

function fillSandboxes() {
  const f = ui.f;
  const names = Array.from(ui.list.keys());
  const have = Array.from(f.select.options).map((o) => o.value);
  if (names.join("\n") !== have.join("\n")) {
    f.select.replaceChildren(...names.map((n) => el("option", { value: n }, n)));
  }
  if (ui.name) f.select.value = ui.name;
}

// The selected profile's saved values into the fields.
function loadFields() {
  const f = ui.f;
  const sc = profile();
  if (!sc) return;
  const extra = sc.sunshine_extra || {};
  setValue(f.backend, sc.backend);
  setValue(f.streamName, sc.stream_name || "");
  f.streamName.setAttribute("placeholder", ui.connect && !sc.stream_name ? ui.connect.name : "");
  setValue(f.interval, sc.preview_interval_s);
  setValue(f.bitrate, extra.max_bitrate || "0");
  setValue(f.preset, extra.nvenc_preset || "1");
  setValue(f.twopass, extra.nvenc_twopass || "quarter_res");
  setValue(f.vbv, extra.nvenc_vbv_increase || "0");
  setValue(f.vaapiQuality, extra.vaapi_quality || "auto");
  setValue(f.vaapiRc, extra.vaapi_rc || "auto");
  setValue(f.vaapiStrict, extra.vaapi_strict_rc_buffer === "enabled");
  setValue(f.gamepad, extra.gamepad || "auto");
  setValue(f.fec, sc.moonshine_fec_percent);
  setValue(f.grace, sc.moonshine_disconnect_grace_min);
  setValue(f.kbLayout, sc.moonshine_keyboard_layout || "");
  setValue(f.kbVariant, sc.moonshine_keyboard_variant || "");
}

// -- state ---------------------------------------------------------------------

function stateLine() {
  const name = ui.name;
  const lane = laneJob();
  const mine = lane && lane.sandbox === name ? lane : null;
  const s = session();
  if (ui.busy === "start" || sessionJob(ui.state, name)) return [t("starting …"), "warn"];
  if (ui.busy === "stop" || (mine && mine.kind === "stop")) return [t("stopping …"), "warn"];
  if (s.running) return [t("● running") + (s.sandbox ? ` | ${s.sandbox}` : ""), "ok"];
  if (ui.error) return [t("Error"), "error"];
  return [t("○ stopped"), "muted"];
}

// The selected sandbox's gates that no question answers, shown before a
// start is tried.
function openGates() {
  const sb = ((ui.state && ui.state.sandboxes) || []).find((x) => x.name === ui.name);
  if (!sb || sb.state !== "blocked") return [];
  return sb.blockers.filter((b) => !ASKED.includes(b.code) && b.code !== "other_session"
    && b.code !== "busy");
}

function percent(value) {
  return value === null || value === undefined ? null : Math.max(0, Math.min(100, value));
}

function setLoad(key, pct, label) {
  const row = ui.f.load[key];
  const value = percent(pct);
  row.bar.value = value === null ? 0 : value;
  row.bar.hidden = value === null;
  row.text.textContent = label || "–";
}

function updatePerf() {
  const f = ui.f;
  const s = session();
  const perf = s.running ? s.perf : null;
  if (!perf) f.fps.textContent = "–";
  else if (perf.fps) f.fps.textContent = `${Math.round(perf.fps)} fps`;
  else f.fps.textContent = t("no new frames");
  const g = s.gpu || {};
  const h = s.host || {};
  const util = g.util_pct;
  setLoad("gpu", util, util === null || util === undefined ? "" : `${util} %`);
  setLoad("vram", g.mem_used_mb && g.mem_total_mb ? (g.mem_used_mb * 100) / g.mem_total_mb : null,
    g.mem_used_mb && g.mem_total_mb ? `${g.mem_used_mb} / ${g.mem_total_mb} MB` : "");
  setLoad("cpu", h.cpu_pct, h.cpu_pct === null || h.cpu_pct === undefined ? "" : `${Math.round(h.cpu_pct)} %`);
  setLoad("ram", h.mem_used_mb && h.mem_total_mb ? (h.mem_used_mb * 100) / h.mem_total_mb : null,
    h.mem_used_mb && h.mem_total_mb ? `${h.mem_used_mb} / ${h.mem_total_mb} MB` : "");
  f.nvencRow.hidden = !ui.state || ui.state.encoder !== "nvenc";
  const n = g.encoder_sessions;
  f.nvencSessions.textContent = n === null || n === undefined ? "–" : t("{n} session(s)", { n });
}

function update() {
  const f = ui.f;
  if (!f) return;
  const sc = profile();
  f.page.hidden = !sc;
  if (!sc) {
    // Nothing before the first answer; then the error or the empty list.
    f.empty.hidden = !ui.state && !ui.pollError;
    f.empty.textContent = ui.pollError || t("No sandbox yet.");
    return;
  }
  f.empty.hidden = true;
  const s = session();
  const here = runningHere();
  const busy = Boolean(ui.busy) || Boolean(laneJob());
  const [label, tone] = stateLine();
  f.state.textContent = label;
  f.state.className = `m-state ${tone}`;
  const gates = here || busy ? [] : openGates();
  const detail = ui.pollError || ui.error || ui.jobLine || ui.message
    || gates.map((b) => blockerText(b.code, b.detail)).join(" ");
  f.detail.textContent = detail;
  f.detail.className = `m-detail ${ui.pollError || ui.error ? "error" : "muted"}`;

  f.start.disabled = busy || Boolean(s.running);
  f.stop.disabled = busy || !here;
  f.pair.disabled = busy || !here;
  f.reconnect.disabled = busy || !here;

  f.game.textContent = here ? (s.game ? s.game.name : t("Big Picture / menu")) : "–";
  f.resolution.textContent = sc.resolution === "ask" ? t("chosen at start") : sc.resolution;
  // The running backend while streaming: the profile's may have changed
  // since the start.
  if (here && s.backend && document.activeElement !== f.backend) f.backend.value = s.backend;
  f.backend.disabled = Boolean(s.running);
  f.backend.title = s.running ? t("Stop the session to switch the backend.")
    : t("Each backend pairs separately.");

  const backend = here && s.backend ? s.backend : sc.backend;
  const sunshine = backend === "sunshine";
  const nvenc = !ui.state || ui.state.encoder !== "vaapi";
  f.sunshine.hidden = !sunshine;
  f.nvenc.hidden = !nvenc;
  f.vaapi.hidden = nvenc;
  f.moonshine.hidden = sunshine;
  f.fecNote.hidden = String(f.fec.value) !== "-1";
  f.apply.hidden = !sunshine;
  f.login.hidden = !sunshine;
  if (!sunshine) hideLogin();
  f.hint.textContent = ui.hint || (sunshine
    ? t("Moonlight picks bitrate and codec; the maximum only caps it.")
    : t("Bitrate and codec: set in Moonlight."));
  f.hint.className = `m-hint ${ui.hint && ui.hintError ? "error" : "muted"}`;
  updatePerf();
  if (!here) showPreviewMessage("");
}

// -- saving --------------------------------------------------------------------

function hint(text, error) {
  ui.hint = text;
  ui.hintError = Boolean(error);
  update();
}

// PATCH the selected profile. Resolves true when saved; a refusal shows
// and the fields go back to the saved values.
async function patch(body, saved) {
  const name = ui.name;
  try {
    const sc = await api.patch(`sandboxes/${enc(name)}`, body);
    ui.list.set(name, { ...ui.list.get(name), ...sc });
    if (saved) hint(saved);
    update();
    return true;
  } catch (err) {
    if (name === ui.name) {
      hint(savedError(err), true);
      loadFields();
      update();
    }
    return false;
  }
}

async function saveStreamName() {
  const f = ui.f;
  f.streamHint.textContent = "";
  const name = ui.name;
  try {
    const sc = await api.patch(`sandboxes/${enc(name)}`, { stream_name: f.streamName.value.trim() });
    ui.list.set(name, { ...ui.list.get(name), ...sc });
    await loadConnect();
    loadFields();
  } catch (err) {
    f.streamHint.textContent = err.code === "invalid"
      ? t("Not saved: at most {n} characters, no control characters.", { n: STREAM_NAME_MAX })
      : errorText(err);
  }
}

// The sunshine_extra on the host now: a merge onto the copy loaded at the
// last config change would drop a key another writer set since.
async function freshExtra() {
  await loadList();
  const sc = profile();
  return { ...((sc && sc.sunshine_extra) || {}) };
}

function intText(node, lo, hi) {
  const value = Number.parseInt(node.value, 10);
  return String(Number.isNaN(value) ? lo : Math.max(lo, Math.min(hi, value)));
}

// The encoder knobs of this GPU and the bitrate cap, as sunshine.conf
// values. The cap is sent only once it was set: a default 0 line written
// by an unrelated change would only add noise to sunshine.conf.
function qualityChanges(extra) {
  const f = ui.f;
  const changes = ui.state && ui.state.encoder === "vaapi"
    ? { vaapi_quality: f.vaapiQuality.value, vaapi_rc: f.vaapiRc.value,
      vaapi_strict_rc_buffer: f.vaapiStrict.checked ? "enabled" : "disabled" }
    : { nvenc_preset: f.preset.value, nvenc_twopass: f.twopass.value,
      nvenc_vbv_increase: intText(f.vbv, 0, 400) };
  const bitrate = intText(f.bitrate, 0, 1000000);
  if (bitrate !== "0" || "max_bitrate" in (extra || {})) changes.max_bitrate = bitrate;
  return changes;
}

async function saveQuality() {
  try {
    const extra = await freshExtra();
    await patch({ sunshine_extra: { ...extra, ...qualityChanges(extra) } },
      t("Saved. 'Apply live' applies it now."));
  } catch (err) {
    hint(savedError(err), true);
  }
}

// Only a pinned pad is written: a "gamepad = auto" line next to the
// gamepad_ds5 switch makes sunshine keep one of the two, silently.
async function saveGamepad() {
  try {
    const extra = await freshExtra();
    if (ui.f.gamepad.value === "auto") delete extra.gamepad;
    else extra.gamepad = ui.f.gamepad.value;
    await patch({ sunshine_extra: extra },
      t("Saved. Applies at the next session start."));
  } catch (err) {
    hint(savedError(err), true);
  }
}

function saveMoonshine() {
  const f = ui.f;
  f.fecNote.hidden = String(f.fec.value) !== "-1";
  return patch({
    moonshine_fec_percent: Number.parseInt(f.fec.value, 10),
    moonshine_disconnect_grace_min: Number.parseInt(f.grace.value, 10),
    moonshine_keyboard_layout: f.kbLayout.value.trim(),
    moonshine_keyboard_variant: f.kbVariant.value.trim(),
  }, t("Saved. Applies at the next session start."));
}

async function applyLive() {
  const f = ui.f;
  const name = ui.name;
  f.apply.disabled = true;
  hint(t("Applying live … (stream briefly interrupts)"));
  try {
    const sc = profile();
    const res = await api.post(`sandboxes/${enc(name)}/quality`,
      { changes: qualityChanges(sc && sc.sunshine_extra) });
    if (res.applied) hint(t("Applied live. The stream is reconnecting."));
    else if (res.error) hint(t("Saved. Live apply failed: {msg}", { msg: res.error }), true);
    else hint(t("Saved. No session running."));
  } catch (err) {
    hint(savedError(err), true);
  } finally {
    f.apply.disabled = false;
  }
}

// -- web UI login --------------------------------------------------------------

function hideLogin() {
  const f = ui.f;
  f.loginBox.replaceChildren();
  f.loginBox.hidden = true;
  f.login.textContent = t("Show web UI login");
}

function readonly(value) {
  const node = el("input", { type: "text", readonly: true, "data-focus": true, spellcheck: "false" });
  node.value = value;
  return node;
}

// Fetched on each click, dropped from the page on the next: the password
// is never part of a GET answer or the page's idle state.
async function toggleLogin() {
  const f = ui.f;
  if (!f.loginBox.hidden) {
    hideLogin();
    return;
  }
  const name = ui.name;
  try {
    const c = await api.post(`sandboxes/${enc(name)}/web-credentials`);
    // Another sandbox was selected while the request was out: its login
    // would show under the wrong name.
    if (name !== ui.name) return;
    f.loginBox.replaceChildren(
      el("div", { class: "m-row" }, field("URL", readonly(c.url)),
        el("a", { href: c.url, target: "_blank", rel: "noopener noreferrer", "data-focus": true },
          t("Open in browser"))),
      field(t("User"), readonly(c.user)),
      field(t("Password"), readonly(c.password)));
    f.loginBox.hidden = false;
    f.login.textContent = t("Hide web UI login");
  } catch (err) {
    if (name === ui.name) hint(errorText(err), true);
  }
}

// -- start, stop, reconnect ------------------------------------------------------

function resolutionChoices() {
  return Object.entries(RESOLUTION_PRESETS).map(([key, [w, h, r]]) => [`${key} | ${w}x${h}@${r}`, key]);
}

// Asks the question of one overridable gate and records the answer.
// False on Cancel.
async function answer(blocker, name, answers) {
  const line = blockerText(blocker.code, blocker.detail);
  switch (blocker.code) {
    case "resolution_needed": {
      const key = await ask(name, [line], resolutionChoices());
      if (key === null) return false;
      answers.resolution = key;
      return true;
    }
    case "desktop_steam_account": {
      // The desktop dialog's choice: close it first, or start without the
      // taken-over games.
      const pick = await ask(name, [line, t("Start anyway leaves the taken-over games out of this session.")],
        ACCOUNT_CHOICES.map(([label, field, primary]) => [t(label), field, primary]));
      if (pick === null) return false;
      answers[pick] = true;
      return true;
    }
    case "desktop_steam":
    case "sandbox_steam_open":
    case "host_lock": {
      const label = blocker.code === "host_lock" ? t("Start anyway")
        : blocker.code === "desktop_steam" ? t("Close desktop Steam and start") : t("Start");
      if (!(await ask(name, [line], [[label, true, true]]))) return false;
      answers[ANSWER_FOR[blocker.code]] = true;
      return true;
    }
    default:
      return false;
  }
}

async function follow(id) {
  const final = await api.job(id, (job) => {
    ui.jobLine = lastLine(job) || ui.jobLine;
    update();
  });
  ui.jobLine = "";
  return final;
}

function jobError(final, fallback) {
  if (final.state === "blocked" && final.blockers && final.blockers.length) {
    return final.blockers.map((b) => blockerText(b.code, b.detail)).join(" ");
  }
  return final.error || fallback;
}

// The desktop page's start: every gate a question answers is asked in
// turn and checked again with the answers; any other gate ends the start
// with its sentence. The answers hold for this one start.
async function start() {
  const name = ui.name;
  if (!name || ui.busy) return;
  // "ask" holds the buttons while a question is open; the state line says
  // "starting" only once the start is sent.
  ui.busy = "ask";
  ui.error = "";
  ui.message = "";
  update();
  const answers = {};
  try {
    for (let round = 0; round < START_ROUNDS; round += 1) {
      const { blockers } = await api.post("session/check", { sandbox: name, ...answers });
      const other = blockers.filter((b) => !ASKED.includes(b.code));
      if (other.length) {
        ui.error = other.map((b) => blockerText(b.code, b.detail)).join(" ");
        return;
      }
      if (blockers.length) {
        if (!(await answer(blockers[0], name, answers))) return;
        continue;
      }
      let res;
      ui.busy = "start";
      update();
      try {
        res = await api.post("session/start", { sandbox: name, ...answers });
      } catch (err) {
        // A gate came up between check and start: ask again.
        if (err.code === "blocked") {
          ui.busy = "ask";
          continue;
        }
        throw err;
      }
      ui.jobLine = t("Starting container (provisioning + podman) …");
      update();
      const final = await follow(res.job);
      if (final.state !== "done") ui.error = jobError(final, t("The session did not start."));
      return;
    }
    ui.error = t("The start gates kept changing. Try again.");
  } catch (err) {
    ui.error = errorText(err);
  } finally {
    ui.busy = "";
    ui.jobLine = "";
    await refresh();
  }
}

async function stop() {
  const name = ui.name;
  if (!name || ui.busy) return;
  ui.busy = "stop";
  ui.error = "";
  ui.message = "";
  update();
  try {
    const res = await api.post("session/stop", { sandbox: name });
    const final = await follow(res.job);
    if (final.state !== "done") ui.error = jobError(final, t("The session did not stop."));
  } catch (err) {
    ui.error = errorText(err);
  } finally {
    ui.busy = "";
    await refresh();
  }
}

async function reconnect() {
  if (ui.busy) return;
  ui.busy = "reconnect";
  ui.error = "";
  ui.message = "";
  update();
  try {
    const res = await api.post("session/gamepad-reconnect");
    const final = await follow(res.job);
    if (final.state === "done") ui.message = t("Gamepads disconnected and reconnected.");
    else ui.error = final.error || t("Error");
  } catch (err) {
    ui.error = errorText(err);
  } finally {
    ui.busy = "";
    update();
  }
}

// -- pairing -------------------------------------------------------------------

async function openPair() {
  const name = ui.name;
  const sc = profile();
  if (!sc) return;
  const sunshine = (session().backend || sc.backend) === "sunshine";
  const server = (ui.connect && ui.connect.name) || name;
  let chosen = "";
  let shownIds = null;
  let busy = false;
  let closed = false;
  const abort = new AbortController();
  const pin = el("input", { type: "text", inputmode: "numeric", maxlength: "4", autocomplete: "off",
    placeholder: t("PIN from Moonlight, e.g. 1234"), "data-focus": true });
  const device = sunshine ? text(64, () => {}) : null;
  if (device) device.value = name;
  const requests = el("div", { class: "m-requests" });
  const status = el("p", { role: "status" });
  const submit = el("button", { type: "submit", class: "primary", "data-focus": true }, t("Pair client"));

  // Rebuilt only when the waiting set changes: a rebuild drops the focus.
  const showRequests = (list) => {
    const ids = list.map((p) => p.id).join("\n");
    if (ids === shownIds) return;
    shownIds = ids;
    if (!list.some((p) => p.id === chosen)) chosen = list.length ? list[0].id : "";
    requests.replaceChildren();
    if (!list.length) return;
    requests.append(el("p", { class: "muted" }, t("Waiting requests")));
    for (const p of list) {
      requests.append(el("button", {
        type: "button", class: "m-request", "data-focus": true, "data-id": p.id,
        "aria-pressed": p.id === chosen ? "true" : "false",
        onclick: (event) => {
          chosen = p.id;
          for (const node of requests.querySelectorAll(".m-request")) {
            node.setAttribute("aria-pressed", node === event.currentTarget ? "true" : "false");
          }
        },
      }, el("span", {}, p.name || t("Unnamed device")), el("span", { class: "muted mono" }, p.address)));
    }
  };
  const loadRequests = async () => {
    if (!sunshine || busy) return;
    try {
      showRequests(await api.get(`session/pairings?sandbox=${enc(name)}`));
    } catch {
      // The list stays as it was; the PIN alone still pairs.
    }
  };

  async function send() {
    if (busy) return;
    if (!/^[0-9]{4}$/.test(pin.value)) {
      status.textContent = t("Enter the four digits Moonlight shows.");
      return;
    }
    busy = true;
    submit.disabled = true;
    status.textContent = t("Pairing …");
    const label = device ? device.value.trim() : "";
    const deadline = Date.now() + PAIR_WINDOW_MS;
    let result = "";
    for (;;) {
      try {
        const res = await api.post("session/pair",
          { sandbox: name, pin: pin.value, name: label, pairing_id: chosen }, { signal: abort.signal });
        if (!res.paired) result = t("PIN submitted but no pairing completed. Restart the pairing in Moonlight.");
        else if (sunshine) result = t("Client '{name}' paired. Moonlight can stream now.", { name: label || name });
        else result = t("Paired. Moonlight can stream now.");
        break;
      } catch (err) {
        if (err.name === "AbortError") return;
        if (err.code === "pair_failed" && Date.now() < deadline && !closed) {
          status.textContent = t("Waiting for Moonlight's request …");
          await sleep(PAIR_RETRY_MS);
          continue;
        }
        if (err.code === "pair_failed") result = t("No pairing request arrived. Select the host in Moonlight first.");
        else result = err.code === "invalid" ? savedError(err) : errorText(err);
        break;
      }
    }
    busy = false;
    submit.disabled = false;
    pin.value = "";
    status.textContent = result;
    shownIds = null;
    loadRequests();
  }

  const form = el("form", { class: "m-form", onsubmit: (event) => {
    event.preventDefault();
    send();
  } },
  el("p", {}, t("Select '{server}' in Moonlight and enter the 4-digit PIN it shows here.", { server })),
  field("PIN", pin),
  device ? field(t("Device name"), device) : null,
  requests,
  status,
  el("div", { class: "m-actions" }, submit,
    el("button", { type: "button", "data-focus": true, "data-back": true, onclick: () => closeDialog(layer) },
      t("Close"))));
  const layer = openDialog([el("h2", {}, t("Pair client")), form]);
  layer.cleanup.push(() => {
    closed = true;
    abort.abort();
  });
  every(form, POLL_MS, loadRequests);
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

// Fetched with the last ETag; a 304 keeps the frame. Drawn on a canvas:
// the CSP allows no blob: or data: image source.
async function loadPreview() {
  const f = ui.f;
  if (!f || !runningHere() || !ui.content.isConnected) return;
  const name = ui.name;
  const p = ui.preview;
  if (p.sandbox !== name) {
    p.sandbox = name;
    p.etag = "";
  }
  const headers = p.etag ? { "If-None-Match": p.etag } : {};
  let resp;
  try {
    resp = await fetch(`/api/v1/session/preview.png?sandbox=${enc(name)}`,
      { headers, cache: "no-store", credentials: "same-origin" });
  } catch {
    return;
  }
  if (resp.status === 401) {
    location.assign("/login");
    return;
  }
  if (resp.status === 304 || name !== ui.name) return;
  if (!resp.ok) {
    const data = await resp.json().catch(() => null);
    const reason = data && data.error && data.error.detail;
    showPreviewMessage(reason === "off" ? t("Preview is off")
      : reason === "getting_ready"
        ? t("Steam is getting ready. The first start can take several minutes.")
        : reason === "waiting" ? t("waiting for preview …")
          : "");
    return;
  }
  let bitmap;
  try {
    bitmap = await createImageBitmap(await resp.blob());
  } catch {
    return;
  }
  if (name !== ui.name) {
    bitmap.close();
    return;
  }
  f.canvas.width = bitmap.width;
  f.canvas.height = bitmap.height;
  f.canvas.getContext("2d").drawImage(bitmap, 0, 0);
  bitmap.close();
  p.etag = resp.headers.get("ETag") || "";
  f.canvas.hidden = false;
  f.previewMsg.hidden = true;
  f.previewBox.hidden = false;
}

// -- mount ---------------------------------------------------------------------

function mount(content) {
  ui.content = content;
  ui.state = null;
  ui.rev = null;
  ui.connect = null;
  ui.busy = "";
  ui.error = "";
  ui.message = "";
  ui.jobLine = "";
  ui.pollError = "";
  ui.preview = { etag: "", sandbox: "" };
  content.append(...build());
  every(content, POLL_MS, refresh);
  every(content, PREVIEW_MS, loadPreview);
}

registerPage("session", mount);
