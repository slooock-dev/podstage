// What the page asks for beside the ticket's mode: its frame rate and bitrate.

// The display's refresh rate in whole Hz, at most the page modes' limit of the
// contract; 60 when none is known. web/js/play_state.mjs has the same rule.
export function streamFps(rate) {
  const fps = Math.round(Number(rate));
  return Number.isFinite(fps) && fps >= 10 ? Math.min(240, fps) : 60;
}

// About 20 Mbit/s at 1920x1080 and 60 fps. Above 60 fps by the square root, the
// rule of default_bitrate_kbps the other clients use.
export function bitrateKbps({ width, height, fps }) {
  const counted = fps <= 60 ? fps : Math.sqrt(fps / 60) * 60;
  return Math.max(5000, Math.min(80000, Math.round((width * height * counted) / 6200)));
}

// The display's refresh rate from a second of animation frames, null where none
// come (a tab in the background). Counted in the usual distance of two frames,
// so a frame the browser left out does not lower it.
export function measuredRate(ms = 1000) {
  return new Promise((resolve) => {
    const stamps = [];
    const done = () => {
      clearTimeout(timer);
      const gaps = stamps.slice(1).map((at, i) => at - stamps[i]).filter((gap) => gap > 0);
      const usual = [...gaps].sort((a, b) => a - b)[gaps.length >> 1];
      const frames = gaps.reduce((sum, gap) => sum + Math.max(1, Math.round(gap / usual)), 0);
      resolve(gaps.length < 5 ? null : (1000 * frames) / (stamps.at(-1) - stamps[0]));
    };
    const timer = setTimeout(done, 2 * ms);
    const step = (now) => {
      stamps.push(now);
      if (now - stamps[0] < ms) requestAnimationFrame(step);
      else done();
    };
    requestAnimationFrame(step);
  });
}
