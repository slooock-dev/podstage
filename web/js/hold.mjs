// Hold buttons: a destructive action (Stop) runs only after its control was
// held for ms without a break, with a visible fill. Sources: pointer on the
// button, key Y, and gamepad button 3 (Y) through gamepad.onHold. Any
// release, a lost pad, a blurred or hidden window resets the fill; a click,
// Enter or gamepad A alone does nothing.
//
// Key Y and pad Y act page-wide, so a control must not stay bound after it
// left the page: call the returned dispose() before the control is
// replaced. A control that is disabled, hidden or under an inert overlay
// ignores every source. No redraw ends a hold: it counts as a press
// (press.mjs) until it is let go or done.

import { onHold } from "./gamepad.mjs";
import { beginPress, endPress } from "./press.mjs";

const FIELD_TAGS = ["INPUT", "TEXTAREA", "SELECT"];

function usable(el) {
  return el.isConnected && !el.disabled && !el.closest("[hidden], [inert]");
}

// Key Y typed into a field is text, not a hold.
function typing() {
  const node = document.activeElement;
  return Boolean(node) && (FIELD_TAGS.includes(node.tagName) || node.isContentEditable);
}

export function holdButton(el, ms = 1000, onDone) {
  let timer = null;
  el.classList.add("hold");
  el.style.setProperty("--hold-ms", `${ms}ms`);

  function reset() {
    if (timer !== null) {
      clearTimeout(timer);
      endPress();
    }
    timer = null;
    el.classList.remove("holding");
  }

  function begin() {
    if (timer !== null || !usable(el)) return;
    el.classList.add("holding");
    beginPress();
    timer = setTimeout(() => {
      timer = null;
      el.classList.remove("holding");
      endPress();
      if (usable(el)) onDone();
    }, ms);
  }

  const onPointerDown = (event) => {
    if (event.button !== 0) return;
    el.setPointerCapture?.(event.pointerId);
    begin();
  };
  const onKeyDown = (event) => {
    if (event.repeat || event.altKey || event.ctrlKey || event.metaKey) return;
    if ((event.key === "y" || event.key === "Y") && !typing()) {
      event.preventDefault();
      begin();
    }
  };
  const onKeyUp = (event) => {
    if (event.key === "y" || event.key === "Y") reset();
  };
  const onVisibility = () => {
    if (document.visibilityState === "hidden") reset();
  };
  const offPad = onHold((down) => (down ? begin() : reset()));

  el.addEventListener("pointerdown", onPointerDown);
  for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) {
    el.addEventListener(type, reset);
  }
  el.addEventListener("contextmenu", (event) => event.preventDefault());
  document.addEventListener("keydown", onKeyDown);
  document.addEventListener("keyup", onKeyUp);
  document.addEventListener("visibilitychange", onVisibility);
  window.addEventListener("blur", reset);

  return function dispose() {
    reset();
    offPad();
    document.removeEventListener("keydown", onKeyDown);
    document.removeEventListener("keyup", onKeyUp);
    document.removeEventListener("visibilitychange", onVisibility);
    window.removeEventListener("blur", reset);
  };
}
