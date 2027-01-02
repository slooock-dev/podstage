// Helpers of the Games page and its editor: host error texts, labels, time
// and size text, job following, the small form controls. Pure of page
// state, so the editor modules and games.mjs share one copy.

import { api, report } from "../api.mjs";
import { el } from "../dom.mjs";
import { codeText, conversionUnsavedText, t } from "../i18n.mjs";


export const JOB_DONE = "done";
export const KINDS = ["proton", "umu", "native"];
export const SLOTS = ["grid", "wide", "hero", "logo", "icon"];
export const IMAGES = [".png", ".jpg", ".jpeg"];
// Mirrors the contract limit game_name_max (a test holds the two equal).
export const NAME_MAX = 128;
// Mirrors games.ART_UPLOAD_MAX: the upload route's own body cap.
export const UPLOAD_MAX = 16 * 1024 * 1024;
// Mirrors games.OWN_TEXT_MAX: the largest own copy edited here.
export const OWN_TEXT_MAX = 500 * 1024;
// The MO2 start list follows a typed start file after this pause.
export const MO2_DELAY_MS = 400;

const SAID_BY_CODE = ["local_only", "manage_only", "host_offline", "no_pending", "pair_failed", "not_running"];

// The detail of a refusal whose own one names something of the host, as a
// device that only plays reads it (SEE_HOST, core ops/play/reader.rs).
const SEE_HOST = "The log on the host names the reason.";

// A labelled checkbox: {box, node}.
export function check(label, action, onchange) {
  const box = el("input", { type: "checkbox", "data-focus": true, onchange, ...action });
  return { box, node: el("label", { class: "m-check" }, box, label) };
}

export function enc(name) {
  return encodeURIComponent(name);
}

// A busy of the session lock (core sandboxes.session_locked), not of a
// job lane: it says the busy blocker's sentence, as the desktop does.
export function sessionBusy(err) {
  // A busy of a job lane names the job; one without is the session lock.
  return Boolean(err && err.code === "busy" && !(err.extra && err.extra.job));
}

// The shown text of a host refusal (an ApiError, or an object with code,
// detail and extra): the sentence of a code that has one, else the host's
// detail. Every web path that shows a refusal goes through here.
export function refusal(err) {
  // A job's refusal is a plain object; only a thrown error is reported.
  if (err instanceof Error) report(err);
  if (err && err.status === 0) return t("The host does not answer.");
  if (sessionBusy(err)) return codeText("busy", err.detail);
  // A device's write that would switch sandboxes to library_rw names them:
  // the code's sentence alone reads as if the edited field were host-only.
  const switching = err && err.code === "local_only" && err.extra && err.extra.sandboxes;
  if (switching && switching.length) return switchAtHost(switching);
  // The details of these name hosts and devices in English.
  if (err && SAID_BY_CODE.includes(err.code)) return codeText(err.code, err.detail);
  if (err && err.code === "busy") return t("The host is busy with another job. Try again when it ends.");
  // The detail is a sentence of the catalog, or one that stays English.
  if (err && ["update_blocked", "update_failed"].includes(err.code)) return t(err.detail);
  if (err && err.code === "conversion_unsaved") return conversionUnsavedText(err.extra);
  if (err && err.detail === SEE_HOST) return t("The log on the host names the reason.");
  return String((err && (err.detail || err.message)) || err);
}

// The sentence of overlay sandboxes a device cannot switch to library_rw.
function switchAtHost(sandboxes) {
  return t("{sandboxes} must switch to library_rw on the host first.", { sandboxes: sandboxes.join(", ") });
}

// The refusal of a play call (check, start, stop, sign-in, logs), where
// forbidden means the device's rights. Elsewhere forbidden names a refused
// path, whose detail holds the reason.
export function playRefusal(err) {
  return err && err.code === "forbidden" ? codeText("forbidden", err.detail) : refusal(err);
}

export function playJobRefusal(job) {
  return job.code === "forbidden" ? codeText("forbidden", job.error) : jobRefusal(job);
}

// The text of a failed job (core.jobs: error, code, extra), as refusal()
// says the same code answered at once; "" for a job without either.
export function jobRefusal(job) {
  const code = job.code || "";
  const detail = job.error || "";
  if (!code && !detail) return "";
  return refusal({ code, detail, message: code, extra: job.extra || {} });
}

// Follows job id; onText sees each progress line. Resolves with the final
// job, rejects as api.job.
export function follow(id, onText) {
  return api.job(id, (job) => {
    if (job.progress && job.progress.text && onText) onText(job.progress.text);
  });
}

export function fieldErrors(err) {
  if (err && err.code === "invalid" && Object.keys(err.fields).length) {
    return Object.entries(err.fields).map(([key, msg]) =>
      t("Not saved: {msg}", { msg: `${fieldLabel(key)}: ${msg}` }));
  }
  return [refusal(err)];
}

// A key of a new game's own-add refusal reads `game.<field>`.
export function fieldLabel(key) {
  switch (key.replace(/^game\./, "")) {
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
    case "appears_in": return t("Appears in");
    case "compat_tool": return t("Compat tool");
    default: return key;
  }
}

export function prefixLabel(mode) {
  switch (mode) {
    case "shared": return t("Shared");
    case "desktop": return t("From the desktop");
    case "parallel": return t("Parallel");
    default: return mode;
  }
}

// A time on this browser's clock in the format of the browser's language,
// `parts` as Intl.DateTimeFormat takes them.
export function timeText(date, parts) {
  return date.toLocaleString(navigator.language || undefined, parts);
}

// The time of day of `seconds` since the epoch.
export function clock(seconds) {
  return timeText(new Date(seconds * 1000), { hour: "2-digit", minute: "2-digit" });
}

// `seconds` since the epoch: the clock alone today, else date and clock.
export function when(seconds) {
  if (!seconds) return t("never");
  const d = new Date(seconds * 1000);
  if (d.toDateString() === new Date().toDateString()) return clock(seconds);
  return timeText(d, { dateStyle: "medium", timeStyle: "short" });
}

export function sizeText(n) {
  for (const unit of ["B", "KB", "MB", "GB"]) {
    if (n < 1024 || unit === "GB") return unit === "B" ? `${n} B` : `${n.toFixed(1)} ${unit}`;
    n /= 1024;
  }
  return "";
}

export function artUrl(g, slot) {
  // The stored path in the query keeps a changed picture from the cache.
  return `/api/v1/games/${enc(g.id)}/art/${slot}?v=${enc(g.art[slot] || "")}`;
}

// Submits a job and follows it; resolves with the job, null when it was
// refused (said through onError). onText sees each progress line.
export async function runJob(request, onError, onText) {
  let res;
  try {
    res = await request();
  } catch (err) {
    onError(refusal(err));
    return null;
  }
  try {
    return await follow(res.job, onText);
  } catch (err) {
    onError(refusal(err));
    return null;
  }
}
export function button(text, cls, onclick, attrs) {
  return el("button", { type: "button", class: cls || null, "data-focus": true, onclick, ...attrs }, text);
}

export function field(caption, ...controls) {
  return el("label", { class: "m-field" }, el("span", { class: "m-caption" }, caption), ...controls);
}

export function info(caption, node) {
  return el("div", { class: "m-field" }, el("span", { class: "m-caption" }, caption), node);
}

export function card(title, ...children) {
  return el("section", { class: "card m-card" }, el("h2", {}, title), ...children);
}

export function textInput(value, attrs) {
  const node = el("input", { type: "text", autocomplete: "off", spellcheck: "false", "data-focus": true,
    ...attrs });
  node.value = value || "";
  return node;
}

export function sandboxPick(names, label) {
  const node = el("select", { "data-focus": true, "aria-label": label },
    names.map((n) => el("option", { value: n }, n)));
  node.hidden = names.length < 2;
  return node;
}

export function envText(env) {
  return Object.entries(env || {}).map(([k, v]) => `${k}=${v}`).join("\n");
}

export function parseEnv(text) {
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

export function lines(text) {
  return text.split("\n").map((line) => line.trim()).filter(Boolean);
}

// The picture's type by its magic bytes, "" for neither PNG nor JPEG. A
// browser may report no type for a renamed file; the host decides the same
// way.
export async function imageType(file) {
  const head = new Uint8Array(await file.slice(0, 8).arrayBuffer());
  const png = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
  if (png.every((b, i) => head[i] === b)) return "image/png";
  if (head[0] === 0xff && head[1] === 0xd8 && head[2] === 0xff) return "image/jpeg";
  return "";
}

export function slotLabel(slot) {
  switch (slot) {
    case "grid": return t("Cover 2:3");
    case "wide": return t("Wide 92:43");
    case "hero": return t("Hero 96:31");
    case "logo": return t("Logo");
    case "icon": return t("Icon");
    default: return slot;
  }
}

export function ownState(o) {
  if (o.not_regular) return [t("not applied, a link or a folder on the desktop"), "warn"];
  if (o.desktop_missing) return [t("gone on the desktop"), "warn"];
  return [o.copied ? t("copied") : t("not copied yet"), "muted"];
}

// The game editor; orig null adds a game by hand.
export function dirOf(path) {
  const p = (path || "").trim();
  const i = p.lastIndexOf("/");
  return i > 0 ? p.slice(0, i) : "";
}
