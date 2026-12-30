// The Performance card of the Sessions page: the session's frame rate, the
// host's load and its encoder sessions, patched in place.

import { el } from "../dom.mjs";
import { t } from "../i18n.mjs";
import { card, info } from "./util.mjs";

function setLoad(row, pct, label) {
  const value = pct === null || pct === undefined ? null : Math.max(0, Math.min(100, pct));
  row.bar.value = value === null ? 0 : value;
  row.bar.hidden = value === null;
  row.text.textContent = label || "-";
}

function ratio(used, total) {
  return used === null || used === undefined || !total ? null : (used * 100) / total;
}

function updatePerf(f, state, s) {
  const perf = s && s.perf;
  if (!perf) f.fps.textContent = "-";
  else if (perf.fps) f.fps.textContent = `${Math.round(perf.fps)} fps`;
  // Without Steam only an X window can be measured, not a Wayland one.
  else f.fps.textContent = s.surface === "podstage" ? t("not measured") : t("no new frames");
  const load = (state && state.host && state.host.load) || {};
  const gpu = load.gpu || {};
  const mb = (used, total) => (ratio(used, total) === null ? "" : `${used} / ${total} MB`);
  setLoad(f.load.gpu, gpu.percent, gpu.percent === null || gpu.percent === undefined ? "" : `${Math.round(gpu.percent)} %`);
  setLoad(f.load.vram, ratio(gpu.vram_used_mb, gpu.vram_total_mb), mb(gpu.vram_used_mb, gpu.vram_total_mb));
  setLoad(f.load.cpu, load.cpu_percent, load.cpu_percent === null || load.cpu_percent === undefined ? ""
    : `${Math.round(load.cpu_percent)} %`);
  setLoad(f.load.ram, ratio(load.ram_used_mb, load.ram_total_mb), mb(load.ram_used_mb, load.ram_total_mb));
  const n = gpu.encoder_sessions;
  f.encoderRow.hidden = n === null || n === undefined;
  f.encoder.textContent = f.encoderRow.hidden ? "" : String(n);
}

// { node, update(state, session) }
export function perfCard() {
  const f = { fps: el("span", { class: "mono" }), encoder: el("span", { class: "mono" }), load: {} };
  f.encoderRow = info(t("Encoder sessions"), f.encoder);
  for (const key of ["gpu", "vram", "cpu", "ram"]) {
    f.load[key] = { bar: el("meter", { min: "0", max: "100", value: "0" }), text: el("span", { class: "mono" }) };
  }
  const node = card(t("Performance"),
    el("div", { class: "m-grid" },
      info("FPS", f.fps),
      ["gpu", "vram", "cpu", "ram"].map((key) =>
        info(key.toUpperCase(), el("span", { class: "m-meter" }, f.load[key].bar, f.load[key].text))),
      f.encoderRow));
  return { node, update: (state, session) => updatePerf(f, state, session) };
}
