// Setup page: the preflight checks (setup_checks.mjs), the settings
// (setup_settings.mjs) and the uninstall (setup_uninstall.mjs).
//
// GET state every POLL_MS: a maintenance job (an image build from any
// device) shows with its progress and holds the job buttons, and a moved
// config revision reloads the settings. Host text reaches the page as text
// nodes only.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { t } from "../i18n.mjs";
import { every, registerPage } from "./shell.mjs";
import { checksCard } from "./setup_checks.mjs";
import { settingsCards } from "./setup_settings.mjs";
import { uninstallCard } from "./setup_uninstall.mjs";
import { refusal } from "./util.mjs";

const POLL_MS = 2000;

function mount(content, ctx) {
  const status = el("p", { class: "m-detail muted", role: "status" });
  const job = el("p", { class: "muted", role: "status", hidden: true });
  let state = null;
  let rev = null;
  let started = 0;

  const page = {
    ctx,
    settings: null,
    say(text, error) {
      status.textContent = text;
      status.className = `m-detail ${error ? "error" : "muted"}`;
    },
    running: () => started > 0 || Boolean(state && state.jobs.some((j) => j.lane === "maintenance"
      && j.state === "running")),
    busy(on) {
      started += on ? 1 : -1;
      settings.lock();
    },
    reload: () => loadSettings(),
  };
  const checks = checksCard(page);
  const settings = settingsCards(page);
  content.append(
    el("h1", {}, t("Setup")), status, job,
    el("div", { class: "m-cards m-setup" }, checks.node, settings.nodes, uninstallCard(ctx)));

  async function loadSettings() {
    try {
      const [values, service] = await Promise.all([api.get("settings"), api.get("service")]);
      page.settings = values;
      settings.apply(values, service, state);
    } catch (err) {
      page.say(refusal(err), true);
    }
  }

  async function poll() {
    try {
      state = await api.get("state");
    } catch (err) {
      page.say(refusal(err), true);
      return;
    }
    if (state.config_rev !== rev) {
      rev = state.config_rev;
      await loadSettings();
    }
    const running = state.jobs.find((j) => j.lane === "maintenance" && j.state === "running");
    job.hidden = !running;
    if (running) job.textContent = (running.progress && running.progress.text) || t("A job runs on the host.");
    checks.lock();
    settings.lock();
  }

  every(content, POLL_MS, poll);
  checks.load();
}

registerPage("setup", mount);
