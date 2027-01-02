// What Play draws from the host's state: tiles, labels and the parts of a
// session screen. Pure builders; play.mjs holds the page's state.

import { el } from "./dom.mjs";
import { blockerLabel, surfaceText, t } from "./i18n.mjs";
import { foreignSessions, sandboxState, sessionOf } from "./play_state.mjs";

// A sandbox that follows its client renders at the client's mode: its
// resolution is only the canvas before a connect.
export function resolutionLabel(sb) {
  if (sb.dynamic_resolution) return t("Automatic (from the device)");
  if (sb.resolution === "ask") return t("Choose at the start");
  return sb.resolution || "";
}

// The mode the session's stream runs at, "" without one. It is what is
// shown while streaming: the session's own resolution is its start mode.
export function streamMode(session) {
  const m = session && session.stream && session.stream.mode;
  return m ? t("{w}x{h} at {fps} fps", { w: m.width, h: m.height, fps: m.fps }) : "";
}

export function runTime(since) {
  if (!since) return "";
  const s = Math.max(0, Math.floor(Date.now() / 1000 - since));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return `${h}:${String(m).padStart(2, "0")} h`;
}

export function percent(value) {
  return value === null || value === undefined ? "-" : `${Math.round(value)} %`;
}

// [label, tone] of a sandbox's state; a blocked one is named by its first
// blocker that no answer clears.
export function stateLabel(state, sandbox) {
  switch (state) {
    case "running": return [t("running"), "ok"];
    case "starting": return [t("starting"), "warn"];
    case "stopping": return [t("Stopping …"), "warn"];
    case "no_answer": return [t("no answer"), "error"];
    case "blocked": {
      const first = sandbox.blockers.find((b) => !b.answers.length);
      return [blockerLabel(first ? first.code : ""), "warn"];
    }
    default: return [t("ready"), "muted"];
  }
}

export function legend(items) {
  return el("footer", { class: "legend" }, items.map(([glyph, text]) =>
    el("span", { class: "legend-item" }, el("span", { class: "glyph" }, glyph), text)));
}

// The reading device only plays: it makes no sandbox and has no Manage.
export function playsOnly(state) {
  return Boolean(state && state.right === "play");
}

export function tilesModel(state) {
  // A sandbox the device may not open is not offered (the host refuses it).
  const tiles = ((state && state.sandboxes) || []).filter((sb) => sb.allowed).map((sb) => {
    const [label, tone] = stateLabel(sandboxState(state, sb), sb);
    const resolution = streamMode(sessionOf(state, sb.name)) || resolutionLabel(sb);
    return { name: sb.name, resolution, label, tone };
  });
  return { tiles, foreign: foreignSessions(state).map((s) => s.container), plays: playsOnly(state) };
}

// on: open(name), add(), notes (the lines below the tiles).
export function tilesView(model, on) {
  const grid = el("div", { class: "tiles" });
  for (const tile of model.tiles) {
    grid.append(el("button", {
      type: "button", class: "tile", "data-focus": true, "data-key": `tile:${tile.name}`,
      onclick: () => on.open(tile.name),
    },
    el("span", { class: "tile-name" }, tile.name),
    el("span", { class: `tile-state ${tile.tone}` }, tile.label),
    el("span", { class: "tile-meta mono" }, tile.resolution)));
  }
  if (!model.plays) {
    grid.append(el("button", {
      type: "button", class: "tile tile-new", "data-focus": true, "data-key": "tile:+",
      onclick: () => on.add(),
    }, el("span", { class: "tile-plus", "aria-hidden": "true" }, "+"),
    el("span", { class: "tile-name" }, t("New sandbox"))));
  }
  return [
    model.foreign.map((container) => el("p", { class: "warn" },
      t("A session of an older version runs. Stop it with: {command}",
        { command: `podman stop ${container}` }))),
    grid,
    model.plays && !model.tiles.length ? el("p", { class: "note" },
      t("No sandbox for this device yet. Create or open one for it on the host, or let it manage there.")) : null,
    on.notes,
    legend([
      model.plays && !model.tiles.length ? null : ["A", t("Open")],
      model.plays ? null : ["Start", t("Manage")],
    ].filter(Boolean)),
  ];
}

// What a Moonlight adds and opens; no address while its ports are closed.
export function connectView(info) {
  if (!info.addresses.length) {
    return el("div", { class: "connect" },
      el("p", { class: "muted" }, "Moonlight"),
      el("p", {}, t("Moonlight cannot reach podstage: access from the network is off. Switch it on in Setup first.")));
  }
  return el("div", { class: "connect" },
    el("p", { class: "muted" }, "Moonlight"),
    el("p", {}, t("Add the host {name} in Moonlight and open {app}.", { name: info.name, app: info.app })),
    el("p", { class: "mono muted" },
      t("Address {address}, port {port}", { address: info.addresses.join(", "), port: info.port })));
}

// pick(value, key) switches the surface; a device that only plays reads it.
export function surfaceLine(model, pick) {
  const row = model.surface;
  if (!row.shown) return null;
  const label = surfaceText(row.value);
  const caption = el("span", { class: "muted" }, t("Surface"));
  if (row.locked || model.plays) {
    return el("p", { class: "surface-line",
      title: model.plays ? null : t("Stop the session to switch the surface.") },
    caption, el("span", {}, label));
  }
  const other = row.value === "podstage" ? "bigpicture" : "podstage";
  const flip = (key) => el("button", { type: "button", class: "surface-step", "data-focus": true,
    "data-key": key, "data-action": "session.surface",
    "aria-label": `${t("Surface")}: ${surfaceText(other)}`,
    onclick: () => pick(other, key) }, key === "surface-prev" ? "<" : ">");
  return el("div", { class: "surface-line" }, caption,
    el("span", { class: "surface-pick" }, flip("surface-prev"),
      el("span", { class: "surface-value", "data-role": "surface-value" }, label),
      flip("surface-next")));
}

export function stats() {
  const game = el("p", { class: "game" });
  const fps = el("p", { class: "mono" });
  const load = el("p", { class: "mono" });
  return { node: el("div", { class: "stats" }, game, fps, load), game, fps, load };
}

