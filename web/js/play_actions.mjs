// Play's actions that run a job or hand over a ticket: the streamed sign-in,
// its finish and "Play here". play.mjs holds the page's state and passes it in.

import { api } from "./api.mjs";
import { t } from "./i18n.mjs";
import { runGated } from "./manage/startgate.mjs";
import { playJobRefusal, playRefusal } from "./manage/util.mjs";
import { question } from "./play_overlay.mjs";
import { playerBridge, refreshRate, screenMode, sessionOf } from "./play_state.mjs";
import { handOver, openTab, streamPage, tabReady } from "./play_tab.mjs";

// The end of the detail of a busy for a stream no browser started
// (BROWSER_JOIN_REFUSED, core ops/play/device.rs).
const JOIN_REFUSED = "a browser joins only a stream a browser started";

// The sentence of a refused "Play here". in_use_by comes with a busy that a
// stream of the session causes, empty when the host does not know the device.
function hereRefusal(sandbox, err) {
  if (err.code === "not_running") return t("{sandbox} does not run. Open it again.", { sandbox });
  if (err.code === "busy" && err.detail.endsWith(JOIN_REFUSED)) {
    return t("{sandbox} streams to Moonlight or the podstage client, and a browser cannot join that stream. Resume it there, or end the session and start it here.", { sandbox });
  }
  const device = err.code === "busy" && err.extra ? err.extra.in_use_by : undefined;
  if (device === undefined || device === null) return playRefusal(err);
  return device
    ? t("{sandbox} is in use by {device}. Disconnect there first.", { sandbox, device })
    : t("{sandbox} is in use by another device. Disconnect there first.", { sandbox });
}

// page: ui (play.mjs's state), render(), refresh() and apiFailed(err).
export function playActions({ ui, render, refresh, apiFailed }) {
  // -- sign-in -------------------------------------------------------------------

  // Follows a sign-in or its finish to its end; send(answers) posts it.
  async function sign(name, send) {
    if (ui.signing.has(name)) return;
    ui.signing.add(name);
    ui.note = "";
    try {
      const res = await runGated(name, send, question);
      if (res && res.error) {
        ui.note = res.error;
      } else if (res && res.final.state !== "done") {
        ui.note = playJobRefusal(res.final) || t("The session did not start.");
      }
    } catch (err) {
      if (err.code === "not_running") {
        ui.note = t("No sign-in session runs any more.");
      } else if (!apiFailed(err)) {
        ui.note = playRefusal(err);
      }
    } finally {
      ui.signing.delete(name);
    }
    await refresh();
  }

  function signIn(name) {
    return sign(name, (answers) => api.post("session/login", { sandbox: name, ...answers }));
  }

  function finishSignIn(name) {
    const session = sessionOf(ui.state, name);
    const body = { sandbox: name };
    if (session && session.since) body.since = session.since;
    return sign(name, (answers) => api.post("session/finish-login", { ...body, ...answers }));
  }

  // -- play here -----------------------------------------------------------------

  // A browser ticket for `name` at this screen's size and `rate`, after a
  // session start where none runs. Null when the person cancelled or the start
  // failed, which ui.note then says. The ticket is single use and goes nowhere
  // but to the stream page.
  async function ticketFor(name, rate) {
    if (!sessionOf(ui.state, name)) {
      const res = await runGated(name,
        (answers) => api.post("session/start", { sandbox: name, ...answers }), question);
      // Cancelled.
      if (!res) return null;
      if (res.error || res.final.state !== "done") {
        ui.note = res.error || playJobRefusal(res.final) || t("The session did not start.");
        return null;
      }
    }
    return api.post("session/stream",
      { sandbox: name, kind: "browser", mode: screenMode(window.screen, window.devicePixelRatio, rate) });
  }

  // In the Android app: hands the ticket to the app's stream page.
  async function playInApp(name) {
    const ticket = await ticketFor(name, refreshRate(window));
    const bridge = playerBridge(window);
    if (ticket && bridge) bridge.play(JSON.stringify(ticket));
  }

  // In a browser: the stream page in a tab of its own (play_tab.mjs). The
  // ticket is asked for once that page runs, a session is started then too: a
  // person who turns back at the browser's warning starts nothing.
  async function playInTab(name, page) {
    const opened = await openTab(page, question);
    if (!opened) return;
    if (opened.blocked) {
      ui.note = t("The browser blocked the new tab. Allow pop-ups for this page, or press Play here with mouse or keyboard.");
      return;
    }
    const { tab } = opened;
    let handed = false;
    try {
      ui.tabs.add(name);
      render();
      const ready = await tabReady(tab, page);
      ui.tabs.delete(name);
      render();
      if (!ready) {
        ui.note = t("The stream page did not open. Go on past the browser's warning in the new tab.");
        return;
      }
      // The page in the tab says which browsers play; it stays.
      handed = ready.type === "unsupported";
      if (handed) return;
      const ticket = await ticketFor(name, ready.hz);
      if (!ticket) return;
      handOver(tab, page, ticket);
      handed = true;
    } finally {
      ui.tabs.delete(name);
      // Back to this tab, which says why.
      if (!handed) tab.close();
    }
  }

  async function playHere(name) {
    if (ui.playing.has(name)) return;
    ui.playing.add(name);
    ui.note = "";
    render();
    try {
      const page = streamPage(window, ui.ctx && ui.ctx.hello);
      await (page ? playInTab(name, page) : playInApp(name));
    } catch (err) {
      if (apiFailed(err)) return;
      ui.note = hereRefusal(name, err);
    } finally {
      ui.playing.delete(name);
      await refresh();
    }
  }

  return { signIn, finishSignIn, playHere };
}
