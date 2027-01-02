// The preview of a running session, read with the last ETag and drawn on a
// canvas: the CSP allows no blob: or data: image source.

import { settled } from "./press.mjs";

// Reads the frame of sandbox `name`. cache.etag is the frame on the canvas;
// current() says whether the caller still shows that canvas. "drawn": a new
// frame stands on the canvas; "none": the host has none; "kept": nothing
// changed, or the answer is stale.
export async function drawPreview(cache, name, canvas, current) {
  const headers = cache.etag ? { "If-None-Match": cache.etag } : {};
  let resp;
  try {
    resp = await fetch(`/api/v1/session/preview.png?sandbox=${encodeURIComponent(name)}`,
      { headers, cache: "no-store", credentials: "same-origin" });
  } catch {
    return "kept";
  }
  // A first frame opens the box and moves the buttons below it.
  await settled();
  if (resp.status === 401) {
    location.assign("/login");
    return "kept";
  }
  if (resp.status === 304 || !current()) return "kept";
  if (!resp.ok) {
    cache.etag = "";
    return "none";
  }
  let bitmap;
  try {
    bitmap = await createImageBitmap(await resp.blob());
  } catch {
    return "kept";
  }
  if (!current()) {
    bitmap.close();
    return "kept";
  }
  canvas.width = bitmap.width;
  canvas.height = bitmap.height;
  canvas.getContext("2d").drawImage(bitmap, 0, 0);
  bitmap.close();
  cache.etag = resp.headers.get("ETag") || "";
  return "drawn";
}
