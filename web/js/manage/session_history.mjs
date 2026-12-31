// The course of the stream's figures beside them on the Sessions page: one
// band per figure over one time axis, each on a scale of its own from zero.
// The figures have different units, so no two share a band.
//
// The page keeps the course itself, for every running session, from the
// first answer it saw: the host stores none. It outlives a change of the
// page, not a reload.

import { el } from "../dom.mjs";
import { t } from "../i18n.mjs";
import { qualityValues } from "../session_lines.mjs";

// The axis takes the first of these that covers the course.
const SPANS_S = [60, 120, 180, 300, 420, 600];
const KEEP_MS = SPANS_S[SPANS_S.length - 1] * 1000;
// Two answers further apart leave a gap: the page was hidden or the host
// silent, and a line across would claim figures nobody read.
const GAP_MS = 7000;
// The size of a band's drawing, stretched to its box.
const W = 1000;
const H = 100;

// sandbox -> { since, points: [{ at, q }] }, q null without a stream.
const courses = new Map();

// Takes the figures of every session from one answer of GET state.
export function record(state, at = performance.now()) {
  const sessions = ((state && state.sessions) || []).filter((s) => s.sandbox);
  const here = new Set(sessions.map((s) => s.sandbox));
  for (const name of courses.keys()) if (!here.has(name)) courses.delete(name);
  for (const s of sessions) {
    let course = courses.get(s.sandbox);
    if (!course || course.since !== s.since) {
      course = { since: s.since, points: [] };
      courses.set(s.sandbox, course);
    }
    course.points.push({ at, q: s.quality || null });
    while (at - course.points[0].at > KEEP_MS) course.points.shift();
  }
}

// floor: the least height of the scale, so that noise near zero stays low.
function bandList() {
  return [
    { key: "fps", caption: t("Stream FPS"), read: (q) => q.fps, floor: 30, worst: Math.min },
    { key: "bitrate", caption: t("Bitrate"), read: (q) => q.bitrate_kbps, floor: 1000, worst: Math.max },
    { key: "encode", caption: t("Encode time"), read: (q) => q.encode_ms, floor: 4, worst: Math.max },
    { key: "roundTrip", caption: t("Round trip"), read: (q) => q.round_trip_ms, floor: 10, worst: Math.max },
    { key: "loss", caption: t("Loss"), read: (q) => q.loss_percent, floor: 2, worst: Math.max },
  ];
}

function svg(tag, attrs) {
  const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
  return node;
}

function buildBand(band) {
  band.value = el("span", { class: "mono" });
  band.area = svg("path", { class: "m-course-area" });
  band.line = svg("path", { class: "m-course-line", "vector-effect": "non-scaling-stroke" });
  const plot = svg("svg", { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none", "aria-hidden": "true" });
  plot.append(band.area, band.line);
  band.node = el("div", { class: "m-course-band", "data-band": band.key },
    el("div", { class: "m-course-head" }, el("span", {}, band.caption), band.value), plot);
  return band.node;
}

// The course of one figure as runs of [x, value] without a gap.
function runs(points, read, xOf) {
  const out = [];
  let last = null;
  for (const p of points) {
    const v = p.q ? read(p.q) : null;
    if (v === null || v === undefined) {
      last = null;
      continue;
    }
    if (last === null || p.at - last > GAP_MS) out.push([]);
    out[out.length - 1].push([xOf(p.at), v]);
    last = p.at;
  }
  return out;
}

function drawBand(band, points, xOf) {
  const parts = runs(points, band.read, xOf);
  const values = parts.flat().map(([, v]) => v);
  band.node.hidden = !values.length;
  if (!values.length) return;
  // A little air above, or the highest point loses half its line.
  const top = Math.max(band.floor, ...values) * 1.08;
  const at = ([x, v]) => `${x.toFixed(1)} ${(H - (v / top) * H).toFixed(1)}`;
  const line = (run) => run.map(at).join(" L ");
  band.line.setAttribute("d", parts.map((run) => `M ${line(run)}${run.length > 1 ? "" : ` L ${at(run[0])}`}`).join(" "));
  band.area.setAttribute("d", parts.map((run) =>
    `M ${run[0][0].toFixed(1)} ${H} L ${line(run)} L ${run[run.length - 1][0].toFixed(1)} ${H} Z`).join(" "));
  const worst = band.worst(...values);
  const holder = points.find((p) => p.q && band.read(p.q) === worst);
  const value = qualityValues(holder.q)[band.key];
  band.value.textContent = band.worst === Math.min ? t("min {value}", { value }) : t("max {value}", { value });
}

function clock(ms) {
  const s = Math.round(ms / 1000);
  return `-${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

// { node, update(session) }: hidden until there are two answers with figures.
export function historyChart() {
  const bands = bandList();
  const from = el("span");
  const read = el("span", { class: "mono" });
  const cursor = el("div", { class: "m-course-cursor", hidden: true });
  const plot = el("div", { class: "m-course-plot" }, bands.map(buildBand), cursor);
  const node = el("div", { class: "m-course", role: "group", "aria-label": t("Course of the stream"), hidden: true },
    plot, el("div", { class: "m-course-axis" }, from, read, el("span", {}, t("now"))));
  let shown = null;
  // Where the pointer is, 0 to 1 of the width; null while it is away.
  let pointer = null;

  function draw() {
    const course = shown && courses.get(shown.sandbox);
    const points = course ? course.points : [];
    node.hidden = points.filter((p) => p.q).length < 2;
    if (node.hidden) return;
    const first = points.find((p) => p.q).at;
    const end = points[points.length - 1].at;
    const span = 1000 * (SPANS_S.find((s) => s * 1000 >= end - first) || SPANS_S[SPANS_S.length - 1]);
    const seen = points.filter((p) => end - p.at <= span);
    const xOf = (at) => W * (1 - (end - at) / span);
    for (const band of bands) drawBand(band, seen, xOf);
    from.textContent = t("{n} min ago", { n: span / 60000 });
    // The answer nearest to the pointer: its figures stand in for the worst.
    const wanted = pointer === null ? null : end - span * (1 - pointer);
    const near = wanted === null ? null : seen.reduce((a, b) =>
      (Math.abs(b.at - wanted) < Math.abs(a.at - wanted) ? b : a));
    cursor.hidden = near === null;
    read.textContent = near ? clock(end - near.at) : "";
    node.classList.toggle("m-course-reading", near !== null);
    if (!near) return;
    cursor.style.left = `${xOf(near.at) / W * 100}%`;
    const values = qualityValues(near.q);
    for (const band of bands) band.value.textContent = values[band.key] || "-";
  }

  function point(event) {
    const box = plot.getBoundingClientRect();
    pointer = Math.min(1, Math.max(0, (event.clientX - box.left) / box.width));
    draw();
  }
  plot.addEventListener("pointermove", point);
  plot.addEventListener("pointerdown", point);
  plot.addEventListener("pointerleave", () => {
    pointer = null;
    draw();
  });
  return {
    node,
    update(session) {
      shown = session || null;
      draw();
    },
  };
}
