// Gamepad API input, polled once per animation frame while a pad is
// connected. Standard mapping: d-pad 12-15 and the left stick move focus
// (threshold 0.5, repeat every 250 ms while held), 0 (A) activates, 1 (B)
// escapes (leaves a field, else goes back), 3 (Y) feeds the hold handlers
// on press and release, 9 (Start) the menu handlers.
//
// Browsers report a pad only after a button press on it, and that press is
// still down on the first frame: buttons and directions already held when
// polling (re)starts count as held, not as presses. Otherwise the waking
// press would act on whatever has focus.
//
// A hold handler gets false on every way a hold can end: Y released, the
// pad gone, the window blurred or hidden. rAF stops in a hidden page, so
// without that the release would arrive only on return, and a hold button
// (Stop) would complete with nothing held.

import { activate, escape, move } from "./focus.mjs";

const THRESHOLD = 0.5;
const REPEAT_MS = 250;
const DPAD = { 12: "up", 13: "down", 14: "left", 15: "right" };
const IDLE = Object.freeze({ a: false, b: false, y: false, start: false });

const holdHandlers = new Set();
const menuHandlers = new Set();
let running = false;
let held = IDLE;
let dir = null;
let nextRepeat = 0;
// Set when polling starts or the page returns: the next frame takes the
// pads' state as held without acting on it.
let reseed = true;

function pads() {
  if (!navigator.getGamepads) return [];
  return Array.from(navigator.getGamepads()).filter(Boolean);
}

export function connected() {
  return pads().length > 0;
}

// fn(true) when Y goes down, fn(false) when the hold ends. Returns the
// function that removes fn.
export function onHold(fn) {
  holdHandlers.add(fn);
  return () => holdHandlers.delete(fn);
}

export function onMenu(fn) {
  menuHandlers.add(fn);
  return () => menuHandlers.delete(fn);
}

// A throwing handler must not end polling: the next frame is already
// scheduled, and the error is logged instead of lost.
function call(fn, ...args) {
  try {
    fn(...args);
  } catch (err) {
    console.error("podstage gamepad handler failed", err);
  }
}

function emitHold(down) {
  for (const fn of holdHandlers) call(fn, down);
}

// Ends a running hold and forgets every held button; the next frame
// reseeds from the pads.
function releaseAll() {
  if (held.y) emitHold(false);
  held = IDLE;
  dir = null;
  reseed = true;
}

function pressed(pad, index) {
  const b = pad.buttons[index];
  return Boolean(b && (b.pressed || b.value > THRESHOLD));
}

function direction(list) {
  for (const pad of list) {
    for (const [index, name] of Object.entries(DPAD)) {
      if (pressed(pad, Number(index))) return name;
    }
    const x = pad.axes[0] || 0;
    const y = pad.axes[1] || 0;
    if (Math.max(Math.abs(x), Math.abs(y)) > THRESHOLD) {
      if (Math.abs(x) > Math.abs(y)) return x > 0 ? "right" : "left";
      return y > 0 ? "down" : "up";
    }
  }
  return null;
}

function step(now, list) {
  const any = (index) => list.some((pad) => pressed(pad, index));
  const state = { a: any(0), b: any(1), y: any(3), start: any(9) };
  const d = direction(list);
  if (reseed) {
    reseed = false;
    if (held.y && !state.y) emitHold(false);
    held = state;
    dir = d;
    nextRepeat = Infinity;
    return;
  }
  if (d !== dir) {
    dir = d;
    nextRepeat = now + REPEAT_MS;
    if (d) move(d);
  } else if (d && now >= nextRepeat) {
    nextRepeat = now + REPEAT_MS;
    move(d);
  }
  const was = held;
  held = state;
  if (state.a && !was.a) call(activate);
  if (state.b && !was.b) call(escape);
  if (state.y !== was.y) emitHold(state.y);
  if (state.start && !was.start) for (const fn of menuHandlers) call(fn);
}

function poll(now) {
  const list = pads();
  if (list.length === 0) {
    running = false;
    releaseAll();
    return;
  }
  requestAnimationFrame(poll);
  step(now, list);
}

// Also on a second pad: its waking press must not act either.
function startPolling() {
  reseed = true;
  if (running) return;
  running = true;
  requestAnimationFrame(poll);
}

// Polls from the first gamepadconnected on, and right away when a pad is
// already known (a reload after a press).
export function bindGamepad() {
  window.addEventListener("gamepadconnected", startPolling);
  window.addEventListener("blur", releaseAll);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") releaseAll();
  });
  if (connected()) startPolling();
}
