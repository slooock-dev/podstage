// Devices page: the browsers and Decks signed in to this host, a one-time
// code for another (the desktop app's Add device dialog) and, when hello
// names a client package, its download with a link invite: the client
// signs in as this device instead of adding one. Above the list, the
// access requests of devices without a code, with Allow and Deny, or one
// line while they are switched off. GET
// auth/devices and auth/requests every POLL_MS, so a device that redeems a
// code or asks shows up without a reload; the list is rebuilt only when it
// changed. Revoke asks first; revoking this device signs the page out. No
// QR code: the code and the address are typed or opened on the new device.
//
// Device names are typed on the devices: they reach the page as text nodes
// only.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { lang, t } from "../i18n.mjs";
import { ask, closeDialog, every, openDialog, registerPage } from "./shell.mjs";

const POLL_MS = 5000;

const ui = {
  content: null,
  f: null,
  devices: [],
  requests: [],
  requestsOn: false,
  pkg: null,
  current: "",
  loaded: false,
  sig: "",
  message: "",
  error: false,
  pollError: "",
};

function when(seconds) {
  return new Date(seconds * 1000).toLocaleString(lang(), { dateStyle: "medium", timeStyle: "short" });
}

function clock(seconds) {
  return new Date(seconds * 1000).toLocaleTimeString(lang(), { hour: "2-digit", minute: "2-digit" });
}

function refusal(err) {
  if (err && err.status === 0) return t("The host does not answer.");
  return String((err && (err.detail || err.message)) || err);
}

function say(text, error) {
  ui.message = text;
  ui.error = Boolean(error);
  update();
}

// -- list ----------------------------------------------------------------------

function row(d) {
  const mine = d.id === ui.current;
  return el("section", { class: "card m-card" },
    el("div", { class: "m-row" },
      el("h2", { class: "m-sb-name m-grow" }, d.name),
      mine ? el("span", { class: "ok" }, t("this device")) : null),
    el("p", { class: "muted" }, t("Signed in {time}", { time: when(d.created) })),
    el("div", { class: "m-actions" },
      el("button", { type: "button", class: "danger", "data-focus": true, "data-key": d.id,
        onclick: () => revoke(d) }, t("Revoke"))));
}

// A device asking for access without a code. Its name is typed on the
// device: text nodes only.
function requestRow(r) {
  return el("section", { class: "card m-card" },
    el("h2", { class: "m-sb-name" }, r.name),
    el("p", {}, t("'{name}' at {address} asks for access. Allowed, it controls podstage like any signed-in device.",
      { name: r.name, address: r.address })),
    el("p", { class: "m-state" }, t("Allow only if the device shows {check}.", { check: r.check })),
    el("div", { class: "m-actions" },
      el("button", { type: "button", class: "primary", "data-focus": true, "data-key": `allow-${r.id}`,
        onclick: () => answer(r, "allow") }, t("Allow")),
      el("button", { type: "button", "data-focus": true, "data-key": `deny-${r.id}`,
        onclick: () => answer(r, "deny") }, t("Deny"))));
}

// Rebuilds the rows when the list changed; the focused button is found
// again by its key (device id, allow-/deny-<request id>), else the first.
function render() {
  const f = ui.f;
  const sig = JSON.stringify([ui.devices, ui.current, ui.loaded, ui.requests]);
  if (sig === ui.sig) return;
  ui.sig = sig;
  const active = document.activeElement;
  const hadFocus = f.rows.contains(active) || f.requests.contains(active);
  const key = hadFocus ? active.dataset.key : null;
  f.requests.replaceChildren(...ui.requests.map(requestRow));
  f.rows.replaceChildren(...ui.devices.map(row));
  f.empty.hidden = ui.devices.length > 0 || !ui.loaded;
  if (!hadFocus) return;
  const items = [...focusables(f.requests), ...focusables(f.rows)];
  focus(items.find((n) => n.dataset.key === key) || items[0] || f.add);
}

function update() {
  const f = ui.f;
  if (!f) return;
  f.status.textContent = ui.pollError || ui.message;
  f.status.className = `m-detail ${ui.pollError || ui.error ? "error" : "muted"}`;
  f.off.hidden = !ui.loaded || ui.requestsOn;
  render();
}

async function load() {
  try {
    const [res, asked] = await Promise.all([api.get("auth/devices"), api.get("auth/requests")]);
    ui.devices = res.devices || [];
    ui.current = res.current || "";
    ui.requests = asked.requests || [];
    ui.requestsOn = asked.enabled === true;
    ui.loaded = true;
    ui.pollError = "";
  } catch (err) {
    ui.pollError = refusal(err);
  }
  update();
}

// -- access requests -------------------------------------------------------------

async function answer(r, verdict) {
  try {
    await api.post(`auth/requests/${encodeURIComponent(r.id)}/${verdict}`);
  } catch (err) {
    say(err && err.status === 404 ? t("The request expired or was answered elsewhere.") : refusal(err), true);
    await load();
    return;
  }
  say(verdict === "allow" ? t("'{name}' allowed.", { name: r.name }) : t("'{name}' denied.", { name: r.name }));
  await load();
}

// -- revoke --------------------------------------------------------------------

async function revoke(d) {
  const mine = d.id === ui.current;
  const lines = [t("'{name}' has to sign in again with a new code.", { name: d.name })];
  if (mine) lines.push(t("This is the device you are using: this page signs out."));
  const choice = await ask(t("Revoke '{name}'?", { name: d.name }), lines,
    [[t("Revoke"), true, true]]);
  if (!choice) return;
  try {
    await api.del(`auth/devices/${encodeURIComponent(d.id)}`);
  } catch (err) {
    say(refusal(err), true);
    return;
  }
  if (mine) {
    location.assign("/login");
    return;
  }
  say(t("'{name}' revoked.", { name: d.name }));
  await load();
}

// -- add -------------------------------------------------------------------------

async function addDevice() {
  let invite;
  try {
    invite = await api.post("auth/invite");
  } catch (err) {
    say(refusal(err), true);
    return;
  }
  const address = el("input", { type: "text", readonly: true, "data-focus": true,
    spellcheck: "false", "aria-label": t("Address") });
  address.value = invite.url;
  // The origin the new device reaches (invite.url avoids a loopback one).
  const client = ui.pkg && ui.requestsOn
    ? el("p", { class: "muted" }, t("Or download the client from {url} and request access there.",
      { url: `${new URL(invite.url).origin}/client` }))
    : null;
  let layer = null;
  layer = openDialog([
    el("h2", {}, t("Add device")),
    el("p", { class: "m-code mono" }, invite.code),
    el("p", { class: "muted" }, t("Open on the new device. Single use, valid until {time}.",
      { time: clock(invite.expires) })),
    address,
    client,
    el("div", { class: "m-actions" },
      el("button", { type: "button", class: "primary", "data-focus": true, "data-back": true,
        onclick: () => closeDialog(layer) }, t("Close"))),
  ]);
  layer.cleanup.push(() => {
    if (ui.content && ui.content.isConnected) load();
  });
}

// -- client download -------------------------------------------------------------

function sizeText(n) {
  for (const unit of ["B", "KB", "MB", "GB"]) {
    if (n < 1024 || unit === "GB") return unit === "B" ? `${n} B` : `${n.toFixed(1)} ${unit}`;
    n /= 1024;
  }
  return "";
}

// The package hello names, null without one.
function clientPackage(hello) {
  return hello && hello.client && typeof hello.client === "object" ? hello.client : null;
}

// The line below the heading: version and size, else how to get a package.
function clientLine(pkg) {
  if (!pkg) return el("p", { class: "m-hint muted" }, t("No client package: podstage web fetch-client"));
  const known = pkg.version && typeof pkg.size === "number"
    ? t("Version {version}, {size}.", { version: pkg.version, size: sizeText(pkg.size) }) : "";
  return el("p", { class: "m-hint muted" }, known);
}

// A link invite for this device: the client signs in as this device
// instead of adding one. It replaces a live invite, as Add device does.
// The download and the script go through /i/<code>/ like the invite page:
// the file is named after host, port and code, so the client starts with
// both filled in.
async function downloadClient() {
  let invite;
  try {
    invite = await api.post("auth/invite", { link: true });
  } catch (err) {
    say(refusal(err), true);
    return;
  }
  const script = el("input", { type: "text", readonly: true, "data-focus": true,
    spellcheck: "false", "aria-label": t("Or in a console:") });
  script.value = `curl -fSsL ${invite.url}/install.sh | sh`;
  let layer = null;
  layer = openDialog([
    el("h2", {}, t("Download client (Linux / Steam Deck)")),
    el("p", {}, el("a", { class: "button primary", href: `${invite.url}/client`, download: true,
      "data-focus": true }, t("Install client"))),
    el("p", { class: "muted" }, t("Make it executable, then start it.")),
    el("p", { class: "muted" }, t("Client code, valid until {time}. Signs in as '{name}'.",
      { time: clock(invite.expires), name: invite.device || "" })),
    el("p", { class: "m-code mono" }, invite.code),
    el("p", { class: "muted" }, t("Or in a console:")),
    script,
    el("div", { class: "m-actions" },
      el("button", { type: "button", "data-focus": true, "data-back": true,
        onclick: () => closeDialog(layer) }, t("Close"))),
  ]);
}

// -- mount ---------------------------------------------------------------------

function mount(content, ctx) {
  ui.content = content;
  ui.devices = [];
  ui.current = "";
  ui.loaded = false;
  ui.sig = "";
  ui.message = "";
  ui.error = false;
  ui.pollError = "";
  const f = {};
  f.add = el("button", { type: "button", class: "primary", "data-focus": true, onclick: addDevice },
    t("Add device"));
  const pkg = clientPackage(ctx && ctx.hello);
  ui.pkg = pkg;
  ui.requests = [];
  ui.requestsOn = Boolean(ctx && ctx.hello && ctx.hello.access_requests);
  const download = pkg ? el("button", { type: "button", "data-focus": true, onclick: downloadClient },
    t("Download client (Linux / Steam Deck)")) : null;
  f.status = el("p", { class: "m-detail muted", role: "status" });
  f.empty = el("p", { class: "placeholder", hidden: true }, t("No devices signed in."));
  f.off = el("p", { class: "muted", hidden: true },
    t("Access requests are switched off: devices sign in with a code."));
  f.requests = el("div", { class: "m-cards" });
  f.rows = el("div", { class: "m-cards" });
  ui.f = f;
  content.append(
    el("div", { class: "m-row" }, el("h1", { class: "m-grow" }, t("Devices")), download, f.add),
    clientLine(pkg), f.status, f.off, f.requests, f.empty, f.rows);
  every(content, POLL_MS, load);
}

registerPage("devices", mount);
