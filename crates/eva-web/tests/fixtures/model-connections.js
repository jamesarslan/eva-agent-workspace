// Loaded only by the loopback browser tests. No provider request ever leaves the page.
const query = (selector) => document.querySelector(selector);
const ready = (selector) => waitForState(() => query(selector), selector);
const choose = (selector, value) => {
  const field = query(selector);
  field.value = value;
  field.dispatchEvent(new Event("change", { bubbles: true }));
};
const expect = (ok, issue) => { if (!ok) issues.push(issue); };
const accountPath = "/api/local/model-connections";
const workPath = "/api/local/work-sessions";
const cliId = "lane:studio";
const account = { id: cliId, label: "Studio", managed: false, ready: true, model: "openrouter/free",
  provider: "OpenRouter", billing: "OpenRouter Free · API", detail: "" };
const report = {
  model_connections: [account],
  connection_support: {
    omp: { supported: true, detail: "" },
    freehand: { supported: false, detail: "FreeHand requires macOS or Linux." },
  },
};
const changeAccount = (label) => {
  report.model_connections[1] = { ...account, id: "named:blue", managed: true, label };
};
const json = (data, status = 200) =>
  new Response(JSON.stringify(data), { status, headers: { "Content-Type": "application/json" } });
const browserFetch = window.fetch.bind(window);
const creates = [];
const accountActions = [];
let chatSends = 0;
let saved = "";
let level = "balanced";
let unavailable = false;
let old = false;
let invalidSignIn = false;
let expires = 600;
let lateSignIn = null;
const signInUrl = "https://openrouter.ai/auth?code_challenge=" + "a".repeat(43) + "&code_challenge_method=S256&key_label=Eva";
window.fetch = async (input, options = {}) => {
  const url = new URL(input, location.href);
  if (url.origin !== location.origin) throw new Error("Unexpected external request");
  const path = url.pathname;
  const method = options.method || "GET";
  if (method === "POST" && (path.endsWith("/threads") || path.endsWith("/chat/stream"))) chatSends++;
  if (path.startsWith(accountPath)) {
    if (method === "GET") return old ? json({}, 404) : unavailable ? json({}, 503) : json(report);
    const suffix = path.slice(accountPath.length);
    const body = JSON.parse(options.body || "{}");
    expect(!url.search && options.redirect === "error", "account write must stay on Eva with an empty query");
    accountActions.push(suffix);
    if (suffix === "/authorize") {
      expect(body.id === "named:blue" || body.label === "Travel", "authorize target");
      if (lateSignIn) await lateSignIn;
      return json({ request_id: "one-request", url: signInUrl + (invalidSignIn ? "&extra=1" : ""), expires_in: expires });
    }
    if (suffix === "/cancel" || suffix === "/complete") {
      expect(body.request_id === "one-request", "sign-in request mismatch");
      if (suffix === "/complete") {
        if (body.code !== "sample-code") return json({ error: body.code }, 400);
        changeAccount("Travel");
      }
    } else if (method === "DELETE") {
      expect(suffix === "/named%3Ablue", "wrong removal target");
      report.model_connections.pop();
    } else if (suffix === "" || suffix === "/named%3Ablue/reconnect") {
      if (body.api_key !== "sample-key") return json({ error: body.api_key }, 422);
      if (suffix === "") changeAccount(body.label);
      else expect(!("label" in body), "reconnect must keep the original label");
    } else {
      expect(suffix === "/lane%3Astudio/check", "unexpected connection action");
    }
    return json({ ok: true, detail: "Available" });
  }
  if (path === workPath && method === "POST") {
    const payload = JSON.parse(options.body);
    creates.push(payload);
    if (!payload.session_only) saved = payload.model_connection;
  }
  const response = await browserFetch(input, options);
  if (path === "/api/local/work-level" && method === "GET") {
    return json({ ...await response.json(), level });
  }
  if (path === "/api/local/presets" && !old) {
    const presets = await response.json();
    presets.presets = presets.presets.filter((p) => p.harness !== "omp" || p.name !== "default");
    return json({ ...presets, ...report });
  }
  if (path === workPath && method === "GET" && !url.search) {
    const hub = await response.json();
    hub.work_level.level = level;
    const project = hub.projects.find((p) => p.id === "p_notes");
    project.last_profile = { ...project.last_profile, preset: "fast", trust_mode: "ask", advisor: true, worktree: true };
    if (saved) project.last_profile = { ...project.last_profile, preset: "default", advisor: false, model_connection: saved };
    return json(hub);
  }
  if (method === "GET" && path.startsWith(workPath + "/") && !path.endsWith("/events")) {
    const detail = await response.json();
    if (detail.session && saved) detail.session.model_connection = saved;
    return json(detail);
  }
  return response;
};
await ready("#main-content h1");
