// The settings cards of Setup: access from the network, the desktop
// integration of a local session, the host and streaming settings, the
// sandbox folder and the update check. Each control saves on change through
// PATCH settings; a refusal shows and the controls go back to the saved
// values. What needs the host's desktop shows in a local session only: a
// device sees the state, never a control it cannot use.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { codeText, t } from "../i18n.mjs";
import { pickPath } from "./filepicker.mjs";
import { closeDialog, openDialog } from "./shell.mjs";
import { button, card, field, jobRefusal, refusal, textInput } from "./util.mjs";

const GUIDE_MIN = 200;
const GUIDE_MAX = 10000;
const GUIDE_DEFAULT = 2000;
const PORT_MIN = 1024;
const PORT_MAX = 65535;

function check(label, action, onchange) {
  const box = el("input", { type: "checkbox", "data-focus": true, onchange, ...action });
  return { box, node: el("label", { class: "m-check" }, box, label) };
}

function select(action, options, onchange) {
  return el("select", { "data-focus": true, onchange, ...action },
    options.map(([value, text]) => el("option", { value }, text)));
}

function number(action, min, max, onchange) {
  return el("input", { type: "number", min: String(min), max: String(max), step: "1", inputmode: "numeric",
    "data-focus": true, onchange, ...action });
}

// Sets a control from the host unless the user is in it.
function set(node, value) {
  if (document.activeElement === node) return;
  if (node.type === "checkbox") node.checked = Boolean(value);
  else node.value = String(value);
}

function languageCard(f, save) {
  f.language = select({ "data-action": "setup.language" },
    [["auto", t("Automatic (system)")], ["en", "English"], ["de", "Deutsch"]],
    () => save({ app: { language: f.language.value } }, t("Language saved. Reload the page to apply it.")));
  return card(t("Language"), field(t("Language"), f.language));
}

function hostCard(f, save, rename) {
  f.hostName = textInput("", { maxlength: "63", "data-action": "setup.host_name", onchange: rename });
  f.portBase = number({ "data-action": "setup.port_base" }, PORT_MIN, PORT_MAX,
    () => save({ host: { port_base: Number(f.portBase.value) } }));
  f.maxSessions = number({ "data-action": "setup.max_sessions" }, 1, 16,
    () => save({ host: { max_sessions: Number(f.maxSessions.value) } }));
  const same = check(t("Same Steam account in several sessions"), { "data-action": "setup.same_account" },
    () => save({ host: { same_account: f.sameAccount.checked } }));
  f.sameAccount = same.box;
  // With one sandbox there is one session: the two settings stay away.
  f.several = el("div", { class: "m-panel" }, field(t("Sessions at once"), f.maxSessions), same.node);
  return card(t("Host"), el("div", { class: "m-row" },
    field(t("Host name"), f.hostName), field(t("Port base"), f.portBase)),
    el("p", { class: "muted" }, t("Leave the host name empty for the machine's name.")), f.several);
}

// What a desktop Steam of the same user still gets of the session's input
// (the doctor's session-pads check).
function padLimit(closes) {
  return closes
    ? t("If the desktop Steam is started again during a session, it also reacts to the session's controllers.")
    : t("A running desktop Steam also reacts to the session's controllers.");
}

function streamingCard(f, save) {
  f.padLimit = el("p", { class: "muted m-pad-limit" });
  const toggle = (key, label, action) => {
    const item = check(label, action, () => save({ host: { [key]: item.box.checked } },
      t("Applies at the next session start.")));
    f[key] = item.box;
    return item.node;
  };
  const guide = check(t("Hold Select to press Guide"), { "data-action": "setup.guide_hold" }, () => {
    f.guideMs.disabled = !guide.box.checked;
    save({ host: { guide_hold_ms: guide.box.checked ? Number(f.guideMs.value) : 0 } });
  });
  f.guide = guide.box;
  f.guideMs = number({ "data-action": "setup.guide_hold" }, GUIDE_MIN, GUIDE_MAX,
    () => save({ host: { guide_hold_ms: Number(f.guideMs.value) } }));
  const hdr = check(t("HDR stream"), { "data-action": "setup.experimental" },
    () => save({ experimental: { hdr: hdr.box.checked } }, t("Applies at the next session start.")));
  f.hdr = hdr.box;
  return el("div", { class: "m-cards" },
    card(t("Streaming"),
      el("div", { class: "m-lines" },
        toggle("close_desktop_steam", t("Close the desktop Steam when a session starts"),
          { "data-action": "setup.close_desktop_steam" }),
        f.padLimit),
      toggle("close_desktop_steam_remote", t("Also for remote starts, without asking"),
        { "data-action": "setup.close_desktop_steam_remote" }),
      toggle("preview_keep_last", t("Keep the last preview frame during static scenes"),
        { "data-action": "setup.preview_keep_last" }),
      toggle("mouse_keyboard", t("Mouse and keyboard input"), { "data-action": "setup.mouse_keyboard" }),
      toggle("perf_metrics", t("Performance metrics (FPS)"), { "data-action": "setup.perf_metrics" }),
      guide.node, field(t("Hold time"), f.guideMs, "ms")),
    card(t("Experimental features"), hdr.node));
}

// Network access: a device sees the state; a local session switches it.
function networkCard(ctx, f, save) {
  f.netState = el("p", { class: "muted" });
  f.addresses = el("p", { class: "mono m-wrap" });
  f.webPort = number({ "data-action": "setup.web_port" }, PORT_MIN, PORT_MAX,
    () => save({ web: { port: Number(f.webPort.value) } }));
  const requests = check(t("Allow access requests"), { "data-action": "setup.access_requests" },
    () => save({ web: { access_requests: f.accessRequests.checked } }));
  f.accessRequests = requests.box;
  const parts = [f.netState, f.addresses];
  if (ctx.local) {
    const lan = check(t("Access from the network"), { "data-action": "setup.lan" },
      () => save({ web: { lan: f.lan.checked } }));
    f.lan = lan.box;
    f.ask = el("div", { class: "card m-banner", hidden: true },
      el("p", {}, t("Allow devices in your network to reach podstage?")),
      el("div", { class: "m-actions" },
        button(t("Yes"), "primary", () => save({ web: { lan: true } }), { "data-action": "setup.ask_lan" }),
        button(t("No"), "", () => save({ web: { lan: false } }), { "data-action": "setup.ask_lan" })));
    parts.push(f.ask, lan.node);
  }
  parts.push(field(t("Port"), f.webPort), requests.node,
    el("div", { class: "m-actions" }, button(t("Add device"), "", () => ctx.show("devices"))));
  return card(t("Access from the network"), ...parts);
}

function desktopCard(ctx, f, save, place) {
  f.tray = select({ "data-action": "setup.tray_load" },
    [["always", t("Always")], ["window", t("While the window is open")], ["off", t("Off")]],
    () => save({ app: { tray_load: f.tray.value } }));
  const notes = check(t("Notifications"), { "data-action": "setup.notifications" },
    () => save({ app: { notifications: f.notifications.checked } }));
  f.notifications = notes.box;
  const parts = [field(t("Load in the tray"), f.tray), notes.node];
  if (ctx.local) {
    f.login = select({ "data-action": "setup.login_start" },
      [["off", t("Do nothing")], ["tray", t("Start podstage in the tray")]],
      () => save({ app: { login_start: f.login.value } }));
    f.askLogin = el("div", { class: "card m-banner", hidden: true },
      el("p", {}, t("Start podstage in the tray when you sign in?")),
      el("div", { class: "m-actions" },
        button(t("Yes"), "primary", () => save({ app: { login_start: "tray", login_start_offered: true } }),
          { "data-action": "setup.ask_login_start" }),
        button(t("No"), "", () => save({ app: { login_start: "off", login_start_offered: true } }),
          { "data-action": "setup.ask_login_start" })));
    const menu = check(t("Show in the distribution's application menu"), { "data-action": "setup.menu_entry" },
      () => save({ app: { menu_entry: f.menu.checked } }));
    f.menu = menu.box;
    f.place = button(t("Keep the AppImage in ~/Applications"), "", () => place(), { "data-action": "setup.appimage_place" });
    f.placed = el("p", { class: "muted", hidden: true }, t("The AppImage is in ~/Applications."));
    parts.push(f.askLogin, field(t("At login"), f.login), menu.node, f.place, f.placed);
  }
  return card(t("Desktop integration"), ...parts);
}

function moveRoot(page) {
  const path = textInput(page.settings.sandbox_root, { "aria-label": t("Sandbox folder") });
  const errors = el("p", { class: "error", role: "alert" });
  const note = el("p", { class: "muted", role: "status" });
  let layer = null;
  const cancel = button(t("Cancel"), "", () => closeDialog(layer), { "data-back": true });
  const go = button(t("Move"), "primary", async () => {
    // The dialog cannot be left while the folders move.
    go.disabled = cancel.disabled = true;
    try {
      const res = await api.post("settings/home-root", { path: path.value.trim() });
      const job = await api.job(res.job, (j) => {
        if (j.progress) note.textContent = j.progress.text;
      });
      if (job.state !== "done") {
        errors.textContent = jobRefusal(job);
      } else {
        closeDialog(layer);
        page.say(t("Sandboxes moved to {path}.", { path: job.result.path }));
        await page.reload();
      }
    } catch (err) {
      errors.textContent = err.code === "invalid" && err.fields.path ? err.fields.path : refusal(err);
    }
    go.disabled = cancel.disabled = false;
  }, { "data-action": "setup.move_root" });
  layer = openDialog([
    el("h2", {}, t("Sandbox folder")),
    el("p", { class: "muted" }, t("Moves every sandbox into the new folder.")),
    el("div", { class: "m-row" }, path, button(t("Browse …"), "", async () => {
      const picked = await pickPath({ title: t("Sandbox folder"), kind: "dir", start: path.value });
      if (picked) path.value = picked;
    }, { "data-action": "setup.root_browse" })),
    note, errors,
    el("div", { class: "m-actions" }, go, cancel)]);
}

function updateCard(page) {
  const out = el("div", { class: "m-panel", role: "status" });
  const go = button(t("Check for updates"), "", async () => {
    go.disabled = true;
    try {
      const u = await api.post("update");
      out.replaceChildren(
        el("p", {}, u.newer ? t("Version {latest} is available (installed: {current}).", u)
          : t("podstage {current} is up to date.", u)),
        u.newer ? el("a", { href: u.url, target: "_blank", rel: "noreferrer", "data-focus": true,
          "data-action": "setup.open_release" }, t("Open release page")) : null,
        u.newer && u.image_rebuild ? el("p", { class: "muted" }, t("The update needs a new image build.")) : null);
    } catch (err) {
      out.replaceChildren(el("p", { class: "error" }, refusal(err)));
    }
    go.disabled = false;
  }, { "data-action": "setup.update" });
  return card(t("Updates"), el("p", { class: "muted mono" }, page.ctx.hello.version), go, out);
}

// page: {ctx, say, reload, running}. apply(settings, service, state) fills
// the controls; lock() holds what a running job blocks.
export function settingsCards(page) {
  const f = {};
  const ctx = page.ctx;

  async function save(body, done) {
    try {
      page.settings = await api.patch("settings", body);
      page.say(done || "");
    } catch (err) {
      page.say(err.code === "invalid" && Object.keys(err.fields).length
        ? t("Not saved: {msg}", { msg: Object.values(err.fields).join("; ") }) : refusal(err), true);
    }
    await page.reload();
  }

  async function place() {
    f.place.disabled = true;
    try {
      const job = await api.job((await api.post("appimage/place")).job);
      if (job.state !== "done") {
        page.say(jobRefusal(job), true);
      } else {
        const left = job.result.left.join(", ");
        page.say(t("Moved to {path}. Quit and start podstage again to use it.", { path: job.result.path })
          + (left ? ` ${t("Still to do: {left}", { left })}` : ""));
      }
    } catch (err) {
      page.say(refusal(err), true);
    }
    await page.reload();
  }

  // An emptied name is the machine's: the field shows the answer's even
  // while it keeps the focus, which apply() leaves alone.
  async function rename() {
    const name = f.hostName.value.trim();
    await save({ host: { name } });
    if (!name && !f.hostName.value) f.hostName.value = page.settings.host.name;
  }

  const root = el("p", { class: "mono m-wrap" });
  // The folder is a host path every session mounts: a device reads it.
  const locationCard = card(t("Sandbox location"), root,
    ctx.local ? button(t("Change …"), "", () => moveRoot(page), { "data-action": "setup.move_root" })
      : el("p", { class: "muted" }, codeText("local_only")));
  const nodes = [networkCard(ctx, f, save), desktopCard(ctx, f, save, place), hostCard(f, save, rename),
    streamingCard(f, save), locationCard, languageCard(f, save), updateCard(page)];

  function apply(settings, service, state) {
    const { host, web, app } = settings;
    set(f.hostName, host.name);
    set(f.portBase, host.port_base);
    set(f.maxSessions, host.max_sessions);
    set(f.sameAccount, host.same_account);
    f.several.hidden = state.sandboxes.length < 2 && host.max_sessions === 1;
    for (const key of ["close_desktop_steam", "close_desktop_steam_remote", "preview_keep_last",
      "mouse_keyboard", "perf_metrics"]) set(f[key], host[key]);
    f.padLimit.textContent = padLimit(host.close_desktop_steam);
    set(f.guide, host.guide_hold_ms > 0);
    set(f.guideMs, host.guide_hold_ms || GUIDE_DEFAULT);
    f.guideMs.disabled = !host.guide_hold_ms;
    set(f.hdr, settings.experimental.hdr === true);
    set(f.language, app.language);
    set(f.tray, app.tray_load);
    set(f.notifications, app.notifications);
    set(f.webPort, web.port);
    set(f.accessRequests, web.access_requests);
    const on = web.lan === true;
    f.netState.textContent = web.lan === null ? t("Not decided yet.")
      : on ? t("On") : t("This computer only");
    f.addresses.textContent = on ? service.addresses.join("  ") : "";
    root.textContent = settings.sandbox_root;
    if (ctx.local) {
      set(f.lan, on);
      f.ask.hidden = web.lan !== null;
      set(f.login, app.login_start);
      f.askLogin.hidden = app.login_start_offered;
      set(f.menu, app.menu_entry);
      f.place.hidden = app.appimage !== "outside";
      f.placed.hidden = app.appimage !== "placed";
    }
  }

  function lock() {
    if (f.place) f.place.disabled = page.running();
  }

  return { nodes, apply, lock };
}
