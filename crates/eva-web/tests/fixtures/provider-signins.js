// Real embedded views. All provider replies are local fixtures, never a login.
(async () => {
  const original = window.fetch;
  const $ = selector => document.querySelector(selector);
  const modal = () => $("#agent-profile-dialog[open]");
  const card = () => $("#agent-profiles");
  const wait = async (probe, label) => {
    const end = performance.now() + 5600;
    while (!probe()) {
      if (performance.now() > end) throw new Error(label);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const check = (v, label) => { if (!v) throw new Error(label); };
  const { preferRemoteSignIn } = await import("/ui/agent-profiles.js");
  check(["localhost", "127.0.0.1", "[::1]"].every(host => !preferRemoteSignIn(host)) &&
    ["eva.example", "localhost.example", "192.0.2.10"].every(host => preferRemoteSignIn(host)),
    "remote sign-in preference");
  const type = (input, value) => {
    input.value = value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const click = label => {
    const btn = Array.from(modal().querySelectorAll("button")).find(b => b.textContent === label);
    check(btn && !btn.disabled, "unavailable action " + label);
    btn.click();
  };
  const fit = () => {
    for (const n of [modal(), modal().querySelector(".dialog-body")]) {
      check(n.scrollWidth <= n.clientWidth + 1, "sign-in overflow");
    }
  };
  const open = async id => {
    $("#models-add-provider-btn").click();
    $('[data-provider="' + id + '"]').click();
    await wait(() => $("#agent-profile-label"), "missing direct sign-in");
    check(!$("#models-add-wizard") && !modal().querySelector("select"), "asked to choose the agent again");
    fit();
  };
  const ready = async label => wait(() => !modal() && !card().inert &&
    [card(), $("#models-needs-sign-in")].some(group => group.textContent.includes(label)), "missing " + label);
  const rows = [], posts = [], errors = [];
  const options = {
    codex: { installed: false, setup: "https://developers.openai.com/codex/cli/" },
    omp: { installed: true, host_browser: true },
    claude: { installed: true, host_browser: true },
    freehand: { installed: true, host_browser: true },
  };
  const claudeLink = "https://claude.com/cai/oauth/authorize?code=true&client_id=sample-client&response_type=code" +
    "&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback" +
    "&scope=user%3Aprofile+user%3Ainference&code_challenge=sample-challenge&code_challenge_method=S256&state=sample-state";
  let release, hold, login, manualLink = claudeLink, answered = false;
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href);
    if (target.origin !== location.origin) throw new Error("remote request");
    if (target.pathname === "/api/local/model-connections") {
      return Response.json({ agent_sign_in: options, vendor_profiles: rows, model_connections: [], connection_support: {} });
    }
    if ((opts.method || "GET") === "GET") return original(url, opts);
    if (target.pathname !== "/api/local/agent-profiles" || opts.method !== "POST") {
      errors.push("unexpected write");
      return Response.json({}, { status: 405 });
    }
    const body = JSON.parse(opts.body);
    // Picking an agent in Chat asks for its sign-in state. It adds nothing and signs nothing in.
    if (body.action === "host") return Response.json({ sign_in: "signed_out", checked_at: 1, models: [] });
    posts.push(body);
    if (body.action === "add" && !body.existing) {
      const { agent, label } = body;
      const id = "vp_" + String(rows.length + 1).padStart(32, "0");
      const profile = { id, agent, label, existing: false, ready: false, in_use: false,
        installed: true, state: "saved", can_open_browser: options[agent].host_browser };
      if (agent === "claude") profile.can_sign_in = options.claude.manual_login;
      if (agent === "omp") profile.profile = "eva-" + id.slice(3);
      rows.push(profile);
      if (hold) await hold;
      return Response.json({ profile });
    }
    if (body.action === "sign_in" && body.method === "host_browser" && body.id === rows.at(-1)?.id) {
      login = rows.at(-1);
      return Response.json({ request_id: "c".repeat(32), method: "host_browser", expires_in: 60 });
    }
    if (body.action === "sign_in" && body.method === "claude_code" && body.id === rows.at(-1)?.id) {
      login = rows.at(-1);
      answered = false;
      return Response.json({ request_id: "d".repeat(32), method: "claude_code", url: manualLink, expires_in: 60 });
    }
    if (body.request_id === "d".repeat(32) && login) {
      if (body.action === "submit_claude_code") {
        check(opts.redirect === "error" && opts.cache === "no-store" && !answered &&
          body.code === "sample-answer#sample-state", "unexpected Claude code submission");
        answered = true;
        return Response.json({ state: "pending" });
      }
      if (body.action === "cancel") return Response.json({ state: "cancelled" });
      if (body.action === "poll") {
        if (!answered) return Response.json({ state: "pending" });
        Object.assign(login, { state: "ready", ready: true, can_sign_in: false });
        return Response.json({ state: "complete", profile: login });
      }
    }
    if (body.action === "poll" && body.request_id === "c".repeat(32) && login) {
      Object.assign(login, { state: "ready", ready: true, can_open_browser: false });
      return Response.json({ state: "complete", profile: login });
    }
    errors.push(body.action);
    return Response.json({}, { status: 409 });
  };
  try {
    location.hash = "#/models";
    await wait(() => card() && !card().hidden && $("#models-add-provider-btn"), "open Models");
    await open("codex");
    check(!modal().querySelector("[data-method=browser]") && modal().querySelector("a")?.href === options.codex.setup,
      "offered a missing CLI or wrong guide");
    click("Back");
    check($("#models-add-wizard") && !posts.length, "back saved a profile");
    const cards = ["codex", "omp", "pi"].map(id => $('#models-add-wizard .provider-group:first-child [data-provider="' + id + '"]'));
    check(cards.every(c => c?.innerText.includes("ChatGPT")) &&
      cards[0].innerText.includes("Chat and Work") && cards[1].innerText.includes("Chat and Work") &&
      cards[2].innerText.includes("Chat only") && cards[2].innerText.includes("no tools"),
      "picker hid the difference between ChatGPT agents");
    $("#models-add-wizard .dialog-head button").click();
    options.codex.setup += "?other=1";
    card().querySelector('[aria-label="Refresh agent sign-ins"]').click();
    await wait(() => !card().inert, "recheck install guide");
    await open("codex");
    check(!modal().querySelector("a"), "opened an altered setup link");
    type($("#agent-profile-label"), "Studio");
    options.codex.installed = true;
    click("Recheck");
    await wait(() => modal().querySelector("[data-method=device]"), "installation recheck");
    check(modal().querySelector(".btn.primary")?.dataset.method === "browser", "lost local browser choice");
    check($("#agent-profile-label").value === "Studio" && !posts.length, "recheck lost the draft or signed in");
    click("Existing sign-in");
    check(modal().innerText.includes("ChatGPT in a browser") && modal().querySelector("[data-method=check]"),
      "existing Codex sign-in confused with a ChatGPT plan");
    click("New profile");
    check($("#agent-profile-label").value === "Studio" && !posts.length, "switching methods changed the draft");
    click("Cancel");
    await open("omp");
    const field = $("#agent-profile-label");
    type(field, ["sk", "or", "v1", "1234abcd".repeat(8)].join("-"));
    click("Sign in with ChatGPT");
    check(!field.value && !posts.length && !field.validity.valid, "sensitive label triggered sign-in");
    type(field, "Late");
    hold = new Promise(resolve => { release = resolve; });
    click("Sign in with ChatGPT");
    await wait(() => posts.length === 1, "save pending");
    click("Close");
    release();
    hold = null;
    await ready("Late");
    check(posts.length === 1, "late save started a sign-in");
    for (const [agent, label] of [["omp", "OMP"], ["omp", "OMP 2"], ["claude", "Claude Code"], ["freehand", "FreeHand"]]) {
      await open(agent);
      check($("#agent-profile-label").placeholder === label, "wrong account name suggestion");
      check(modal().querySelector(".btn.primary")?.dataset.method === "host_browser", "lost local host browser choice");
      const from = posts.length;
      click(agent === "claude" ? "Sign in with Claude" : "Sign in with ChatGPT");
      await wait(() => modal()?.innerText.includes("browser on the computer"), "missing host instructions");
      check(!modal().querySelector("a, .device-code, code"), "unexpected link or code");
      fit();
      await ready(label + " is signed in");
      check(posts.slice(from).map(p => p.action).join() === "add,sign_in,poll" && posts[from].label === label &&
        posts[from].existing === false && posts[from + 1].method === "host_browser", "wrong profile or method");
    }
    options.omp.host_browser = false;
    options.claude.host_browser = false;
    options.claude.manual_login = true;
    card().querySelector('[aria-label="Refresh agent sign-ins"]').click();
    await wait(() => !card().inert, "recheck headless host");
    await open("omp");
    check(!modal().querySelector("[data-method=host_browser]") && modal().querySelector("[data-method=terminal]"),
      "invalid desktop method on a terminal host");
    click("Cancel");
    await open("claude");
    check(modal().querySelector(".btn.primary")?.dataset.method === "claude_code" &&
      !modal().querySelector("[data-method=host_browser]"), "no remote Claude sign-in");
    click("Sign in with Claude");
    await wait(() => $("#agent-claude-code"), "Claude code field missing");
    fit();
    const link = modal().querySelector("a"), input = $("#agent-claude-code");
    check(link.href === claudeLink && link.target === "_blank" && link.rel.includes("noreferrer") &&
      link.innerText.includes("Continue to Claude") && input.type === "password", "unsafe Claude sign-in prompt");
    for (const bad of ["https://example.com", "sample-answer#wrong-state", "sk-example-key", "x".repeat(513)]) {
      type(input, bad);
      click("Submit code");
      check(!input.value && !posts.some(p => p.action === "submit_claude_code"), "posted invalid code");
    }
    type(input, "sample-answer#sample-state");
    click("Submit code");
    check(!input.value && input.disabled, "code left in field");
    await ready("Claude Code 2 is signed in");
    check(answered && !document.body.innerText.includes("sample-answer"), "Claude sign-in not confirmed privately");
    manualLink = claudeLink.replace("platform.claude.com", "example.com");
    await open("claude");
    click("Sign in with Claude");
    await ready("invalid sign-in link");
    check(posts.at(-1).action === "cancel" && !$("#agent-claude-code"), "offered an untrusted login page");
    const count = posts.length;
    location.hash = "#/";
    await wait(() => $("#chat-model-picker:enabled") && $("#chat-input"), "Chat");
    await boxKit.use("codex");
    const draft = "Keep this message here.";
    type($("#chat-input"), draft);
    // The menu of models leads to the page where accounts are added, and that page back to the draft.
    $("#chat-model-picker").click();
    $("#chat-model-picker-card .box-level-model")?.click();
    await wait(() => $("#chat-model-picker-menu a.model-menu-item"), "the menu offers no account to add");
    $("#chat-model-picker-menu a.model-menu-item").click();
    await wait(() => location.hash === "#/models" && $("#models-add-provider-btn") && $("#models-back"), "Chat to Models");
    await open("codex");
    check($("#agent-profile-title").textContent === "ChatGPT with Codex", "wrong agent");
    click("Cancel");
    $("#models-back").click();
    await wait(() => $("#chat-input")?.value === draft && !modal(), "lost Chat draft");
    check(posts.length === count && !errors.length, "added a profile or sent a message without consent");
    return "ok";
  } finally { release?.(); window.fetch = original; }
})()
