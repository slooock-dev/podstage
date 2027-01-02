// What the Sandboxes page starts on the host and follows to its end: a
// session and the sign-in over the stream through the start gates, and the
// jobs of one sandbox: measure, discard, delete, the sign-in on the host's
// screen. sandboxes.mjs holds the page's state and passes it in.

import { api } from "../api.mjs";
import { t } from "../i18n.mjs";
import { sessionOf } from "../play_state.mjs";
import { ask } from "./shell.mjs";
import { runGated, sentences, startSession } from "./startgate.mjs";
import { enc, jobRefusal, playJobRefusal, playRefusal, refusal as hostRefusal, sessionBusy } from "./util.mjs";

// The sentence for a refused request or a host that does not answer.
export function refusal(err) {
  if (err && err.code === "session_running") return t("Stop the running session first.");
  if (err && err.code === "sandbox_steam_open") return t("This sandbox's Steam is open on the host. Close it first.");
  if (err && err.code === "busy" && !sessionBusy(err)) {
    return t("Another maintenance job is running on the host. Try again when it ends.");
  }
  return hostRefusal(err);
}

// The same for a start or a sign-in over the stream.
function startRefusal(err) {
  if (err && err.code === "busy" && !sessionBusy(err)) {
    return t("Another start or stop is running on the host. Try again when it ends.");
  }
  if (err && err.code === "blocked" && err.blockers.length) return sentences(err.blockers);
  if (err && err.code === "not_running") return t("No sign-in session runs any more.");
  return playRefusal(err);
}

// page: ui (the page's state), box(name), say(name, text, error), update(),
// refresh() and sizeOf(name, what).
export function sandboxActions({ ui, box, say, update, refresh, sizeOf }) {
  // The sign-in state is in no revision: what ran may have changed it.
  function over(name) {
    ui.busy.delete(name);
    ui.listedAt = 0;
  }

  // -- start and sign-in over the stream -----------------------------------------

  // Runs a start or a sign-in to its end. go(sent) resolves as runGated;
  // sent() says that the request goes out.
  async function play(name, go) {
    if (ui.asking.has(name) || ui.busy.has(name)) return;
    ui.asking.add(name);
    say(name, "");
    try {
      const res = await go(() => {
        ui.busy.set(name, "play.start");
        update();
      });
      const final = res && res.final;
      if (res && res.error) say(name, res.error, true);
      if (final && final.state !== "done") {
        const why = final.state === "blocked" && final.blockers.length ? sentences(final.blockers)
          : playJobRefusal(final);
        say(name, why || t("The session did not start."), true);
      }
    } catch (err) {
      say(name, startRefusal(err), true);
    } finally {
      ui.asking.delete(name);
      over(name);
      await refresh();
    }
  }

  function start(name) {
    return play(name, async (sent) => {
      const res = await startSession(name, sent);
      return res && res.job ? { final: await api.job(res.job) } : res;
    });
  }

  function login(name) {
    return play(name, (sent) => runGated(name, (answers) => {
      sent();
      return api.post("session/login", { sandbox: name, ...answers });
    }, ask));
  }

  function finish(name) {
    const s = sessionOf(ui.state, name);
    const body = { sandbox: name, ...(s && s.since ? { since: s.since } : {}) };
    return play(name, (sent) => runGated(name, (answers) => {
      sent();
      return api.post("session/finish-login", { ...body, ...answers });
    }, ask));
  }

  // -- jobs ----------------------------------------------------------------------

  // Submits a job of a sandbox and follows it. Resolves with the finished
  // job, null when it was refused or failed, which is said.
  async function runJob(name, kind, request, onText) {
    if (ui.busy.has(name)) return null;
    ui.busy.set(name, kind);
    update();
    try {
      const { job: id } = await request();
      const job = await api.job(id, (now) => {
        if (onText && now.progress && now.progress.text) onText(now.progress.text);
      });
      if (job.state === "done") return job;
      say(name, job.state === "blocked" && job.blockers.length ? sentences(job.blockers)
        : t("Error: {msg}", { msg: jobRefusal(job) }), true);
    } catch (err) {
      say(name, refusal(err), true);
    } finally {
      over(name);
    }
    return null;
  }

  async function measure(name) {
    const job = await runJob(name, "sandboxes.sizes_run", () => api.post(`sandboxes/${enc(name)}/sizes`));
    if (job) ui.sizes.set(name, job.result);
    await refresh();
  }

  async function discard(name) {
    const choice = await ask(t("Discard the changes to games?"), [
      t("What sessions of '{name}' changed in the games' folders goes ({size}): updates, mods, and the saves some games keep there.",
        { name, size: sizeOf(name, "overlay") }),
      t("Updates load again. The PC's own games and everything else in the sandbox stay."),
    ], [[t("Discard"), "clear", true, { "data-key": "clear-yes", "data-action": "sandboxes.clear_overlay" }]]);
    if (choice !== "clear") return;
    const job = await runJob(name, "sandboxes.clear_overlay",
      () => api.post(`sandboxes/${enc(name)}/clear-overlay`));
    if (job) {
      ui.discarded.set(name, job.finished);
      say(name, t("The changes to games in '{name}' are gone.", { name }));
    }
    await refresh();
  }

  async function hostLogin(name) {
    const go = await ask(t("Steam login on the host"), [
      t("Steam opens on the host's screen ({home}). Log in, confirm Steam Guard, quit Steam.",
        { home: box(name).home_dir }),
    ], [[t("Open Steam"), "yes", true, { "data-key": "host-login-yes", "data-action": "sandboxes.host_login" }]]);
    if (go !== "yes") return;
    const hint = t("Steam is open on the host: close Steam when you are signed in.");
    say(name, hint);
    const job = await runJob(name, "sandboxes.host_login_run",
      () => api.post(`sandboxes/${enc(name)}/host-login/run`), (text) => say(name, `${hint} ${text}`));
    if (job) {
      const ok = job.result.login === "logged_in";
      say(name, ok ? t("'{name}' is signed in to Steam and can start.", { name })
        : t("Steam closed, but no login was found."), !ok);
    }
    await refresh();
  }

  async function remove(name, withData) {
    const home = box(name).home_dir;
    if (withData) say(name, t("Deleting {home} …", { home }));
    const job = await runJob(name, "sandboxes.delete",
      () => api.del(`sandboxes/${enc(name)}`, { delete_data: withData }));
    if (job) {
      const { data_deleted: deleted } = job.result || {};
      ui.writes += 1;
      ui.list = ui.list.filter((sb) => sb.name !== name);
      say("", deleted ? t("'{name}' and its folder are deleted.", { name })
        : t("'{name}' is off the list, its folder stays: {home}", { name, home }));
    }
    await refresh();
  }

  return { start, login, finish, measure, discard, hostLogin, remove };
}
