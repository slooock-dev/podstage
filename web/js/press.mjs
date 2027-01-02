// A press under way holds back what would redraw the page. A click needs its
// begin and its end on the same button: a redraw in between replaces that
// button, or moves it from under the pointer, and the press then does nothing,
// without a sign. Every redraw a person did not ask for follows an answer of
// the host or a wait, so api.mjs and preview.mjs hand theirs on only when no
// press is under way (settled), and no view has to know of it.
//
// A press begins on a control (data-focus) with the primary pointer or Space,
// or with a hold (hold.mjs), and ends with its click. The click of a mouse
// follows its release at once, that of a finger as an event of its own up to
// TAP_MS later. A press whose end the page never sees (a picker or a menu took
// it, the window lost the focus) ends with the next move of a free pointer, the
// blur, or after PRESS_MAX_MS: longer, the page would stand still.

const TAP_MS = 300;
const PRESS_MAX_MS = 3000;

let press = null;

export function beginPress(pointer = false) {
  if (press) return;
  let over;
  const done = new Promise((resolve) => { over = resolve; });
  press = { done, over, pointer, limit: setTimeout(endPress, PRESS_MAX_MS) };
}

export function endPress() {
  if (!press) return;
  clearTimeout(press.limit);
  press.over();
  press = null;
}

// Resolves once no press is under way.
export async function settled() {
  while (press) await press.done;
}

// Ends the press under way after ms, unless it ended and another began.
function endSoon(ms) {
  const mine = press;
  setTimeout(() => { if (press === mine) endPress(); }, ms);
}

function onControl(event) {
  return event.target instanceof Element && Boolean(event.target.closest("[data-focus]"));
}

document.addEventListener("pointerdown", (event) => {
  if (event.isPrimary && event.button === 0 && onControl(event)) beginPress(true);
}, true);
document.addEventListener("pointerup", (event) => {
  if (event.isPrimary) endSoon(event.pointerType === "mouse" ? 0 : TAP_MS);
}, true);
document.addEventListener("pointermove", (event) => {
  if (press && press.pointer && event.pointerType === "mouse" && event.buttons === 0) endSoon(0);
}, true);
document.addEventListener("keydown", (event) => {
  if (event.key === " " && onControl(event)) beginPress();
}, true);
document.addEventListener("keyup", (event) => {
  if (event.key === " ") endSoon(0);
}, true);
document.addEventListener("click", () => endSoon(0), true);
document.addEventListener("pointercancel", endPress, true);
document.addEventListener("visibilitychange", endPress);
window.addEventListener("blur", endPress);
