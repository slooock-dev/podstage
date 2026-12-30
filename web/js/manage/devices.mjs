// Devices page: every device of this host (browsers signed in, paired
// Moonlights), a one-time code or a PIN for another, rename, sandbox rights
// and remove. Above the list, the access requests of devices without a code,
// with Allow and Deny, or one line while they are switched off, and the
// Moonlights that wait for a PIN, each with its address and its own PIN pad:
// the name is the client's choice, so the address is what tells two apart. GET auth/devices, auth/requests,
// auth/devices/pending and state every POLL_MS, so a device that redeems a
// code or asks shows up without a reload; the list is rebuilt only when it
// changed. Remove asks first; removing this device signs the page out. A
// local session with network access off links to Setup, since a code is no
// use then. The rights show only where there is something to choose (two
// sandboxes, or a device that lacks one); cards drawn before the host said
// which sandboxes there are keep their room, so Remove never moves. With a client package
// (hello.client) the page links the download, and Add device offers the
// client for the new device with its install line.
//
// Device names are typed on the devices: they reach the page as text nodes
// only.

import { api, report, sleep } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { lang, t } from "../i18n.mjs";
import { deviceLines, openPinPad } from "./pinpad.mjs";
import { ask, closeDialog, every, openDialog, registerPage } from "./shell.mjs";
import { button, enc, field, refusal, textInput } from "./util.mjs";

const POLL_MS = 5000;
// How long the settings and the host's answer may hold back the cards.
const WARN_WAIT_MS = 1000;
// When an unanswered settings or host ask is given up, for the next poll to
// ask again.
const ASK_TIMEOUT_MS = 10000;
// Mirrors the contract limit device_name_max (a test holds the two equal).
const NAME_MAX = 40;

const ui = {
  content: null,
  ctx: null,
  f: null,
  devices: [],
  requests: [],
  requestsOn: false,
  pending: [],
  sandboxes: [],
  host: null,
  // The host answered for the sandboxes and the waiting pairings. Cards
  // drawn before that reserve the rights' room for this mount.
  hostKnown: false,
  reserve: false,
  // Null until the settings answered; only a local session asks.
  lanOff: null,
  lanAsk: null,
  hostAsk: null,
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

// The time of day of a pairing request or an invite.
function clock(seconds) {
  return new Date(seconds * 1000).toLocaleTimeString(lang(), { hour: "2-digit", minute: "2-digit" });
}

function say(text, error) {
  ui.message = text;
  ui.error = Boolean(error);
  update();
}

// -- list ----------------------------------------------------------------------

function kindText(kind) {
  if (kind === "web") return t("Browser");
  return kind === "moonlight" ? "Moonlight" : kind;
}

function rightsShown(d) {
  if (ui.sandboxes.length >= 2) return true;
  return d.sandboxes !== null && ui.sandboxes.some((name) => !d.sandboxes.includes(name));
}

function rightsText(d) {
  if (d.sandboxes === null) return t("All");
  return d.sandboxes.length ? d.sandboxes.join(", ") : t("None");
}

function row(d) {
  const mine = d.id === ui.current;
  const seen = d.last_seen === null ? t("never") : when(d.last_seen);
  const signed = d.kind === "moonlight" ? t("Paired {time}", { time: when(d.created) })
    : t("Signed in {time}", { time: when(d.created) });
  const shown = rightsShown(d);
  const rights = shown || ui.reserve;
  const unshown = shown ? "" : " m-unshown";
  return el("section", { class: "card m-card" },
    el("div", { class: "m-row" },
      el("h2", { class: "m-sb-name m-grow" }, d.name),
      mine ? el("span", { class: "ok" }, t("this device")) : null),
    el("div", { class: "m-lines" },
      el("p", { class: "muted" }, `${kindText(d.kind)} | ${signed}`),
      el("p", { class: "muted" }, t("Last seen: {time}", { time: seen })),
      rights ? el("p", { class: `muted m-wrap${unshown}` }, t("Sandboxes: {list}", { list: rightsText(d) })) : null),
    el("div", { class: "m-actions" },
      button(t("Rename …"), "", () => rename(d), { "data-action": "devices.rename", "data-key": `rename-${d.id}` }),
      rights ? button(t("Sandboxes …"), unshown.trim(), () => editRights(d),
        { "data-action": "devices.sandboxes", "data-key": `sandboxes-${d.id}` }) : null,
      button(t("Remove"), "danger", () => revoke(d), { "data-action": "devices.revoke", "data-key": d.id })));
}

// A Moonlight that waits for its PIN.
function pendingRow(p) {
  return el("div", { class: "m-row" },
    el("div", { class: "m-grow m-wrap" },
      el("p", { class: "m-state" }, t("Waiting for a PIN"), ` | ${clock(p.since)}`),
      deviceLines(p)),
    button(t("Enter PIN …"), "", () => pairMoonlight(p), { "data-action": "devices.pair", "data-key": `pair-${p.request}` }));
}

// A device asking for access without a code.
function requestRow(r) {
  return el("section", { class: "card m-card" },
    el("h2", { class: "m-sb-name" }, r.name),
    el("div", { class: "m-lines" },
      el("p", {}, t("'{name}' at {address} asks for access. Allowed, it controls podstage like any signed-in device.",
        { name: r.name, address: r.address })),
      el("p", { class: "m-state" }, t("Allow only if the device shows {check}.", { check: r.check }))),
    el("div", { class: "m-actions" },
      button(t("Allow"), "primary", () => allow(r), { "data-action": "devices.allow", "data-key": `allow-${r.id}` }),
      button(t("Deny"), "", () => deny(r), { "data-action": "devices.deny", "data-key": `deny-${r.id}` })));
}

// Rebuilds the rows when the list changed; the focused button is found
// again by its key.
function render() {
  const f = ui.f;
  if (ui.loaded && !ui.hostKnown && !ui.reserve) {
    ui.reserve = true;
    // Waiting pairings that turn up later stand below the cards.
    f.rows.after(f.pending);
  }
  const sig = JSON.stringify([ui.devices, ui.current, ui.loaded, ui.requests, ui.pending, ui.sandboxes]);
  if (sig === ui.sig) return;
  ui.sig = sig;
  const active = document.activeElement;
  const hadFocus = [f.requests, f.pending, f.rows].some((n) => n.contains(active));
  const key = hadFocus ? active.dataset.key : null;
  f.requests.replaceChildren(...ui.requests.map(requestRow));
  f.pending.replaceChildren(...ui.pending.map(pendingRow));
  f.rows.replaceChildren(...ui.devices.map(row));
  f.empty.hidden = ui.devices.length > 0 || !ui.loaded;
  if (!hadFocus) return;
  const items = [...focusables(f.requests), ...focusables(f.pending), ...focusables(f.rows)];
  focus(items.find((n) => n.dataset.key === key) || items[0] || f.add);
}

function update() {
  const f = ui.f;
  if (!f) return;
  f.status.textContent = ui.pollError || ui.message;
  f.status.className = `m-detail ${ui.pollError || ui.error ? "error" : "muted"}`;
  f.off.hidden = !ui.loaded || ui.requestsOn;
  warn(f.lan, ui.ctx.local && ui.lanOff);
  warn(f.hostDown, ui.host && !ui.host.up);
  render();
}

// A warning stands above the cards and below the status line, whose room
// keeps it off the header buttons. One that turns up once any card or row
// is drawn stands below them instead: above, it would move Allow or Remove
// under the pointer and a click aimed at it lands beside it.
function warn(node, on) {
  if (on && node.hidden) {
    const f = ui.f;
    // The waiting pairings stand before or after the rows.
    const last = f.rows.nextElementSibling === f.pending ? f.pending : f.rows;
    if ([f.requests, f.pending, f.rows].some((n) => n.childElementCount)) last.after(node);
    else f.off.before(node);
  }
  node.hidden = !on;
}

// The settings and the host's answer get WARN_WAIT_MS before the cards are
// drawn without them: a request for either that hangs would else leave the
// page empty and stop the poll. One request of each at a time.
async function load() {
  ui.lanAsk ||= loadLan().finally(() => { ui.lanAsk = null; });
  ui.hostAsk ||= loadHost().finally(() => { ui.hostAsk = null; });
  const aside = Promise.all([ui.lanAsk, ui.hostAsk]);
  try {
    const [res, asked] = await Promise.all([api.get("auth/devices"), api.get("auth/requests")]);
    ui.devices = res.devices;
    ui.current = res.current || "";
    ui.requests = asked.requests;
    ui.requestsOn = asked.enabled === true;
    ui.loaded = true;
    ui.pollError = "";
  } catch (err) {
    ui.pollError = refusal(err);
  }
  let late = true;
  await Promise.race([aside.then(() => { late = false; }), sleep(WARN_WAIT_MS)]);
  update();
  if (late) aside.then(update).catch(report);
}

async function loadLan() {
  if (!ui.ctx.local || ui.lanOff !== null) return;
  try {
    const asked = await api.get("settings", { signal: AbortSignal.timeout(ASK_TIMEOUT_MS) });
    ui.lanOff = asked.web.lan !== true;
  } catch (err) {
    // Without an answer the next poll asks again.
    if (err.status !== 0) ui.lanOff = false;
  }
}

// The sandboxes, the host's answer and the waiting pairings; a failure
// keeps what the page had.
async function loadHost() {
  try {
    const opts = { signal: AbortSignal.timeout(ASK_TIMEOUT_MS) };
    const state = await api.get("state", opts);
    ui.sandboxes = state.sandboxes.map((sb) => sb.name);
    ui.host = state.host;
    ui.pending = state.host.up ? (await api.get("auth/devices/pending", opts)).pending : [];
    ui.hostKnown = true;
  } catch {
    // The page keeps the last answer until the next poll.
  }
}

// -- access requests -------------------------------------------------------------

async function answered(r, request, said) {
  try {
    await request();
  } catch (err) {
    say(err && err.status === 404 ? t("The request expired or was answered elsewhere.") : refusal(err), true);
    await load();
    return;
  }
  say(said);
  await load();
}

function allow(r) {
  return answered(r, () => api.post(`auth/requests/${enc(r.id)}/allow`), t("'{name}' allowed.", { name: r.name }));
}

function deny(r) {
  return answered(r, () => api.post(`auth/requests/${enc(r.id)}/deny`), t("'{name}' denied.", { name: r.name }));
}

// -- rename, rights and remove ---------------------------------------------------

function rename(d) {
  const name = textInput(d.name, { maxlength: String(NAME_MAX), required: true, "aria-label": t("Device name") });
  const errors = el("p", { class: "error", role: "alert" });
  let layer = null;
  const form = el("form", { class: "m-form", onsubmit: async (event) => {
    event.preventDefault();
    try {
      await api.patch(`auth/devices/${enc(d.id)}`, { name: name.value.trim() });
    } catch (err) {
      errors.textContent = err.code === "invalid" && err.fields.name ? err.fields.name : refusal(err);
      return;
    }
    closeDialog(layer);
    await load();
  } },
  field(t("Device name"), name),
  errors,
  el("div", { class: "m-actions" },
    el("button", { type: "submit", class: "primary", "data-focus": true, "data-action": "devices.rename" },
      t("Rename")),
    button(t("Cancel"), "", () => closeDialog(layer), { "data-back": true })));
  layer = openDialog([el("h2", {}, t("Rename '{name}'", { name: d.name })), form]);
}

// Saves null for every sandbox (one added later included), else the
// ticked names; an empty list opens none.
function editRights(d) {
  const all = el("input", { type: "checkbox", name: "all", "data-focus": true, checked: d.sandboxes === null });
  const boxes = ui.sandboxes.map((name) => el("input", { type: "checkbox", value: name, "data-focus": true,
    checked: d.sandboxes === null || d.sandboxes.includes(name) }));
  const sync = () => {
    for (const box of boxes) box.disabled = all.checked;
  };
  all.addEventListener("change", sync);
  const errors = el("p", { class: "error", role: "alert" });
  let layer = null;
  const form = el("form", { class: "m-form", onsubmit: async (event) => {
    event.preventDefault();
    const sandboxes = all.checked ? null : boxes.filter((b) => b.checked).map((b) => b.value);
    try {
      await api.patch(`auth/devices/${enc(d.id)}`, { sandboxes });
    } catch (err) {
      errors.textContent = err.code === "invalid" && err.fields.sandboxes ? err.fields.sandboxes : refusal(err);
      return;
    }
    closeDialog(layer);
    await load();
  } },
  el("label", { class: "m-check" }, all, t("All")),
  ui.sandboxes.map((name, i) => el("label", { class: "m-check m-indent" }, boxes[i], name)),
  errors,
  el("div", { class: "m-actions" },
    el("button", { type: "submit", class: "primary", "data-focus": true, "data-action": "devices.sandboxes" },
      t("Save")),
    button(t("Cancel"), "", () => closeDialog(layer), { "data-back": true })));
  sync();
  layer = openDialog([el("h2", {}, t("Sandboxes of '{name}'", { name: d.name })), form]);
}

async function revoke(d) {
  const mine = d.id === ui.current;
  const lines = [d.kind === "moonlight" ? t("'{name}' has to pair again.", { name: d.name })
    : t("'{name}' has to sign in again with a new code.", { name: d.name })];
  if (mine) lines.push(t("This is the device you are using: this page signs out."));
  const choice = await ask(t("Remove '{name}'?", { name: d.name }), lines,
    [[t("Remove"), true, true, { "data-key": "revoke-yes" }]]);
  if (!choice) return;
  try {
    await api.del(`auth/devices/${enc(d.id)}`);
  } catch (err) {
    say(refusal(err), true);
    return;
  }
  if (mine) {
    location.assign("/login");
    return;
  }
  say(t("'{name}' removed.", { name: d.name }));
  await load();
}

// -- add -------------------------------------------------------------------------

// The package hello names, null without one: the download routes answer
// no_client_package then.
function clientPackage(ctx) {
  const hello = ctx && ctx.hello;
  return hello && hello.client && typeof hello.client === "object" ? hello.client : null;
}

// The client for the device an invite adds: the download through
// <url>/client is named after host, port and code, so the client starts
// with both filled in; the line does the same in a console.
function clientPart(url) {
  if (!clientPackage(ui.ctx)) return [];
  const line = el("input", { type: "text", readonly: true, "data-focus": true, spellcheck: "false",
    "aria-label": t("Or in a console:"), value: `curl -fsSL ${url}/install.sh | sh` });
  return [
    el("h3", {}, t("Linux / Steam Deck (Desktop Mode)")),
    el("p", {}, el("a", { class: "button primary", href: `${url}/client`, download: true, "data-focus": true },
      t("Install client"))),
    el("p", { class: "muted" }, t("Make it executable, then start it.")),
    el("p", { class: "muted" }, t("Or in a console:")),
    line,
  ];
}

async function addDevice() {
  let invite;
  try {
    invite = await api.post("auth/invite");
  } catch (err) {
    say(refusal(err), true);
    return;
  }
  const addresses = (invite.urls.length ? invite.urls : [invite.url]).map((url) => {
    const node = el("input", { type: "text", readonly: true, "data-focus": true, spellcheck: "false",
      "aria-label": t("Address") });
    node.value = url;
    return node;
  });
  let layer = null;
  layer = openDialog([
    el("h2", {}, t("Add device")),
    el("p", { class: "m-code mono" }, invite.code),
    el("p", { class: "muted" }, t("Open on the new device. Single use, valid until {time}.",
      { time: clock(invite.expires) })),
    addresses,
    clientPart(invite.url),
    el("div", { class: "m-actions" },
      button(t("Close"), "primary", () => closeDialog(layer), { "data-back": true })),
  ]);
  layer.cleanup.push(() => {
    if (ui.content && ui.content.isConnected) load();
  });
}

// chosen: the waiting request of the row, none from the button above.
function pairMoonlight(chosen) {
  openPinPad(ui.host ? ui.host.name : "podstage", async (device) => {
    say(t("'{name}' paired.", { name: device.name }));
    await load();
  }, chosen);
}

// -- mount ---------------------------------------------------------------------

function mount(content, ctx) {
  Object.assign(ui, { content, ctx, devices: [], requests: [], requestsOn: false, pending: [],
    sandboxes: [], host: null, hostKnown: false, reserve: false, lanOff: null, lanAsk: null, hostAsk: null,
    current: "", loaded: false, sig: "", message: "", error: false, pollError: "" });
  const f = {};
  f.add = button(t("Add device"), "primary", addDevice, { "data-action": "devices.invite" });
  f.pair = button(t("Pair Moonlight device"), "", () => pairMoonlight(null), { "data-action": "devices.pair" });
  f.download = clientPackage(ctx) ? el("a", { class: "button", href: "/client/podstage.AppImage", download: true,
    "data-focus": true }, t("Download client (Linux / Steam Deck)")) : null;
  f.hostDown = el("p", { class: "warn m-host-down", hidden: true }, t("The stream host is not running."));
  f.pending = el("div", { class: "m-panel" });
  f.status = el("p", { class: "m-detail muted", role: "status" });
  f.lan = el("div", { class: "card m-row m-banner", hidden: true },
    el("p", { class: "warn m-grow" }, t("Access from the network is off: a new device cannot reach podstage.")),
    button(t("Open Setup"), "", () => ctx.show("setup"), { "data-action": "devices.open_setup" }));
  f.empty = el("p", { class: "placeholder", hidden: true }, t("No devices signed in."));
  f.off = el("p", { class: "muted", hidden: true },
    t("Access requests are switched off: devices sign in with a code."));
  f.requests = el("div", { class: "m-cards" });
  f.rows = el("div", { class: "m-cards" });
  ui.f = f;
  content.append(
    el("div", { class: "m-row" }, el("h1", { class: "m-grow" }, t("Devices")), f.download, f.pair, f.add),
    f.status, f.lan, f.hostDown, f.off, f.requests, f.pending, f.empty, f.rows);
  every(content, POLL_MS, load);
}

registerPage("devices", mount);
