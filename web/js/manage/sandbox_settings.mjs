// The settings of the chosen sandbox as cards: games and Steam, picture and
// keyboard, storage, and what few people need behind "Advanced". A change
// saves by itself through PATCH sandboxes: a switch or a list when it is
// changed, a text on Enter or on leaving its field; only what changed is
// sent. A refusal stands in the row of its setting. A text then keeps what
// was typed, a switch or a list goes back to what the host has.
//
// The view is built once per sandbox and patched in place. update() never
// writes into a field that holds the focus or a value the host does not have
// yet, so a poll takes nothing from under the person typing.

import { el } from "../dom.mjs";
import { focus } from "../focus.mjs";
import { codeText, t } from "../i18n.mjs";
import { sessionJob, sessionOf } from "../play_state.mjs";
import { pickPath } from "./filepicker.mjs";
import { refusal } from "./sandbox_actions.mjs";
import { openGames } from "./sandbox_dialogs.mjs";
import {
  ASK, CUSTOM, differs, gamesText, isRunning, maintenanceJob, modeOf, modes, startPlan, starts, workOf,
} from "./sandbox_model.mjs";
import { button, lines, sizeText, textInput, when } from "./util.mjs";

const PORT_MIN = 1024;
const PORT_MAX = 64000;
// The two entries of the keyboard list.
const HOST = "host";
const OWN = "own";

let rowIds = 0;

// Marks a button that does nothing now. It keeps the focus and stays within
// reach of a gamepad, which a disabled one does not.
export function hold(node, held) {
  if (held) node.setAttribute("aria-disabled", "true");
  else node.removeAttribute("aria-disabled");
}

// A button that hold() can stop.
export function act(text, cls, fn, attrs) {
  return button(text, cls, (event) => {
    if (event.currentTarget.getAttribute("aria-disabled") !== "true") fn();
  }, attrs);
}

// One setting: its name, its controls, what became of the last save, and a
// line below for what holds it. The first control is the named one.
function row(caption, ...controls) {
  const id = `m-set-${++rowIds}`;
  const first = controls[0];
  const named = ["INPUT", "SELECT", "TEXTAREA"].includes(first.tagName);
  if (named) first.id = id;
  const name = el(named ? "label" : "span", { class: "m-set-name", for: named ? id : null }, caption);
  const said = el("span", { class: "m-set-said", role: "status" });
  const hint = el("p", { class: "m-set-hint muted", id: `${id}-hint`, hidden: true });
  first.setAttribute("aria-describedby", hint.id);
  const node = el("div", { class: "m-set" }, name, el("div", { class: "m-set-value" }, controls, said), hint);
  return {
    node,
    name,
    say(text, tone) {
      said.textContent = text;
      said.className = `m-set-said ${tone || "muted"}`;
    },
    hint(text) {
      hint.hidden = !text;
      hint.textContent = text;
    },
  };
}

function switchBox(attrs) {
  return el("input", { type: "checkbox", role: "switch", class: "m-switch", "data-focus": true,
    "data-action": "sandboxes.edit", ...attrs });
}

function options(list) {
  return list.map(([value, text]) => el("option", { value }, text));
}

function setOf(title, ...rows) {
  return el("section", { class: "card m-card" }, el("h2", {}, title), el("div", { class: "m-set-list" }, rows));
}

function refusalText(err) {
  const fields = err && err.code === "invalid" ? Object.values(err.fields) : [];
  return fields.length ? t("Not saved: {msg}", { msg: fields.join("; ") }) : refusal(err);
}

// page: local; box(), state(), library(), games(), sizes(), sent() as they
// are now; readLibrary() asks for the installed games anew; advanced(open)
// tells and keeps whether "Advanced" is open; save(change) sends one {patch}
// or {game, autostart}; redraw(); say(text); and what the buttons do:
// finish(), measure(), discard(), hostLogin(), rename(), remove().
// Returns {node, update, refused}; refused() is the reason of a change that
// was not taken, which is gone with the view.
export function settingsView(page) {
  const node = el("div", { class: "m-cards" });
  // The row that says "Saved.": the next save takes it back.
  let saved = null;
  // The refusal of the last save, "" once one was taken.
  let refused = "";

  // Sends the changes in order. Resolves with whether the host took all.
  async function save(at, changes) {
    const now = changes.map((c) => (c.patch ? { patch: differs(page.box(), c.patch) } : c))
      .filter((c) => !c.patch || Object.keys(c.patch).length);
    if (saved) saved.say("");
    saved = null;
    at.say("");
    try {
      for (const change of now) await page.save(change);
    } catch (err) {
      const text = refusalText(err);
      refused = text;
      at.say(text, "error");
      // Another sandbox is shown by now: the row is gone with its refusal.
      if (!node.isConnected) page.say(text);
      return false;
    }
    refused = "";
    if (now.length) {
      at.say(t("Saved."));
      saved = at;
    }
    return true;
  }

  // A text field. body(value) is the patch of what is typed.
  function typed(at, field, body) {
    let shown = field.value;
    let sent = null;
    const commit = async () => {
      const { value } = field;
      // Back at the saved value: the refusal of the other one is over.
      if (value === shown && saved !== at) {
        refused = "";
        at.say("");
      }
      if (value === shown || value === sent || field.readOnly) return;
      sent = value;
      if (await save(at, [{ patch: body(value) }])) shown = value;
      if (sent === value) sent = null;
      page.redraw();
    };
    field.addEventListener("change", commit);
    // A refused text is sent again with Enter: it raises no change event.
    if (field.tagName !== "TEXTAREA") {
      field.addEventListener("keydown", (event) => { if (event.key === "Enter") commit(); });
    }
    return {
      commit,
      held: () => document.activeElement === field || field.value !== shown,
      set(value) { field.value = shown = value; },
    };
  }

  // A switch or a list. changes(value) is what its choice sends; back() shows
  // the host's value again.
  function chosen(at, control, changes, back) {
    let busy = false;
    control.addEventListener("change", async () => {
      const list = changes(control.type === "checkbox" ? control.checked : control.value);
      if (!list) return;
      busy = true;
      const ok = await save(at, list);
      busy = false;
      if (!ok) back(page.box());
      page.redraw();
    });
    return { held: () => busy || document.activeElement === control };
  }

  function flag(at, control, key) {
    const back = (sb) => { control.checked = sb[key]; };
    const held = chosen(at, control, (on) => [{ patch: { [key]: on } }], back);
    return (sb) => { if (!held.held()) back(sb); };
  }

  // -- games and Steam ---------------------------------------------------------

  const login = el("span");
  const finish = act(t("Finish sign-in"), "", () => page.finish(),
    { "data-action": "session.finish_login", "data-key": "finish" });
  const steamRow = row(t("Steam"), login, finish);
  const shown = el("span", { class: "m-set-text" });
  const gamesRow = row(t("Games here"), shown, act(t("Choose …"), "", () => pickGames(),
    { "data-action": "sandboxes.edit", "data-key": "games" }));
  const start = el("select", { "data-focus": true, "data-action": "sandboxes.autostart",
    "data-key": "autostart" });
  const startRow = row(t("Start with the session"), start);
  let startSig = "";
  const fillStart = (sb) => {
    const { value, steam, own } = starts(sb, page.library(), page.games());
    const sig = JSON.stringify([steam, own]);
    if (sig !== startSig) {
      startSig = sig;
      const group = (label, list) => (list.length ? el("optgroup", { label }, options(list)) : null);
      start.replaceChildren(...[el("option", { value: "" }, t("Nothing")), group(t("Steam"), steam),
        group(t("Non-Steam games"), own)].filter(Boolean));
    }
    start.value = value;
  };
  const startHeld = chosen(startRow, start, (value) => startPlan(page.box(), value), fillStart);

  async function pickGames() {
    const library = await page.readLibrary();
    if (!library) return;
    openGames({ sb: page.box(), library, save: async (apps) => {
      const patch = differs(page.box(), { apps });
      try {
        if (patch.apps) await page.save({ patch });
      } catch (err) {
        return err;
      }
      page.redraw();
      return null;
    } });
  }

  function updateGames(sb, s) {
    const [text, tone] = !sb.steam ? [t("without Steam"), "muted"]
      : s && s.login ? [t("A sign-in over the stream is running."), "warn"]
        : sb.login === "logged_in" ? [t("✓ signed in"), "ok"]
          : sb.login === "bootstrapped" ? [t("✗ not signed in"), "warn"]
            : [t("✗ not signed in, Steam never ran here"), "warn"];
    login.textContent = text;
    login.className = `m-set-text ${tone}`;
    finish.hidden = !(s && s.login);
    gamesRow.node.hidden = !sb.steam;
    shown.textContent = gamesText(sb, page.library());
    if (!startHeld.held()) fillStart(sb);
  }

  // -- picture and keyboard ----------------------------------------------------

  const follow = switchBox({ "data-key": "dynamic_resolution" });
  const followRow = row(t("Follow the device"), follow);
  const setFollow = flag(followRow, follow, "dynamic_resolution");
  const mode = el("select", { "data-focus": true, "data-action": "sandboxes.edit", "data-key": "resolution" },
    options([...modes(), [ASK, t("Choose at the start")], [CUSTOM, t("Another one")]]));
  const size = textInput("", { class: "m-set-short", placeholder: t("WidthxHeight@Hz, e.g. 1920x1080@60"),
    "aria-label": t("Resolution"), "data-action": "sandboxes.edit", "data-key": "resolution_text" });
  const modeRow = row(t("Resolution"), mode, size);
  const ownSize = typed(modeRow, size, (value) => ({ resolution: value.trim() }));
  const fillMode = (sb) => {
    mode.value = modeOf(sb.resolution);
    size.hidden = mode.value !== CUSTOM;
    ownSize.set(mode.value === CUSTOM ? sb.resolution : "");
  };
  // "Another one" opens its field and sends nothing by itself.
  const modeHeld = chosen(modeRow, mode, (value) => {
    size.hidden = value !== CUSTOM;
    if (value === CUSTOM) return focus(size);
    ownSize.set("");
    return [{ patch: { resolution: value } }];
  }, fillMode);

  const keyboard = el("select", { "data-focus": true, "data-action": "sandboxes.edit", "data-key": "keyboard" },
    options([[HOST, t("As on the PC")], [OWN, t("Another one")]]));
  const layout = textInput("", { class: "m-set-short m-set-layout", maxlength: "64", placeholder: t("layout, e.g. de"),
    "aria-label": t("Keyboard"), "data-action": "sandboxes.edit", "data-key": "keyboard_layout" });
  const variant = textInput("", { class: "m-set-short", maxlength: "64",
    placeholder: t("variant, e.g. nodeadkeys"), "aria-label": t("Keyboard variant"),
    "data-action": "sandboxes.edit", "data-key": "keyboard_variant" });
  const keyboardRow = row(t("Keyboard"), keyboard, layout, variant);
  const ownLayout = typed(keyboardRow, layout, (value) => ({ keyboard_layout: value.trim() }));
  const ownVariant = typed(keyboardRow, variant, (value) => ({ keyboard_variant: value.trim() }));
  const fillKeyboard = (sb) => {
    keyboard.value = sb.keyboard_layout || sb.keyboard_variant ? OWN : HOST;
    layout.hidden = variant.hidden = keyboard.value === HOST;
    ownLayout.set(sb.keyboard_layout);
    ownVariant.set(sb.keyboard_variant);
  };
  const keyboardHeld = chosen(keyboardRow, keyboard, (value) => {
    layout.hidden = variant.hidden = value === HOST;
    if (value === OWN) return focus(layout);
    ownLayout.set("");
    ownVariant.set("");
    return [{ patch: { keyboard_layout: "", keyboard_variant: "" } }];
  }, fillKeyboard);

  function updatePicture(sb) {
    const asks = sb.resolution === ASK;
    setFollow(sb);
    follow.disabled = asks && !sb.dynamic_resolution;
    followRow.hint(asks ? t("The resolution is chosen at each start.") : "");
    modeRow.name.textContent = sb.dynamic_resolution ? t("Otherwise") : t("Resolution");
    if (![modeHeld, ownSize].some((c) => c.held())) fillMode(sb);
    if (![keyboardHeld, ownLayout, ownVariant].some((c) => c.held())) fillKeyboard(sb);
  }

  // -- storage -----------------------------------------------------------------

  const home = el("span", { class: "m-set-text" });
  const measure = act(t("Measure"), "", () => page.measure(),
    { "data-action": "sandboxes.measure", "data-key": "measure" });
  const homeRow = row(t("Space in use"), home, measure);
  const changes = el("span", { class: "m-set-text" });
  const discard = act(t("Discard …"), "", () => page.discard(),
    { "data-action": "sandboxes.clear_overlay", "data-key": "discard" });
  const changesRow = row(t("Changes to games"), changes, discard);

  function updateStorage(held, why) {
    const sizes = page.sizes();
    const text = (bytes) => (!sizes ? t("not measured")
      : bytes === null ? t("not measurable") : bytes ? sizeText(bytes) : t("none yet"));
    home.textContent = text(sizes && sizes.home);
    changes.textContent = text(sizes && sizes.overlay);
    homeRow.hint(sizes ? t("As of {when}", { when: when(sizes.measured) }) : "");
    changesRow.hint(why);
    hold(discard, held);
  }

  // -- advanced ----------------------------------------------------------------

  const steam = switchBox({ "data-key": "steam" });
  const withSteam = row(t("With Steam"), steam);
  const setSteam = flag(withSteam, steam, "steam");
  const port = el("input", { type: "number", min: String(PORT_MIN), max: String(PORT_MAX), step: "1",
    inputmode: "numeric", "data-focus": true, "data-action": "sandboxes.edit", "data-key": "port_base" });
  const portRow = row(t("Port"), port);
  const ownPort = typed(portRow, port, (value) => ({ port_base: Number(value) }));
  const folder = el("span", { class: "m-set-text mono m-wrap" });
  const folderRow = row(t("Folder"), folder);
  // Folders of the host: a device reads them and sends none.
  const mounts = el("textarea", { rows: "3", "data-focus": true, spellcheck: "false", readonly: !page.local,
    placeholder: "/path/to/games\n/path/to/launcher:rw", "data-action": "sandboxes.edit",
    "data-key": "extra_mounts" });
  const browse = act(t("Add folder …"), "", async () => {
    const picked = await pickPath({ title: t("Add folder …"), kind: "dir" });
    if (!picked) return;
    mounts.value = [...lines(mounts.value), picked].join("\n");
    ownMounts.commit();
  }, { "data-action": "sandboxes.mount_browse", "data-key": "mount_browse" });
  const mountsRow = row(t("Folders of the PC"), mounts, page.local ? browse : null);
  const ownMounts = typed(mountsRow, mounts, (value) => ({ extra_mounts: lines(value) }));
  const library = switchBox({ "data-key": "library_rw", disabled: !page.local });
  const libraryRow = row(t("Write game updates to the PC's library"), library);
  const setLibrary = flag(libraryRow, library, "library_rw");
  const hostLogin = act(t("Open Steam …"), "", () => page.hostLogin(),
    { "data-action": "sandboxes.host_login", "data-key": "host_login" });
  const hostRow = row(t("Steam on the PC's screen"), hostLogin);

  const only = page.local ? "" : ` ${codeText("local_only")}`;
  mountsRow.hint(t("One folder per line. Sessions cannot change it; with ':rw' at the end they can.") + only);
  libraryRow.hint(only.trim());

  const body = el("div", { class: "m-set-list", hidden: !page.advanced() }, withSteam.node, portRow.node,
    folderRow.node, mountsRow.node, libraryRow.node, page.local ? hostRow.node : null);
  const fold = button([el("strong", { class: "m-grow" }, t("Advanced")),
    el("span", { class: "muted" }, t("Port, folders of the PC, game updates"))], "m-set-fold", () => {
    page.advanced(body.hidden);
    body.hidden = !body.hidden;
    fold.setAttribute("aria-expanded", String(!body.hidden));
  }, { "aria-expanded": String(!body.hidden), "data-fold": "advanced", "data-key": "advanced" });

  function updateAdvanced(sb, runs, busy) {
    setSteam(sb);
    steam.disabled = runs;
    withSteam.hint([runs ? t("Locked while running.") : "",
      sb.steam ? "" : t("The Steam login stays; Big Picture is off.")].filter(Boolean).join(" "));
    if (!ownPort.held()) ownPort.set(String(sb.port_base));
    folder.textContent = sb.home_dir;
    if (!ownMounts.held()) ownMounts.set(sb.extra_mounts.join("\n"));
    setLibrary(sb);
    hostRow.node.hidden = !sb.steam;
    hostRow.hint(runs ? t("Locked while running.") : "");
    hold(hostLogin, runs || busy);
  }

  // -- its name and its end ----------------------------------------------------

  const rename = act(t("Rename …"), "", () => page.rename(),
    { "data-action": "sandboxes.rename", "data-key": "rename" });
  const remove = act(t("Delete …"), "danger", () => page.remove(),
    { "data-action": "sandboxes.delete", "data-key": "delete" });
  const locked = el("span", { class: "muted" });
  const next = el("p", { class: "m-set-next muted", hidden: true }, t("Changes count from the next start."));

  function update() {
    const sb = page.box();
    const state = page.state();
    const runs = isRunning(sb, state);
    const lane = Boolean(sessionJob(state, sb.name));
    const busy = Boolean(workOf(sb, state, page.sent())) || lane;
    const waits = Boolean(maintenanceJob(state)) || busy;
    const why = runs ? t("Locked while running.") : waits ? t("A job runs on the host.") : "";
    next.hidden = !runs;
    updateGames(sb, sessionOf(state, sb.name));
    updatePicture(sb);
    updateStorage(runs || waits, why);
    hold(measure, waits);
    updateAdvanced(sb, runs, busy);
    hold(rename, runs || busy);
    hold(remove, runs || waits);
    hold(finish, busy);
    locked.textContent = why;
  }

  node.append(next,
    setOf(t("Games and Steam"), steamRow.node, gamesRow.node, startRow.node),
    setOf(t("Picture and keyboard"), followRow.node, modeRow.node, keyboardRow.node),
    setOf(t("Storage"), homeRow.node, changesRow.node),
    el("section", { class: "card m-card" }, el("h2", { class: "m-set-head" }, fold), body),
    el("div", { class: "m-actions m-set-end" }, rename, remove, locked));
  return { node, update, refused: () => refused };
}
