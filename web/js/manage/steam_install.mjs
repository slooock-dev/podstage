// The dialog that installs a Steam game: what the account of the chosen
// sandbox owns and has not installed, by name. It stays open after an order,
// and the row says what became of it. A row is built once and keeps its node:
// a new state changes what is in it and never the filter, the place in the
// list or the focus, also with several hundred rows.

import { el } from "../dom.mjs";
import { t, tk } from "../i18n.mjs";
import { closeDialog, openDialog } from "./shell.mjs";
import { again, isOpen, orderKey, orderOf, orderShare } from "./steam_model.mjs";
import { button, sizeText } from "./util.mjs";

// How far an order is, as a bar; null while Steam names no size.
export function orderMeter(order) {
  const share = orderShare(order);
  return share === null ? null : el("span", { class: "m-meter" },
    el("progress", { max: "1", value: String(share), "aria-label": order.name }),
    el("span", { class: "mono" }, `${Math.floor(share * 100)} %`));
}

// host: answer() (GET steam/games, null before the first), work(), account()
// as they are now; order(body) resolves with true or the refusal; closed().
// Returns {update()}, for when one of them changed.
export function openInstall(host) {
  const rows = new Map();
  let layer = null;

  const free = el("span", { class: "muted m-free" });
  const filter = el("input", { type: "text", autocomplete: "off", spellcheck: "false", "data-focus": true,
    "data-key": "install-filter", "data-action": "games.steam_install_filter", placeholder: t("Filter"),
    "aria-label": t("Filter"), oninput: () => sift() });
  const empty = el("p", { class: "muted", role: "status" });
  const list = el("div", { class: "m-install-rows", "data-focus-column": true });
  const unnamed = el("p", { class: "muted" });
  const close = button(t("Close"), "", () => closeDialog(layer), { "data-back": true, "data-key": "install-close" });

  // -- a row -------------------------------------------------------------------

  async function send(row, body) {
    if (row.busy) return;
    row.busy = true;
    row.refused = "";
    const taken = await host.order(body);
    row.busy = false;
    row.refused = taken === true ? "" : taken;
    draw(row);
  }

  // What is at the end of a row: Install, what its order does, or the button
  // for a failed one. Each takes the focus, so it stays with the game.
  function control(row, order) {
    const key = { "data-key": `install:${row.appid}` };
    if (!order) {
      const body = () => ({ action: "install", appid: row.appid, sandbox: host.account() });
      return button(t("Install"), "", () => send(row, body()), { ...key, "data-action": "games.steam_install",
        "aria-label": t("Install {name}", { name: row.name.textContent }) });
    }
    if (!isOpen(order)) {
      return button(t("Try again"), "", () => send(row, again(order)), { ...key,
        "data-action": "games.steam_again" });
    }
    return el("span", { ...key, class: "m-install-state muted", tabindex: "-1", "data-focus": true },
      el("span", {}, order.state === "waiting" ? t("waits") : tk(orderKey(order))), orderMeter(order));
  }

  function draw(row) {
    const order = orderOf(host.work(), row.appid);
    const open = order && isOpen(order);
    if (open) row.refused = "";
    const sig = JSON.stringify([order, row.refused]);
    if (sig === row.sig) return;
    row.sig = sig;
    const focused = row.node.contains(document.activeElement);
    const end = control(row, order);
    const why = order && !open ? el("span", { class: "error m-full" }, tk(orderKey(order))) : null;
    row.node.replaceChildren(...[row.name, row.size, end,
      row.refused ? el("span", { class: "error m-full", role: "alert" }, row.refused) : why].filter(Boolean));
    // Without a scroll: somebody may look at another part of the list.
    if (focused) end.focus({ preventScroll: true });
  }

  function make(appid) {
    return { appid, node: el("div", { class: "m-steam-row", "data-app": String(appid) }),
      name: el("span", { class: "m-tile-name" }), size: el("span", { class: "muted" }),
      refused: "", busy: false, sig: "" };
  }

  // -- the list ----------------------------------------------------------------

  function sift() {
    const needle = filter.value.trim().toLowerCase();
    let shown = 0;
    for (const row of rows.values()) {
      row.node.hidden = !row.name.textContent.toLowerCase().includes(needle);
      if (!row.node.hidden) shown += 1;
    }
    const answer = host.answer();
    empty.hidden = shown > 0;
    empty.textContent = !answer ? t("Reading the games ...") : rows.size ? t("No game has this name.")
      : answer.games.length ? t("There is nothing left to install.") : t("This account owns no games.");
  }

  // The row that takes the focus of one that goes: the next, else the one
  // before.
  function beside(node, stays) {
    for (const step of ["nextElementSibling", "previousElementSibling"]) {
      for (let n = node[step]; n; n = n[step]) {
        if (!n.hidden && stays.has(n.dataset.app)) return n;
      }
    }
    return null;
  }

  function update() {
    const answer = host.answer();
    const games = (answer ? answer.games : []).filter((g) => !g.installed);
    const stays = new Set(games.map((g) => String(g.appid)));
    const active = document.activeElement;
    let place = list.contains(active) ? active.closest("[data-app]") : null;
    if (place && !stays.has(place.dataset.app)) place = beside(place, stays);
    const lost = list.contains(active);
    for (const [appid, row] of rows) {
      if (stays.has(String(appid))) continue;
      row.node.remove();
      rows.delete(appid);
    }
    let at = list.firstElementChild;
    for (const g of games) {
      const row = rows.get(g.appid) || make(g.appid);
      rows.set(g.appid, row);
      if (row.name.textContent !== g.name) [row.name.textContent, row.sig] = [g.name, ""];
      row.size.textContent = g.size_bytes ? sizeText(g.size_bytes) : t("size unknown");
      draw(row);
      if (row.node === at) at = at.nextElementSibling;
      else list.insertBefore(row.node, at);
    }
    const bytes = answer ? answer.free_bytes : null;
    free.textContent = bytes === null || bytes === undefined ? "" : t("{size} free", { size: sizeText(bytes) });
    const n = answer ? answer.unnamed : 0;
    unnamed.hidden = !n;
    unnamed.textContent = n === 1
      ? t("Steam has not named 1 game yet. It is listed after Steam's next start.")
      : t("Steam has not named {n} games yet. They are listed after Steam's next start.", { n });
    sift();
    if (lost && !list.contains(document.activeElement)) {
      const next = place && place.querySelector("[data-focus]");
      (next || filter).focus({ preventScroll: true });
    }
  }

  layer = openDialog([el("div", { class: "m-row" }, el("h2", { class: "m-grow" }, t("Install a game")), free),
    filter, empty, list, unnamed, el("div", { class: "m-actions" }, close)]);
  layer.node.querySelector(".m-dialog-box").classList.add("m-dialog-install");
  layer.cleanup.push(host.closed);
  update();
  return { update };
}
