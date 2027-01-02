// The dialogs of the Sandboxes page: a new sandbox, the games that show in
// one, its new name and its end. A new sandbox is written in one request,
// over an existing folder when "Use an existing folder" is set: the folders
// the host lists, or for a local session any path, each checked before it is
// taken. Every rule is the host's; a dialog sends values and shows the field
// messages.

import { api } from "../api.mjs";
import { append, clear, el } from "../dom.mjs";
import { deliberate } from "../focus.mjs";
import { t } from "../i18n.mjs";
import { pickPath } from "./filepicker.mjs";
import { refusal } from "./sandbox_actions.mjs";
import { pickedApps } from "./sandbox_model.mjs";
import { closeDialog, openDialog } from "./shell.mjs";
import { button, enc, field, textInput } from "./util.mjs";

// Mirrors the contract limit sandbox_name_max (a test holds the two equal).
const NAME_MAX = 64;

function fieldLabel(key) {
  switch (key) {
    case "name": return t("Name");
    case "home": return t("Folder");
    case "apps": return t("Games here");
    case "steam": return t("With Steam");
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

const errorBox = () => el("div", { class: "error", role: "alert" });

// A dialog with one form: title, its parts, the answer `go` and Cancel.
// submit() resolves with true to close it; a press while it is out is none.
function formDialog(title, parts, go, submit) {
  let layer = null;
  let busy = false;
  const form = el("form", { class: "m-form", onsubmit: async (event) => {
    event.preventDefault();
    if (busy) return;
    busy = true;
    try {
      if (await submit()) closeDialog(layer);
    } finally {
      busy = false;
    }
  } },
  parts,
  el("div", { class: "m-actions" }, go,
    button(t("Cancel"), "", () => closeDialog(layer), { "data-back": true })));
  layer = openDialog([el("h2", {}, title), form]);
}

// -- a new sandbox -------------------------------------------------------------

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
      append(clear(result), [
        el("p", {}, `${login} ${t("{n} Wine prefixes.", { n: found.prefixes })}`),
        found.leftover_names.length ? el("p", { class: "warn" },
          t("Data is left over for: {names}. A sandbox of that name takes it over.",
            { names: found.leftover_names.join(", ") })) : null]);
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

// local: the host's own session. created(sandbox) gets the host's row.
export function openNew({ local, created }) {
  const name = textInput("", { name: "name", maxlength: String(NAME_MAX), required: true,
    placeholder: t("e.g. deck, laptop, livingroom") });
  const steam = el("input", { type: "checkbox", "data-focus": true, checked: true, name: "steam" });
  const adopt = adoption(local, (folder) => {
    if (!name.value.trim()) name.value = folder;
  });
  const errors = errorBox();
  formDialog(t("New sandbox"), [
    field(t("Name"), name),
    el("label", { class: "m-check" }, steam, t("With Steam")),
    el("p", { class: "muted" }, t("Without Steam it starts the games you added yourself.")),
    adopt.node,
    errors,
  ], el("button", { type: "submit", class: "primary", "data-focus": true, "data-action": "sandboxes.add" },
    t("Create")), async () => {
    errors.replaceChildren();
    const home = adopt.value();
    if (adopt.wanted() && !home) {
      errors.replaceChildren(el("p", {}, t("Check the folder first.")));
      return false;
    }
    let row;
    try {
      row = await api.post("sandboxes", { name: name.value.trim(), steam: steam.checked,
        ...(home ? { home } : {}) });
    } catch (err) {
      showErrors(errors, err);
      return false;
    }
    // After the dialog closed: it gives the focus back to its opener first.
    setTimeout(() => created(row), 0);
    return true;
  });
}

// -- the games that show in it -------------------------------------------------

// library: the installed games. save(apps) resolves with null, or with the
// refusal as an error.
export function openGames({ sb, library, save }) {
  const selected = new Set(sb.apps);
  const all = el("input", { type: "checkbox", "data-focus": true, checked: !selected.size });
  const filter = textInput("", { placeholder: t("Filter games …"), "aria-label": t("Filter games …") });
  const count = el("p", { class: "muted", role: "status" });
  const boxes = library.map((g) => el("input", { type: "checkbox", "data-focus": true,
    value: String(g.appid), checked: !selected.size || selected.has(g.appid) }));
  const items = library.map((g, i) => el("label", { class: "m-check m-game" }, boxes[i],
    `${g.name}   (${g.appid})`));
  // Ids the host lists no more stay selected: the list cannot show them.
  const known = new Set(library.map((g) => g.appid));
  const unlisted = sb.apps.filter((id) => !known.has(id));
  const ticked = () => boxes.filter((b) => b.checked).map((b) => Number(b.value));
  const counted = () => {
    count.textContent = all.checked ? t("All {total} games included.", { total: library.length })
      : t("{n} of {total} games selected.", { n: ticked().length, total: library.length });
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
  counted();
  const errors = errorBox();
  formDialog(t("Games in '{name}'", { name: sb.name }), library.length ? [
    el("label", { class: "m-check" }, all, t("Include every installed game (and any you add later)")),
    filter, el("div", { class: "m-games" }, items), count, errors,
  ] : el("p", { class: "muted" }, t("No installed games found. Log in to the sandbox's Steam first.")),
  library.length ? el("button", { type: "submit", class: "primary", "data-focus": true,
    "data-action": "sandboxes.edit" }, t("Save")) : null, async () => {
    errors.replaceChildren();
    const apps = pickedApps(all.checked, ticked(), unlisted);
    if (!apps) {
      errors.replaceChildren(el("p", {}, t("Choose at least one game.")));
      return false;
    }
    const refused = await save(apps);
    if (refused) showErrors(errors, refused);
    return !refused;
  });
}

// -- its name and its end ------------------------------------------------------

// renamed(row) gets the host's row under the new name.
export function openRename({ sb, renamed }) {
  const name = textInput(sb.name, { maxlength: String(NAME_MAX), required: true, "aria-label": t("Name") });
  const errors = errorBox();
  formDialog(t("Rename '{name}'", { name: sb.name }), [
    field(t("Name"), name),
    el("p", { class: "muted" }, t("Renaming keeps the folder.")),
    errors,
  ], el("button", { type: "submit", class: "primary", "data-focus": true, "data-action": "sandboxes.rename" },
    t("Rename")), async () => {
    const wanted = name.value.trim();
    if (!wanted || wanted === sb.name) return false;
    let row;
    try {
      row = await api.post(`sandboxes/${enc(sb.name)}/rename`, { name: wanted });
    } catch (err) {
      showErrors(errors, err);
      return false;
    }
    setTimeout(() => renamed(row), 0);
    return true;
  });
}

// size: what its folder takes, as text. remove(withData) runs once it is
// answered; with the data only after the name was typed out.
export function openDelete({ sb, size, remove }) {
  const { name } = sb;
  const radio = (value, checked, text) => el("label", { class: "m-check" },
    el("input", { type: "radio", name: "delete-kind", value, checked, "data-focus": true,
      onchange: () => sync() }), text);
  const keep = radio("keep", true, t("Take it off the list and keep its folder"));
  const data = radio("data", false,
    t("Delete it with its folder: {home} ({size})", { home: sb.home_dir, size }));
  const typed = textInput("", { placeholder: t("Type '{name}' to confirm", { name }),
    "aria-label": t("Type '{name}' to confirm", { name }), oninput: () => sync(), hidden: true });
  const warn = el("p", { class: "muted", hidden: true }, t("Deletes the Steam login, settings and saves."));
  const go = deliberate(el("button", { type: "submit", class: "danger", "data-focus": true,
    "data-action": "sandboxes.delete" }, t("Delete")));
  const withData = () => data.querySelector("input").checked;
  function sync() {
    typed.hidden = !withData();
    warn.hidden = !withData();
    go.disabled = withData() && typed.value !== name;
  }
  sync();
  formDialog(t("Delete '{name}'", { name }), [keep, data, typed, warn], go, async () => {
    if (go.disabled) return false;
    remove(withData());
    return true;
  });
}
