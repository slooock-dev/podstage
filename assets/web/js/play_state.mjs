// The Play session screen's state table as a pure function: no DOM, no
// fetch, so tests/test_play_state.py runs it under node.
//
// screenFor(state, sandbox, local) -> {state, main, secondary}
//   state:   the GET /api/v1/state body
//   sandbox: one entry of state.sandboxes
//   local:   what this page knows beyond the host's state:
//     job         {id, sandbox, kind, state, error} of the start or login
//                 this page submitted, else null: its failure and its end
//                 are known only here. A running start or login from any
//                 caller shows through state.jobs (each names its sandbox).
//     pairings    the requests session/pairings lists (sunshine only)
//     pairedSeen  a PIN from this page paired a device
//     answers     {resolution, confirm_desktop_steam, force,
//                 close_sandbox_steam} given on this screen for the next
//                 start; they never outlive one submit. leave_out_taken_over
//                 comes from the account question's second button
//
// A question screen also names its blocker in ``question``. The desktop
// Steam question adds ``always: "always_close"``, a third action that
// closes it and stores the setting for every remote start. A running
// streamed login whose Steam login landed (session.login, logged_in) offers
// ``continue_with_library``: finish_login replaces it with the regular
// session.
//
// Precedence: a running start or login of this sandbox, another
// sandbox's session, this sandbox's session, own failed job, blockers.
// Among blockers: blocked > resolution_needed > question.

// Mirrors config.RESOLUTION_PRESETS (held equal by tests/test_play_state.py).
export const RESOLUTION_PRESETS = {
  deck: [1280, 800, 60],
  "1080p60": [1920, 1080, 60],
  "1080p120": [1920, 1080, 120],
  "1440p60": [2560, 1440, 60],
  "4k60": [3840, 2160, 60],
};

// The start request field that answers each overridable blocker.
export const ANSWER_FOR = {
  sandbox_steam_open: "close_sandbox_steam",
  resolution_needed: "resolution",
  host_lock: "force",
  desktop_steam: "confirm_desktop_steam",
  desktop_steam_account: "confirm_desktop_steam",
};

// The answers to desktop_steam_account as [English label, start field,
// primary]: the desktop dialog's start anyway and close.
export const ACCOUNT_CHOICES = [
  ["Start anyway", "leave_out_taken_over", false],
  ["Close desktop Steam and start", "confirm_desktop_steam", true],
];

// Blockers the question screen asks: both close the desktop Steam.
export const QUESTIONS = ["desktop_steam", "desktop_steam_account"];

// Job kinds that end in this sandbox's session.
const STARTING_KINDS = ["start", "login", "finish_login"];

// The blockers the blocked screen shows: every one but those with a screen
// of their own (resolution, questions) while they can be answered.
export function shownBlockers(blockers) {
  return blockers.filter((b) => !(b.overridable
    && (b.code === "resolution_needed" || QUESTIONS.includes(b.code))));
}

// The code of the question blocker the question screen asks, else "".
export function questionCode(blockers) {
  const b = blockers.find((x) => x.overridable && QUESTIONS.includes(x.code));
  return b ? b.code : "";
}

// The answers "Start anyway" gives: only for the blockers the blocked
// screen showed. The questions and resolution_needed stay open, so their
// own screens still ask; answering a question here would close the host's
// Steam without it ever showing.
export function startAnywayAnswers(sandbox, local) {
  const answers = {};
  for (const b of shownBlockers(openBlockers(sandbox, local))) {
    const field = ANSWER_FOR[b.code];
    if (b.overridable && field) answers[field] = true;
  }
  return answers;
}

// The running start or login of this sandbox, whoever submitted it.
export function sessionJob(state, name) {
  return ((state && state.jobs) || []).find((j) => j.lane === "session" && j.state === "running"
    && j.sandbox === name && STARTING_KINDS.includes(j.kind)) || null;
}

// Blockers the streamed login clears: a sandbox without them offers the
// login next to "Check again".
const LOGIN_FIXES = ["no_login", "not_set_up"];

// Blockers that also stop a streamed login; with one of them the login is
// not offered.
const LOGIN_GATES = ["seat_rule", "other_session", "image_missing", "busy"];

function screen(state, main, secondary) {
  return { state, main, secondary: secondary || null };
}

// The sandbox's blockers minus those local.answers already answers.
export function openBlockers(sandbox, local) {
  const answers = (local && local.answers) || {};
  return (sandbox.blockers || []).filter((b) => {
    const field = ANSWER_FOR[b.code];
    return !(b.overridable && field && answers[field]);
  });
}

function blockedSecondary(others) {
  if (others.every((b) => b.overridable)) return "start_anyway";
  const codes = others.map((b) => b.code);
  if (codes.some((c) => LOGIN_FIXES.includes(c)) && !codes.some((c) => LOGIN_GATES.includes(c))) {
    return "login";
  }
  if (codes.includes("image_missing") || codes.includes("seat_rule")) return "manage";
  return null;
}

// The own job, when it belongs to this sandbox and is a start or login. Its
// state is the host's while the host still lists it, else the page's last
// poll of it.
function ownJob(state, sandbox, local) {
  const job = local && local.job;
  if (!job || job.sandbox !== sandbox.name || !STARTING_KINDS.includes(job.kind)) return null;
  const live = (state.jobs || []).find((j) => j.id === job.id);
  return { ...job, state: live && live.state === "running" ? "running" : job.state };
}

export function screenFor(state, sandbox, local) {
  const session = (state && state.session) || {};
  const job = ownJob(state, sandbox, local);
  if ((job && job.state === "running") || sessionJob(state, sandbox.name)) {
    return screen("starting", "none");
  }
  if (session.running && session.sandbox !== sandbox.name) {
    return screen("other_session", "view_other");
  }
  // Own continue done, the state still from the login session: no stale
  // Continue until the sampler sees the regular one.
  if (session.running && session.login && job && job.kind === "finish_login"
      && job.state === "done") {
    return screen("starting", "none");
  }
  if (session.running) {
    const waiting = (local && local.pairings) || [];
    if (!(local && local.pairedSeen) && waiting.length > 0) {
      return screen("running_unpaired", "pair");
    }
    if (session.login && session.logged_in) return screen("running", "continue_with_library", "pair");
    return screen("running", "none", "pair");
  }
  if (job && job.state === "failed") return screen("error", "retry");
  // Done, but the sampler has not seen the container yet.
  if (job && job.state === "done") return screen("starting", "none");

  const blockers = openBlockers(sandbox, local);
  const others = shownBlockers(blockers);
  if (others.length > 0) return screen("blocked", "check_again", blockedSecondary(others));
  if (blockers.some((b) => b.code === "resolution_needed")) {
    return screen("resolution_needed", "pick_resolution");
  }
  const question = questionCode(blockers);
  // The account question also offers the start without the taken-over
  // games (back leaves); the plain one closes or cancels.
  if (question === "desktop_steam_account") {
    return { ...screen("question", "confirm_start", "leave_out"), question };
  }
  if (question === "desktop_steam") {
    return { ...screen("question", "confirm_start", "cancel"), question, always: "always_close" };
  }
  if (question) return { ...screen("question", "confirm_start", "cancel"), question };
  return screen("ready", "start");
}

// The Android client's bridge (clients/android) in scope, else null. The
// client injects it into pages of its host only; a browser has none.
export function moonlightBridge(scope) {
  const bridge = scope ? scope.podstageAndroid : null;
  return bridge && typeof bridge.postMessage === "function" ? bridge : null;
}

// Play offers Open in Moonlight on a running session whose stream name and
// app the host named (session/connect), and only with the bridge.
export function moonlightOffered(screen, connect, bridge) {
  return Boolean(bridge) && screen.state === "running"
    && Boolean(connect && connect.name && connect.app);
}

// Blockers whose answer closes a Steam: the desktop's or the sandbox's.
const CLOSES_STEAM = ["desktop_steam", "desktop_steam_account", "sandbox_steam_open"];

// The one answer button of a login or finish_login refusal (gatesBlocked)
// for the blockers ``closes`` it answers: "close_and_login" for a login,
// "close_and_continue" when the answer closes a Steam, else
// "continue_anyway". A button that closes Steam must say so.
export function gateAnswer(kind, closes) {
  if (kind === "login") return "close_and_login";
  return closes.some((b) => CLOSES_STEAM.includes(b.code)) ? "close_and_continue"
    : "continue_anyway";
}

// The session screen's buttons as [action, class], in order; "moonlight"
// stands for Open in Moonlight (moonlightOffered). It leads the row while
// the screen has no main action of its own and follows that action
// otherwise. resolution_needed's presets are its main action, drawn in the
// body.
export function actionRow(screen, moonlight) {
  const row = [];
  const main = screen.main !== "none" && screen.main !== "pick_resolution";
  if (main) row.push([screen.main, "primary main"]);
  if (moonlight) row.push(["moonlight", main ? "secondary" : "primary main"]);
  if (screen.always) row.push([screen.always, "secondary"]);
  if (screen.secondary) {
    row.push([screen.secondary,
      screen.main === "none" && !moonlight ? "primary secondary" : "secondary"]);
  }
  return row;
}
