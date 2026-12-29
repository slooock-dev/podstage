// Quit of the host's service, asked by the sidebar and by `/#quit` (the
// tray). The service refuses a quit without stop_sessions while a session
// or a job runs, so a running session is named in the question. After the
// quit the page asks the host nothing more.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { t } from "../i18n.mjs";
import { ask, openDialog } from "./shell.mjs";
import { refusal } from "./util.mjs";

function said(line) {
  openDialog([el("h2", {}, t("Quit")), el("p", { role: "status" }, line)]);
}

export async function openQuit() {
  let sessions = [];
  try {
    const state = await api.get("state");
    sessions = (state.sessions || []).filter((s) => !s.foreign && s.sandbox);
  } catch (err) {
    said(refusal(err));
    return;
  }
  const running = sessions.map((s) => (s.kind === "runtime"
    ? t("A test run of the session image is running (runtime shell or healthcheck).")
    : t("The session of '{name}' is running.", { name: s.sandbox })));
  const yes = await ask(t("Quit podstage?"), running,
    [[running.length ? t("Stop the sessions and quit") : t("Quit"), "yes", true,
      { "data-key": running.length ? "quit-stop" : "quit-yes" }]]);
  if (yes !== "yes") return;
  try {
    await api.post("service/quit", running.length ? { stop_sessions: true } : {});
  } catch (err) {
    said(err.code === "session_running" ? t("A session is running. Stop it first.") : refusal(err));
    return;
  }
  api.keepPage();
  said(t("podstage has quit."));
}
