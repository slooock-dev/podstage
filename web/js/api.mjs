// JSON calls to /api/v1. The device token travels as the HttpOnly cookie;
// no module reads it. A 401 means the token is gone (revoked, expired) and
// sends the browser to the sign-in page, unless api.keepPage was called.
//
// An answer, a refusal included, and the end of a wait reach the page only
// while nobody presses a button (press.mjs): most of them redraw it.

import { settled } from "./press.mjs";

const BASE = "/api/v1/";
const JOB_POLL_MS = 1000;
// Polls in a row without an answer before api.job gives up. The job runs on
// the host regardless; one lost poll must not report it as failed.
const JOB_UNREACHABLE_TRIES = 3;
// Set by keepPage: a 401 is an ApiError like any other answer.
let stay = false;

// The server's error body {error: {code, detail, fields?, blockers?,
// confirm?}}, or status 0 with code "unreachable" when no answer arrived.
// confirm: the codes a 409 confirm_needed asks about; extra: the whole body.
export class ApiError extends Error {
  constructor(status, error) {
    const e = error || {};
    super(e.detail || e.code || `HTTP ${status}`);
    this.name = "ApiError";
    this.status = status;
    this.code = e.code || "";
    this.detail = e.detail || "";
    this.fields = e.fields || {};
    this.blockers = e.blockers || [];
    this.confirm = e.confirm || [];
    this.extra = e;
  }
}

// opts.signal aborts the request; the AbortError is rethrown as is, so an
// abort never reads as the host being unreachable. opts.raw ({blob, type})
// sends a file as the body with its own type (the artwork upload).
async function request(method, path, body, opts) {
  try {
    return await send(method, path, body, opts);
  } finally {
    await settled();
  }
}

async function send(method, path, body, opts) {
  const init = { method, credentials: "same-origin", headers: { Accept: "application/json" },
    signal: opts && opts.signal };
  // The server requires a JSON body with its content type on every
  // state-changing method, DELETE included; an empty one is {}.
  if (opts && opts.raw) {
    init.headers["Content-Type"] = opts.raw.type;
    init.body = opts.raw.blob;
  } else if (method !== "GET") {
    init.headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(body === undefined ? {} : body);
  }
  let resp;
  try {
    resp = await fetch(BASE + path, init);
  } catch (exc) {
    if (exc && exc.name === "AbortError") throw exc;
    throw new ApiError(0, { code: "unreachable", detail: String(exc) });
  }
  const data = await resp.json().catch(() => null);
  if (resp.status === 401 && !stay) {
    location.assign("/login");
  }
  if (!resp.ok) {
    const err = new ApiError(resp.status, data && data.error);
    if (err.code === "manage_only" && api.onManageOnly) api.onManageOnly();
    throw err;
  }
  return data;
}

// An error that is no answer of the host is a script error, a render that
// threw: the page that catches it keeps showing it, and the console has it
// too, where a test and a person looking for the cause find it.
export function report(err) {
  if (!(err instanceof ApiError)) console.error(err);
}

// Resolves after ms; the polls of every page wait with it.
export function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms)).then(settled);
}

export const api = {
  // onState: sees every answer of GET state, for what only the boot read
  // would else learn.
  onState: null,
  // onManageOnly: runs when the host refuses this device as one that only
  // plays.
  onManageOnly: null,
  async get(path, opts) {
    const data = await request("GET", path, undefined, opts);
    if (path === "state" && this.onState) this.onState(data);
    return data;
  },
  post: (path, body, opts) => request("POST", path, body, opts),
  patch: (path, body) => request("PATCH", path, body),
  del: (path, body) => request("DELETE", path, body),
  upload: (path, blob, type) => request("POST", path, undefined, { raw: { blob, type } }),

  // A 401 no longer leaves the page: an uninstall deletes the device store
  // while the page still shows what is left to run.
  keepPage() {
    stay = true;
  },

  // Polls jobs/<id> until its state leaves "running"; onUpdate sees every
  // answer. Resolves with the final job (done, failed or blocked); rejects
  // with the ApiError after JOB_UNREACHABLE_TRIES polls in a row without an
  // answer, or at once on an error answer (404: the job expired).
  async job(id, onUpdate) {
    let misses = 0;
    for (;;) {
      let job;
      try {
        job = await request("GET", `jobs/${encodeURIComponent(id)}`);
      } catch (err) {
        if (!(err instanceof ApiError) || err.status !== 0) throw err;
        misses += 1;
        if (misses >= JOB_UNREACHABLE_TRIES) throw err;
        await sleep(JOB_POLL_MS);
        continue;
      }
      misses = 0;
      if (onUpdate) onUpdate(job);
      if (job.state !== "running") return job;
      await sleep(JOB_POLL_MS);
    }
  },
};
