// Single daemon API client: attaches the session bearer token and turns failures into one plain sentence.

import { elsewhere } from "./visit.js";

const TOKEN_KEY = "eva.session.token";

// A trial can reuse a previous loopback port. Never read or replace a
// remembered sign-in there. Only the active page holds the trial bearer.
const trialHost = typeof location !== "undefined" && ["127.0.0.1", "localhost", "[::1]"].includes(location.hostname);
export let trialPage = trialHost && new URLSearchParams(location.search).get("trial") === "1";
// The sign-in of a trial or of another computer's Eva. It ends with the page.
let pageToken = "";
// Only a hint for this page. The daemon checks Access independently on every request.
let browserSession = false;
export const usesBrowserAccess = () => browserSession;

let unauthorizedHandler = null;
let connectionHandler = null;
let sessionRevision = 0;
export function currentSessionRevision() { return sessionRevision; }

// Remembered sign-ins can change in another tab without a call to setToken
// here. This tab may instead have an independent, temporary sign-in.
export function rememberedSignInChanged(event) {
  if (trialPage || elsewhere || (event.key !== null && event.key !== TOKEN_KEY)) return false;
  try {
    return event.storageArea === localStorage && !sessionStorage.getItem(TOKEN_KEY);
  } catch {
    return true;
  }
}

export function getToken() {
  if (trialPage || elsewhere) return pageToken;
  try {
    const fromSession = sessionStorage.getItem(TOKEN_KEY);
    if (fromSession) return fromSession;
  } catch (_err) {
    // Ignore storage errors in restricted environments.
  }
  try {
    return localStorage.getItem(TOKEN_KEY) || "";
  } catch (_err) {
    return "";
  }
}

export function setToken(token, { remember = false } = {}) {
  sessionRevision++;
  browserSession = false;
  const clean = String(token || "").trim();
  if (trialPage || elsewhere) {
    pageToken = clean;
    return;
  }
  if (!clean) {
    try {
      sessionStorage.removeItem(TOKEN_KEY);
    } catch (_err) {
      // Ignore storage errors in restricted environments.
    }
    try {
      localStorage.removeItem(TOKEN_KEY);
    } catch (_err) {
      // Ignore storage errors in restricted environments.
    }
    return;
  }
  if (remember) {
    try {
      localStorage.setItem(TOKEN_KEY, clean);
    } catch (_err) {
      // Ignore storage errors in restricted environments.
    }
    try {
      sessionStorage.removeItem(TOKEN_KEY);
    } catch (_err) {
      // Ignore storage errors in restricted environments.
    }
  } else {
    try {
      sessionStorage.setItem(TOKEN_KEY, clean);
    } catch (_err) {
      // Ignore storage errors in restricted environments.
    }
    try {
      localStorage.removeItem(TOKEN_KEY);
    } catch (_err) {
      // Ignore storage errors in restricted environments.
    }
  }
}

export function clearToken() {
  setToken("");
}

export function hasToken() {
  return browserSession || Boolean(getToken());
}

export function onUnauthorized(fn) {
  unauthorizedHandler = fn;
}

export function onConnectionChange(fn) {
  connectionHandler = fn;
}

function reportConnection(state, label) {
  if (connectionHandler) connectionHandler({ state, label });
}

// Reject every 401 locally. Only ask for sign-in if it belongs to the
// current session. A remembered login can also change in another tab.
function rejectUnauthorized(revision, headers, notify = true) {
  const message = headers["X-Eva-Browser"] === "1"
    ? "Your Cloudflare Access session ended. Reload this page to sign in again."
    : plainErrorMessage(401, null);
  if (revision === sessionRevision && headers.Authorization === buildHeaders().Authorization) {
    reportConnection("warn", "Sign in needed");
    if (notify && unauthorizedHandler) unauthorizedHandler();
  }
  throw new ApiError(message, { status: 401, unauthorized: true });
}

function plainErrorMessage(status, body) {
  if (/disk is full|No space left on device/.test(body?.error)) return "The disk of the computer Eva runs on is full. Free some space, then try again.";
  if (status === 400) {
    if (body && typeof body.error === "string" && body.error.trim()) {
      return body.error.trim();
    }
    return "Eva could not accept that request.";
  }
  if (status === 401) return "Sign in with your access token to continue.";
  if (status === 403) {
    if (body && typeof body.code === "string" && typeof body.error === "string" && body.error.trim()) {
      return body.error.trim();
    }
    return "Your account does not have permission to view this.";
  }
  if (status === 404) {
    if (body && typeof body.error === "string" && body.error.trim()) {
      return body.error.trim();
    }
    return "That item could not be found.";
  }
  if (status === 409) {
    if (body && typeof body.error === "string" && body.error.trim()) {
      return body.error.trim();
    }
    return "Another action is already in progress. Wait for it to finish and try again.";
  }
  if (status === 503) {
    if (body && typeof body.error === "string" && body.error.trim()) {
      return body.error.trim();
    }
    return "Eva could not reach Workbench right now.";
  }
  if (status >= 500) return "Eva ran into a problem on the server.";
  if (body && typeof body.error === "string" && body.error.trim()) {
    return body.error.trim();
  }
  return "Eva could not complete that request.";
}

export class ApiError extends Error {
  constructor(
    message,
    {
      status = 0,
      unauthorized = false,
      field = "",
      code = "",
      failedCommand = "",
      outputTail = "",
      command = "",
      needs = "",
      serverError = "",
      activeRunId = "",
      retryAfterSeconds = 0,
      signIn = null,
    } = {},
  ) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.unauthorized = unauthorized;
    this.field = field;
    this.code = code;
    this.failedCommand = failedCommand;
    this.outputTail = outputTail;
    // Set when the daemon names a command to run at the computer, for example to raise the safety level.
    this.command = command;
    this.needs = needs;
    // The daemon's own sentence, kept even for a 5xx answer (the message above is then generic).
    this.serverError = serverError;
    this.activeRunId = activeRunId;
    this.retryAfterSeconds = retryAfterSeconds;
    // The agent that needs a sign-in, and whether it is a saved account: { agent, account }.
    this.signIn = signIn;
  }
}

/** The page stands in the Eva app for the Mac, which opens other sites in the person's browser. */
export const inMacApp = () => Boolean(globalThis.webkit?.messageHandlers?.eva);

export function buildHeaders({ skipAuth = false, accept = "application/json", extra = null, hasBody = false } = {}) {
  const headers = { Accept: accept };
  if (hasBody) {
    headers["Content-Type"] = "application/json";
  }
  if (!skipAuth) {
    if (browserSession) headers["X-Eva-Browser"] = "1";
    else {
      const token = getToken();
      if (token) headers.Authorization = "Bearer " + token;
    }
    // Somebody looks at Eva, so she needs no notification for what waits.
    if (globalThis.document?.hasFocus?.()) headers["X-Eva-In-Front"] = "1";
  }
  if (extra) {
    for (const [k, v] of Object.entries(extra)) {
      if (v !== undefined && v !== null) headers[k] = String(v);
    }
  }
  return headers;
}

export function newIdempotencyKey() {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return "web-" + Date.now().toString(36) + "-" + Math.random().toString(36).slice(2, 10);
}

export async function request(
  path,
  {
    method = "GET",
    body = undefined,
    headers: extraHeaders = null,
    signal = undefined,
    skipAuth = false,
    suppressUnauthorized = false,
    redirect = "follow",
    keepalive = false,
  } = {},
) {
  const hasBody = body !== undefined;
  const revision = sessionRevision;
  const headers = buildHeaders({ skipAuth, extra: extraHeaders, hasBody });

  let response;
  try {
    response = await fetch(path, {
      method,
      headers,
      redirect,
      body: hasBody ? JSON.stringify(body) : undefined,
      signal,
      keepalive,
      credentials: "same-origin",
      cache: "no-store",
    });
  } catch (err) {
    if (err && err.name === "AbortError") throw err;
    reportConnection("down", "Disconnected");
    throw new ApiError("Could not reach Eva. Check that the service is running.");
  }

  let data = null;
  const contentType = response.headers.get("content-type") || "";
  if (contentType.includes("application/json")) {
    try {
      data = await response.json();
    } catch (_err) {
      data = null;
    }
  }

  if (response.status === 401) rejectUnauthorized(revision, headers, !skipAuth && !suppressUnauthorized);

  if (!response.ok) {
    // With a code it is this Eva that answers, and another computer that did not or cannot.
    if (response.status >= 500 && !([501, 502].includes(response.status) && typeof data?.code === "string")) {
      reportConnection("warn", "Problem connecting");
    } else {
      reportConnection("ok", "Connected");
    }
    const field =
      data && typeof data.field === "string" && data.field.trim() ? data.field.trim() : "";
    const code =
      data && typeof data.code === "string" && data.code.trim() ? data.code.trim() : "";
    const failedCommand =
      data && typeof data.failed_command === "string" && data.failed_command.trim()
        ? data.failed_command.trim()
        : "";
    const outputTail =
      data && typeof data.output_tail === "string" ? data.output_tail : "";
    const command =
      data && typeof data.command === "string" && data.command.trim() ? data.command.trim() : "";
    const needs = data && typeof data.needs === "string" ? data.needs.trim() : "";
    const serverError = data && typeof data.error === "string" ? data.error.trim() : "";
    throw new ApiError(plainErrorMessage(response.status, data), {
      status: response.status,
      field,
      code,
      failedCommand,
      outputTail,
      command,
      needs,
      serverError,
      activeRunId: response.status === 409 && path.startsWith("/api/local/factories/") &&
        ((method === "POST" && code === "task_in_progress") || (method === "DELETE" && code === "factory_active")) &&
        typeof data.active_run_id === "string" ? data.active_run_id : "",
      retryAfterSeconds: Number.isInteger(data?.retry_after_seconds) && data.retry_after_seconds > 0 &&
        data.retry_after_seconds <= 86400 ? data.retry_after_seconds : 0,
    });
  }

  reportConnection("ok", "Connected");
  return data;
}

// One request about speech. A speech engine that is away is no trouble with the connection to Eva.
export async function voiceRequest(path = "", { method = "GET", body, signal, keepalive = false } = {}) {
  const revision = sessionRevision;
  const sound = body instanceof Uint8Array;
  const headers = buildHeaders({ hasBody: body !== undefined, extra: sound ? { "Content-Type": "application/octet-stream" } : null });
  let response;
  try {
    response = await fetch("/api/voice" + path, { method, headers, signal, keepalive, redirect: "manual",
      body: sound || body === undefined ? body : JSON.stringify(body), credentials: "same-origin", cache: "no-store" });
  } catch (err) {
    if (err?.name === "AbortError") throw err;
    throw new ApiError("Could not reach Eva.");
  }
  if (response.status === 401) rejectUnauthorized(revision, headers);
  const data = await response.json().catch(() => null);
  // Eva never answers like this. A hosted address with its own sign-in shows its sign-in page.
  if (response.type === "opaqueredirect" || (response.ok && !data && response.status !== 204)) {
    throw Object.assign(new ApiError("Your sign-in to this address may have ended. Sign in again in another tab."), { code: "signed_out" });
  }
  if (!response.ok) {
    throw Object.assign(new ApiError(plainErrorMessage(response.status, data), {
      status: response.status, code: data?.code || "", serverError: data?.error || "",
    }), { next: data?.next });
  }
  return data;
}

// One JSON object per line, for as long as the server keeps the answer open.
export async function streamLines(path, body, { signal, headers: extra, onLine }) {
  const revision = sessionRevision;
  const headers = buildHeaders({ accept: "application/x-ndjson", extra, hasBody: true });
  const response = await fetch(path, {
    method: "POST", headers, body: JSON.stringify(body), signal,
    redirect: "error", credentials: "same-origin", cache: "no-store",
  });
  if (response.status === 401) rejectUnauthorized(revision, headers, true);
  if (!response.ok) {
    const data = await response.json().catch(() => null);
    throw new ApiError(plainErrorMessage(response.status, data), {
      status: response.status, code: data?.code || "", serverError: data?.error || "",
    });
  }
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let held = "";
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return;
    const parts = value.split("\n");
    held += parts.shift();
    for (const part of parts) {
      if (held) onLine(JSON.parse(held));
      held = part;
    }
  }
}

export async function fetchHealth({ signal, bootstrap = false } = {}) {
  const checkAccess = bootstrap && !trialPage && !elsewhere && globalThis.location?.protocol === "https:";
  const revision = sessionRevision;
  const health = await request("/api/health", { skipAuth: true, signal,
    ...(checkAccess ? { headers: { "X-Eva-Browser": "1" }, redirect: "error" } : {}) });
  if (checkAccess && revision === sessionRevision && health?.browser_session === true &&
      health?.bearer_auth_enforced === true && !health.trial && !getToken()) {
    browserSession = true;
    sessionRevision++;
  }
  // The same trial can be reopened without the CLI's non-secret URL hint.
  if (trialHost && health?.trial === true) trialPage = true;
  return health;
}

// A trial URL hint alone must never invite the user to select a private file.
// Only the matching authenticated loopback trial can offer the picker.
export function trialFileId(health) {
  const id = health?.trial_file_id;
  return trialPage && location.protocol === "http:" && location.hostname === "127.0.0.1" &&
    health?.trial === true && health.bearer_auth_enforced === true && health.bind === location.host &&
    typeof id === "string" && /^[a-f0-9]{32}$/.test(id) ? id : "";
}

export async function trialFileToken(file, expected) {
  if (!expected || file?.name !== "secrets.env" || !file.size || file.size > 160) return "";
  const text = await file.text();
  const match = /^EVA_API_BEARER_TOKEN=([a-f0-9]{64})\r?\n# Eva trial ([a-f0-9]{32})\r?\n$/.exec(text);
  if (text.length !== file.size || !match || match[2] !== expected) return "";
  // The old tab may have outlived its trial and a new process reused its port.
  const current = await request("/api/health", { skipAuth: true, redirect: "error" });
  return trialFileId(current) === expected ? match[1] : "";
}

export function fetchOverview({ suppressUnauthorized = false } = {}) {
  return request("/api/overview", { suppressUnauthorized, redirect: trialPage ? "error" : "follow" });
}

export function fetchWorkbenchRoute() {
  return request("/api/workbench/route");
}

export function updateWorkbenchRoute(policy) {
  return request("/api/workbench/route", {
    method: "PUT",
    body: { policy },
  });
}

// Eva's first pick under "Eva chooses"; null goes back to the settings file's value.
export function updateWorkbenchFirstPick(profileId) {
  return request("/api/workbench/route", {
    method: "PUT",
    body: { default_profile: profileId || null },
  });
}

// --- Models of the settings file, in the order Eva tries them. `changeModelMenu` changes it. ---

export function fetchModelOrder() {
  return request("/api/models/order");
}

export function fetchRuns(scope = "all", limit = 100, machine = "") {
  const params = new URLSearchParams({ scope, limit: String(limit) });
  if (machine && machine !== "local") params.set("machine", machine);
  return request("/api/runs?" + params.toString());
}

export function fetchRunDetail(id, { signal, progress = false } = {}) {
  return request("/api/runs/" + encodeURIComponent(id) + (progress ? "?progress=true" : ""), { signal });
}

// Starts a run in a folder on the server. `dotId` names the assistant whose permission to start
// runs the daemon checks; the folder must be one the run route lists, or inside one.
export function startRun({ dotId = "eva", repo, profile, workflow, task }) {
  return request("/api/wb/launch", {
    method: "POST",
    body: { dot_id: dotId, repo, profile, workflow, task },
  });
}

// Answers a run that waits for its owner. With `execute` the agent goes ahead and makes the changes.
export function replyToRun(id, text, { execute = false, dotId = "eva", revision, signal } = {}) {
  return request("/api/runs/" + encodeURIComponent(id) + "/reply", {
    method: "POST",
    signal,
    body: { text, execute: Boolean(execute), dot_id: dotId, expected_reply_revision: revision },
  });
}

// --- Dots / Chat ---

// Chats asked for per agent; the list says when there are more.
export const THREADS_LIMIT = 500;

export function fetchThreads(dotId = "eva", { limit = 0, archived = false, watch } = {}) {
  let qs = archived ? "?archived=true" : limit ? "?limit=" + encodeURIComponent(String(limit)) : "";
  if (watch != null) qs += (qs ? "&" : "?") + "watch=" + encodeURIComponent(watch);
  return request("/api/dots/" + encodeURIComponent(dotId) + "/threads" + qs);
}

export function createThread(dotId = "eva", title = "", projectId = "") {
  // Without a project it says so. Left out, Eva takes the project that the agent usually works in.
  const body = { title, project_id: projectId };
  return request("/api/dots/" + encodeURIComponent(dotId) + "/threads", {
    method: "POST",
    body,
  });
}

function threadPath(dotId, threadId) {
  return "/api/dots/" + encodeURIComponent(dotId) + "/threads/" + encodeURIComponent(threadId);
}

// Rename a chat ({ title }), move it ({ project_id: "p_…" | null }) or put it away ({ archived }).
export function patchThread(dotId, threadId, changes) {
  return request(threadPath(dotId, threadId), { method: "PATCH", body: changes });
}

// The chat can come back for `undo_seconds`. After that Eva removes it for good.
export function deleteThread(dotId, threadId) {
  return request(threadPath(dotId, threadId), { method: "DELETE" });
}

export function restoreThread(dotId, threadId) {
  return request(threadPath(dotId, threadId) + "/restore", { method: "POST", body: {} });
}

/** A new chat with everything up to and including one message. */
export function branchThread(dotId, threadId, messageId) {
  return request(threadPath(dotId, threadId) + "/branch", { method: "POST", body: { message_id: messageId } });
}

/** The newest chats of every agent and Work sessions whose title has these words, or this ID. */
export function fetchReferences(words, signal) {
  return request("/api/references?q=" + encodeURIComponent(words), { signal });
}

export function searchChats(dotId, words, signal) {
  return request("/api/dots/" + encodeURIComponent(dotId) + "/chat/search?q=" + encodeURIComponent(words), { signal });
}

// --- Files sent with a message ---

// Where the files of one message live: how they are sent, read and taken back.
function filePlace(folder, work, query = {}) {
  const address = (id) => folder + "/" + encodeURIComponent(id);
  return {
    work, address,
    /** One picture of a video that was sent. */
    preview: (id) => address(id) + "/preview",
    /** `onSent` hears how much of the file is on its way, from 0 to 1. */
    send: (name, blob, onSent, signal) => sendFile(folder + "?" + new URLSearchParams({ ...query, name }), name, blob, onSent, signal),
    /** Use a sent file again without sending its bytes a second time. */
    copy: async (id) => savedFile(200, await request(address(id) + "?" + new URLSearchParams(query), { method: "POST" })),
    read: (id) => readBlob(address(id)),
    remove: (id) => request(address(id), { method: "DELETE" }),
  };
}

/** The files of a chat. Only sending one needs `thread`. */
export const chatPlace = (dot, thread = "") =>
  filePlace("/api/dots/" + encodeURIComponent(dot) + "/chat/files", false, { thread_id: thread });

/** The files of a Work session. */
export const workPlace = (id) => filePlace("/api/local/work-sessions/" + encodeURIComponent(id) + "/files", true);

/** What a Work session takes: { files, pictures, note }. */
export const fetchWorkSessionTakes = (id) => request("/api/local/work-sessions/" + encodeURIComponent(id) + "/files");

async function sendFile(address, name, blob, onSent, signal) {
  const revision = sessionRevision;
  const headers = buildHeaders({ extra: { "Content-Type": "application/octet-stream" } });
  let status, answer;
  try {
    ({ status, answer } = await sendWithProgress(address, headers, blob, onSent, signal));
  } catch {
    throw new ApiError("Could not reach Eva to send " + name + ".");
  }
  if (status === 401) rejectUnauthorized(revision, headers);
  return savedFile(status, answer);
}

// Only this older way of sending tells how far it is.
function sendWithProgress(address, headers, blob, onSent, signal) {
  return new Promise((done, failed) => {
    const sending = new XMLHttpRequest();
    sending.open("POST", address);
    for (const [key, value] of Object.entries(headers)) sending.setRequestHeader(key, value);
    sending.responseType = "json";
    sending.upload.addEventListener("progress", (ev) => { if (ev.lengthComputable) onSent(ev.loaded / ev.total); });
    sending.addEventListener("load", () => done({ status: sending.status, answer: sending.response }));
    for (const name of ["error", "abort"]) sending.addEventListener(name, failed);
    signal.addEventListener("abort", () => sending.abort(), { once: true });
    sending.send(blob);
  });
}

function savedFile(status, answer) {
  if (status < 200 || status > 299 || !answer?.file) throw new ApiError(plainErrorMessage(status, answer), { status });
  return answer.file;
}

async function readBlob(address) {
  const revision = sessionRevision;
  const headers = buildHeaders({ accept: "*/*", hasBody: false });
  const response = await fetch(address, { headers, credentials: "same-origin", cache: "no-store" })
    .catch(() => { throw new ApiError("Could not reach Eva. Check that the service is running."); });
  if (response.status === 401) rejectUnauthorized(revision, headers);
  if (!response.ok) throw new ApiError(plainErrorMessage(response.status, await response.json().catch(() => null)), { status: response.status });
  return response.blob();
}

// --- Projects (folders that chats belong to) ---

// Looking for folders to suggest takes seconds, so pages ask for the saved ones only.
export function fetchProjects({ suggestions = false } = {}) {
  return request("/api/local/projects" + (suggestions ? "" : "?suggestions=0"));
}

export function addProject(folder, name = "", createChild = "") {
  const body = { folder };
  if (createChild) body.create_child = createChild;
  if (name) body.name = name;
  return request("/api/local/projects", { method: "POST", body });
}

export function patchProject(id, changes) {
  return request("/api/local/projects/" + encodeURIComponent(id), { method: "PATCH", body: changes });
}

export function removeProject(id) {
  return request("/api/local/projects/" + encodeURIComponent(id), { method: "DELETE" });
}

export function fetchFolders(path = "", opts = {}) {
  const params = new URLSearchParams();
  if (path) params.set("path", path);
  if (opts && opts.machine && opts.machine !== "local") params.set("machine", opts.machine);
  const qs = params.toString();
  return request("/api/local/folders" + (qs ? "?" + qs : ""));
}

export function fetchMessages(dotId = "eva", threadId = "", before = null) {
  // The page shows notices itself, so they must not be in the text as well.
  const params = new URLSearchParams({ notices: "separate" });
  if (threadId) params.set("thread_id", threadId);
  if (before != null) params.set("before", String(before));
  return request("/api/dots/" + encodeURIComponent(dotId) + "/messages?" + params);
}

export function fetchActivity(dotId = "eva", threadId = "") {
  const params = new URLSearchParams();
  if (threadId) params.set("thread_id", threadId);
  const qs = params.toString();
  return request("/api/dots/" + encodeURIComponent(dotId) + "/activity" + (qs ? "?" + qs : ""));
}

function dispatchSseBlock(block, handlers) {
  let eventName = "message";
  const dataLines = [];
  for (const rawLine of block.split(/\r?\n/)) {
    if (!rawLine || rawLine.startsWith(":")) continue;
    if (rawLine.startsWith("event:")) {
      eventName = rawLine.slice(6).trim();
    } else if (rawLine.startsWith("data:")) {
      dataLines.push(rawLine.slice(5).trimStart());
    }
  }
  if (!dataLines.length) return null;
  let payload = null;
  try {
    payload = JSON.parse(dataLines.join("\n"));
  } catch (_err) {
    return null;
  }

  if (eventName === "started" && handlers.onStarted) {
    handlers.onStarted(payload);
  } else if (eventName === "steer" && handlers.onSteer) {
    handlers.onSteer(payload);
  } else if (eventName === "steered" && handlers.onSteered) {
    handlers.onSteered(payload);
  } else if (eventName === "workbench" && handlers.onWorkbench) {
    handlers.onWorkbench(payload);
  } else if (eventName === "activity" && handlers.onActivity) {
    handlers.onActivity(payload);
  } else if (eventName === "status" && handlers.onStatus) {
    handlers.onStatus(payload);
  } else if ((eventName === "chunk" || eventName === "delta") && handlers.onChunk) {
    const piece = typeof payload.delta === "string" ? payload.delta : payload.text || "";
    if (piece) handlers.onChunk(piece);
  } else if (eventName === "questions" && handlers.onQuestions) {
    handlers.onQuestions(payload);
  } else if (eventName === "todo" && handlers.onTodo) {
    handlers.onTodo(payload);
  } else if (eventName === "desktop_request" && handlers.onDesktopRequest) {
    handlers.onDesktopRequest(payload);
  } else if (eventName === "reply" || eventName === "idle") {
    return { type: "reply", payload };
  } else if (eventName === "error") {
    return { type: "error", payload };
  }
  return null;
}

const signInNeeded = body => body?.code === "sign_in_required" && typeof body.agent === "string"
  ? { agent: body.agent, account: body.account === true } : null;

export async function streamChat(
  dotId = "eva",
  { message, thread_id = "", files = [], replace_from = null, chat_mode = "", chat_engine = "", chat_model = "", latest_message_id = null, route = null, agentRevision = null, projectPolicy = "", agentRouting = false, nativeReview, checkSignIn = false },
  handlers = {},
) {
  const { onDesktopRequest, signal } = handlers;
  const base = "/api/dots/" + encodeURIComponent(dotId);
  const revision = sessionRevision;
  const guard = latest_message_id == null ? null : { "X-Eva-Latest-Message-Id": String(latest_message_id) };
  if (onDesktopRequest) {
    if (!guard || route?.agent !== "harness" || chat_engine !== "harness" || chat_mode !== "chat" || dotId !== "eva") {
      throw new ApiError("Review this desktop request in Eva Native.", { code: "local_desktop" });
    }
    guard["X-Eva-Local-Desktop"] = "review";
  }
  const checked = nativeReview === undefined ? guard : { ...guard, "X-Eva-Native-Preset": nativeReview };
  const headers = buildHeaders({ accept: "text/event-stream", hasBody: true,
    extra: route && agentRevision != null
      ? { ...checked, "X-Eva-Agent": "active", "X-Eva-Agent-Revision": String(agentRevision),
          ...(agentRouting && !onDesktopRequest ? { "X-Eva-Agent-Routing": "reviewed" } : {}),
          ...(projectPolicy ? { "X-Eva-Project-Access": projectPolicy } : {}) }
      : checked });
  const reqBody = { message, thread_id, notices: "separate" };
  if (files.length) reqBody.files = files;
  if (replace_from != null) reqBody.replace_from = replace_from;
  if (route) reqBody.route = route;
  if (chat_mode && typeof chat_mode === "string") reqBody.chat_mode = chat_mode;
  if (chat_engine && typeof chat_engine === "string") reqBody.chat_engine = chat_engine;
  if (chat_model && typeof chat_model === "string") reqBody.chat_model = chat_model;
  if (checkSignIn) reqBody.check_sign_in = true;

  let response;
  try {
    response = await fetch(base + (route ? "/chat/routed/stream" : "/chat/stream"), {
      method: "POST",
      ...(route || onDesktopRequest ? { redirect: "error" } : {}),
      headers,
      body: JSON.stringify(reqBody),
      signal,
      credentials: "same-origin",
      cache: "no-store",
    });
  } catch (err) {
    if (err && err.name === "AbortError") throw err;
    reportConnection("down", "Disconnected");
    throw new ApiError("Could not reach Eva. Check that the service is running.");
  }

  if (response.status === 401) rejectUnauthorized(revision, headers);

  // Fallback to non-streaming POST /api/dots/{id}/chat if streaming is unavailable.
  if (response.status === 404 || response.status === 405) {
    if (route) {
      // Older daemons ignore unknown JSON fields. Never resend on their default agent.
      throw new ApiError("Update Eva on this computer to choose an account in Chat.", { code: "chat_route" });
    }
    return request(base + "/chat", {
      method: "POST",
      body: reqBody,
      headers: guard,
      signal,
    });
  }

  if (!response.ok) {
    let errBody = null;
    try {
      errBody = await response.json();
    } catch (_err) {
      errBody = null;
    }
    reportConnection("warn", "Problem connecting");
    throw new ApiError(plainErrorMessage(response.status, errBody), { status: response.status, code: errBody?.code, signIn: signInNeeded(errBody) });
  }

  reportConnection("ok", "Connected");

  const ct = response.headers.get("content-type") || "";
  if (ct.includes("application/json")) {
    return response.json();
  }

  return readAnswer(response, handlers);
}

// The events of one answer. Returns the last one, or null when the connection ended without it.
async function readAnswer(response, handlers) {
  const reader = response.body && response.body.getReader ? response.body.getReader() : null;
  if (!reader) {
    throw new ApiError("Your browser could not read the live response stream.");
  }

  const decoder = new TextDecoder();
  let buffer = "";
  let terminalReply = null;
  const take = (block) => {
    const result = dispatchSseBlock(block, handlers);
    if (result?.type === "error") {
      const msg = typeof result.payload?.error === "string" ? result.payload.error : "Eva could not finish that answer.";
      throw new ApiError(msg, { code: result.payload?.code, signIn: signInNeeded(result.payload) });
    }
    if (result?.type === "reply") terminalReply = result.payload;
  };

  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      let sepIdx = buffer.indexOf("\n\n");
      while (sepIdx !== -1) {
        const block = buffer.slice(0, sepIdx);
        buffer = buffer.slice(sepIdx + 2);
        take(block);
        sepIdx = buffer.indexOf("\n\n");
      }
    }
    if (buffer.trim()) take(buffer);
  } finally {
    try {
      reader.releaseLock();
    } catch (_err) {
      // Ignore release errors.
    }
  }

  return terminalReply;
}

// Join the answer a chat is writing now, for example after a reload. Everything written so far
// comes first. With nothing running the result has no reply; the saved messages then have it.
export async function followChat(dotId, threadId, handlers) {
  const revision = sessionRevision;
  const headers = buildHeaders({ accept: "text/event-stream" });
  const path = "/api/dots/" + encodeURIComponent(dotId) + "/chat/live?thread_id=" + encodeURIComponent(threadId || "");
  const response = await fetch(path, {
    headers, signal: handlers.signal, credentials: "same-origin", cache: "no-store",
  });
  if (response.status === 401) rejectUnauthorized(revision, headers);
  if (!response.ok) throw new ApiError("Could not read the running answer.", { status: response.status });
  return readAnswer(response, handlers);
}

export function stopChat(dotId = "eva", threadId = "") {
  const body = threadId ? { thread_id: threadId } : {};
  return request("/api/dots/" + encodeURIComponent(dotId) + "/stop", {
    method: "POST",
    body,
  });
}

// --- Approvals ---

export function fetchApprovals(status = "all") {
  const params = new URLSearchParams({ status });
  return request("/api/approvals?" + params.toString());
}

export function fetchApproval(id) {
  return request("/api/approvals/" + encodeURIComponent(id));
}

// `overrides`: a waiting Workbench run's changed folder and/or agent ({ repo, profile }), sent only
// when the person changed something on the card; without it the request is what it always was.
// `opts`: `{ allowSession: true }` for the rest of the chat, `{ always: true }` for good (only on approve).
export function decideApproval(id, decision, note = "", overrides = null, opts = null) {
  const body = { decision };
  if (note && note.trim()) body.note = note.trim();
  if (overrides && typeof overrides === "object" && Object.keys(overrides).length) body.overrides = overrides;
  if (opts && opts.allowSession && decision === "approve") {
    if (opts.reads) body.scope = "reads";
    else body.allow_session = true;
  }
  // The person's own choice for this tool of an app, kept from now on.
  if (opts && opts.always && decision === "approve") body.scope = "always";
  return request("/api/approvals/" + encodeURIComponent(id) + "/decide", {
    method: "POST",
    body,
    headers: { "Idempotency-Key": newIdempotencyKey() },
  });
}

// "Allow everything for this session" of one chat or Work session: GET looks, POST turns it on with
// its two boxes after the person read the warning, DELETE turns it off.
export function askingOffRequest(method, target, boxes) {
  const start = method === "POST";
  const path = "/api/asking-off" + (start ? "" : "?" + new URLSearchParams(target));
  return request(path, { method, ...(start ? { body: { ...target, ...boxes, understood: true } } : {}), headers: { "X-Eva-Agent": "active" } });
}

// What "Allow everything for this session" would mean, before a session is there.
export const askingOffOffer = () => request("/api/asking-off/offer", { headers: { "X-Eva-Agent": "active" } });

// Another mode for a chat. It ends "Allow everything", and counts from the next step of a running answer.
export const chooseChatMode = (chat, mode) =>
  request("/api/chat-mode", { method: "POST", body: { ...chat, mode }, headers: { "X-Eva-Agent": "active" } });

export async function fetchSessionAllows(dotId = "eva", threadId = "") {
  const params = new URLSearchParams();
  params.set("thread_id", String(threadId || ""));
  try {
    const data = await request(
      "/api/dots/" + encodeURIComponent(dotId || "eva") + "/session-allows?" + params.toString(),
    );
    return {
      allows: Array.isArray(data && data.allows) ? data.allows : [],
      unsupported: false,
    };
  } catch (err) {
    if (err && (err.status === 404 || err.status === 405)) {
      return { allows: [], unsupported: true };
    }
    throw err;
  }
}

export async function clearSessionAllows(dotId = "eva", threadId = "", allowKey = "") {
  const params = new URLSearchParams();
  params.set("thread_id", String(threadId || ""));
  if (allowKey && String(allowKey).trim()) {
    params.set("allow_key", String(allowKey).trim());
  }
  try {
    const data = await request(
      "/api/dots/" + encodeURIComponent(dotId || "eva") + "/session-allows?" + params.toString(),
      { method: "DELETE" },
    );
    return data || { ok: true, cleared: 0, allows: [] };
  } catch (err) {
    if (err && (err.status === 404 || err.status === 405)) {
      return { ok: true, cleared: 0, allows: [], unsupported: true };
    }
    throw err;
  }
}

// --- Local machine & models ---

function withFresh(path, fresh) {
  return fresh ? path + "?fresh=1" : path;
}

export function fetchLocalHardware({ fresh = false } = {}) {
  return request(withFresh("/api/local/hardware", fresh));
}

export function fetchOpenRouterModels() {
  return request("/api/local/model-router/openrouter/models", { method: "POST", body: {} });
}

export function runOfflineChecks() {
  return request("/api/local/offline-checks", { method: "POST", body: {} });
}

export function fetchLocalDoctor({ fresh = false } = {}) {
  return request(withFresh("/api/local/doctor", fresh));
}

/** `shown` is the repair the person read. Eva changes nothing when it is another one by now. */
export function repairDoctorCheck(id, shown) {
  return request("/api/local/doctor/repair", { method: "POST", body: { id, shown } });
}

export function fetchLocalServers({ fresh = false } = {}) {
  return request(withFresh("/api/local/servers", fresh));
}

export function checkLocalServer(address) {
  return request("/api/local/servers/models", { method: "POST", redirect: "error", body: { address } });
}

export function fetchLocalRecommendation({ fresh = false } = {}) {
  return request(withFresh("/api/local/recommendation", fresh));
}

export function fetchLocalModels({ fresh = false } = {}) {
  return request(withFresh("/api/local/models", fresh));
}

export function fetchLocalMachines({ fresh = false } = {}) {
  return request(withFresh("/api/local/machines", fresh));
}

export function checkLocalMachine(name) {
  return request("/api/local/machines/" + encodeURIComponent(name) + "/check", {
    method: "POST",
    body: {},
  });
}

export function fetchLocalPlugins({ fresh = false, signal } = {}) {
  return request(withFresh("/api/local/plugins", fresh), { signal });
}

export function fetchNativeSources(agent, project, signal) {
  const query = new URLSearchParams({ agent, project_id: project?.id || "" });
  return request("/api/local/plugins/native-sources?" + query, { signal });
}

export function fetchLocalKits({ fresh = false } = {}) {
  return request(withFresh("/api/local/kits", fresh));
}

export function fetchLocalSessions(folder, limit = 20) {
  const params = new URLSearchParams();
  if (folder !== undefined && folder !== null && String(folder).trim() !== "") {
    params.set("folder", String(folder));
  }
  if (limit) params.set("limit", String(limit));
  const qs = params.toString();
  return request(qs ? "/api/local/sessions?" + qs : "/api/local/sessions");
}

export function fetchLocalSessionDetail(id, { folder = "", limit = 50 } = {}) {
  const params = new URLSearchParams();
  if (folder && String(folder).trim()) params.set("folder", String(folder).trim());
  if (limit) params.set("limit", String(limit));
  const qs = params.toString();
  const base = "/api/local/sessions/" + encodeURIComponent(id);
  return request(qs ? base + "?" + qs : base);
}

export function endLocalSession(id, { folder = "" } = {}) {
  const body = folder && String(folder).trim() ? { folder: String(folder).trim() } : {};
  return request("/api/local/sessions/" + encodeURIComponent(id) + "/end", {
    method: "POST",
    body,
  });
}

export function resumeLocalSession(id, { folder = "" } = {}) {
  const body = folder && String(folder).trim() ? { folder: String(folder).trim() } : {};
  return request("/api/local/sessions/" + encodeURIComponent(id) + "/resume", {
    method: "POST",
    body,
  });
}

export function fetchLocalLanes({ fresh = false } = {}) {
  return request(withFresh("/api/local/lanes", fresh));
}

export function carryLocalSession(folder, id, agent) {
  return request("/api/local/sessions/carry", {
    method: "POST",
    body: { folder, id, agent },
  });
}

// --- Local packs ---

export function fetchLocalPacks() {
  return request("/api/local/packs");
}

export function fetchLocalPackPlan(id, { withoutLocalModel = false } = {}) {
  const qs = withoutLocalModel ? "?without_local_model=1" : "";
  return request("/api/local/packs/" + encodeURIComponent(id) + "/plan" + qs);
}

export function startLocalPackSetup(
  id,
  { withoutLocalModel = false, downloadOwnModel = false } = {},
) {
  const body = { without_local_model: Boolean(withoutLocalModel) };
  if (downloadOwnModel) body.download_own_model = true;
  return request("/api/local/packs/" + encodeURIComponent(id) + "/setup", {
    method: "POST",
    body,
  });
}

export function fetchLocalPackJob(jobId) {
  return request("/api/local/packs/jobs/" + encodeURIComponent(jobId));
}

export function stopLocalPackJob(jobId) {
  return request("/api/local/packs/jobs/" + encodeURIComponent(jobId) + "/stop", {
    method: "POST",
    body: {},
  });
}

export function removeLocalPack(id) {
  return request("/api/local/packs/" + encodeURIComponent(id), {
    method: "DELETE",
  });
}

// --- Plugin tools & accounts ---

/** Ask an app for its tools now. Answers { ok, app } or { ok: false, problem }. */
export function checkPlugin(account, { signal } = {}) {
  return request("/api/local/plugins/" + encodeURIComponent(account) + "/check", { method: "POST", body: {}, signal });
}

export function createPluginAccount(body) {
  return request("/api/local/plugins/accounts", {
    method: "POST", redirect: "error",
    body,
  });
}

export function setPluginProject(accountId, projectId, enabled) {
  return request("/api/local/plugins/" + encodeURIComponent(accountId) + "/project", {
    method: "POST", body: { project_id: projectId, enabled }, redirect: "error",
  });
}

export function updatePluginAccount(accountId, body) {
  return request("/api/local/plugins/accounts/" + encodeURIComponent(accountId), {
    method: "PUT", redirect: "error",
    body,
  });
}

export function deletePluginAccount(accountId) {
  return request("/api/local/plugins/accounts/" + encodeURIComponent(accountId), {
    method: "DELETE",
  });
}

export function checkGithubLogin() {
  return request("/api/local/plugins/github-cli/login", { method: "POST", redirect: "error", body: {} });
}

export function checkNotionLogin(workspace) {
  return request("/api/local/plugins/notion-cli/login", {
    method: "POST", redirect: "error", body: workspace ? { workspace_id: workspace } : {},
  });
}

export function installPluginAdapter(accountId, service, repair) {
  return request("/api/local/plugins/" + encodeURIComponent(accountId) + "/install", {
    method: "POST", redirect: "error", body: { service, repair },
  });
}

export function selectPluginBrowser(accountId, service, action, managed) {
  return request("/api/local/plugins/" + encodeURIComponent(accountId) + "/browser", {
    method: "POST", redirect: "error", body: { service, action, expected_managed: managed },
  });
}

export function testPluginAccount(accountId, { signal } = {}) {
  return request("/api/local/plugins/accounts/" + encodeURIComponent(accountId) + "/test", {
    method: "POST",
    signal,
    body: {},
  });
}

// --- Custom MCP servers ---

export function fetchCustomMcpServers() {
  return request("/api/local/mcp-servers");
}

export function createCustomMcpServer(payload) {
  return request("/api/local/mcp-servers", {
    method: "POST",
    body: payload,
  });
}

const reviewedServer = revision => revision ? { "If-Match": revision } : {};

export function editCustomMcpServer(id, revision, payload) {
  return request("/api/local/mcp-servers/" + encodeURIComponent(id), {
    method: "PUT",
    headers: reviewedServer(revision),
    body: payload,
  });
}

export function setCustomMcpCommandApproval(id, approved, revision) {
  return request("/api/local/mcp-servers/" + encodeURIComponent(id) + "/command", {
    method: "PUT",
    headers: reviewedServer(revision),
    body: { approved },
  });
}

export function setCustomMcpServerEnabled(id, enabled, revision) {
  return request("/api/local/mcp-servers/" + encodeURIComponent(id) + "/enabled", {
    method: "PUT",
    headers: reviewedServer(revision),
    body: { enabled: Boolean(enabled) },
  });
}

export function validateCustomMcpServer(id, { commandApproved = false, revision } = {}) {
  return request("/api/local/mcp-servers/" + encodeURIComponent(id) + "/validate", {
    method: "POST",
    headers: reviewedServer(revision),
    body: { command_approved: Boolean(commandApproved) },
  });
}

export function deleteCustomMcpServer(id, revision) {
  return request("/api/local/mcp-servers/" + encodeURIComponent(id), {
    method: "DELETE",
    headers: reviewedServer(revision),
  });
}

// --- Custom routines ---

export function fetchCustomRoutines() {
  return request("/api/routines/custom");
}

export function draftCustomRoutine(text, { suggestOwner = false, freeSearch = false } = {}) {
  const body = { text: String(text || "") };
  if (suggestOwner) Object.assign(body, { suggest_owner:true, free_search:freeSearch });
  return request("/api/routines/custom/draft", {
    method: "POST",
    body,
  });
}

export function checkCustomRoutineCapabilities(payload) {
  return request("/api/routines/custom/capabilities", {
    method: "POST",
    body: payload,
  });
}

// Says that the person chose this on a page of Eva. A page of another website cannot send it.
const HERE = { "X-Eva-Agent": "active" };

export function createCustomRoutine(payload) {
  return request("/api/routines/custom", {
    method: "POST", redirect: "error", headers: HERE,
    body: payload,
  });
}

export function updateCustomRoutine(id, payload) {
  return request("/api/routines/custom/" + encodeURIComponent(id), {
    method: "PUT", redirect: "error", headers: HERE,
    body: payload,
  });
}

export function deleteCustomRoutine(id) {
  return request("/api/routines/custom/" + encodeURIComponent(id), {
    method: "DELETE",
  });
}

export function runCustomRoutine(id) {
  return request("/api/routines/custom/" + encodeURIComponent(id) + "/run", {
    method: "POST",
    body: {},
  });
}

export function stopCustomRoutine(id) {
  return request("/api/routines/custom/" + encodeURIComponent(id) + "/stop", {
    method: "POST",
    body: {},
  });
}

export function fetchCustomRoutineRuns(id, limit = 20) {
  const params = new URLSearchParams({ limit: String(limit) });
  return request("/api/routines/custom/" + encodeURIComponent(id) + "/runs?" + params.toString());
}

// --- Code factories ---

export function fetchLocalLook(folder) {
  const qs = "?folder=" + encodeURIComponent(String(folder || "").trim());
  return request("/api/local/look" + qs);
}

export function fetchLocalFactories(machine = "") {
  const qs = machine && machine !== "local" ? "?machine=" + encodeURIComponent(machine) : "";
  return request("/api/local/factories" + qs);
}

export function importLocalFactory(payload) {
  return request("/api/local/factories/import", {
    method: "POST",
    body: payload,
  });
}

export function fetchLocalFactory(name) {
  return request("/api/local/factories/" + encodeURIComponent(name));
}

export function fetchLocalFactoryGraph(name) {
  return request("/api/local/factories/" + encodeURIComponent(name) + "/graph");
}

export function prepareLocalFactory(payload) {
  return request("/api/local/factories/prepare", {
    method: "POST",
    body: payload,
  });
}

export function confirmLocalFactory(payload) {
  return request("/api/local/factories/confirm", {
    method: "POST",
    body: payload,
  });
}

export function updateLocalFactoryLevel(name, payload) {
  return request("/api/local/factories/" + encodeURIComponent(name) + "/level", {
    method: "PUT",
    body: payload,
  });
}

export function runLocalFactory(name, payload) {
  return request("/api/local/factories/" + encodeURIComponent(name) + "/run", {
    method: "POST",
    body: payload,
  });
}

export function deleteLocalFactory(name) {
  return request("/api/local/factories/" + encodeURIComponent(name), {
    method: "DELETE",
  });
}

// --- Templates gallery ---

export function fetchLocalTemplates(filters = {}) {
  const params = new URLSearchParams();
  if (filters && filters.level) params.set("level", String(filters.level));
  if (filters && filters.kind) params.set("kind", String(filters.kind));
  if (filters && typeof filters.ready === "boolean") {
    params.set("ready", filters.ready ? "true" : "false");
  }
  const qs = params.toString();
  return request("/api/local/templates" + (qs ? "?" + qs : ""));
}

export function fetchLocalTemplate(id) {
  return request("/api/local/templates/" + encodeURIComponent(id));
}

export function renderLocalTemplate(id, values = {}, revision) {
  return request("/api/local/templates/" + encodeURIComponent(id) + "/render", {
    method: "POST",
    redirect: "error",
    body: { values: values && typeof values === "object" ? values : {}, revision },
  });
}

export function saveLocalTemplate(id, fields) {
  const suffix = id ? "/" + encodeURIComponent(id) : "";
  return request("/api/local/templates" + suffix, {
    method: id ? "PUT" : "POST", redirect: "error", body: fields,
  });
}

export function deleteLocalTemplate(id, revision) {
  return request("/api/local/templates/" + encodeURIComponent(id), {
    method: "DELETE", redirect: "error", body: { revision },
  });
}

// --- Makers (Skill Maker & MCP Maker) ---

export function fetchLocalMakers() {
  return request("/api/local/makers");
}

export function createMakerSkill(payload) {
  return request("/api/local/makers/skill", {
    method: "POST",
    body: payload,
  });
}

export function createMakerMcp(payload) {
  return request("/api/local/makers/mcp", {
    method: "POST",
    body: payload,
  });
}

// --- Safety level (how much Eva may do without asking, for the whole computer) ---

export function fetchWorkLevel() {
  return request("/api/local/work-level");
}

// Only the same or a lower level is accepted here; raising happens at the computer.
export function updateWorkLevel(level) {
  return request("/api/local/work-level", {
    method: "PUT",
    body: { level: String(level || "") },
  });
}

// --- Phone (connect the iPhone app with a one-time code to scan) ---

export function startPhonePair() {
  return request("/api/local/phone/pair", { method: "POST", body: {} });
}

// Whether a code is waiting and the last phone that connected; never the code itself.
export function fetchPhonePairStatus() {
  return request("/api/local/phone/pair");
}

export function cancelPhonePair() {
  return request("/api/local/phone/pair", { method: "DELETE" });
}

// --- Connect this browser with a one-time code from `eva connect` ---

const PAIR_CODE = /^[0-9a-f]{32}$/i;
const PAIR_MARK = "#pair=";

// The one-time code in a link from `eva connect` (it ends in `#pair=` and the code) or in a bare
// 32-character code; "" for anything else, such as an access token.
export function pairCodeFromText(text) {
  const raw = String(text || "").trim();
  const at = raw.toLowerCase().lastIndexOf(PAIR_MARK);
  const code = at >= 0 ? raw.slice(at + PAIR_MARK.length) : raw;
  return PAIR_CODE.test(code) ? code.toLowerCase() : "";
}

// A plain name for this browser, like "Firefox on Linux". Eva shows it as the last browser that
// connected and writes it to its audit trail.
export function browserDeviceName(userAgent = "") {
  const ua = String(userAgent || (typeof navigator !== "undefined" && navigator.userAgent) || "");
  let browser = "Browser";
  if (/\bEdg(e|A|iOS)?\//.test(ua)) browser = "Edge";
  else if (/\bOPR\//.test(ua)) browser = "Opera";
  else if (/\b(Firefox|FxiOS)\//.test(ua)) browser = "Firefox";
  else if (/\bChromium\//.test(ua)) browser = "Chromium";
  else if (/(Chrome|CriOS)\//.test(ua)) browser = "Chrome";
  else if (/\bSafari\//.test(ua)) browser = "Safari";
  let system = "";
  if (/\biPhone\b/.test(ua)) system = "iPhone";
  else if (/\biPad\b/.test(ua)) system = "iPad";
  else if (/\bAndroid\b/.test(ua)) system = "Android";
  else if (/\bWindows\b/.test(ua)) system = "Windows";
  else if (/\bCrOS\b/.test(ua)) system = "ChromeOS";
  else if (/\bMac OS X\b|\bMacintosh\b/.test(ua)) system = "macOS";
  else if (/\bLinux\b|\bX11\b/.test(ua)) system = "Linux";
  return (system ? browser + " on " + system : browser).slice(0, 64);
}

// Trades the one-time code for the sign-in token. It is sent without a token, because this
// browser has none yet; the code works once.
export function claimPairCode(code, deviceName = browserDeviceName()) {
  return request("/api/pair/claim", {
    method: "POST",
    body: { code: String(code || ""), device_name: String(deviceName || "").slice(0, 64) },
    skipAuth: true,
  });
}

// --- Maintenance & updates ---

export function fetchUpdateStatus() {
  return request("/api/local/update-status");
}

// --- Multi-question batches ---

export function fetchQuestions(dotId = "", threadId = null) {
  const params = new URLSearchParams();
  if (dotId && String(dotId).trim()) params.set("dot_id", String(dotId).trim());
  if (threadId != null) params.set("thread_id", String(threadId).trim());
  const qs = params.toString();
  return request("/api/questions" + (qs ? "?" + qs : ""));
}

export function answerQuestionBatch(batchId, payload = {}) {
  return request("/api/questions/" + encodeURIComponent(batchId) + "/answer", {
    method: "POST",
    body: {
      cancelled: Boolean(payload && payload.cancelled),
      answers: Array.isArray(payload && payload.answers) ? payload.answers : [],
    },
  });
}

// --- Chat engine & FreeHand settings ---

export function fetchHarnessSettings({ composer = false } = {}) {
  return request("/api/settings/harness", {
    headers: composer ? { "X-Eva-View": "composer" } : null,
  });
}

export function saveHarnessSettings(body) {
  return request("/api/settings/harness", {
    method: "PUT",
    body,
  });
}

export function installFreehandBatteries() {
  return request("/api/local/freehand/install-batteries", {
    method: "POST",
    body: {},
  });
}

// --- Web Terminal ---

export function fetchTerminalPresets() {
  return request("/api/local/terminal/presets");
}

export function fetchTerminalSessions() {
  return request("/api/local/terminal/sessions");
}

export function createTerminalSession(body = {}) {
  return request("/api/local/terminal/sessions", {
    method: "POST",
    body,
  });
}

export function closeTerminalSession(sessionId) {
  return request("/api/local/terminal/sessions/" + encodeURIComponent(sessionId), {
    method: "DELETE",
  });
}

// --- Authenticated safe artifacts (strict CSP img-src 'self' data: compliant) ---

const MAX_ARTIFACT_CACHE = 40;
const artifactDataUrlCache = new Map();
const artifactInflight = new Map();

function blobToDataUrl(blob) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ""));
    reader.onerror = () => reject(new ApiError("Could not read downloaded file data."));
    reader.readAsDataURL(blob);
  });
}

// Files Eva serves to this page: those a tool made, and those a person sent in a chat.
export function isEvaFile(url) {
  return url.startsWith("/api/files/artifact?") ||
    /^\/api\/(dots\/[^/?#]+\/chat|local\/work-sessions\/[^/?#]+)\/files\/[0-9a-f]+(\/preview)?$/.test(url);
}

export function clearArtifactCache() {
  artifactDataUrlCache.clear();
  artifactInflight.clear();
}

export function getCachedArtifactDataUrl(artifactUrl) {
  const key = String(artifactUrl || "").trim();
  const hit = artifactDataUrlCache.get(key);
  return hit ? hit.dataUrl : "";
}

export async function fetchArtifactDataUrl(artifactUrl) {
  const key = String(artifactUrl || "").trim();
  if (!isEvaFile(key)) {
    throw new ApiError("That file link is not allowed.");
  }
  const cached = artifactDataUrlCache.get(key);
  if (cached) {
    // Refresh recency in bounded Map
    artifactDataUrlCache.delete(key);
    artifactDataUrlCache.set(key, cached);
    return cached;
  }
  if (artifactInflight.has(key)) {
    return artifactInflight.get(key);
  }

  const job = (async () => {
    const revision = sessionRevision;
    const headers = buildHeaders({ accept: "*/*", hasBody: false });
    let response;
    try {
      response = await fetch(key, {
        method: "GET",
        headers,
        credentials: "same-origin",
        cache: "no-store",
      });
    } catch (_err) {
      throw new ApiError("Could not reach Eva to load this file.");
    }
    if (response.status === 401) rejectUnauthorized(revision, headers);
    if (!response.ok) {
      throw new ApiError("Could not load this file.", { status: response.status });
    }
    const blob = await response.blob();
    const dataUrl = await blobToDataUrl(blob);
    if (!dataUrl.startsWith("data:")) {
      throw new ApiError("Unexpected file encoding.");
    }
    const entry = {
      dataUrl,
      contentType: response.headers.get("content-type") || blob.type || "application/octet-stream",
    };
    if (artifactDataUrlCache.size >= MAX_ARTIFACT_CACHE) {
      const oldest = artifactDataUrlCache.keys().next().value;
      if (oldest !== undefined) artifactDataUrlCache.delete(oldest);
    }
    artifactDataUrlCache.set(key, entry);
    return entry;
  })();

  artifactInflight.set(key, job);
  try {
    return await job;
  } finally {
    artifactInflight.delete(key);
  }
}

export async function triggerArtifactDownload(artifactUrl, filename = "download") {
  const { dataUrl } = await fetchArtifactDataUrl(artifactUrl);
  const cleanName = String(filename || "download")
    .trim()
    .replace(/[/\\<>:"|?*\0]+/g, "_") || "download";
  const a = document.createElement("a");
  a.href = dataUrl;
  a.download = cleanName;
  a.rel = "noopener noreferrer";
  document.body.append(a);
  try {
    a.click();
  } finally {
    a.remove();
  }
}

// --- Work sessions ---

export function fetchLocalPresets({ signal, accessOnly = false } = {}) {
  const headers = accessOnly ? { "X-Eva-Model-View": "launch-access" } : {};
  return request("/api/local/presets", { signal, headers });
}

export function saveOmpWorkPreset(expected, preset) {
  return request("/api/local/harness-defaults/omp-work", {
    method: "PUT", redirect: "error", body: { expected, preset },
  });
}

const connectionPath = "/api/local/model-connections";

export function fetchModelConnections({ signal, composer = false } = {}) {
  return request(connectionPath, { signal, headers: composer ? { "X-Eva-View": "composer" } : null });
}

// The menu of models. Reading it asks no provider. `account` returns one account with every model,
// `search` looks for extra models within that account or across all accounts.
export function readModelMenu({ account, search } = {}) {
  const query = new URLSearchParams({ ...(account && { account }), ...(search && { search }) }).toString();
  return request("/api/local/model-menu" + (query ? "?" + query : ""));
}

export const changeModelMenu = (body) => request("/api/local/model-menu", { method: "POST", body, redirect: "error" });
export const readImageModels = () => request("/api/local/image-models", { redirect: "error" });
export const changeImageModels = (body) => request("/api/local/image-models", { method: "POST", body, redirect: "error" });

// Asks an installed agent about its own sign-in and models. Sent only on the owner's choice.
export const checkAgentSignIn = (body) => request("/api/local/agent-profiles", { method: "POST", body, redirect: "error" });

// Credentials go only in request bodies to Eva. Never follow a redirect with one.
function connectionPost(suffix, body) {
  return request(connectionPath + suffix, { method: "POST", body, redirect: "error" });
}

export const addModelConnection = (label, apiKey) => connectionPost("", { label, api_key: apiKey });
export const reconnectModelConnection = (id, apiKey) =>
  connectionPost("/" + encodeURIComponent(id) + "/reconnect", { api_key: apiKey });
export const checkModelConnection = (id) => connectionPost("/" + encodeURIComponent(id) + "/check", {});
export const removeModelConnection = (id) =>
  request(connectionPath + "/" + encodeURIComponent(id), { method: "DELETE", redirect: "error" });
export async function authorizeModelConnection(target) {
  const revision = sessionRevision;
  const result = await connectionPost("/authorize", target);
  // A response from a previous sign-in cannot be completed or cancelled
  // under the new account. The daemon expires unclaimed requests.
  return revision === sessionRevision ? result : null;
}
export const completeModelConnection = (requestId, code) =>
  connectionPost("/complete", { request_id: requestId, code });
export const cancelModelConnection = (requestId) => connectionPost("/cancel", { request_id: requestId });

// Only the isolated preview serves this path. Keep it separate from OAuth
// and allow only the public fields reviewed in the example dialog.
export function addOpenRouterExample(label, { model, reasoning_effort, set_default }) {
  return request("/api/preview/openrouter-account", {
    method: "POST", redirect: "error", body: { label, model, reasoning_effort, set_default },
  });
}

export function fetchWorkSessions({ signal, activity = false } = {}) {
  return request("/api/local/work-sessions" + (activity ? "?activity=true" : ""), { signal });
}

export function fetchWorkPlugins(projectId, { signal } = {}) {
  return request("/api/local/work-sessions/omp-plugins?project_id=" + encodeURIComponent(projectId), { signal });
}

export function saveWorkPlugins(project_id, choices, expected) {
  return request("/api/local/work-sessions/omp-plugins", {
    method: "POST", redirect: "error", body: { project_id, choices, expected },
  });
}

export function createWorkSession(payload = {}, nativeReview) {
  return request("/api/local/work-sessions", {
    method: "POST",
    headers: nativeReview === undefined ? HERE : { ...HERE, "X-Eva-Native-Preset": nativeReview },
    body: payload,
  });
}

// Loads a session with its newest events: `tail` events (newest last), or the events after `after`.
export function fetchWorkSession(id, { after = 0, tail = 0, signal } = {}) {
  const qs =
    after > 0
      ? "?after=" + encodeURIComponent(String(after))
      : tail > 0
        ? "?tail=" + encodeURIComponent(String(tail))
        : "";
  return request("/api/local/work-sessions/" + encodeURIComponent(id) + qs, { signal });
}

// Older events for "Show earlier": the `limit` events before `before`, oldest first.
export function fetchWorkSessionHistory(id, { before, limit = 200, signal } = {}) {
  const params = new URLSearchParams();
  params.set("before", String(Math.max(0, Number(before) || 0)));
  params.set("limit", String(limit));
  return request(
    "/api/local/work-sessions/" + encodeURIComponent(id) + "/history?" + params.toString(),
    { signal },
  );
}

/** The turns before this one, in the file of the program that wrote them. */
export function fetchEarlierTurns(id, before, folder = "") {
  const find = new URLSearchParams({ limit: "50", before: String(before), ...(folder && { folder }) });
  return request("/api/local/sessions/" + encodeURIComponent(id) + "?" + find);
}

export function resumeWorkSession(id, model = "") {
  return request("/api/local/work-sessions/" + encodeURIComponent(id) + "/resume", {
    method: "POST",
    body: model ? { omp_primary: { selector: model } } : {},
  });
}

export function fetchWorkSessionModels(id, details = false) {
  return request("/api/local/work-sessions/" + encodeURIComponent(id) + "/model" + (details ? "?details=true" : ""));
}

export function switchWorkSessionModel(id, expected, selector, thinking = null) {
  return request("/api/local/work-sessions/" + encodeURIComponent(id) + "/model", {
    method: "POST", redirect: "error", body: { expected, selector, ...thinking },
  });
}

/** Another model or level for an Eva Native, Codex or Claude Code session, from the next message on. */
export function chooseWorkSessionModel(id, { harness, preset, model_connection, agent_model }) {
  return request("/api/local/work-sessions/" + encodeURIComponent(id) + "/choice", {
    method: "POST", body: { harness, preset, model_connection, agent_model },
  });
}

// OMP's page of the whole conversation, as a file to save.
export const fetchWorkSessionPage = (id) => readBlob("/api/local/work-sessions/" + encodeURIComponent(id) + "/export");

export function sendWorkSessionInput(id, { mode = "send", message, submissionId = "", images = [], files = [], persistent = null } = {}) {
  return request("/api/local/work-sessions/" + encodeURIComponent(id) + "/input", {
    method: "POST",
    body: {
      mode,
      message,
      submission_id: submissionId || newIdempotencyKey(),
      ...(images.length ? { images } : {}),
      ...(files.length ? { files } : {}),
      ...(persistent ? { persistent } : {}),
    },
  });
}

/** Pause a goal, let it go on, switch it off, or change its limits. */
export function changeWorkGoal(id, action, limits = {}) {
  return request("/api/local/work-sessions/" + encodeURIComponent(id) + "/goal", { method: "POST", body: { action, limits } });
}

// By the message's id, or its place in the list for older servers.
export function removeWorkSessionQueueItem(id, index) {
  return request(
    "/api/local/work-sessions/" + encodeURIComponent(id) + "/queue/" + encodeURIComponent(String(index)),
    { method: "DELETE" },
  );
}

export function interruptWorkSession(id) {
  return request("/api/local/work-sessions/" + encodeURIComponent(id) + "/interrupt", {
    method: "POST",
    body: {},
  });
}

export function answerWorkSessionQuestion(id, payload = {}) {
  return request("/api/local/work-sessions/" + encodeURIComponent(id) + "/answer", {
    method: "POST",
    body: payload,
  });
}

export function decideWorkSessionApproval(id, { requestId, decision } = {}) {
  return request("/api/local/work-sessions/" + encodeURIComponent(id) + "/decide", {
    method: "POST",
    body: { request_id: requestId, decision },
  });
}

export function endWorkSession(id) {
  return request("/api/local/work-sessions/" + encodeURIComponent(id) + "/end", {
    method: "POST",
    body: {},
  });
}

function parseWorkSseBlock(block) {
  let eventName = "message";
  let eventId = "";
  const dataLines = [];
  for (const rawLine of block.split("\n")) {
    if (!rawLine || rawLine.startsWith(":")) continue;
    if (rawLine.startsWith("id:")) {
      eventId = rawLine.slice(3).trim();
    } else if (rawLine.startsWith("event:")) {
      eventName = rawLine.slice(6).trim();
    } else if (rawLine.startsWith("data:")) {
      dataLines.push(rawLine.slice(5).trimStart());
    }
  }
  if (!dataLines.length) return null;
  try {
    const data = JSON.parse(dataLines.join("\n"));
    return { eventName, eventId, data };
  } catch (_err) {
    return null;
  }
}

export async function streamWorkSessionEvents(
  id,
  { after = 0, signal, onEvent, onOpen } = {},
) {
  const qs = "?after=" + encodeURIComponent(String(Math.max(0, Number(after) || 0)));
  const url = "/api/local/work-sessions/" + encodeURIComponent(id) + "/events" + qs;
  const revision = sessionRevision;
  const headers = buildHeaders({
    accept: "text/event-stream",
    extra: after > 0 ? { "Last-Event-ID": String(after) } : null,
  });

  let response;
  try {
    response = await fetch(url, {
      method: "GET",
      headers,
      signal,
      credentials: "same-origin",
      cache: "no-store",
    });
  } catch (err) {
    if (err && err.name === "AbortError") throw err;
    reportConnection("down", "Disconnected");
    throw new ApiError("Could not reach Eva. Check that the service is running.");
  }

  if (response.status === 401) rejectUnauthorized(revision, headers);

  if (!response.ok) {
    let errBody = null;
    try {
      errBody = await response.json();
    } catch (_err) {
      errBody = null;
    }
    if (response.status >= 500) {
      reportConnection("warn", "Problem connecting");
    }
    throw new ApiError(plainErrorMessage(response.status, errBody), {
      status: response.status,
      code: errBody && typeof errBody.code === "string" ? errBody.code : "",
    });
  }

  reportConnection("ok", "Connected");
  if (onOpen) onOpen();

  const reader = response.body && response.body.getReader ? response.body.getReader() : null;
  if (!reader) {
    throw new ApiError("Your browser could not read the live session stream.");
  }

  const decoder = new TextDecoder();
  let buffer = "";
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true }).replace(/\r/g, "");
      let sepIdx = buffer.indexOf("\n\n");
      while (sepIdx !== -1) {
        const block = buffer.slice(0, sepIdx);
        buffer = buffer.slice(sepIdx + 2);
        const parsed = parseWorkSseBlock(block);
        if (parsed && onEvent) {
          onEvent(parsed.data, parsed);
        }
        sepIdx = buffer.indexOf("\n\n");
      }
    }
    if (buffer.trim()) {
      const parsed = parseWorkSseBlock(buffer);
      if (parsed && onEvent) {
        onEvent(parsed.data, parsed);
      }
    }
  } finally {
    try {
      reader.releaseLock();
    } catch (_err) {
      // Ignore release errors.
    }
  }
}

// --- Build & FreeHand ---

export function fetchLocalProofs(filters = {}) {
  const params = new URLSearchParams();
  if (filters.run_id) params.set("run_id", String(filters.run_id));
  if (filters.session_id) params.set("session_id", String(filters.session_id));
  if (filters.factory) params.set("factory", String(filters.factory));
  if (filters.limit) params.set("limit", String(filters.limit));
  const qs = params.toString();
  return request("/api/local/proofs" + (qs ? "?" + qs : ""));
}

export function switchFreehandConnection({ connection, model = "" } = {}) {
  const body = { connection: String(connection || "").trim() };
  const cleanModel = String(model || "").trim();
  if (cleanModel) body.model = cleanModel;
  return request("/api/local/freehand/connection", {
    method: "POST",
    body,
  });
}

export function relayFreehandCallback(url) {
  return request("/api/local/freehand/callback-relay", {
    method: "POST",
    body: { url: String(url || "").trim() },
  });
}

// --- Unified Model Router, Coding Agent Defaults, Local Engines & Models ---

export function fetchModelRouter() {
  return request("/api/local/model-router", { headers: { "X-Eva-Model-View": "library" } });
}

export function addModelRouterProvider(body) {
  return request("/api/local/model-router/provider", {
    method: "POST",
    redirect: "error",
    body,
  });
}

// `change` is a new model with its effort, or a new key.
export function updateModelRouterProvider(id, { model, reasoning_effort }) {
  return request("/api/local/model-router/provider/" + encodeURIComponent(id), {
    method: "PATCH",
    redirect: "error",
    body: { model, reasoning_effort },
  });
}

export function replaceModelRouterKey(id, api_key) {
  return request("/api/local/model-router/provider/" + encodeURIComponent(id) + "/key", {
    method: "PUT",
    redirect: "error",
    body: { api_key },
  });
}

// With `models`, the models saved for the account go too.
export function deleteModelRouterProvider(id, { models = false } = {}) {
  return request("/api/local/model-router/provider/" + encodeURIComponent(id) + (models ? "?models=true" : ""), {
    method: "DELETE",
  });
}

export function relayOAuthCallback(url) {
  return request("/api/local/oauth/relay-callback", {
    method: "POST",
    body: { url: String(url || "").trim() },
  });
}

export function fetchHarnessDefaults() {
  return request("/api/local/harness-defaults");
}

export function saveHarnessDefault(body) {
  return request("/api/local/harness-defaults", {
    method: "PUT",
    body,
  });
}

export function installHarnessBatteries(body = {}) {
  return request("/api/local/harnesses/install-batteries", {
    method: "POST",
    body,
  });
}

export function fetchLocalEngineStatus() {
  return request("/api/local/engine");
}

export function installLocalEngine(body = {}) {
  return request("/api/local/engine/install", {
    method: "POST",
    body,
  });
}

export function fetchLocalEngineJob(jobId) {
  return request("/api/local/engine/jobs/" + encodeURIComponent(jobId));
}

export function startLocalServer(body) {
  return request("/api/local/engine/start", {
    method: "POST",
    body,
  });
}

export function stopLocalServer(expected) {
  return request("/api/local/engine/stop", {
    method: "POST",
    body: { expected },
  });
}

export function fetchLocalModelDownloads() {
  return request("/api/local/models/downloads");
}

export function downloadLocalModel(id) {
  return request("/api/local/models/" + encodeURIComponent(id) + "/download", {
    method: "POST",
    body: {},
  });
}

export function cancelLocalModelDownload(id) {
  return request("/api/local/models/" + encodeURIComponent(id) + "/cancel", {
    method: "POST",
    body: {},
  });
}

export function deleteLocalModel(id) {
  return request("/api/local/models/" + encodeURIComponent(id), {
    method: "DELETE",
  });
}

// --- Factory Planning & Opt-in Scoped Memory ---

export function planLocalFactory(body) {
  return request("/api/local/factories/plan", {
    method: "POST",
    body,
  });
}

export function fetchMemoryConfig() {
  return request("/api/local/memory/config");
}

export function saveMemoryConfig(body) {
  return request("/api/local/memory/config", {
    method: "PUT",
    body,
  });
}

export function fetchMemoryScopes() {
  return request("/api/local/memory/scopes");
}

export function bindMemoryScope(body) {
  return request("/api/local/memory/scopes/bind", {
    method: "POST",
    body,
  });
}

export function pairedProjectMemory(machine, folder, change, signal) {
  return request("/api/local/memory/paired-project", {
    method: "POST", redirect: "error", signal, body: { machine, folder, ...change },
  });
}

export function memoryConsolidation(scope, enabled) {
  const path = "/api/local/memory/scopes/" + encodeURIComponent(scope) + "/consolidation";
  return request(path, enabled === undefined ? {} : { method: "PUT", body: { enabled } });
}

export function fetchMemoryEntries({ scope = "", folder = "", q = "", limit = 30, offset = 0 } = {}) {
  const params = new URLSearchParams();
  if (scope) params.set("scope", String(scope));
  if (folder) params.set("folder", String(folder));
  if (q) params.set("q", String(q));
  if (limit) params.set("limit", String(limit));
  if (offset > 0) params.set("offset", String(offset));
  const qs = params.toString();
  return request("/api/local/memory/entries" + (qs ? "?" + qs : ""));
}

export function recordMemoryEntry(body) {
  return request("/api/local/memory/entries", {
    method: "POST",
    body,
  });
}

export function rateMemoryEntry(id, helpful) {
  return request("/api/local/memory/entries/" + encodeURIComponent(id) + "/rate", {
    method: "POST",
    body: { helpful: Boolean(helpful) },
  });
}

export function editMemoryEntry(id, body) {
  return request("/api/local/memory/entries/" + encodeURIComponent(id), { method: "PUT", body });
}

// { state: "active" } or { state: "replaced", by: id of the newer note }
export function setMemoryEntryState(id, body) {
  return request("/api/local/memory/entries/" + encodeURIComponent(id) + "/state", { method: "POST", body });
}

export function fetchCoreNotes() {
  return request("/api/local/memory/core");
}

export function saveCoreNote(key, body) {
  return request("/api/local/memory/core/" + encodeURIComponent(key), { method: "PUT", body });
}

export function deleteCoreNote(key) {
  return request("/api/local/memory/core/" + encodeURIComponent(key), { method: "DELETE" });
}

export function undoCoreNote(id) {
  return request("/api/local/memory/core/undo", { method: "POST", body: { id } });
}

export function deleteMemoryEntry(id) {
  return request("/api/local/memory/entries/" + encodeURIComponent(id), {
    method: "DELETE",
  });
}

// --- Pasted Secrets Obfuscation & Session Vault ---

export function fetchSecretsConfig() {
  return request("/api/local/secrets/config");
}

export function saveSecretsConfig(body) {
  return request("/api/local/secrets/config", {
    method: "PUT",
    body,
  });
}

export function obfuscatePastedSecrets(body) {
  return request("/api/local/secrets/obfuscate", {
    method: "POST",
    redirect: "error",
    body,
  });
}

export function clearSecretsVault() {
  return request("/api/local/secrets/vault", {
    method: "DELETE",
  });
}
