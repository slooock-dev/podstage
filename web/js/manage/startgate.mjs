// The start of a session through its gates. session/check names the gates
// that hold; each one that carries answers is asked and checked again with
// the chosen flag, and one without answers ends the start with its
// sentence. The question is built from the blocker's answers, so a new gate
// needs no change here.

import { api } from "../api.mjs";
import { codeText, t } from "../i18n.mjs";
import { RESOLUTION_PRESETS } from "../play_state.mjs";
import { ask } from "./shell.mjs";

// Check rounds of one start: each answers a question or follows a gate that
// came up between check and start.
const ROUNDS = 6;

function presetLabel(name) {
  const [w, h, r] = RESOLUTION_PRESETS[name] || [];
  return w ? `${name} | ${w}x${h}@${r}` : name;
}

// [label, start fields, primary, attrs] of one answer of a blocker.
function choicesOf(answer, blocker) {
  const one = (label, attrs) => [[label, { [answer]: true }, false, { ...attrs, "data-key": answer }]];
  switch (answer) {
    case "resolution":
      return (blocker.choices || []).map((name) => [presetLabel(name), { resolution: name }, false,
        { "data-action": "session.answer_resolution", "data-key": `resolution-${name}` }]);
    case "close_sandbox_steam":
      return one(t("Close the sandbox Steam and start"),
        { "data-action": "session.answer_close_sandbox_steam" });
    case "confirm_desktop_steam":
      return one(t("Close desktop Steam and start"),
        { "data-action": "session.answer_close_desktop_steam" });
    case "always_close_desktop_steam":
      return one(t("Always close desktop Steam and start"),
        { "data-action": "session.answer_always_close_desktop_steam" });
    case "leave_out_taken_over":
      return one(t("Start and leave the taken-over games out"),
        { "data-action": "session.answer_leave_out" });
    case "force":
      return one(t("Start anyway"), { "data-action": "session.answer_force" });
    default:
      return [];
  }
}

export function sentences(blockers) {
  return blockers.map((b) => codeText(b.code, b.detail)).join(" ");
}

// One round over the blockers: {fields} with the answer picked, {error} when
// none can be given, null when the question was cancelled.
async function answerFor(name, blockers, question) {
  const fixed = blockers.filter((b) => !b.answers.length);
  if (fixed.length) return { error: sentences(fixed) };
  const blocker = blockers[0];
  const choices = blocker.answers.flatMap((a) => choicesOf(a, blocker));
  if (!choices.length) return { error: sentences(blockers) };
  choices[0][2] = true;
  const picked = await question(name, [codeText(blocker.code, blocker.detail)], choices);
  return picked === null ? null : { fields: picked };
}

function gatesKeptChanging() {
  return { error: t("The start gates kept changing. Try again.") };
}

// Resolves with {job} once the start is sent, {error} for a gate no answer
// clears, null when the question was cancelled. onSent runs before the start
// is sent.
export async function startSession(name, onSent) {
  const answers = {};
  for (let round = 0; round < ROUNDS; round += 1) {
    const { blockers } = await api.post("session/check", { sandbox: name, ...answers });
    if (blockers.length) {
      const step = await answerFor(name, blockers, ask);
      if (step === null || step.error) return step;
      Object.assign(answers, step.fields);
      continue;
    }
    onSent();
    try {
      return await api.post("session/start", { sandbox: name, ...answers });
    } catch (err) {
      // A gate came up between check and start: ask again.
      if (err.code !== "blocked") throw err;
    }
  }
  return gatesKeptChanging();
}

// A job that has no check route (the streamed sign-in and its finish): sent,
// and sent again with the answer when it is blocked. send(answers) posts it;
// question is the page's ask. Resolves with {final} (the finished job),
// {error} or null as startSession.
export async function runGated(name, send, question) {
  const answers = {};
  for (let round = 0; round < ROUNDS; round += 1) {
    let blockers;
    try {
      const final = await api.job((await send(answers)).job);
      if (final.state !== "blocked") return { final };
      blockers = final.blockers;
    } catch (err) {
      if (err.code !== "blocked" || !err.blockers.length) throw err;
      blockers = err.blockers;
    }
    const step = await answerFor(name, blockers, question);
    if (step === null || step.error) return step;
    Object.assign(answers, step.fields);
  }
  return gatesKeptChanging();
}
