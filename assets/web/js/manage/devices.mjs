// Devices page: the browsers and Decks signed in to this host, and a
// one-time code for another (the desktop app's Add device dialog). GET
// auth/devices every POLL_MS, so a device that redeems a code shows up
// without a reload; the list is rebuilt only when it changed. Revoke asks
// first; revoking this device signs the page out. No QR code: the code and
// the address are typed or opened on the new device.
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

// Rebuilds the rows when the list changed; the focused Revoke is found
// again by its device id, else the first row's.
function render() {
  const f = ui.f;
  const sig = JSON.stringify([ui.devices, ui.current, ui.loaded]);
  if (sig === ui.sig) return;
  ui.sig = sig;
  const active = document.activeElement;
  const hadFocus = f.rows.contains(active);
  const key = hadFocus ? active.dataset.key : null;
  f.rows.replaceChildren(...ui.devices.map(row));
  f.empty.hidden = ui.devices.length > 0 || !ui.loaded;
  if (!hadFocus) return;
  const items = focusables(f.rows);
  focus(items.find((n) => n.dataset.key === key) || items[0] || f.add);
}

function update() {
  const f = ui.f;
  if (!f) return;
  f.status.textContent = ui.pollError || ui.message;
  f.status.className = `m-detail ${ui.pollError || ui.error ? "error" : "muted"}`;
  render();
}

async function load() {
  try {
    const res = await api.get("auth/devices");
    ui.devices = res.devices || [];
    ui.current = res.current || "";
    ui.loaded = true;
    ui.pollError = "";
  } catch (err) {
    ui.pollError = refusal(err);
  }
  update();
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
  let layer = null;
  layer = openDialog([
    el("h2", {}, t("Add device")),
    el("p", { class: "m-code mono" }, invite.code),
    el("p", { class: "muted" }, t("Open this address on the new device. The code is valid until {time} and works once.",
      { time: clock(invite.expires) })),
    address,
    el("div", { class: "m-actions" },
      el("button", { type: "button", class: "primary", "data-focus": true, "data-back": true,
        onclick: () => closeDialog(layer) }, t("Close"))),
  ]);
  layer.cleanup.push(() => {
    if (ui.content && ui.content.isConnected) load();
  });
}

// -- mount ---------------------------------------------------------------------

function mount(content) {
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
  f.status = el("p", { class: "m-detail muted", role: "status" });
  f.empty = el("p", { class: "placeholder", hidden: true }, t("No devices signed in."));
  f.rows = el("div", { class: "m-cards" });
  ui.f = f;
  content.append(
    el("div", { class: "m-row" }, el("h1", { class: "m-grow" }, t("Devices")), f.add),
    f.status, f.empty, f.rows);
  every(content, POLL_MS, load);
}

registerPage("devices", mount);
