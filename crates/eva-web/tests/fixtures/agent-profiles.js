// Synthetic loopback preview. Never open a provider link or use the system clipboard.
(async () => {
  const original = window.fetch;
  const $ = selector => document.querySelector(selector);
  const card = () => $("#agent-profiles");
  const modal = () => $("#agent-profile-dialog[open]");
  // Accounts that need a sign-in have their own group above the working ones.
  const waiting = () => $("#models-needs-sign-in");
  const row = name => [...document.querySelectorAll("#models-needs-sign-in .row, #agent-profiles .row")]
    .find(node => node.querySelector(".row-title").textContent === name);
  const btn = (root, text) => [...root.querySelectorAll("button")].find(b => b.textContent === text);
  const click = text => btn(modal(), text).click();
  const check = (ok, message) => { if (!ok) throw new Error(message); };
  const wait = async (probe, message) => {
    const end = performance.now() + 8000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(message);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const settled = () => card() && !card().inert && !modal();
  const add = async engine => {
    $("#models-add-provider-btn").click();
    $('#models-add-wizard [data-provider="' + engine + '"]').click();
    await wait(modal, "the provider did not open its sign-in form");
  };
  const noOverflow = () => {
    for (const n of [document.documentElement, card(), modal()?.querySelector(".dialog-body")]) {
      if (n) check(n.scrollWidth <= n.clientWidth + 1, "horizontal overflow");
    }
  };
  const json = (body, status = 200) => Response.json(body, { status });
  const result = (agent, label, n, existing = false, state = "saved") => ({
    id: "vp_" + String(n).padStart(32, "0"), agent, label, existing, state,
    ready: state === "ready", installed: true, in_use: false,
    billing: agent === "omp" ? "OMP profile" : agent === "claude" ? "Claude account" : "ChatGPT account",
  });
  const codex = result("codex", "Studio", 1);
  const rows = [codex, result("claude", "Notes", 2),
    { ...result("freehand", "Active", 3, true, "ready"), in_use: true },
    { ...result("claude", "Older", 4, false, "claude_update"),
      detail: "Use Claude Code 2.1.268 or newer and check again." },
    { ...result("codex", "Updating", 5, false, "busy"), in_use: true }];
  const sent = [], cancelled = [];
  let signing = null, nextId = rows.length + 1;
  let old = true, copied = "", polls = 0, attempt = 0, release, gate, invalid, expires, failed, unexpected = false;
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: {
    writeText: async value => { copied = value; },
  } });
  const code = "TEST-1234";
  const requestId = () => String(attempt).padStart(32, "a");
  const noChallenge = () => {
    const visible = [document.body.innerText, location.href, JSON.stringify(localStorage), JSON.stringify(sessionStorage)].join(" ");
    check(!visible.includes(code) && !visible.includes(requestId()) && !visible.includes("sample-error") &&
      !document.querySelector("#agent-profile-dialog a"), "sign-in details survived the dialog");
  };
  window.fetch = async (input, init = {}) => {
    const u = new URL(input.url || input, location.href);
    if (u.origin !== location.origin) throw new Error("external request");
    if (u.pathname === "/api/local/model-connections" && init.method === "GET") {
      return json({ model_connections: [], connection_support: {}, ...(old ? {} : { vendor_profiles: rows,
        default_harnesses: { omp: { connection_id: "shared:studio" } } }) });
    }
    if (u.pathname !== "/api/local/agent-profiles") {
      if ((init.method || "GET") !== "GET") {
        unexpected = true;
        throw new Error("unexpected write");
      }
      return original.call(window, input, init);
    }
    if (u.search || init.method !== "POST" || init.redirect !== "error") unexpected = true;
    const body = JSON.parse(init.body);
    if (body.action === "add" && (body.label === "Taken" || body.profile === "linked")) {
      const code = body.label === "Taken" ? "agent_profile_name_taken" : "agent_profile_already_linked";
      return json({ code, error: "sample-error" }, 409);
    }
    sent.push(body);
    const target = rows.find(p => p.id === body.id);
    switch (body.action) {
      case "models": return json({models: ["sample-model"]});
      case "set_model":
        target.model = body.model;
        if (target.agent === "pi") target.chat_allowed = body.model === "sample-model";
        return json({profile: target});
      case "prefer": codex.preferred = body.enabled; return json({profile: codex});
      case "add": {
        const profile = result(body.agent, body.label, nextId++, body.existing);
        if (body.agent === "omp") profile.profile = body.profile || (body.existing ? "default" : "eva-" + profile.id.slice(3));
        if (body.agent === "pi") {
          if (body.existing || "profile" in body) unexpected = true;
          Object.assign(profile, {provider: "openai-codex", can_sign_in: true, model: "", chat_allowed: false});
        }
        rows.push(profile);
        return json({ profile });
      }
      case "check":
        target.state = target.existing ? "changed" : "ready";
        target.ready = !target.existing;
        if (target.agent === "omp" && target.ready) target.billing = "ChatGPT via OMP";
        return json({ profile: target });
      case "remove":
        rows.splice(rows.indexOf(target), 1);
        return json({ removed: true });
      case "sign_in":
        if (target !== codex && (target?.agent !== "pi" || body.method !== "device")) unexpected = true;
        signing = target;
        attempt++;
        if (gate) await gate;
        return json({ method: body.method, request_id: requestId(), expires_in: expires || 600,
          url: invalid ? "https://example.com/invalid" : "https://auth.openai.com/codex/device",
          ...(body.method === "device" ? { user_code: code } : {}) });
      case "poll":
        if (body.request_id !== requestId()) unexpected = true;
        if (failed) return json({ code: "agent_profile", error: "sample-error" }, 504);
        if (++polls === 1) return json({ state: "pending" });
        Object.assign(signing, { ready: true, state: "ready", can_sign_in: false });
        return json({ state: "complete", profile: signing });
      case "cancel":
        cancelled.push(body.request_id);
        return json({ state: "cancelled" });
      default:
        unexpected = true;
        return json({ error: "sample-error" }, 400);
    }
  };
  const start = method => {
    btn(row("Studio"), "Sign in").click();
    click(method);
  };
  try {
    location.hash = "#/models";
    await wait(settled, "older daemon");
    check(card().hidden, "older host showed unsupported sign-ins");
    old = false;
    location.hash = "#/settings";
    await wait(() => !card(), "left Models");
    location.hash = "#/models";
    await wait(() => settled() && row("Studio"), "accounts loaded");
    check(!btn(row("Active"), "Sign in") && btn(row("Active"), "Check").disabled &&
      btn(row("Active"), "Remove").disabled, "allowed an in-use account to change");
    check(row("Active").innerText.includes("In use") && row("Updating").innerText.includes("Busy") &&
      !btn(row("Updating"), "Sign in") && btn(row("Updating"), "Check").disabled &&
      btn(row("Updating"), "Remove").disabled, "account changes looked like an active session");
    check(waiting().contains(row("Studio")) && waiting().contains(row("Notes")) && btn(row("Studio"), "Recheck") &&
      !waiting().contains(row("Active")) && !waiting().contains(row("Older")), "wrong accounts in Needs sign-in");
    check(!btn(row("Older"), "Sign in") && !btn(row("Older"), "Check").disabled &&
      row("Older").innerText.includes("Check version") && row("Older").innerText.includes("2.1.268"),
      "older Claude Code sent the user back to sign-in");
    const accounts = $(".models-accounts");
    check(accounts.innerText.includes("OpenRouter") && accounts.innerText.includes("limits"), "missing plan guidance");
    noOverflow();
    for (const engine of ["claude", "omp", "codex", "freehand"]) {
      await wait(() => $("#models-add-provider-btn"), "provider wizard missing");
      $("#models-add-provider-btn").click();
      const wizard = $("#models-add-wizard");
      wizard.querySelector('[data-provider="' + engine + '"]').click();
      await wait(modal, "selecting a provider should open its real sign-in form");
      check(!$("#wizard-open-profile") && !$("#wizard-oauth-relay-url") &&
        btn(modal(), "New profile").getAttribute("aria-pressed") === "true", "redundant sign-in screen");
      check(engine === "codex" ? btn(modal(), "Browser") && btn(modal(), "Device code")
        : btn(modal(), "Terminal command"), "wrong sign-in options");
      const expected = { claude: "Claude Code", codex: "ChatGPT with Codex", omp: "OMP", freehand: "FreeHand" };
      check(!$("#models-add-wizard") && !modal().querySelector("select") &&
        $("#agent-profile-title").textContent.startsWith(expected[engine]), "wrong agent after provider selection");
      noOverflow();
      click("Cancel");
      check(!modal() && sent.length === 0, "picker started a sign-in without consent");
    }
    await add("codex");
    $("#agent-profile-label").value = "Unsaved";
    click("Cancel");
    check(!modal() && sent.length === 0, "cancel saved a draft");
    await add("codex");
    check(!$("#agent-profile-label").value, "reopened a private draft");
    click("Cancel");
    await add("freehand");
    check(btn(modal(), "New profile").getAttribute("aria-pressed") === "true" &&
      !btn(modal(), "Terminal command").disabled && modal().innerText.includes("Confirm the right account"),
      "adding a second account led to a disabled link");
    click("Existing sign-in");
    check(btn(modal(), "Link and check").disabled && modal().innerText.includes("already linked"), "duplicate native account");
    click("Cancel");
    await add("omp");
    click("Existing sign-in");
    check(modal().innerText.includes("Vertex") && modal().innerText.includes("Agent default"),
      "existing OMP setup did not distinguish Vertex");
    $("#agent-profile-label").value = "Personal";
    $("#agent-omp-profile").value = "../invalid";
    click("Link and check");
    check(!sent.length && modal().querySelector("[role=alert]").textContent, "accepted a path");
    $("#agent-omp-profile").value = "linked";
    click("Link and check");
    await wait(() => modal().innerText.includes("already linked"), "missing sign-in conflict");
    check(document.activeElement === $("#agent-omp-profile") && $("#agent-profile-label").value === "Personal",
      "wrong account conflict focus");
    $("#agent-omp-profile").value = "daily";
    $("#agent-profile-label").value = "Taken";
    click("Link and check");
    await wait(() => modal().innerText.includes("display name is taken"), "missing duplicate message");
    check(document.activeElement === $("#agent-profile-label") && $("#agent-omp-profile").value === "daily",
      "wrong name conflict focus");
    noChallenge();
    $("#agent-profile-label").value = "Personal";
    noOverflow();
    click("Link and check");
    await wait(() => settled() && row("Personal"), "saved existing OMP");
    check(sent[0].existing && sent[0].profile === "daily" && row("Personal").innerText.includes("daily") &&
      waiting().contains(row("Personal")), "changed existing sign-in");
    const before = sent.length;
    btn(row("Personal"), "Sign in").click();
    check(modal().querySelector(".cmd-row").innerText.includes("omp login") && !modal().querySelector("a, input"),
      "an existing sign-in did not show the agent's own command");
    click("Close");
    check(sent.length === before, "showing the agent's command changed the account");
    check(sent[1].action === "check" && sent[1].id === rows.at(-1).id, "existing account was not checked directly");
    await wait(() => settled() && row("Personal").textContent.includes("Account changed"), "changed identity");
    await add("omp");
    $("#agent-omp-profile").value = "daily";
    click("New profile");
    $("#agent-profile-label").value = "Separate";
    click("Terminal command");
    await wait(() => modal()?.querySelector(".cmd-row"), "new OMP command");
    check($("#wizard-oauth-relay-url")?.type === "password" && !$(".wizard-relay").open, "wrong OMP callback handling");
    click("Close");
    await wait(() => settled() && row("Separate"), "saved new OMP");
    check(sent.length === 3 && !sent[2].existing && !("profile" in sent[2]), "leaked existing OMP profile");
    btn(row("Notes"), "Sign in").click();
    noOverflow();
    click("Copy");
    check(copied === "eva accounts login " + rows[1].id && !modal().querySelector("a"), "wrong agent login command");
    click("Check");
    await wait(() => settled() && card().contains(row("Notes")), "CLI sign-in check");
    btn(row("Notes"), "Remove").click();
    click("Cancel");
    check(row("Notes") && !sent.some(b => b.action === "remove"), "removed without confirmation");
    btn(row("Notes"), "Remove").click();
    click("Remove profile");
    await wait(() => settled() && !row("Notes"), "remove");
    start("Browser");
    await wait(() => modal()?.querySelector("a"), "browser challenge");
    const link = modal().querySelector("a");
    check(link.target === "_blank" && link.rel.includes("noreferrer") && !modal().innerText.includes(code) &&
      sent.at(-1).method === "browser", "unsafe browser action");
    click("Cancel sign-in");
    await wait(() => settled() && cancelled.includes(requestId()), "browser cancellation");
    noChallenge();
    invalid = true;
    start("Device code");
    await wait(() => settled() && cancelled.includes(requestId()), "invalid provider link not discarded");
    invalid = false;
    noChallenge();
    expires = 0.1;
    start("Device code");
    await wait(() => settled() && cancelled.includes(requestId()), "expiry");
    expires = 0;
    noChallenge();
    failed = true;
    start("Device code");
    await wait(() => settled() && card().innerText.includes("did not respond"), "failed terminal poll");
    check(!cancelled.includes(requestId()), "cancelled an already consumed flow");
    failed = false;
    noChallenge();
    start("Device code");
    await wait(() => modal()?.innerText.includes(code), "device challenge");
    noOverflow();
    check(sent.at(-1).method === "device" && !JSON.stringify(localStorage).includes(code) &&
      !JSON.stringify(sessionStorage).includes(code), "persisted a device code");
    await wait(() => settled() && card().contains(row("Studio")), "poll and finish");
    check(polls === 2 && !cancelled.includes(requestId()), "wrong poll or completion");
    noChallenge();
    const writes = sent.length;
    for (const [label, engine] of [["OMP · Chat and Work", "omp"], ["Pi · Chat only", "pi"]]) {
      btn(card(), label).click();
      check(modal().querySelector("select").value === engine && !$("#agent-profile-label").value &&
        btn(modal(), "New profile").getAttribute("aria-pressed") === "true", "wrong separate profile");
      if (engine === "omp") check(modal().innerText.includes("OpenAI Codex"), "missing OMP login instructions");
      noOverflow();
      click("Cancel");
      check(!modal() && sent.length === writes, "setup shortcut wrote to the account");
    }
    const empty = rows.find(p => p.label === "Personal");
    Object.assign(empty, { state: "omp_no_oauth", detail: "For Vertex use OMP with Agent default." });
    btn(row("Separate"), "Sign in").click();
    check(modal().innerText.includes("OpenAI Codex") && !modal().querySelector("a[href^=http]"),
      "wrong OMP subscription flow");
    click("Check");
    await wait(() => settled() && row("Separate").innerText.includes("ChatGPT via OMP"), "verified OMP billing");
    check(!btn(card(), "OMP · Chat and Work") && btn(card(), "Pi · Chat only") &&
      row("Personal").innerText.includes("No OAuth account") && row("Personal").innerText.includes("Agent default"),
      "wrong OMP profile readiness");
    const omp = rows.find(p => p.label === "Separate");
    for (const [state, label] of [["omp_unverified", "Cannot verify"], ["multiple", "Multiple sign-ins"]]) {
      Object.assign(omp, {state, ready: false});
      card().querySelector('[aria-label="Refresh agent sign-ins"]').click();
      await wait(() => settled() && row("Separate").innerText.includes(label), "missing OMP status");
      check(!row("Separate").innerText.includes("ChatGPT via OMP") && !btn(row("Separate"), "Sign in"), "unverified OMP profile kept its status or offered a duplicate login");
    }
    btn(row("Separate"), "Check").click();
    await wait(() => settled() && row("Separate").innerText.includes("ChatGPT via OMP"), "OMP check recovery");
    noOverflow();
    btn(row("Studio"), "Change main model").click();
    await wait(() => row("Studio").querySelector("select"), "catalog");
    const picker = row("Studio").querySelector("select");
    picker.value = "sample-model";
    noOverflow();
    btn(row("Studio"), "Save").click();
    await wait(() => settled() && row("Studio").innerText.includes("sample-model"), "saved model");
    $("#models-add-provider-btn").click();
    const piWizard = $("#models-add-wizard");
    piWizard.querySelector('[data-provider="pi"]').click();
    await wait(modal, "direct Pi setup");
    const profileKind = modal().querySelector('[aria-label="Profile type"]');
    check($("#agent-profile-title").textContent === "Pi sign-in" && profileKind.hidden, "Pi never links the everyday profile");
    $("#agent-profile-label").value = "Reading";
    noOverflow();
    click("Device code");
    await wait(() => modal()?.innerText.includes(code), "direct Pi device challenge");
    click("Cancel sign-in");
    await wait(() => settled() && row("Reading"), "saved new Pi");
    check(btn(row("Reading"), "Recheck").disabled,"unverified Pi action");
    btn(row("Reading"),"Sign in").click();
    check(!btn(modal(),"Browser") && !modal().innerText.includes("eva accounts"),"Pi only uses device login");
    click("Device code");
    await wait(() => modal()?.innerText.includes(code), "Pi device challenge");
    noOverflow();
    await wait(() => settled() && btn(row("Reading"),"Choose model"), "Pi signed in");
    check(!btn(card(), "Pi · Chat only"), "duplicate Pi setup shortcut");
    noChallenge();
    check(row("Reading").innerText.includes("Chat only"),"Pi requires an explicit model");
    btn(row("Reading"), "Choose model").click();
    await wait(() => row("Reading").querySelector("select"), "Pi catalog");
    const piPicker = row("Reading").querySelector("select");
    check(!row("Reading").innerText.includes("Codex default") && btn(row("Reading"),"Save").disabled,
      "blank Pi model allowed");
    piPicker.value = "sample-model";
    piPicker.dispatchEvent(new Event("change",{bubbles:true}));
    btn(row("Reading"),"Save").click();
    await wait(() => settled() && !row("Reading").querySelector("select"),"Pi model saved");
    check(row("Reading").innerText.includes("sample-model") && !btn(row("Reading"),"Sign in"), "Pi model missing or sign-in repeated");
    noOverflow();
    codex.ready = false;
    codex.state = "sign_in";
    card().querySelector('[aria-label="Refresh agent sign-ins"]').click();
    await wait(() => settled() && btn(row("Studio"), "Sign in"), "reload");
    gate = new Promise(resolve => { release = resolve; });
    start("Device code");
    click("Cancel sign-in");
    $("#models-add-provider-btn").click();
    $('#models-add-wizard [data-provider="codex"]').click();
    await wait(() => $("#provider-selection-error").textContent, "second action was not refused");
    check(card().inert && !modal(), "second action overlapped cancellation");
    $("#models-add-wizard .dialog-head button").click();
    gate = null;
    release();
    await wait(() => settled() && cancelled.includes(requestId()), "could not cancel pending challenge");
    noChallenge();
    gate = new Promise(resolve => { release = resolve; });
    start("Device code");
    location.hash = "#/settings";
    await wait(() => !modal() && !card(), "navigate away while starting");
    gate = null;
    release();
    await wait(() => cancelled.includes(requestId()), "late start not cancelled");
    noChallenge();
    location.hash = "#/models";
    await wait(() => settled() && row("Studio"), "return");
    start("Device code");
    await wait(() => modal()?.innerText.includes(code), "device start before sign out");
    $("#signout-btn").click();
    await wait(() => cancelled.includes(requestId()) && !modal(), "cancel on sign out");
    noChallenge();
    check(!unexpected && cancelled.length === 7 && new Set(cancelled).size === cancelled.length,
      "unexpected write or duplicate cancellation");
    return "ok";
  } catch (error) {
    return error.stack || error.message;
  } finally {
    release?.();
    window.fetch = original;
  }
})()
