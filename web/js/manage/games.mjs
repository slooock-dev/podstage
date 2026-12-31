// Games page: one cover grid of the global game list with the sandboxes each
// game appears in as chips (from two sandboxes on), the lock and save
// conflict markers from each game's status; one Add games dialog over every
// source (addgames.mjs); an editor per game (game_editor.mjs).
//
// Every rule is the host's: the editor sends the fields it changed, so a
// field it does not show keeps its value, and answers each question a
// confirm_needed names. The prefix switch, Detach, Update from source and a
// backup delete are jobs; the page follows them. Host strings reach the
// document as text nodes; covers load from the art route, which serves only
// files the config references. Folders and files on the host are chosen
// through the picker (GET /api/v1/fs).

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { gameKindText, gameStatusText, t, tk } from "../i18n.mjs";
import { openAddGames } from "./addgames.mjs";
import { openEditor } from "./game_editor.mjs";
import {
  chipKey, chips, hasConflict, lockKey, needsAttention, statusCode,
} from "./games_model.mjs";
import { every, registerPage } from "./shell.mjs";
import { artUrl, button, refusal } from "./util.mjs";

const POLL_MS = 2000;
const LIST_MS = 10000;

const ui = {
  content: null,
  ctx: null,
  sandboxes: [],
  games: [],
  state: null,
  rev: null,
  listedAt: 0,
  message: "",
  error: false,
  pollError: "",
  sig: "",
  f: null,
};

function say(text, error) {
  ui.message = text;
  ui.error = Boolean(error);
  update();
}


// What the editor needs of the page.
const editorHost = {
  sandboxNames: () => ui.sandboxes.map((sb) => sb.name),
  fresh,
  say,
  refresh,
  refocus,
};

// A game drawn before its status answered (`unprobed`) has no lock,
// backups or Proton change yet: the editor waits for its own probe, or it
// would open without the lock and the backups card.
async function edit(g, adopt) {
  openEditor(g && g.unprobed ? await withStatus(g) : g, editorHost, adopt);
}

// -- list ----------------------------------------------------------------------

function cover(g) {
  if (g.art_slots.includes("grid")) {
    return el("img", { class: "m-cover-img", alt: "", src: artUrl(g, "grid") });
  }
  return el("span", { class: "m-cover-name" }, g.name);
}

function chipTitle(g, sandbox, mark) {
  const a = g.appears_in.find((x) => x.sandbox === sandbox);
  switch (mark) {
    case "running": return null;
    case "left_out": return a ? a.left_out : "";
    case "needs_login": return gameStatusText("needs_login");
    default: return null;
  }
}

function chipRow(g) {
  const out = chips(g, ui.sandboxes.length).map(([sandbox, mark]) => el("span", {
    class: `m-chip${mark ? ` m-chip-${mark}` : ""}`, title: chipTitle(g, sandbox, mark),
  }, mark ? tk(chipKey(sandbox, mark)) : sandbox));
  const lock = lockKey(g);
  if (lock) out.push(el("span", { class: "m-chip m-chip-running" }, tk(lock)));
  return out.length ? el("span", { class: "m-chips" }, out) : null;
}

function tile(g) {
  const conflict = hasConflict(g);
  const attention = needsAttention(g, ui.sandboxes.length) || Boolean(g.status_error);
  const sub = [gameKindText(g.kind)];
  const status = statusCode(g, ui.sandboxes.length);
  if (status) sub.push(gameStatusText(status));
  return el("button", {
    type: "button", class: `m-tile${attention ? " warn" : ""}`, "data-focus": true, "data-key": g.id,
    "data-action": "games.open", title: g.target, onclick: () => edit(g),
  },
  el("span", { class: "m-cover" }, cover(g),
    g.prefix_mode === "desktop" ? el("span", { class: "m-badge" }, t("Desktop")) : null,
    conflict ? el("span", { class: "m-badge warn", title: t("Saves differ: open the game to choose.") }, t("● Conflict")) : null),
  el("span", { class: "m-tile-name" }, g.name),
  el("span", { class: "m-tile-sub muted" }, sub.join(" | ")),
  g.status_error ? el("span", { class: "m-tile-sub warn" },
    t("Status unknown: {msg}", { msg: g.status_error })) : null,
  chipRow(g));
}

function signature() {
  return JSON.stringify([ui.games, ui.sandboxes.map((sb) => [sb.name, sb.login]), ui.state !== null,
    ui.pollError, ui.f.filter.value]);
}

function renderList() {
  const f = ui.f;
  const sig = signature();
  if (sig === ui.sig) return;
  ui.sig = sig;
  const lacking = ui.sandboxes.find((sb) => sb.steam && sb.login !== "logged_in");
  f.banner.hidden = !lacking;
  if (lacking) {
    f.bannerText.textContent = ui.sandboxes.length <= 1
      ? t("No Steam login yet. Games appear after the first login.")
      : t("No Steam login yet in {sandbox}. Its games appear there after the first login.",
        { sandbox: lacking.name });
  }
  const needle = f.filter.value.trim().toLowerCase();
  const shown = ui.games.filter((g) => !needle || g.name.toLowerCase().includes(needle));
  const attention = ui.games.filter((g) => needsAttention(g, ui.sandboxes.length)).length;
  f.count.textContent = attention
    ? t("{n} games | {k} need attention", { n: ui.games.length, k: attention })
    : ui.games.length === 1 ? t("1 game") : t("{n} games", { n: ui.games.length });
  const active = document.activeElement;
  const hadFocus = f.grid.contains(active);
  const key = hadFocus ? active.dataset.key : null;
  f.grid.replaceChildren(...shown.map(tile));
  const any = ui.sandboxes.length > 0;
  f.empty.hidden = !any || ui.games.length > 0;
  f.library.hidden = !any || ui.games.length === 0;
  f.noSandbox.hidden = any || !ui.state;
  f.add.disabled = !any;
  if (!hadFocus) return;
  const again = focusables(f.grid).find((n) => n.dataset.key === key);
  focus(again || focusables(f.grid)[0] || f.add);
}

function update() {
  const f = ui.f;
  if (!f) return;
  f.status.textContent = ui.pollError || ui.message;
  f.status.className = `m-detail ${ui.pollError || ui.error ? "error" : "muted"}`;
  renderList();
}

// The list leaves out what needs a probe: games.status carries the lock,
// the Proton change, the backup count and the vault state. A status that
// does not answer is said on the game: unknown is not "nothing there".
async function withStatus(g) {
  try {
    const st = await api.get(`games/${encodeURIComponent(g.id)}/status`);
    return { ...g, unprobed: false, lock: st.lock, proton_change: st.proton_change, backups: st.backups,
      saves_status: st.saves_status };
  } catch (err) {
    return { ...g, unprobed: false, lock: null, proton_change: null, backups: 0, saves_status: [],
      status_error: refusal(err) };
  }
}

function statusOf(g) {
  return { lock: (g && g.lock) || null, proton_change: (g && g.proton_change) || null,
    backups: (g && g.backups) || 0, saves_status: (g && g.saves_status) || [],
    status_error: g && g.status_error, unprobed: !g || Boolean(g.unprobed) };
}

async function loadGames() {
  const [sandboxes, games] = await Promise.all([api.get("sandboxes"), api.get("games")]);
  ui.sandboxes = sandboxes.sandboxes;
  // The list is drawn first, each game with the status it had; the probes
  // fill it in after.
  const known = new Map(ui.games.map((g) => [g.id, g]));
  ui.games = games.games.map((g) => ({ ...g, ...statusOf(known.get(g.id)) }));
  update();
  ui.games = await Promise.all(games.games.map(withStatus));
  ui.listedAt = Date.now();
}

async function refresh(force) {
  try {
    ui.state = await api.get("state");
    if (force || ui.state.config_rev !== ui.rev || Date.now() - ui.listedAt >= LIST_MS) {
      await loadGames();
      ui.rev = ui.state.config_rev;
    }
    ui.pollError = "";
  } catch (err) {
    ui.pollError = err.status === 503 ? "" : refusal(err);
  }
  update();
}

// The listed game gameId as the host has it now, null when gone.
async function fresh(gameId) {
  await refresh(true);
  return ui.games.find((g) => g.id === gameId) || null;
}

// -- add -----------------------------------------------------------------------

function addGames() {
  if (!ui.sandboxes.length) return;
  openAddGames({
    local: ui.ctx.local,
    onByHand: (adopt) => edit(null, adopt),
    onAdded: (text, error) => {
      say(text, error);
      refresh(true);
    },
  });
}

// -- editor --------------------------------------------------------------------
function refocus(key) {
  const active = document.activeElement;
  if (!ui.f || (active && active !== document.body)) return;
  const items = focusables(ui.f.grid);
  focus(items.find((n) => n.dataset.key === key) || items[0] || ui.f.add);
}

// -- mount ---------------------------------------------------------------------

function mount(content, ctx) {
  ui.content = content;
  ui.ctx = ctx;
  ui.state = null;
  ui.rev = null;
  ui.listedAt = 0;
  ui.games = [];
  ui.sandboxes = [];
  ui.message = "";
  ui.error = false;
  ui.pollError = "";
  ui.sig = "";
  const f = {};
  f.add = button(t("Add games …"), "primary", () => addGames(),
    { "data-key": "add", "data-action": "games.add_batch" });
  f.bannerText = el("p", { class: "warn m-grow" });
  f.banner = el("div", { class: "card m-row m-banner", hidden: true },
    f.bannerText, button(t("Open Sandboxes"), "", () => ctx.show("sandboxes")));
  f.status = el("p", { class: "m-detail muted", role: "status" });
  f.filter = el("input", { type: "text", autocomplete: "off", spellcheck: "false", "data-focus": true,
    "data-action": "games.filter", placeholder: t("Filter"), "aria-label": t("Filter"), oninput: () => renderList() });
  f.count = el("span", { class: "muted" });
  f.grid = el("div", { class: "m-covers" });
  f.library = el("div", { class: "m-panel", hidden: true },
    el("div", { class: "m-row" }, f.filter, f.count), f.grid);
  f.empty = el("div", { class: "card m-panel", hidden: true },
    el("h2", {}, t("No non-Steam games yet")));
  f.noSandbox = el("p", { class: "placeholder", hidden: true }, t("No sandbox yet."));
  ui.f = f;
  content.append(
    el("div", { class: "m-row" }, el("h1", { class: "m-grow" }, t("Non-Steam games")), f.add),
    f.banner, f.status, f.noSandbox, f.empty, f.library);
  every(content, POLL_MS, () => refresh(false));
}

registerPage("games", mount);