// The saves view of the Games page: every game that syncs saves with its
// state, the time of the last sync and its snapshots (GET /api/v1/saves), in
// the host's order, conflicts first. It has no action of its own: a row opens
// the game's editor at its saves, where resolve, sync and restore are.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { t, tk } from "../i18n.mjs";
import { saveState } from "./games_model.mjs";
import { refusal, when } from "./util.mjs";

// open(entry): a row was chosen. sandboxes(): how many there are; one is not
// named.
export function savesView(open, sandboxes) {
  const error = el("p", { class: "error", role: "status", hidden: true });
  const rows = el("div", { class: "m-panel" });
  let sig = "";

  function row(s) {
    const [word, cls] = saveState(s.state);
    const facts = [t("Last sync: {time}", { time: when(s.last_sync) }),
      s.snapshots === 1 ? t("1 snapshot") : t("{n} snapshots", { n: s.snapshots })];
    if (sandboxes() > 1) facts.unshift(s.sandbox || t("All sandboxes"));
    return el("button", { type: "button", class: "m-save-row", "data-focus": true,
      "data-action": "games.saves_open", "data-key": `${s.game}/${s.sandbox || ""}`, onclick: () => open(s) },
    el("span", { class: "m-tile-name" }, s.name), el("span", { class: cls }, tk(word)),
    el("span", { class: "m-tile-sub muted" },
      ...facts.flatMap((fact, i) => [i ? " | " : "", el("span", {}, fact)])));
  }

  // An answer that fails keeps the rows away: an old "synced" says nothing.
  async function load() {
    let saves = [];
    let msg = "";
    try {
      saves = (await api.get("saves")).saves;
    } catch (err) {
      msg = refusal(err);
    }
    error.textContent = msg;
    error.hidden = !msg;
    const now = JSON.stringify([saves, sandboxes()]);
    if (now === sig) return;
    sig = now;
    const key = rows.contains(document.activeElement) ? document.activeElement.dataset.key : null;
    rows.replaceChildren(...saves.map(row));
    if (key === null) return;
    const all = focusables(rows);
    focus(all.find((n) => n.dataset.key === key) || all[0]);
  }

  return { node: el("div", { class: "m-panel", hidden: true }, error, rows), rows, load };
}
