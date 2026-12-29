// Node construction for every page. Text reaches the document only as text
// nodes: a device, game or sandbox name holding markup shows as text. No
// module builds markup from strings (no HTML parsing setter or writer); a test
// enforces that.

// el("button", {class: "x", "data-focus": true, onclick: fn}, "Label", child)
// Attribute values: true sets an empty attribute, false/null/undefined skip
// it. on* keys take functions only; a string handler would be inline script.
export function el(tag, attrs, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs || {})) {
    if (value === false || value === null || value === undefined) continue;
    if (key.startsWith("on")) {
      if (typeof value !== "function") throw new TypeError(`${key} needs a function`);
      node.addEventListener(key.slice(2).toLowerCase(), value);
    } else if (key === "class") {
      node.className = value;
    } else {
      node.setAttribute(key, value === true ? "" : String(value));
    }
  }
  append(node, children);
  return node;
}

// Strings and numbers become text nodes, arrays are flattened, null skipped.
export function append(node, children) {
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    if (Array.isArray(child)) {
      append(node, child);
    } else if (child instanceof Node) {
      node.appendChild(child);
    } else {
      node.appendChild(document.createTextNode(String(child)));
    }
  }
  return node;
}

export function clear(node) {
  while (node.firstChild) node.removeChild(node.firstChild);
  return node;
}
