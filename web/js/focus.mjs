// Spatial focus for keyboard, D-pad and gamepad: every control a page marks
// with data-focus is reachable with arrows, activated with Enter and left
// with Escape, without a pointer. The Deck shows the page fullscreen and the
// browser hands it no other navigation; a TV remote or a Steam Input
// template may send arrows only, so no field may keep all four.
//
// Fields and the arrows they keep:
//   text inputs: Left/Right (caret); Up/Down move focus.
//   number and range inputs: Left/Right (caret, value); Up/Down move focus,
//     so neither steps its value with Up/Down.
//   textarea: Left/Right; Up only below its first line, Down only above its
//     last line.
//   select: none; Enter or gamepad A opens its picker.
//   checkbox and radio: none; Enter or gamepad A toggles.
// Escape in a field leaves the field (the next arrow moves on from it); a
// second Escape goes back.
//
// A [data-focus-scope] element (the Play root) keeps Left/Right inside it,
// and Up/Down leave it only where it has no control in that direction: the
// bar's mode switch is reached by Up from the first row, never by running
// off the end of a row.
//
// A [data-focus-column] element (a list whose lines hold buttons at any
// width) is walked line by line: Up/Down go to the first control of the next
// line, whatever its distance across, and Left/Right move within a line.
// Scored by centres, Down from a button far right passes over a short line.

const DIRS = {
  ArrowUp: "up",
  ArrowDown: "down",
  ArrowLeft: "left",
  ArrowRight: "right",
};

const FIELD_TAGS = ["INPUT", "TEXTAREA", "SELECT"];
const BUTTON_TYPES = ["button", "checkbox", "radio", "submit", "reset", "image", "color", "file"];

// The control an arrow starts from while focus is on the body (after
// Escape left a field).
let last = null;

function visible(node) {
  if (!node.isConnected || node.disabled || node.closest("[hidden], [inert]")) return false;
  const rect = node.getBoundingClientRect();
  if (rect.width === 0 && rect.height === 0) return false;
  return getComputedStyle(node).visibility !== "hidden";
}

// A key held down repeats onto whatever control takes the focus next.
let lastKey = { at: -Infinity, repeat: false };
document.addEventListener("keydown", (event) => {
  lastKey = { at: event.timeStamp, repeat: event.repeat };
}, true);

// Activations closer than this to the control's appearance are the rest of
// the gesture that made it appear: a double tap or a bouncing finger.
const SETTLE_MS = 600;

// Makes node a destructive answer (closes the desktop Steam, deletes):
// its click counts only when the activation began on node after it
// appeared. A pointer click needs a pointerdown on node SETTLE_MS after
// it was made; a key or gamepad click (detail 0) needs that delay and a
// fresh key press, not a repeat. Without this the second tap of a double
// tap on a tile, or a held Enter, lands on the answer that replaced the
// tile and closes the desktop Steam unasked. Returns node.
export function deliberate(node) {
  const made = performance.now();
  let pressed = false;
  node.addEventListener("pointerdown", (event) => {
    pressed = event.timeStamp - made >= SETTLE_MS;
  });
  // Capture on the target runs before the element's onclick.
  node.addEventListener("click", (event) => {
    let ok;
    if (event.detail > 0) {
      ok = pressed;
    } else {
      const byKey = event.timeStamp - lastKey.at < 100;
      ok = event.timeStamp - made >= SETTLE_MS && !(byKey && lastKey.repeat);
    }
    pressed = false;
    if (!ok) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  }, true);
  return node;
}

export function focusables(root) {
  return Array.from((root || document).querySelectorAll("[data-focus]")).filter(visible);
}

function centre(node) {
  const r = node.getBoundingClientRect();
  return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
}

// Focuses node; a div or tile without tabindex gets -1, else focus() is a
// no-op on it.
export function focus(node) {
  if (!node) return;
  if (node.tabIndex < 0 && !node.hasAttribute("tabindex")) node.setAttribute("tabindex", "-1");
  node.focus({ preventScroll: true });
  node.scrollIntoView({ block: "nearest", inline: "nearest" });
}

// Focuses the first visible data-focus control inside root and returns
// it; null when root has none.
export function focusFirst(root) {
  const first = focusables(root)[0] || null;
  focus(first);
  return first;
}

// The leftmost control of the line below ("down") or above from, within
// column; null when the column has none there. A line is what overlaps the
// nearest control in height.
function nextLine(column, from, dir) {
  const a = from.getBoundingClientRect();
  const down = dir === "down";
  // A pixel of slack: fractional layout lets adjacent lines touch.
  const ahead = focusables(column).map((node) => [node, node.getBoundingClientRect()])
    .filter(([, r]) => (down ? r.top >= a.bottom - 1 : r.bottom <= a.top + 1));
  if (!ahead.length) return null;
  const [, near] = ahead.reduce((x, y) => ((down ? y[1].top < x[1].top : y[1].bottom > x[1].bottom) ? y : x));
  const line = ahead.filter(([, r]) => (down ? r.top < near.bottom : r.bottom > near.top));
  return line.reduce((x, y) => (y[1].left < x[1].left ? y : x))[0];
}

// Focus the nearest visible data-focus element whose centre lies in dir
// ("up", "down", "left", "right") from the focused one. Score: distance on
// the pressed axis plus twice the distance across it, so a control in line
// wins over a closer one off to the side. Inside a [data-focus-scope] a
// control of the scope wins over any outside it. Nothing focused yet: the
// first.
export function move(dir) {
  const items = focusables();
  let from = document.activeElement;
  if (!items.includes(from)) from = items.includes(last) ? last : null;
  if (!from) {
    focus(items[0]);
    return items[0] || null;
  }
  const a = centre(from);
  const across = dir === "left" || dir === "right";
  const column = across ? null : from.closest("[data-focus-column]");
  const next = column && nextLine(column, from, dir);
  if (next) {
    focus(next);
    return next;
  }
  const scope = from.closest("[data-focus-scope]");
  let best = null;
  let bestScore = Infinity;
  let bestInside = false;
  for (const node of items) {
    if (node === from) continue;
    const inside = !scope || scope.contains(node);
    if ((!inside && across) || (bestInside && !inside)) continue;
    const c = centre(node);
    const dx = c.x - a.x;
    const dy = c.y - a.y;
    const [primary, cross] = {
      up: [-dy, Math.abs(dx)],
      down: [dy, Math.abs(dx)],
      left: [-dx, Math.abs(dy)],
      right: [dx, Math.abs(dy)],
    }[dir];
    if (primary <= 0) continue;
    const score = primary + 2 * cross;
    if ((inside && !bestInside) || score < bestScore) {
      best = node;
      bestScore = score;
      bestInside = inside;
    }
  }
  const target = best || (from !== document.activeElement ? from : null);
  if (target) focus(target);
  return target;
}

function openPicker(node) {
  if (typeof node.showPicker !== "function") return false;
  try {
    node.showPicker();
    return true;
  } catch {
    return false;
  }
}

// Activates the focused element (gamepad A, Enter on a non-native
// control): a select opens its picker, anything else gets a click.
export function activate() {
  const node = document.activeElement;
  if (!node || node === document.body) return;
  if (node.tagName === "SELECT" && openPicker(node)) return;
  node.click();
}

// Clicks the last visible [data-back] element: the topmost dialog's cancel
// or the page's back control, since overlays are appended after the page.
export function back() {
  const all = Array.from(document.querySelectorAll("[data-back]")).filter(visible);
  const node = all[all.length - 1];
  if (node) node.click();
  return Boolean(node);
}

function isField(node) {
  return Boolean(node) && FIELD_TAGS.includes(node.tagName)
    && !(node.tagName === "INPUT" && BUTTON_TYPES.includes(node.type));
}

// Escape and gamepad B: a focused field is left first, anything else goes
// back.
export function escape() {
  const node = document.activeElement;
  if (isField(node)) {
    last = node;
    node.blur();
    return true;
  }
  return back();
}

function onFirstLine(area) {
  return area.value.lastIndexOf("\n", area.selectionStart - 1) === -1;
}

function onLastLine(area) {
  return area.value.indexOf("\n", area.selectionEnd) === -1;
}

// True when the focused field handles key itself.
function keepsKey(node, key) {
  if (!isField(node) || node.tagName === "SELECT") return false;
  if (key === "ArrowLeft" || key === "ArrowRight" || key === "Enter") return true;
  if (node.tagName === "TEXTAREA") {
    if (key === "ArrowUp") return !onFirstLine(node);
    if (key === "ArrowDown") return !onLastLine(node);
  }
  return false;
}

// Buttons, links and inputs act on Enter themselves; a second click from
// here would act twice.
function nativeEnter(node) {
  return ["A", "BUTTON", "INPUT", "TEXTAREA", "SUMMARY"].includes(node.tagName);
}

// Enter on a checkbox or radio does nothing natively, and inside a form it
// submits the form (implicit submission): a delete dialog would run with
// the choice still on the previous radio. Here Enter toggles it, as
// gamepad A does.
function isToggle(node) {
  return Boolean(node) && node.tagName === "INPUT" && (node.type === "checkbox" || node.type === "radio");
}

export function bindKeys() {
  document.addEventListener("focusin", (event) => {
    const node = event.target;
    if (node instanceof Element && node.hasAttribute("data-focus")) last = node;
  });
  document.addEventListener("keydown", (event) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const node = document.activeElement;
    if (keepsKey(node, event.key)) return;
    const dir = DIRS[event.key];
    if (dir) {
      if (move(dir)) event.preventDefault();
    } else if (event.key === "Enter") {
      if (isToggle(node)) {
        event.preventDefault();
        node.click();
      } else if (node && node.tagName === "SELECT") {
        if (openPicker(node)) event.preventDefault();
      } else if (node && node.hasAttribute("data-focus") && !nativeEnter(node)) {
        event.preventDefault();
        node.click();
      }
    } else if (event.key === "Escape") {
      if (escape()) event.preventDefault();
    }
  });
}
