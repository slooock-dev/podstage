// Devices page: every device of this host (browsers signed in, paired
// Moonlights), a one-time code or a PIN for another, rename, what a browser
// may do (play, or play and manage), its sandboxes and remove. Only a local
// session offers to let a device manage; the host refuses it to every other.
// Above the list, the access requests of devices without a code, with Allow
// and Deny, or one line while they are switched off, and the Moonlights that
// wait for a PIN, each with its address and its own PIN pad: the name is the
// client's choice, so the address is what tells two apart. GET auth/devices, auth/requests,
// auth/devices/pending and state every POLL_MS, so a device that redeems a
// code or asks shows up without a reload; the list is rebuilt only when it
// changed. Remove asks first; removing this device signs the page out. A
// local session with network access off links to Setup, since a code is no
// use then. The sandboxes show where there is something to choose (two of
// them, a device that lacks one or only plays); cards drawn before the host said
// which sandboxes there are keep their room, so Remove never moves. With a client package
// (hello.client) the page links the download, and Add device offers the
// client for the new device with its install line.
//
// Allow, Add device and the PIN pad ask first what the new device gets
// (access.mjs): it plays unless the host's own page picked otherwise.
//
// Another podstage that asks for the devices of this one, and taking over
// those of another one, are in handover.mjs.
//
// Device names are typed on the devices: they reach the page as text nodes
// only.

import { api, report, sleep } from "../api.mjs";
import { append, clear, el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { t } from "../i18n.mjs";
import { accessPick, accessRefusal, mayText, rightPick, sandboxList } from "./access.mjs";
import { askedCard, handoverPart } from "./handover.mjs";
import { deviceLines, openPinPad } from "./pinpad.mjs";
import { ask, closeDialog, every, openDialog, registerPage } from "./shell.mjs";
import { button, clock, enc, field, refusal, textInput, when } from "./util.mjs";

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
  // Whether the names in `sandboxes` were read: the waiting pairings, which
  // `hostKnown` counts too, fail alone while the stream host is offline.
  named: false,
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

// -- what a device may do --------------------------------------------------------

function rightsShown(d) {
  if (ui.sandboxes.length >= 2 || d.right === "play") return true;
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
      d.kind === "web" ? el("p", { class: "muted" }, mayText(d.right)) : null,
      rights ? el("p", { class: `muted m-wrap${unshown}` }, t("Sandboxes: {list}", { list: rightsText(d) })) : null),
    el("div", { class: "m-actions" },
      button(t("Rename …"), "", () => rename(d), { "data-action": "devices.rename", "data-key": `rename-${d.id}` }),
      rightOffered(d) ? button(t("Rights …"), "", () => editRight(d),
        { "data-action": "devices.right", "data-key": `right-${d.id}` }) : null,
      rights ? button(t("Sandboxes …"), unshown.trim(), () => editRights(d),
        { "data-action": "devices.sandboxes", "data-key": `sandboxes-${d.id}` }) : null,
      button(t("Remove"), "danger", () => revoke(d), { "data-action": "devices.revoke", "data-key": d.id })));
}

// A local session changes it either way; a device lowers one that manages.
function rightOffered(d) {
  return d.kind === "web" && (ui.ctx.local || d.right === "manage");
}

// A Moonlight that waits for its PIN.
function pendingRow(p) {
  return el("div", { class: "m-row" },
    el("div", { class: "m-grow m-wrap" },
      el("p", { class: "m-state" }, t("Waiting for a PIN"), ` | ${clock(p.since)}`),
      deviceLines(p)),
    button(t("Enter PIN …"), "", () => pairMoonlight(p), { "data-action": "devices.pair", "data-key": `pair-${p.request}` }));
}

function requestLines(r) {
  return el("div", { class: "m-lines" },
    el("p", {}, t("'{name}' at {address} asks for access.", { name: r.name, address: r.address })),
    el("p", { class: "m-state" }, t("Allow only if the device shows {check}.", { check: r.check })));
}

// A device asking for access without a code, or another podstage.
function requestRow(r) {
  if (r.handover) {
    return askedCard(r, { local: ui.ctx.local, answered: (text, error) => {
      say(text, error);
      load().catch(report);
    } });
  }
  return el("section", { class: "card m-card" },
    el("h2", { class: "m-sb-name" }, r.name),
    requestLines(r),
    el("div", { class: "m-actions" },
      button(t("Allow …"), "primary", () => allow(r), { "data-action": "devices.allow", "data-key": `allow-${r.id}` }),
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
  f.remote.hidden = !ui.loaded || ui.ctx.local;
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
    ui.f.handover.open(res.handover_open || 0);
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
    ui.named = true;
    ui.host = state.host;
    ui.pending = state.host.up ? (await api.get("auth/devices/pending", opts)).pending : [];
    ui.hostKnown = true;
  } catch {
    // The page keeps the last answer until the next poll.
  }
}

// -- access requests -------------------------------------------------------------

const GONE = () => t("The request expired or was answered elsewhere.");

function allow(r) {
  return letIn({
    title: t("Allow '{name}'?", { name: r.name }),
    lines: requestLines(r),
    key: "allow",
    device: r.name,
    go: el("button", { type: "submit", class: "primary", "data-focus": true, "data-action": "devices.allow" },
      t("Allow")),
    send: (grant) => api.post(`auth/requests/${enc(r.id)}/allow`, grant),
    done: async (layer) => {
      closeDialog(layer);
      say(t("'{name}' allowed.", { name: r.name }));
      await load();
    },
    failed: (layer, err) => {
      if (!err || err.status !== 404) return false;
      closeDialog(layer);
      say(GONE(), true);
      load().catch(report);
      return true;
    },
  });
}

async function deny(r) {
  try {
    await api.post(`auth/requests/${enc(r.id)}/deny`);
  } catch (err) {
    say(err && err.status === 404 ? GONE() : refusal(err), true);
    await load();
    return;
  }
  say(t("'{name}' denied.", { name: r.name }));
  await load();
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

// What a browser may do. Away from the host only down, and that says it does
// not go back from there.
function editRight(d) {
  let right = d.right;
  const errors = el("p", { class: "error", role: "alert" });
  let layer = null;
  const lower = !ui.ctx.local;
  const save = async (event) => {
    event.preventDefault();
    try {
      await api.patch(`auth/devices/${enc(d.id)}`, { right: lower ? "play" : right });
    } catch (err) {
      errors.textContent = refusal(err);
      return;
    }
    closeDialog(layer);
    await load();
  };
  const form = el("form", { class: "m-form", onsubmit: save },
    lower ? el("p", {}, t("'{name}' then only plays. Only the host can let it manage again.", { name: d.name }))
      : rightPick("right", right, (picked) => { right = picked; }),
    // Playing, its list is a limit, and "all" limits nothing.
    d.right === "manage" ? el("p", { class: "muted" },
      t("Its sandboxes stay as they are: {sandboxes}.", { sandboxes: rightsText(d) })) : null,
    errors,
    el("div", { class: "m-actions" },
      el("button", { type: "submit", class: "primary", "data-focus": true, "data-action": "devices.right" },
        lower ? t("Only play") : t("Save")),
      button(t("Cancel"), "", () => closeDialog(layer), { "data-back": true })));
  layer = openDialog([el("h2", {}, t("Rights of '{name}'", { name: d.name })), form]);
}

// Saves null for every sandbox (one added later included), else the
// ticked names; an empty list opens none.
function editRights(d) {
  const list = sandboxList({ names: ui.sandboxes, devices: ui.devices.filter((o) => o.id !== d.id), device: d.name,
    opens: d.sandboxes, changed: () => {} });
  const errors = el("p", { class: "error", role: "alert" });
  let layer = null;
  const form = el("form", { class: "m-form", onsubmit: async (event) => {
    event.preventDefault();
    try {
      await api.patch(`auth/devices/${enc(d.id)}`, { sandboxes: await list.settle() });
    } catch (err) {
      errors.textContent = accessRefusal(err);
      return;
    }
    closeDialog(layer);
    await load();
  } },
  list.node,
  errors,
  el("div", { class: "m-actions" },
    el("button", { type: "submit", class: "primary", "data-focus": true, "data-action": "devices.sandboxes" },
      t("Save")),
    button(t("Cancel"), "", () => closeDialog(layer), { "data-back": true })));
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

// What the device gets comes first, then its code: a code made before the
// choice would open what nobody chose.
async function addDevice() {
  await letIn({
    title: t("Add device"),
    key: "invite",
    go: el("button", { type: "submit", class: "primary", "data-focus": true, "data-action": "devices.invite" },
      t("Create code")),
    send: (grant) => api.post("auth/invite", grant),
    done: (layer, invite, grant) => {
      const box = layer.node.firstChild;
      append(clear(box), [
        el("h2", {}, t("Add device")),
        el("div", { class: "m-form" },
          el("p", {}, grant.right === "manage" ? mayText("manage")
            : `${mayText("play")} | ${t("Sandboxes: {list}", { list: rightsText(grant) })}`),
          codePart(invite)),
        el("div", { class: "m-actions" },
          button(t("Close"), "primary", () => closeDialog(layer), { "data-back": true })),
      ]);
      focus(focusables(box)[0]);
      layer.cleanup.push(() => {
        if (ui.content && ui.content.isConnected) load();
      });
    },
  });
}

// A dialog that lists the sandboxes opens once the host named them: a list
// that is only late would read as "there is none".
async function sandboxesKnown() {
  if (!ui.named) await (ui.hostAsk ||= loadHost().finally(() => { ui.hostAsk = null; }));
  if (!ui.named) say(t("The sandboxes could not be read. Try again."), true);
  return ui.named;
}

// The dialog of a device to let in: what it gets, then `go`, the button that
// waits for the choice. send(grant) asks the host, done(layer, answer,
// grant) goes on; failed(layer, err) is true for a refusal the page says.
async function letIn({ title, lines, key, device, go, send, done, failed }) {
  if (!await sandboxesKnown()) return;
  const errors = el("p", { class: "error", role: "alert" });
  let busy = false;
  const sync = () => { go.disabled = busy || !pick.ready(); };
  const pick = accessPick({ key, right: ui.ctx.local, names: ui.sandboxes, devices: ui.devices, device,
    changed: () => sync() });
  let layer = null;
  const form = el("form", { class: "m-form", onsubmit: async (event) => {
    event.preventDefault();
    if (busy || !pick.ready()) return;
    busy = true;
    errors.textContent = "";
    sync();
    try {
      const grant = await pick.grant();
      done(layer, await send(grant), grant);
      return;
    } catch (err) {
      if (failed && failed(layer, err)) return;
      errors.textContent = accessRefusal(err);
    }
    busy = false;
    sync();
  } },
  pick.node,
  errors,
  el("div", { class: "m-actions" }, go, button(t("Cancel"), "", () => closeDialog(layer), { "data-back": true })));
  sync();
  layer = openDialog([el("h2", {}, title), lines || null, form]);
}

// The code of an invite, where to open it and the client for it.
function codePart(invite) {
  const addresses = (invite.urls.length ? invite.urls : [invite.url]).map((url) => {
    const node = el("input", { type: "text", readonly: true, "data-focus": true, spellcheck: "false",
      "aria-label": t("Address") });
    node.value = url;
    return node;
  });
  return [
    el("p", { class: "m-code mono" }, invite.code),
    el("p", { class: "muted" }, t("Open on the new device. Single use, valid until {time}.",
      { time: clock(invite.expires) })),
    addresses,
    clientPart(invite.url),
  ];
}

// chosen: the waiting request of the row, none from the button above.
async function pairMoonlight(chosen) {
  if (!await sandboxesKnown()) return;
  openPinPad(ui.host ? ui.host.name : "podstage", async (device) => {
    say(t("'{name}' paired.", { name: device.name }));
    await load();
  }, chosen, { names: ui.sandboxes, devices: ui.devices, closed: moonlightClosed });
}

// The host opens its Moonlight ports with access from the network or a
// paired Moonlight. A device that reads this page came over the network.
function moonlightClosed() {
  return Boolean(ui.ctx.local && ui.lanOff) && !ui.devices.some((d) => d.kind === "moonlight");
}

// -- mount ---------------------------------------------------------------------

function mount(content, ctx) {
  Object.assign(ui, { content, ctx, devices: [], requests: [], requestsOn: false, pending: [],
    sandboxes: [], host: null, hostKnown: false, named: false, reserve: false, lanOff: null, lanAsk: null, hostAsk: null,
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
  f.remote = el("p", { class: "muted m-remote", hidden: true },
    t("A device you let in from here may play. Only the host lets one manage."));
  f.requests = el("div", { class: "m-cards" });
  f.rows = el("div", { class: "m-cards" });
  f.handover = handoverPart({ local: ctx.local, say, reload: load,
    known: async () => (await sandboxesKnown() ? { names: ui.sandboxes, devices: ui.devices } : null) });
  ui.f = f;
  content.append(
    el("div", { class: "m-row" }, el("h1", { class: "m-grow" }, t("Devices")), f.download, f.pair, f.add),
    f.status, f.lan, f.hostDown, f.off, f.remote, f.requests, f.pending, f.empty, f.rows, f.handover.node);
  every(content, POLL_MS, load);
  f.handover.search().catch(report);
}

registerPage("devices", mount);
