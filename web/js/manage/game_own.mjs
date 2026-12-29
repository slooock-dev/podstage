// The own copies block of the game editor: the game's list of desktop
// files that run from a per-sandbox copy, each copy's state (known after Edit
// or Reset), Edit, Reset
// from desktop and Remove. The list is the game's (Save writes it), the
// copies are the sandboxes'. A file listed but not saved yet has no copy to
// edit or reset: its row says so.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { t } from "../i18n.mjs";
import { pickPath } from "./filepicker.mjs";
import { ask } from "./shell.mjs";
import { openOwnEditor } from "./takeover.mjs";
import {
  button, dirOf, enc, fieldLabel, lines, OWN_TEXT_MAX, ownState, refusal, sandboxPick,
} from "./util.mjs";

// The refusal of an own-add: the path, or each field of the entry that does
// not hold, as `game.<field>`.
function ownErrors(err) {
  const fields = err && err.code === "invalid" ? Object.entries(err.fields) : [];
  if (!fields.length) return [refusal(err)];
  return fields.map(([key, msg]) => (key === "path" ? msg : `${fieldLabel(key)}: ${msg}`));
}

// form: the editor's nodes {kind, prefix, mounts, target}; values(): its
// current fields (an unsaved game is sent along with the first file);
// errors: where a refusal is said.
export function createOwn({ g, isNew, names, appears, home, form, values, errors }) {
  let ownFiles = [...g.own_files];
  const ownSandbox = sandboxPick(appears.length ? appears : names, t("Sandbox"));
  ownSandbox.setAttribute("data-action", "games.own_sandbox");
  const ownRows = el("div", { class: "m-panel" });
  // sandbox -> host path -> state, from the answers of Edit and Reset.
  const ownStates = new Map();
  const addOwn = button(t("Add file …"), "", async () => {
    const path = await pickPath({ title: t("Add file …"), kind: "file", start: dirOf(form.target.value),
      attrs: { "data-action": "games.own_browse" } });
    if (!path) return;
    try {
      const res = await api.post(`sandboxes/${enc(ownSandbox.value || home)}/games/own-add`,
        { ...(isNew ? {} : { original_id: g.id }), game: values(), path });
      ownFiles = [...ownFiles, res.line];
      errors.replaceChildren();
      renderOwn();
    } catch (err) {
      errors.replaceChildren(...ownErrors(err).map((msg) => el("p", {}, msg)));
    }
  }, { "data-key": "own-add", "data-action": "games.own_add" });
  ownSandbox.addEventListener("change", () => renderOwn());
  const own = el("div", { class: "m-panel m-sub-card" },
    el("div", { class: "m-row" }, el("h3", { class: "m-grow" }, t("Own copies in this sandbox")), ownSandbox),
    ownRows,
    el("div", { class: "m-actions" }, addOwn),
    el("p", { class: "muted" }, t("Used instead of the desktop files from the next session start.")));

  // The host decides which file can have an own copy and refuses the rest,
  // so a stored game always shows the card.
  function showOwn() {
    own.hidden = isNew && !ownFiles.length;
  }

  function renderOwn() {
    const sandbox = ownSandbox.value || home;
    const states = ownStates.get(sandbox) || new Map();
    const saved = new Set(g.own_files);
    ownRows.replaceChildren(...ownFiles.map((line) => {
      const o = [...states.values()].find((x) => x.path === line || x.host === line) || null;
      const stored = saved.has(line) && !isNew;
      const [text, cls] = o ? ownState(o) : stored ? ["", "muted"] : [t("Save the game first"), "muted"];
      const host = o ? o.host : line;
      const remember = (state) => {
        if (!ownStates.has(sandbox)) ownStates.set(sandbox, new Map());
        ownStates.get(sandbox).set(state.host, state);
        renderOwn();
      };
      const reset = button(t("Reset from desktop"), "", async () => {
        const yes = await ask(t("Reset from desktop"), [t("Copy the desktop's {name} over this sandbox's copy? The sandbox's changes to it are lost.",
          { name: line.split("/").pop() })], [[t("Reset"), "yes", true]]);
        if (yes !== "yes") return;
        try {
          remember(await api.post(`sandboxes/${enc(sandbox)}/games/${enc(g.id)}/own-reset`, { path: host }));
        } catch (err) {
          errors.replaceChildren(el("p", {}, refusal(err)));
        }
      }, { "data-action": "games.own_reset" });
      reset.disabled = !stored || Boolean(o && (!o.live || o.desktop_missing || o.not_regular));
      const edit = button(t("Edit"), "", async () => {
        const state = await openOwnEditor({ sandbox, gameId: g.id, host, max: OWN_TEXT_MAX,
          onError: (msg) => errors.replaceChildren(el("p", {}, msg)) });
        if (state) remember(state);
      }, { "data-action": "games.own_edit" });
      edit.disabled = !stored || Boolean(o && (!o.live || o.not_regular || (!o.copied && o.desktop_missing)));
      const drop = button("✕", "", async () => {
        const yes = await ask(t("Remove own copy"), [t("Remove {name} from the own copies? Save deletes the copies in every sandbox; the desktop file stays.",
          { name: line.split("/").pop() })], [[t("Remove"), "yes", true]]);
        if (yes !== "yes") return;
        ownFiles = ownFiles.filter((x) => x !== line);
        renderOwn();
      }, { "aria-label": t("Remove own copy"), title: t("Remove own copy") });
      return el("div", { class: "m-own-row" },
        el("span", { class: "mono m-ellipsis", title: host }, line),
        el("span", { class: cls }, text), edit, reset, drop);
    }));
    showOwn();
  }

  return { node: own, files: () => ownFiles, render: renderOwn, show: showOwn };
}
