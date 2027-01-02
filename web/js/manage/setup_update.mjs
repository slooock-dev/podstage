// The updates of podstage itself: the look at the release server, which only
// a press starts, the update by button, and the way back to the version
// before. The host does all of it; the page shows its job and then waits
// until the host answers again, as the other version or, when that one did
// not start, as this one.

import { api, sleep } from "../api.mjs";
import { el } from "../dom.mjs";
import { t } from "../i18n.mjs";
import { ask, openDialog } from "./shell.mjs";
import { button, card, check, jobRefusal, refusal } from "./util.mjs";

const LOOK_MS = 1000;
// The host gives the other version two minutes, then starts this one again.
const WAIT_MS = 240_000;
// Looks in a row at which the other version answers a page whose session
// ended: the host decides within five seconds whether it stays.
const STAYS = 10;

// Resolves with "" once the host runs `version` for good, with why it does
// not otherwise.
async function restarted(version) {
  const end = Date.now() + WAIT_MS;
  let stays = 0;
  while (Date.now() < end) {
    await sleep(LOOK_MS);
    let runs = false;
    try {
      runs = (await api.get("hello")).version === version;
      const { update } = await api.get("service");
      if (!(update && update.running)) {
        if (runs) return "";
        const failed = update && update.failed;
        if (failed && failed.version === version) return failure(failed);
      }
    } catch (err) {
      // A local session ended with the service that held it, so this page
      // is not told how the change goes on.
      if (err.status === 401) {
        if (!runs) return t("podstage did not change to version {version}.", { version });
        stays += 1;
        if (stays >= STAYS) return "";
        continue;
      }
      // Else it restarts.
    }
    stays = 0;
  }
  return t("The PC does not answer. Look at it there: the version before starts again by itself if the new one does not.");
}

function failure(failed) {
  return `${t("podstage did not change to version {version}.", failed)} ${t(failed.why)}`;
}

// page: as settingsCards has it. Returns {node, build, apply, lock}: apply
// shows what the service says of updates, lock holds the buttons while a job
// runs.
export function updateCard(page, save) {
  const build = check(t("Build the session image after an update"), { "data-action": "setup.build_image" },
    () => save({ app: { build_image: build.box.checked } }));
  const out = el("div", { class: "m-panel", role: "status" });
  const last = el("p", { hidden: true });
  let install = null;
  let previous = "";
  let changing = false;
  let looking = false;

  // Runs the job that `start` begins and waits for the other version.
  async function change(start, version) {
    if (changing) return;
    changing = true;
    last.hidden = true;
    lock();
    const note = el("p", {}, t("The PC prepares version {version}.", { version }));
    out.replaceChildren(note);
    try {
      const { job } = await start();
      // A local session ends with the service: the page says so itself.
      if (page.ctx.local) api.keepPage();
      const ended = await api.job(job, (j) => {
        if (j.progress && j.progress.text) note.textContent = t(j.progress.text);
      }).catch((err) => {
        // The service stopped before the page read the end of its job, or
        // the one that answers does not know it.
        if ([0, 401, 404].includes(err.status)) return null;
        throw err;
      });
      if (ended && ended.state !== "done") throw ended;
      note.textContent = t("podstage restarts as version {version}. This page comes back by itself.", { version });
      const why = await restarted(version);
      if (page.ctx.local) {
        openDialog([el("h2", {}, t("Updates")), el("p", { role: "status" }, why
          || t("podstage runs as version {version}.", { version })),
        el("p", {}, t("Open this page again from the tray icon or the menu."))]);
        return;
      }
      if (!why) {
        // The page of the other version, here again.
        location.hash = "setup";
        location.reload();
        return;
      }
      out.replaceChildren(el("p", { class: "error" }, why));
    } catch (err) {
      out.replaceChildren(el("p", { class: "error" }, err instanceof Error ? refusal(err) : jobRefusal(err)));
    }
    changing = false;
    lock();
    await page.reload();
  }

  function found(u) {
    install = null;
    if (!u.newer) return [el("p", {}, t("podstage {current} is up to date.", u))];
    const parts = [el("p", {}, t("Version {latest} is available (installed: {current}).", u))];
    if (u.install) {
      install = button(t("Update to {version}", { version: u.latest }), "primary",
        () => change(() => api.post("update/install", { version: u.latest }), u.latest), { "data-action": "setup.update_install" });
      parts.push(el("p", { class: "muted" }, t("podstage fetches it, checks it and restarts. If it does not start, this version comes back by itself.")),
        el("div", { class: "m-row" }, install));
    } else if (u.why) {
      parts.push(el("p", { class: "muted" }, `${t(u.why)} ${t("Install the update by hand.")}`));
    }
    parts.push(el("a", { href: u.url, target: "_blank", rel: "noreferrer", "data-focus": true,
      "data-action": "setup.open_release" }, t("Open release page")));
    if (u.image_rebuild) parts.push(el("p", { class: "muted" }, t("The update needs a new image build.")));
    return parts;
  }

  const look = button(t("Check for updates"), "", async () => {
    looking = true;
    lock();
    try {
      out.replaceChildren(...found(await api.post("update")));
    } catch (err) {
      out.replaceChildren(el("p", { class: "error" }, refusal(err)));
    }
    looking = false;
    lock();
  }, { "data-action": "setup.update" });

  const back = button("", "", async () => {
    const version = previous;
    const label = t("Back to {version}", { version });
    const yes = await ask(`${label}?`,
      [t("podstage restarts as that version, with the settings and devices of now. The file of this version goes.")],
      [[label, "yes", true, { "data-key": "update-back-yes" }]]);
    if (yes === "yes") await change(() => api.post("update/back"), version);
  }, { "data-action": "setup.update_back", hidden: true });

  function lock() {
    const held = changing || page.running();
    for (const one of [install, back]) if (one) one.disabled = held;
    look.disabled = changing || looking;
  }

  function apply(update) {
    previous = (update && update.previous) || "";
    back.hidden = !previous;
    back.textContent = t("Back to {version}", { version: previous });
    const { running, failed } = update || {};
    last.hidden = changing || !(running || failed);
    last.className = running ? "" : "error";
    last.textContent = running ? t("The PC prepares version {version}.", { version: running })
      : failed ? failure(failed) : "";
  }

  const node = card(t("Updates"), el("p", { class: "muted mono" }, page.ctx.hello.version), last, look, out, back,
    build.node);
  return { node, build: build.box, apply, lock };
}
