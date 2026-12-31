// The New and Edit dialogs of the Sandboxes page, and the rename dialog. A
// new sandbox is written in one request, over an existing folder when "Use
// an existing folder" is set: the folders the host lists, or for a local
// session any path, each checked before it is taken. Every rule is the
// host's; the page sends values and shows the field messages.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { codeText, t } from "../i18n.mjs";
import { RESOLUTION_PRESETS } from "../play_state.mjs";
import { pickPath } from "./filepicker.mjs";
import { closeDialog, openDialog } from "./shell.mjs";
import { button, enc, field, lines, refusal, textInput } from "./util.mjs";

// Mirrors the contract limit sandbox_name_max (a test holds the two
// equal) and the port base range.
const NAME_MAX = 64;
const PORT_MIN = 1024;
const PORT_MAX = 64000;
const ASK = "ask";
const CUSTOM = "custom";

function fieldLabel(key) {
  switch (key) {
    case "name": return t("Name");
    case "home": return t("Folder");
    case "resolution": return t("Resolution");
    case "dynamic_resolution": return t("Follow the client's resolution");
    case "port_base": return t("Port");
    case "apps": return t("Games in this sandbox");
    case "extra_mounts": return t("Extra mounts");
    case "library_rw": return t("Host library");
    case "steam": return t("With Steam");
    case "keyboard_layout": return t("Keyboard");
    case "keyboard_variant": return t("Keyboard variant");
    default: return key;
  }
}

function showErrors(errors, err) {
  if (err && err.code === "invalid" && Object.keys(err.fields).length) {
    errors.replaceChildren(...Object.entries(err.fields).map(([key, msg]) =>
      el("p", {}, t("Not saved: {msg}", { msg: `${fieldLabel(key)}: ${msg}` }))));
  } else {
    errors.replaceChildren(el("p", {}, refusal(err)));
  }
}

// The check list of the desktop's installed games; value() is undefined
// without a list, [] for every game.
function gamePick(sb, library) {
  const selected = new Set((sb && sb.apps) || []);
  const all = el("input", { type: "checkbox", "data-focus": true, checked: !selected.size });
  const filter = el("input", { type: "text", autocomplete: "off", spellcheck: "false",
    "data-focus": true, placeholder: t("Filter games …"), "aria-label": t("Filter games …") });
  const count = el("p", { class: "muted" });
  const boxes = library.map((g) => el("input", { type: "checkbox", "data-focus": true,
    value: String(g.appid), checked: !selected.size || selected.has(g.appid) }));
  const items = library.map((g, i) => el("label", { class: "m-check m-game" }, boxes[i],
    `${g.name}   (${g.appid})`));
  const counted = () => {
    count.textContent = all.checked ? t("All {total} games included.", { total: library.length })
      : t("{n} of {total} games selected.",
        { n: boxes.filter((b) => b.checked).length, total: library.length });
  };
  all.addEventListener("change", () => {
    if (all.checked) for (const b of boxes) b.checked = true;
    counted();
  });
  for (const b of boxes) {
    b.addEventListener("change", () => {
      all.checked = false;
      counted();
    });
  }
  filter.addEventListener("input", () => {
    const needle = filter.value.toLowerCase();
    items.forEach((item, i) => {
      item.hidden = !library[i].name.toLowerCase().includes(needle);
    });
  });

  const box = el("div", { class: "m-field", role: "group", "aria-label": t("Games in this sandbox") },
    el("span", { class: "m-caption" }, t("Games in this sandbox")));
  if (!library.length) {
    box.append(el("p", { class: "muted" },
      t("No installed games found. Log in to the sandbox's Steam first.")));
    return { node: box, value: () => undefined };
  }
  counted();
  box.append(el("label", { class: "m-check" }, all, t("Include every installed game (and any you add later)")),
    filter, el("div", { class: "m-games" }, items), count);
  // Ids the host no longer lists stay selected: the list cannot show them.
  const known = new Set(library.map((g) => g.appid));
  const hidden = Array.from(selected).filter((id) => !known.has(id));
  return {
    node: box,
    value: () => (all.checked ? [] : boxes.filter((b) => b.checked).map((b) => Number(b.value))
      .concat(hidden)),
  };
}

// The "Use an existing folder" block of the New dialog. value() is the
// folder to adopt or "" for a new one; a picked folder counts once checked.
function adoption(local, onName) {
  const use = el("input", { type: "checkbox", "data-focus": true, "data-action": "sandboxes.adopt" });
  const list = el("select", { "data-focus": true, "aria-label": t("Folder") });
  const path = textInput("", { "aria-label": t("Folder") });
  const browse = button(t("Browse …"), "", async () => {
    const picked = await pickPath({ title: t("Folder"), kind: "dir", start: path.value });
    if (picked) {
      path.value = picked;
      uncheck();
    }
  }, { "data-action": "sandboxes.mount_browse" });
  const check = button(t("Check folder"), "", () => run(), { "data-action": "sandboxes.adopt_check" });
  const result = el("div", { class: "m-panel", role: "status" });
  const body = el("div", { class: "m-panel", hidden: true },
    local ? el("div", { class: "m-row" }, path, browse) : null,
    list, check, result);
  // The folder of the last check; every change of the shown one drops it.
  let checked = "";
  const uncheck = () => {
    checked = "";
    result.replaceChildren();
  };

  list.addEventListener("change", () => {
    if (local) path.value = list.value;
    uncheck();
  });
  path.addEventListener("input", uncheck);

  use.addEventListener("change", async () => {
    body.hidden = !use.checked;
    uncheck();
    if (!use.checked) return;
    try {
      const res = await api.get("sandboxes/adoptable");
      list.replaceChildren(...res.folders.map((f) => el("option", { value: f.path }, f.name)));
      list.hidden = !res.folders.length;
      if (local && res.folders.length) path.value = res.folders[0].path;
      if (!res.folders.length && !local) {
        result.replaceChildren(el("p", { class: "muted" }, t("No folder to take over in {root}.", { root: res.root })));
      }
    } catch (err) {
      result.replaceChildren(el("p", { class: "error" }, refusal(err)));
    }
  });

  async function run() {
    const wanted = local ? path.value.trim() : list.value;
    if (!wanted) return;
    try {
      const found = await api.post("sandboxes/adopt-check", { path: wanted });
      // The field moved on while the check was out: its answer is stale.
      if ((local ? path.value.trim() : list.value) !== wanted) return;
      checked = wanted;
      const login = found.login === "logged_in" ? t("Steam is logged in.") : t("No Steam login.");
      result.replaceChildren(
        el("p", {}, `${login} ${t("{n} Wine prefixes.", { n: found.prefixes })}`),
        found.leftover_names.length ? el("p", { class: "warn" },
          t("Data is left over for: {names}. A sandbox of that name takes it over.",
            { names: found.leftover_names.join(", ") })) : null);
      onName(wanted.replace(/\/+$/, "").split("/").pop());
    } catch (err) {
      checked = "";
      result.replaceChildren(el("p", { class: "error" }, refusal(err)));
    }
  }

  return {
    node: el("div", { class: "m-panel" },
      el("label", { class: "m-check" }, use, t("Use an existing folder")), body),
    wanted: () => use.checked,
    value: () => (use.checked ? checked : ""),
  };
}

// The editor: sb null for a new sandbox. running: its session runs, which
// locks Steam. local: the host's own session. done(text) closes with the
// line the page shows.
export async function openEditor({ sb, local, running, done, onClose }) {
  let library = [];
  try {
    library = (await api.get("steam/library")).apps;
  } catch (err) {
    if (err.status === 0) {
      done(refusal(err), true);
      return;
    }
  }
  const name = textInput(sb ? sb.name : "", { name: "name", maxlength: String(NAME_MAX), required: true,
    placeholder: t("e.g. deck, laptop, livingroom"), disabled: Boolean(sb) });
  const presets = Object.keys(RESOLUTION_PRESETS);
  const resolution = el("select", { "data-focus": true },
    presets.map((p) => el("option", { value: p }, p)),
    el("option", { value: ASK }, t("Choose at the start")),
    el("option", { value: CUSTOM }, t("custom")));
  const custom = textInput("", { placeholder: t("WidthxHeight@Hz, e.g. 1920x1080@60"),
    "aria-label": t("custom") });
  const current = sb ? sb.resolution : "deck";
  if (presets.includes(current) || current === ASK) {
    resolution.value = current;
  } else {
    resolution.value = CUSTOM;
    custom.value = current;
  }
  const dynamic = el("input", { type: "checkbox", "data-focus": true,
    checked: sb ? sb.dynamic_resolution : true });
  const port = el("input", { type: "number", min: String(PORT_MIN), max: String(PORT_MAX), step: "1",
    inputmode: "numeric", "data-focus": true, placeholder: sb ? "" : t("automatic") });
  if (sb) port.value = String(sb.port_base);
  const kbLayout = textInput(sb ? sb.keyboard_layout : "", { maxlength: "64", placeholder: "de",
    "aria-label": t("Keyboard") });
  const kbVariant = textInput(sb ? sb.keyboard_variant : "", { maxlength: "64",
    placeholder: t("variant, e.g. nodeadkeys"), "aria-label": t("Keyboard variant") });
  const games = gamePick(sb, library);
  // Extra mounts are host paths: a device reads them and sends none.
  const mounts = el("textarea", { rows: "3", "data-focus": true, spellcheck: "false", readonly: !local,
    placeholder: "/path/to/games\n/path/to/launcher:rw", "aria-label": t("Extra mounts") });
  mounts.value = sb ? sb.extra_mounts.join("\n") : "";
  const addMount = button(t("Add folder …"), "", async () => {
    const picked = await pickPath({ title: t("Add folder …"), kind: "dir" });
    if (picked) mounts.value = [...lines(mounts.value), picked].join("\n");
  }, { "data-action": "sandboxes.mount_browse" });
  // The host libraries plain rw in place of overlay lowerdirs: like the
  // extra mounts, a device reads the switch and sends none.
  const libraryRw = el("input", { type: "checkbox", "data-focus": true, checked: sb ? sb.library_rw : false,
    disabled: !local, "aria-label": t("Write game updates to the host library") });
  const steam = el("input", { type: "checkbox", "data-focus": true, checked: sb ? sb.steam : true,
    disabled: running, title: running ? t("Locked while running.") : null });
  const steamNote = el("p", { class: "muted", hidden: true }, t("The Steam login stays; Big Picture is off."));
  const adopt = sb ? null : adoption(local, (folder) => {
    if (!name.value.trim()) name.value = folder;
  });
  const errors = el("div", { class: "error", role: "alert" });
  let layer = null;

  const sync = () => {
    steamNote.hidden = steam.checked || !sb;
    custom.hidden = resolution.value !== CUSTOM;
    const asking = resolution.value === ASK;
    dynamic.disabled = asking;
    if (asking) dynamic.checked = false;
  };
  resolution.addEventListener("change", sync);
  steam.addEventListener("change", sync);

  function values() {
    const out = {
      resolution: resolution.value === CUSTOM ? custom.value.trim() : resolution.value,
      dynamic_resolution: dynamic.checked,
      keyboard_layout: kbLayout.value.trim(),
      keyboard_variant: kbVariant.value.trim(),
      extra_mounts: lines(mounts.value),
      library_rw: libraryRw.checked,
      steam: steam.checked,
    };
    const apps = games.value();
    if (apps !== undefined) out.apps = apps;
    if (port.value.trim() !== "") out.port_base = Number(port.value);
    return out;
  }

  // An edit sends what was changed only, so a field set elsewhere meanwhile
  // (the CLI, another browser) stays.
  const before = sb ? values() : null;
  const changed = (now) => Object.fromEntries(Object.entries(now)
    .filter(([key, value]) => JSON.stringify(value) !== JSON.stringify(before[key])));
  let saving = false;
  async function save() {
    if (saving) return;
    errors.replaceChildren();
    const data = values();
    if (adopt && adopt.wanted() && !adopt.value()) {
      errors.replaceChildren(el("p", {}, t("Check the folder first.")));
      return;
    }
    saving = true;
    const given = name.value.trim();
    try {
      if (sb) {
        await api.patch(`sandboxes/${enc(sb.name)}`, changed(data));
      } else {
        const home = adopt.value();
        await api.post("sandboxes", { name: given, ...data, ...(home ? { home } : {}) });
      }
    } catch (err) {
      showErrors(errors, err);
      return;
    } finally {
      saving = false;
    }
    closeDialog(layer);
    done(sb ? t("Profile '{name}' saved.", { name: sb.name }) : t("Sandbox {name} created.", { name: given }));
  }

  const form = el("form", { class: "m-form", onsubmit: (event) => {
    event.preventDefault();
    save();
  } },
  adopt ? adopt.node : null,
  field(t("Name"), name),
  field(t("Resolution"), resolution),
  custom,
  el("label", { class: "m-check" }, dynamic, t("Follow the client's resolution")),
  field(t("Port"), port),
  el("label", { class: "m-check" }, steam, t("With Steam")),
  steamNote,
  el("div", { class: "m-field", role: "group", "aria-label": t("Keyboard") },
    el("span", { class: "m-caption" }, t("Keyboard")), kbLayout, kbVariant),
  games.node,
  field(t("Extra mounts"), mounts),
  local ? addMount : el("p", { class: "muted" }, codeText("local_only")),
  el("p", { class: "muted" }, t("One folder per line, read-only overlay; ':rw' to write.")),
  el("label", { class: "m-check" }, libraryRw, t("Write game updates to the host library")),
  local ? null : el("p", { class: "muted" }, codeText("local_only")),
  errors,
  el("div", { class: "m-actions" },
    el("button", { type: "submit", class: "primary", "data-focus": true,
      ...(sb ? { "data-action": "sandboxes.edit" } : { "data-action": "sandboxes.add" }) }, t("Save")),
    button(t("Cancel"), "", () => closeDialog(layer), { "data-back": true })));
  sync();
  layer = openDialog([el("h2", {}, sb ? t("Edit profile") : t("New profile")), form]);
  if (onClose) layer.cleanup.push(onClose);
}

export function openRename({ sb, done }) {
  const name = textInput(sb.name, { maxlength: String(NAME_MAX), required: true, "aria-label": t("Name") });
  const errors = el("div", { class: "error", role: "alert" });
  let layer = null;
  const form = el("form", { class: "m-form", onsubmit: async (event) => {
    event.preventDefault();
    const wanted = name.value.trim();
    if (!wanted || wanted === sb.name) return;
    try {
      await api.post(`sandboxes/${enc(sb.name)}/rename`, { name: wanted });
    } catch (err) {
      showErrors(errors, err);
      return;
    }
    closeDialog(layer);
    done(t("'{old}' is now '{name}'.", { old: sb.name, name: wanted }));
  } },
  field(t("Name"), name),
  el("p", { class: "muted" }, t("Renaming keeps the folder.")),
  errors,
  el("div", { class: "m-actions" },
    el("button", { type: "submit", class: "primary", "data-focus": true, "data-action": "sandboxes.rename" },
      t("Rename")),
    button(t("Cancel"), "", () => closeDialog(layer), { "data-back": true })));
  layer = openDialog([el("h2", {}, t("Rename '{name}'", { name: sb.name })), form]);
}
