// What Play shows for a sandbox, as pure functions of the GET /api/v1/state
// body: no DOM, no fetch.
//
// Also the values the Manage pages share with Play: the resolution presets,
// the session and job lookups and the Surface row.

export const RESOLUTION_PRESETS = {
  deck: [1280, 800, 60],
  "1080p60": [1920, 1080, 60],
  "1080p120": [1920, 1080, 120],
  "1440p60": [2560, 1440, 60],
  "4k60": [3840, 2160, 60],
};

// The running job of a sandbox's session lane (start or stop), else null.
export function sessionJob(state, name) {
  return ((state && state.jobs) || []).find((j) => j.state === "running"
    && j.sandbox === name && j.lane === `session:${name}`) || null;
}

// The session of a sandbox, else null. A foreign session names no sandbox,
// the runtime session is no sandbox's. kind is null when the host cannot
// read the session's record: it counts, else it could not be stopped here.
export function sessionOf(state, name) {
  return ((state && state.sessions) || []).find((s) => !s.foreign && s.sandbox === name
    && s.kind !== "runtime") || null;
}

// Steam of the sandbox has no sign-in: the start gates say so while no
// session of it runs.
export function needsLogin(sandbox) {
  return sandbox.blockers.some((b) => b.code === "no_login" || b.code === "not_set_up");
}

// The Android client's bridge (clients/android) in scope, else null. The
// client injects it into pages of its host only; a browser has none.
export function moonlightBridge(scope) {
  const bridge = scope ? scope.podstageAndroid : null;
  return bridge && typeof bridge.postMessage === "function" ? bridge : null;
}

// The bridge where the Android app can also play the browser stream in its
// own page (canPlay), else null. A browser has no bridge; there the stream
// page opens in a tab (play_tab.mjs).
export function playerBridge(scope) {
  const bridge = scope ? scope.podstageAndroid : null;
  return bridge && typeof bridge.play === "function" && typeof bridge.canPlay === "function"
    && bridge.canPlay() === true ? bridge : null;
}

// An Android app whose WebView is too old for the stream page.
export function playerBlocked(scope) {
  const bridge = scope ? scope.podstageAndroid : null;
  return Boolean(bridge && typeof bridge.canPlay === "function" && bridge.canPlay() === false);
}

// The refresh rate of the display, where the Android app names it, else null.
// A browser tells a page none: its stream page measures it.
export function refreshRate(scope) {
  const bridge = scope ? scope.podstageAndroid : null;
  return bridge && typeof bridge.refreshRate === "function" ? bridge.refreshRate() : null;
}

// A refresh rate as a stream's fps: whole Hz, at most the page modes' limit of
// the contract; 60 when the device names none.
function streamFps(rate) {
  const fps = Math.round(Number(rate));
  return Number.isFinite(fps) && fps >= 10 ? Math.min(240, fps) : 60;
}

// The mode a stream to this device's screen asks for: landscape, even sizes,
// the display's rate, inside the page modes of the contract.
export function screenMode(screen, ratio, rate) {
  const sides = [screen.width, screen.height].map((side) => Math.round(side * (ratio || 1)));
  const fit = (value, min, max) => Math.min(max, Math.max(min, value)) & ~1;
  const size = { width: fit(Math.max(...sides), 320, 7680), height: fit(Math.min(...sides), 200, 4320) };
  return { ...size, fps: streamFps(rate) };
}

// The running containers of an older version.
export function foreignSessions(state) {
  return ((state && state.sessions) || []).filter((s) => s.foreign);
}

// One of "starting", "stopping", "running", "no_answer", "blocked",
// "ready". A blocker that carries answers is asked at the start and does
// not mark the sandbox blocked.
export function sandboxState(state, sandbox) {
  const job = sessionJob(state, sandbox.name);
  if (job) return job.kind === "play.stop" ? "stopping" : "starting";
  const session = sessionOf(state, sandbox.name);
  if (session) {
    if (session.status === "no_answer") return "no_answer";
    return session.status === "reserved" ? "starting" : "running";
  }
  if (sandbox.status === "running") return "running";
  if (sandbox.status === "reserved") return "starting";
  if (sandbox.status === "blocked" && sandbox.blockers.some((b) => !b.answers.length)) {
    return "blocked";
  }
  return "ready";
}

// The Surface row: {shown, value, locked}. Only a sandbox with Steam has
// one. While its session runs the row is locked and shows the session's
// surface.
export function surfaceRow(sandbox, session) {
  return {
    shown: Boolean(sandbox.steam),
    value: (session && session.surface) || sandbox.surface,
    locked: Boolean(session),
  };
}
