// The preflight card of Setup: the doctor by group with its fixes, fix all,
// what setup would do, and the image. A fix that runs as root shows its
// command to copy; a local session may have the host run it through pkexec,
// where the person authenticates in the system's dialog. "Mark as applied"
// is for a check whose effect the doctor cannot read back (fix_by_hand).
// Doctor names, details and commands are host text: text nodes only.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { t, tk } from "../i18n.mjs";
import { ask } from "./shell.mjs";
import { commandBox } from "./setup_uninstall.mjs";
import { button, enc, jobRefusal, refusal, sizeText } from "./util.mjs";

const GLYPHS = { ok: "✓", warn: "!", fail: "✗", info: "i" };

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
  const card = el("section", { class: "card m-card" },
    el("h2", {}, t("Preflight checks")),
    el("div", { class: "m-row" }, summary, recheck, fixAll, plan),
    rows,
    el("div", { class: "m-actions" }, build, prune),
    output);
  let checks = [];
  // check id -> the root line shown under its row.
  const lines = new Map();

  function say(text, ...more) {
    output.replaceChildren(el("p", {}, text), ...more);
  }

  function lock() {
    for (const b of card.querySelectorAll("button[data-job]")) b.disabled = page.running();
    for (const b of [fixAll, recheck, plan, build, prune]) b.disabled = page.running();
  }

  function row(c) {
    const actions = el("div", { class: "m-actions" });
    if (c.status !== "ok") {
      if (c.fix && !c.fix_root) {
        actions.append(button(t("Fix"), "", () => fix(c), { "data-action": "setup.fix", "data-job": true }));
      }
      if (c.fix && c.fix_root) {
        actions.append(button(t("Show command"), "", () => showRoot(c), { "data-action": "setup.fix_show" }));
      }
      if (c.fix_by_hand) {
        actions.append(button(t("Mark as applied"), "", () => markApplied(c), { "data-action": "setup.mark_applied" }));
      }
    }
    return el("div", { class: "m-check-row" },
      el("span", { class: `m-glyph ${c.status === "ok" ? "ok" : c.status === "info" ? "muted" : "warn"}` },
        GLYPHS[c.status] || "?"),
      el("span", { class: "m-check-name" }, checkName(c.name)),
      el("span", { class: "muted m-wrap m-grow" }, c.detail),
      actions,
      lines.has(c.id) ? rootBox(lines.get(c.id), c.id) : null);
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
    rows.replaceChildren(...["host", "streaming", "web"].map((group) => {
      const own = checks.filter((c) => c.group === group);
      return own.length ? el("div", { class: "m-panel" }, el("h3", {}, groupTitle(group)), own.map(row)) : null;
    }).filter(Boolean));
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
      say(jobRefusal(job));
      return;
    }
    say(job.result.output || t("Done."),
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
