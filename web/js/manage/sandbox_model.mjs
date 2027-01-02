// What the Sandboxes page shows of a sandbox and what its controls send,
// without the DOM: plain functions over GET sandboxes, GET state, the
// installed games (GET steam/library) and the own games (GET games).

import { blockerText, t } from "../i18n.mjs";
import { RESOLUTION_PRESETS, sandboxState, sessionJob, sessionOf } from "../play_state.mjs";
import { runTime, stateLabel } from "../play_view.mjs";

export const ASK = "ask";
export const CUSTOM = "custom";

const HOST_LOGIN = "sandboxes.host_login_run";

// -- its state -----------------------------------------------------------------

export function signInMissing(sb) {
  return sb.steam && sb.login !== "logged_in";
}

// Its session runs, or may: what the host locks is locked here.
export function isRunning(sb, state) {
  return sb.running || Boolean(sessionOf(state, sb.name));
}

// The running job that keeps every sandbox's maintenance waiting, else null.
export function maintenanceJob(state) {
  return ((state && state.jobs) || []).find((j) => j.lane === "maintenance" && j.state === "running") || null;
}

// The kind of the job at work on the sandbox besides a start or stop, ""
// without one. sent: the kind this page asked for and the state may not show yet.
export function workOf(sb, state, sent) {
  if (sent) return sent;
  const job = maintenanceJob(state);
  if (job && job.sandbox === sb.name) return job.kind;
  const own = sessionJob(state, sb.name);
  return own && own.kind === HOST_LOGIN ? own.kind : "";
}

function workLabel(kind) {
  switch (kind) {
    case "play.start": return t("starting …");
    case "sandboxes.delete": return t("deleting …");
    case "sandboxes.clear_overlay": return t("discarding changes …");
    case "sandboxes.sizes_run": return t("measuring …");
    case HOST_LOGIN: return t("Steam open on the host …");
    default: return kind;
  }
}

function playOf(sb, state) {
  return ((state && state.sandboxes) || []).find((p) => p.name === sb.name) || null;
}

function phase(sb, state) {
  const play = playOf(sb, state);
  if (play) return sandboxState(state, play);
  return sb.running ? "running" : "ready";
}

// [label, tone] in the list and beside the name.
export function stateOf(sb, state, sent) {
  const work = workOf(sb, state, sent);
  if (work) return [workLabel(work), "warn"];
  const now = phase(sb, state);
  if (now === "running") return [t("● running"), "ok"];
  if (now !== "ready" && now !== "blocked") return stateLabel(now, playOf(sb, state));
  if (signInMissing(sb)) return [t("sign-in missing"), "warn"];
  if (now === "blocked") return stateLabel(now, playOf(sb, state));
  return [sb.steam ? t("ready") : t("without Steam"), "muted"];
}

function runningLine(s) {
  const game = s.game ? s.game.name : s.surface === "podstage" ? "podstage" : t("Big Picture / menu");
  const streams = s.stream && s.stream.state !== "idle";
  const what = streams ? t("{game} on {device}", { game, device: s.stream.device || t("Unnamed device") })
    : t("{game}, no device is streaming", { game });
  const time = runTime(s.since);
  return time ? t("{what}, for {time}", { what, time }) : what;
}

// The one line below the name: what it does, needs or holds.
export function lineOf(sb, state) {
  const s = sessionOf(state, sb.name);
  if (s && s.login) {
    return t("Open it on a device, sign in to Steam there, then press Finish sign-in below.");
  }
  if (s) return runningLine(s);
  const job = sessionJob(state, sb.name);
  if (job) return (job.progress && job.progress.text) || "";
  if (signInMissing(sb)) return t("Sign in to Steam once, then it can start.");
  const play = playOf(sb, state);
  const gates = play && play.status === "blocked" ? play.blockers.filter((b) => !b.answers.length) : [];
  if (gates.length) return gates.map(blockerText).join(" ");
  if (!sb.steam) return t("Without Steam, for the games you added yourself");
  if (!sb.apps.length) return t("All games, signed in to Steam");
  return sb.apps.length === 1 ? t("1 game, signed in to Steam")
    : t("{n} games, signed in to Steam", { n: sb.apps.length });
}

// What the main button does: "show" the session, "start" one, or sign in to
// Steam, on the host's screen from a local page and over the stream from a
// device.
export function mainOf(sb, state, local) {
  const job = sessionJob(state, sb.name);
  if (sessionOf(state, sb.name) || (job && job.kind !== HOST_LOGIN)) return "show";
  if (!signInMissing(sb)) return "start";
  return local ? "host_login" : "login";
}

// -- its settings --------------------------------------------------------------

// The fields of body whose value is another than the sandbox's: a save sends
// these only, so a field set elsewhere meanwhile stays.
export function differs(sb, body) {
  return Object.fromEntries(Object.entries(body)
    .filter(([key, value]) => JSON.stringify(value) !== JSON.stringify(sb[key])));
}

// [value, text] of every resolution the host has a name for.
export function modes() {
  return Object.entries(RESOLUTION_PRESETS).map(([name, [w, h, hz]]) =>
    [name, t("{w}x{h}, {hz} Hz", { w, h, hz })]);
}

// The name of a resolution among modes(), ASK, or CUSTOM for any other.
export function modeOf(resolution) {
  if (resolution === ASK) return ASK;
  if (Object.hasOwn(RESOLUTION_PRESETS, resolution)) return resolution;
  const [, w, h, hz] = /^(\d+)x(\d+)(?:@(\d+))?$/.exec(resolution) || [];
  const same = ([, m]) => m[0] === Number(w) && m[1] === Number(h) && m[2] === Number(hz || 60);
  const found = Object.entries(RESOLUTION_PRESETS).find(same);
  return found ? found[0] : CUSTOM;
}

// How many of the installed games show here; library null: not read.
export function gamesText(sb, library) {
  const total = library ? library.length : 0;
  if (!sb.apps.length) return total ? t("all {total}", { total }) : t("all");
  const n = sb.apps.length;
  return total ? t("{n} of {total}", { n, total: Math.max(n, total) }) : String(n);
}

// The selection to save: [] shows every game, so null where none is chosen.
// unlisted: chosen ids the host does not list now; they stay chosen.
export function pickedApps(all, ticked, unlisted) {
  if (all) return [];
  const apps = ticked.concat(unlisted);
  return apps.length ? apps : null;
}

// What can start with the session: {value, steam, own}, the last two as
// [value, name]. Only games the sandbox shows; the one that is set stays in
// its list when no answer holds it.
export function starts(sb, library, games) {
  const shown = (app) => !sb.apps.length || sb.apps.includes(app.appid);
  const steam = (sb.steam ? library || [] : []).filter(shown).map((app) => [`app:${app.appid}`, app.name]);
  const own = (games || []).filter((g) => g.appears_in.some((a) => a.sandbox === sb.name))
    .map((g) => [`game:${g.id}`, g.name]);
  let value = "";
  if (sb.autostart_app) {
    value = `app:${sb.autostart_app}`;
    if (!steam.some(([v]) => v === value)) {
      steam.push([value, t("Steam game {appid}", { appid: sb.autostart_app })]);
    }
  } else if (sb.autostart_game) {
    value = `game:${sb.autostart_game}`;
    if (!own.some(([v]) => v === value)) own.push([value, sb.autostart_game]);
  }
  return { value, steam, own };
}

// The writes that make `value` of starts() the one that starts, as the game
// pages send them: {patch} of the sandbox, or {game, autostart} of an own
// game in it. The host lets one of the two kinds replace the other.
export function startPlan(sb, value) {
  if (value.startsWith("app:")) return [{ patch: { autostart_app: Number(value.slice(4)) } }];
  if (value.startsWith("game:")) return [{ game: value.slice(5), autostart: true }];
  if (sb.autostart_app) return [{ patch: { autostart_app: null } }];
  return sb.autostart_game ? [{ game: sb.autostart_game, autostart: false }] : [];
}

// A measurement after the changes to games were discarded at `discarded`
// (host seconds): the host keeps the one from before.
export function sizesAfter(sizes, discarded) {
  if (!sizes || discarded === undefined || sizes.measured > discarded) return sizes;
  return { ...sizes, overlay: 0 };
}
