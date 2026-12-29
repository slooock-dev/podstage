// Host folder and file picker over GET /api/v1/fs: names only, inside the
// folders the host allows (home, game folders, Steam libraries), never in
// a sandbox home or a hidden folder. The host decides; a refused folder
// shows its message and the list of roots stays reachable.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { t } from "../i18n.mjs";
import { closeDialog, openDialog } from "./shell.mjs";
import { refusal } from "./util.mjs";

function join(dir, name) {
  return dir.endsWith("/") ? dir + name : `${dir}/${name}`;
}

// attrs: added to each entry button, for a picker that is an action of its own.
// Resolves with the chosen absolute path, null on Cancel. kind "dir" picks
// a folder ("Use this folder"), "file" a file whose name ends with one of
// accept (lower case, e.g. [".png", ".jpg"]; empty: any file). start is
// the folder to open first; a refused or missing one opens the roots.
export function pickPath({ title, kind = "dir", start = "", accept = [], attrs = {} }) {
  return new Promise((resolve) => {
    let layer = null;
    let current = { path: "", parent: "", entries: [], truncated: false };
    const heading = el("p", { class: "mono m-pick-path" });
    const note = el("p", { class: "muted", role: "status" });
    const list = el("div", { class: "m-pick-list" });
    const up = el("button", { type: "button", "data-focus": true, onclick: () => load(current.parent) },
      t("Up"));
    const use = el("button", { type: "button", class: "primary", "data-focus": true,
      onclick: () => done(current.path) }, t("Use this folder"));
    use.hidden = kind !== "dir";

    function done(value) {
      closeDialog(layer);
      resolve(value);
    }

    function fits(name) {
      const lower = name.toLowerCase();
      return !accept.length || accept.some((suffix) => lower.endsWith(suffix));
    }

    function render() {
      heading.textContent = current.path || t("Folders the host shares");
      up.disabled = !current.path;
      use.disabled = !current.path;
      const rows = current.entries.filter((e) => e.dir || fits(e.name)).map((e) => el("button", {
        type: "button", class: "m-pick-item", "data-focus": true, ...attrs,
        onclick: () => {
          const path = current.path ? join(current.path, e.name) : e.name;
          if (e.dir) load(path);
          else done(path);
        },
      }, e.dir ? `${e.name}/` : e.name));
      list.replaceChildren(...rows);
      // A device browses the game folders only: none set, no roots.
      if (!rows.length) {
        list.append(el("p", { class: "muted" }, current.path ? t("Nothing here.")
          : t("Nothing to browse. Set game folders on the host.")));
      }
      if (current.truncated) note.textContent = t("Only the first entries are shown.");
      const first = focusables(list)[0];
      focus(first || (current.path ? up : null) || focusables(layer.node)[0]);
    }

    async function load(path) {
      note.textContent = "";
      try {
        current = path ? await api.get(`fs?path=${encodeURIComponent(path)}&kind=${kind}`)
          : await api.get(`fs?kind=${kind}`);
      } catch (err) {
        note.textContent = err.status === 0 ? t("The host does not answer.")
          : t("Not allowed: {msg}", { msg: refusal(err) });
        if (path) {
          current = await api.get(`fs?kind=${kind}`).catch(() => current);
        }
      }
      render();
    }

    layer = openDialog([
      el("h2", {}, title),
      heading,
      list,
      note,
      el("div", { class: "m-actions" }, up, use,
        el("button", { type: "button", "data-focus": true, "data-back": true, onclick: () => done(null) },
          t("Cancel"))),
    ]);
    layer.node.querySelector(".m-dialog-box").classList.add("m-dialog-wide");
    load(start);
  });
}
