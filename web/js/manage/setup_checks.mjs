// The preflight card of Setup: the doctor with its fixes, fix all, what setup
// would do, and the image. Problems stand first (blockers, warnings, notes with
// an action), the passed checks and the other notes fold into one line that
// opens to them by group, and a long detail opens on its button. A fix that runs as root shows its command to
// copy; a local session may have the host run it through pkexec, where the
// person authenticates in the system's dialog. "Mark as applied" is for a
// check whose effect the doctor cannot read back (fix_by_hand). The fix of
// NVIDIA's graphics part downloads from NVIDIA: its row says what and under
// whose licence, and the press agrees to it.
// Doctor names, details and commands are host text: text nodes only.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { t, tk } from "../i18n.mjs";
import { ask } from "./shell.mjs";
import { commandBox } from "./setup_uninstall.mjs";
import { button, enc, jobRefusal, refusal, sizeText } from "./util.mjs";

const GLYPHS = { ok: "✓", warn: "!", fail: "✗", info: "i" };

// The order of the checks listed on top.
const RANKS = { fail: 0, warn: 1 };

// The check whose fix downloads NVIDIA's graphics libraries. It is there only
// on a host whose driver came without them.
const NVIDIA = "nvidia-graphics";
const NVIDIA_LICENCE = "https://www.nvidia.com/en-us/drivers/nvidia-license/linux/";

// A note with nothing to press is no problem: it folds with the passed checks.
function folds(check) {
  return check.status === "ok" || (check.status === "info" && !check.fix && !check.fix_by_hand);
}

// The fold's line: how many passed, and how many notes fold with them.
function foldLabel(folded) {
  const passed = folded.filter((c) => c.status === "ok").length;
  const notes = folded.length - passed;
  const text = passed === 1 ? t("1 check passed") : t("{n} checks passed", { n: passed });
  if (!notes) return text;
  return `${text} \u00b7 ${notes === 1 ? t("1 note") : t("{n} notes", { n: notes })}`;
}

// A longer detail stays behind its button.
const SHORT_DETAIL = 60;

function groupTitle(group) {
  switch (group) {
    case "host": return t("Host");
    case "streaming": return t("Streaming");
    default: return t("Access from the network");
  }
}

function headline(checks) {
  const fails = checks.filter((c) => c.status === "fail").length;
  const warns = checks.filter((c) => c.status === "warn").length;
  if (fails) return t("{n} blocker(s), {m} warning(s). Fix top to bottom.", { n: fails, m: warns });
  return warns ? t("Ready, {m} warning(s).", { m: warns }) : t("All set");
}

// A button that shows and hides target. data-fold names it for tests: a
// view toggle calls no route, so it is no data-action of the surface.
function opener(text, open, target, fold, toggled) {
  target.hidden = !open;
  const node = button(text, "m-fold", () => {
    target.hidden = !target.hidden;
    node.setAttribute("aria-expanded", String(!target.hidden));
    toggled(!target.hidden);
  }, { "aria-expanded": String(open), "data-fold": fold });
  return node;
}

// page: {ctx, running(), say(text), busy(on)}. busy holds every job button.
// A check's name arrives as a catalog key; progress lines carry the same.
function checkName(name) {
  return tk([name, {}]);
}

export function checksCard(page) {
  const summary = el("p", { class: "m-state" }, t("checking …"));
  const output = el("div", { class: "m-panel", role: "status" });
  const rows = el("div", { class: "m-panel" });
  const fixAll = button(t("Fix all"), "", () => fixAllRun(), { "data-action": "setup.fix_all" });
  const recheck = button(t("Re-check"), "", () => run(), { "data-action": "setup.recheck" });
  const plan = button(t("What setup does …"), "", () => showPlan(), { "data-action": "setup.plan" });
  const build = button(t("Build image"), "", () => buildImage(), { "data-action": "setup.image_build" });
  const prune = button(t("Clean up images"), "", () => pruneImages(), { "data-action": "setup.image_prune" });
  const card = el("section", { class: "card m-card", "data-focus-column": true },
    el("h2", {}, t("Preflight checks")),
    el("div", { class: "m-row" }, summary, recheck, fixAll, plan),
    rows,
    el("div", { class: "m-row m-image" }, el("span", { class: "m-caption" }, t("Session image")), build, prune),
    output);
  let checks = [];
  // check id -> the root line shown under its row.
  const lines = new Map();
  // What the person opened stays open over a new report.
  const opened = new Set();
  let passedOpen = false;

  // A reason can hold an address or a file name with no place to break.
  function say(text, ...more) {
    output.replaceChildren(el("p", { class: "m-wrap" }, text), ...more.flat().filter(Boolean));
  }

  function lock() {
    for (const b of card.querySelectorAll("button[data-job]")) b.disabled = page.running();
    for (const b of [fixAll, recheck, plan, build, prune]) b.disabled = page.running();
  }

  function row(c) {
    const actions = el("div", { class: "m-actions" });
    if (c.status !== "ok") {
      if (c.fix && !c.fix_root && c.id !== NVIDIA) {
        actions.append(button(t("Fix"), "", () => fix(c), { "data-action": "setup.fix", "data-job": true }));
      }
      if (c.fix && c.fix_root) {
        actions.append(button(t("Show command"), "", () => showRoot(c), { "data-action": "setup.fix_show" }));
      }
      if (c.fix_by_hand) {
        actions.append(button(t("Mark as applied"), "", () => markApplied(c), { "data-action": "setup.mark_applied" }));
      }
    }
    const long = c.detail.length > SHORT_DETAIL;
    const detail = el(long ? "p" : "span",
      { class: `m-check-detail muted m-wrap${long ? " m-full" : ""}` }, c.detail);
    const more = long ? el("span", {},
      opener(t("Details"), opened.has(c.id), detail, "detail",
        (on) => (on ? opened.add(c.id) : opened.delete(c.id)))) : null;
    const name = el("span", { class: "m-check-name" }, checkName(c.name));
    // Every opener reads "Details": a screen reader needs its check.
    if (long) {
      name.id = `check-name-${c.id}`;
      detail.id = `check-detail-${c.id}`;
      more.firstChild.setAttribute("aria-describedby", name.id);
      more.firstChild.setAttribute("aria-controls", detail.id);
    }
    return el("div", { class: "m-check-row", "data-check": c.id },
      el("span", { class: `m-glyph ${c.status === "ok" ? "ok" : c.status === "info" ? "muted" : "warn"}` },
        GLYPHS[c.status] || "?"),
      name,
      long ? more : detail,
      actions.childElementCount ? actions : null,
      long ? detail : null,
      c.id === NVIDIA && c.fix && c.status !== "ok" ? nvidiaStep(c) : null,
      lines.has(c.id) ? rootBox(lines.get(c.id), c.id) : null);
  }

  // What the download is, before the press that starts it.
  function nvidiaStep(c) {
    return el("div", { class: "m-panel m-full", role: "group", "aria-labelledby": "nvidia-step" },
      el("h3", { id: "nvidia-step" }, t("NVIDIA graphics part")),
      el("p", {}, t("The NVIDIA driver here came without libraries that a session needs. podstage can fetch them: it downloads NVIDIA's installer from NVIDIA (about 550 MB) and keeps the libraries in its own folder (about 660 MB). Nothing is installed on the system.")),
      el("p", {}, t("After a driver update podstage fetches the matching version by itself.")),
      el("p", {}, `${t("NVIDIA's driver licence applies:")} `,
        el("a", { href: NVIDIA_LICENCE, target: "_blank", rel: "noreferrer", class: "m-wrap" }, NVIDIA_LICENCE)),
      el("div", {}, button(t("Agree and download"), "", () => fix(c),
        { "data-action": "setup.fix", "data-job": true })));
  }

  // The line that stands for the folded checks, and they by group.
  function passedFold(folded) {
    const body = el("div", { class: "m-panel" }, ["host", "streaming", "web"].map((group) => {
      const own = folded.filter((c) => c.group === group);
      return own.length ? el("div", { class: "m-panel" }, el("h3", {}, groupTitle(group)), own.map(row)) : null;
    }));
    return el("div", { class: "m-panel" },
      el("div", {}, opener(foldLabel(folded), passedOpen, body, "passed", (on) => { passedOpen = on; })),
      body);
  }

  // The command to copy, and in a local session the run through pkexec.
  function rootBox(line, check) {
    return el("div", { class: "m-panel m-full" }, commandBox(line),
      page.ctx.local ? button(t("Run as administrator"), "", () => rootRun(check),
        { "data-action": "setup.root_run", "data-job": true }) : null);
  }

  function render(report) {
    checks = report.checks;
    summary.textContent = headline(checks);
    const runnable = checks.filter((c) => c.status !== "ok" && c.fix && (c.fix_all || c.fix_root));
    fixAll.hidden = runnable.length < 2;
    const rank = (c) => (c.status in RANKS ? RANKS[c.status] : 2);
    const listed = checks.filter((c) => !folds(c)).sort((x, y) => rank(x) - rank(y));
    const folded = checks.filter(folds);
    rows.replaceChildren(...[...listed.map(row), folded.length ? passedFold(folded) : null].filter(Boolean));
    lock();
  }

  // Submits a job route and follows it; null when refused (said).
  async function follow(request, onText) {
    page.busy(true);
    lock();
    try {
      const res = await request();
      return await api.job(res.job, (job) => {
        if (job.progress && job.progress.text && onText) onText(job.progress);
      });
    } catch (err) {
      say(refusal(err));
      return null;
    } finally {
      page.busy(false);
      lock();
    }
  }

  async function run() {
    summary.textContent = t("checking …");
    const job = await follow(() => api.post("doctor"));
    if (job && job.state === "done") render(job.result);
    else if (job) say(jobRefusal(job));
  }

  // The last run of the service, else a new one.
  async function load() {
    try {
      render(await api.get("doctor"));
    } catch (err) {
      if (err.status === 404) await run();
      else say(refusal(err));
    }
  }

  async function fix(c) {
    say(t("{name} running …", { name: checkName(c.name) }));
    const job = await follow(() => api.post("doctor/fix", { check: c.id }),
      (p) => say(checkName(p.text)));
    if (!job) return;
    if (job.state !== "done") {
      const msg = jobRefusal(job);
      say(c.id === NVIDIA ? t("NVIDIA's graphics libraries were not fetched: {msg}", { msg }) : msg);
      return;
    }
    say(c.id === NVIDIA ? t("NVIDIA's graphics libraries are in place.") : job.result.output || t("Done."),
      job.result.root_shell ? rootBox(job.result.root_shell, c.id) : null);
    await run();
  }

  async function showRoot(c) {
    try {
      const plan_ = await api.get(`doctor/fix?check=${enc(c.id)}`);
      if (plan_.root_shell) lines.set(c.id, plan_.root_shell);
      render({ checks });
    } catch (err) {
      say(refusal(err));
    }
  }

  // Without a check the root items of fix all.
  async function rootRun(check) {
    const job = await follow(() => api.post("doctor/fix-run", check ? { check } : {}));
    if (!job) return;
    if (job.state !== "done") {
      say(t("{msg} Run the command by hand.", { msg: jobRefusal(job) }));
      return;
    }
    say(job.result.ok ? t("Done.") : t("The command failed."), el("p", { class: "mono m-wrap" }, job.result.output));
    if (job.result.ok) lines.delete(check);
    await run();
  }

  async function markApplied(c) {
    try {
      await api.post("doctor/applied", { check: c.id });
    } catch (err) {
      say(refusal(err));
      return;
    }
    say(t("Marked as applied."));
    await run();
  }

  async function fixAllRun() {
    const job = await follow(() => api.post("doctor/fix-all"), (p) => say(p.text));
    if (!job) return;
    if (job.state !== "done") {
      say(jobRefusal(job));
      return;
    }
    const r = job.result;
    say(t("{n} fixed.", { n: r.done.length }),
      Object.entries(r.failed).map(([name, text]) => el("p", { class: "error" }, `${name}: ${text}`)),
      r.root_shell ? rootBox(r.root_shell, "") : null);
    await run();
  }

  async function showPlan() {
    const job = await follow(() => api.post("setup/plan"));
    if (!job) return;
    if (job.state !== "done") {
      say(jobRefusal(job));
      return;
    }
    say(t("Setup runs these commands:"),
      el("pre", { class: "mono m-wrap" }, job.result.commands.join("\n")),
      job.result.root_shell ? commandBox(job.result.root_shell) : null);
  }

  async function buildImage() {
    const started = Date.now();
    say(t("Building the image …"));
    const job = await follow(() => api.post("image/build"), (p) => {
      const s = Math.floor((Date.now() - started) / 1000);
      say(`${p.text} (${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")})`,
        p.fraction === null ? null : el("meter", { min: "0", max: "1", value: String(p.fraction) }));
    });
    if (!job) return;
    if (job.state !== "done") {
      say(jobRefusal(job));
      return;
    }
    say(tk([job.result.message, {}]));
    await run();
  }

  async function pruneImages() {
    const yes = await ask(t("Clean up images"), [t("Delete the session images nothing uses any more?")],
      [[t("Clean up"), "yes", true, { "data-key": "prune-yes" }]]);
    if (yes !== "yes") return;
    const job = await follow(() => api.post("image/prune"));
    if (!job) return;
    say(job.state === "done" ? t("{n} images removed, {size} freed.",
      { n: job.result.count, size: sizeText(job.result.freed) }) : jobRefusal(job));
  }

  return { node: card, load, lock };
}
