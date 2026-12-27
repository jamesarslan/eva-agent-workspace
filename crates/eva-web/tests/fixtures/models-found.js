// Production-shaped answers inside the preview page. Nothing leaves this server.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const btn = (root, text) => [...(root?.querySelectorAll("button") || [])].find(b => b.textContent === text);
  const found = name => $('#models-found [role=group][aria-label="' + name + '"]');
  const waiting = name => $('#models-needs-sign-in [role=group][aria-label="' + name + '"]');
  const shown = node => Boolean(node?.getClientRects().length);
  const settled = () => $("#models-defaults") && $("#agent-profiles") && !$("#agent-profiles").inert;
  const one = "http://127.0.0.1:8080/v1", many = "http://127.0.0.1:11434/v1";
  const servers = [
    { base: one, label: "llama.cpp server (127.0.0.1:8080)", kind: "llamacpp", models: [{ id: "demo/small-model" }] },
    { base: many, label: "Ollama", kind: "ollama", models: [{ id: "demo-a" }, { id: "demo-b" }] },
    { base: "http://127.0.0.1:9999/v1", label: "Empty server", kind: "openai", models: [] },
    { base: "http://127.0.0.1:9100/v1", label: "Used server", kind: "openai", models: [{ id: "demo-c" }] },
    { base: "http://127.0.0.1:9200/v1", label: "Switched-off server", kind: "openai", models: [{ id: "demo-d" }] },
  ];
  const signIns = {
    codex: { installed: true, sign_in: "signed_out", checked_at: 1700000000 },
    claude: { installed: true, sign_in: "not_checked", checked_at: null },
    agy: { installed: true, sign_in: "signed_in", checked_at: 1700000000 },
    omp: { installed: true }, pi: { installed: false }, freehand: { installed: false },
  };
  const keys = [
    { name: "OPENROUTER_API_KEY", provider: "openrouter", provider_name: "OpenRouter", in_use: false },
    { name: "GROQ_API_KEY", provider: "groq", provider_name: "Groq", in_use: false },
    { name: "XAI_API_KEY", provider: "xai", provider_name: "xAI", in_use: true },
  ];
  const posts = [], added = [], unexpected = [];
  // The last account that was saved. Asking for its models follows it.
  const lastSaved = () => posts.filter(p => p.path === "/api/local/model-router/provider").at(-1);
  let release;
  const scan = new Promise(resolve => { release = resolve; });
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href);
    check(target.origin === location.origin, "external contact");
    const path = target.pathname;
    if ((opts.method || "GET") === "GET") {
      if (path === "/api/local/servers") {
        await scan;
        return Response.json({ endpoints: servers });
      }
      if (path === "/api/local/model-connections") {
        return Response.json({ model_connections: [], connection_support: {}, vendor_profiles: [], agent_sign_in: signIns });
      }
      if (path === "/api/local/model-router") {
        const report = await (await original(url, opts)).json();
        const lane = (id, port, enabled) => ({ kind: "lane", id, label: id, host: "localhost", enabled, server: "http://localhost:" + port });
        return Response.json({ ...report, routes: [...report.routes, lane("used", 9100, true), lane("off", 9200, false), ...added], env_keys: keys,
          provider_presets: { ...report.provider_presets, sign_in_preview: false } });
      }
      return original(url, opts);
    }
    const body = JSON.parse(opts.body);
    posts.push({ path, body });
    if (path === "/api/local/agent-profiles" && body.action === "host") {
      signIns[body.agent] = { installed: true, sign_in: "signed_in", checked_at: 1700000100 };
      return Response.json(signIns[body.agent]);
    }
    if (path === "/api/local/servers/models") {
      const server = servers.find(s => s.base === body.address);
      return Response.json({ base: server.base, models: server.models });
    }
    if (path === "/api/local/model-router/provider") {
      if (body.keyless) added.push({ kind: "shared_provider", id: "found", label: body.label, host: body.base_url,
        model: body.model, provider: "OpenAI-compatible", ready: true });
      return Response.json({ ok: true, id: "found", model: body.model });
    }
    // One look at the models of the account that was just saved.
    if (path === "/api/local/model-menu" && body.action === "refresh" && body.account === "shared:found") return original("/api/local/model-menu");
    unexpected.push(path);
    return Response.json({}, { status: 405 });
  };
  try {
    location.hash = "#/models";
    await wait(() => settled() && found("OpenRouter API key"), "first screen");
    const order = ["#models-defaults", "#models-needs-sign-in", "#agent-profiles", "#models-other-accounts", "#models-found", "#models-advanced"].map($);
    check(order.every(Boolean) && order.every((n, i) => !i || order[i - 1].compareDocumentPosition(n) & Node.DOCUMENT_POSITION_FOLLOWING),
      "the first screen lost its order");
    check($("#models-defaults h2").textContent === "Default model" && $("#models-default-chat") && $("#models-default-work") && $("#models-add-provider-btn").textContent.trim() === "Add an account" &&
      ![...document.querySelectorAll("#main-content button")].some(b => /^Add (sign-in|account|provider)$/.test(b.textContent.trim())),
      "more than one way to add an account");
    // The providers that OMP keeps share one row until it is opened.
    await wait(() => $("#models-omp-accounts"), "the providers of OMP on the page");
    const kept = $("#models-omp-accounts"), of = name => kept.querySelector('[role=group][aria-label="' + name + '"]');
    check(kept && !kept.open && shown(kept.querySelector("summary")) && !of("Anthropic in OMP").checkVisibility() &&
      kept.querySelector("summary").innerText.includes("3 providers"), "the providers of OMP are not one row");
    kept.querySelector("summary").click();
    await wait(() => btn(of("Anthropic in OMP"), "Edit models").checkVisibility() && of("OpenAI in OMP").checkVisibility(), "the providers of OMP");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "overflow");
    kept.querySelector("summary").click();
    // A slow scan of the computer must not hold up the page.
    check(!found("Ollama"), "the page waited for the server scan");
    release();
    await wait(() => found("Ollama") && found("llama.cpp server"), "running servers");
    check(!found("Empty server") && !found("Used server") && !found("xAI API key"), "offered something that is empty or already in use");
    check(found("Switched-off server"), "hid a server that no model uses");
    check(found("Groq API key").innerText.includes("GROQ_API_KEY"), "the variable has no name");

    // Status comes from the agent. Signed out goes to Needs sign-in, signed in to the accounts.
    check(shown(waiting("Codex")) && btn(waiting("Codex"), "Sign in") && waiting("Codex").innerText.includes("Signed out"),
      "signed-out Codex is not in Needs sign-in");
    check($("#agent-profiles").innerText.includes("Antigravity") && $("#agent-profiles").innerText.includes("Signed in") &&
      !found("Antigravity"), "signed-in Antigravity is not an account");
    check(found("Claude Code").innerText.includes("not checked") && btn(found("Claude Code"), "Check") && !btn(found("OMP"), "Check"),
      "unchecked sign-in looked ready");
    btn(waiting("Codex"), "Sign in").click();
    const dialog = $("#agent-profile-dialog[open]");
    check(dialog.innerText.includes("codex login") && !posts.length, "wrong sign-in command");
    btn(dialog, "Recheck").click();
    await wait(() => settled() && !shown($("#models-needs-sign-in")), "recheck");
    check(posts.length === 1 && posts[0].body.recheck === true && posts[0].body.agent === "codex" &&
      $("#agent-profiles").innerText.includes("Codex is signed in"), "wrong recheck");

    // A found key is saved by name.
    btn(found("Groq API key"), "Use this key").click();
    await wait(() => $("#wizard-provider-found-key"), "key form");
    check($("#wizard-provider-found-key").checked && !$("#wizard-provider-key") && $("#wizard-provider-service").value === "groq" &&
      $("#models-add-wizard").innerText.includes("GROQ_API_KEY"), "the key form asked for a key");
    $("#wizard-provider-found-key").click();
    await wait(() => $("#wizard-provider-key"), "own key field");
    $("#wizard-provider-found-key").click();
    const model = $("#wizard-provider-model");
    model.value = "demo/name";
    model.dispatchEvent(new Event("input", { bubbles: true }));
    $("#wizard-provider-save-btn").click();
    await wait(() => $("#models-add-wizard")?.innerText.includes("Saved "), "save key");
    const saved = lastSaved().body;
    check(saved.api_key_env === "GROQ_API_KEY" && !("api_key" in saved) && saved.provider === "groq" && !saved.keyless,
      "the key was not saved by name");
    $("#models-add-wizard .actions button").click();

    // A key goes only to its own company, also after another choice in the same form.
    await wait(() => settled() && found("Groq API key"), "the first screen after saving");
    for (const [id, provider] of [["openrouter", "openrouter"], ["deepseek", "deepseek"]]) {
      btn(found("Groq API key"), "Use this key").click();
      await wait(() => $("#wizard-provider-found-key"), "key form");
      btn($("#models-add-wizard"), "Back").click();
      $('#models-add-wizard [data-provider="' + id + '"]').click();
      await wait(() => $("#wizard-provider-label") && !$("#wizard-provider-service"), id + " form");
      check(!$("#models-add-wizard").innerText.includes("GROQ_API_KEY") && !/groq/i.test($("#wizard-provider-label").value),
        id + " form still belongs to Groq");
      const own = $("#wizard-provider-key");
      if (own) {
        own.value = "made-up-key";
        own.dispatchEvent(new Event("input", { bubbles: true }));
      }
      $("#wizard-provider-save-btn").click();
      await wait(() => $("#models-add-wizard")?.innerText.includes("Saved "), "save " + id);
      const post = lastSaved().body;
      check(post.provider === provider && post.api_key_env !== "GROQ_API_KEY" && (own ? post.api_key === "made-up-key" : post.api_key_env === "OPENROUTER_API_KEY"),
        "saved a key for the wrong company: " + JSON.stringify(post));
      $("#models-add-wizard .actions button").click();
      await wait(() => settled() && found("Groq API key"), "the first screen again");
    }

    // One model needs no question. Defaults stay as they are.
    await wait(() => settled() && found("llama.cpp server"), "back to the first screen");
    btn(found("llama.cpp server"), "Use").click();
    await wait(() => settled() && !found("llama.cpp server") && $("#main-content").innerText.includes("Added small-model. Your default model stays the same."), "add server");
    const server = posts.at(-1).body;
    check(server.base_url === one && server.model === "demo/small-model" && server.keyless === true &&
      server.set_default === false && server.apply_to_all_agents === false, "wrong server account");
    // More than one model does.
    const before = posts.length;
    btn(found("Ollama"), "Use").click();
    await wait(() => document.querySelector("dialog[open]")?.innerText.includes("demo-a"), "model choice");
    check(posts.slice(before).every(p => p.path === "/api/local/servers/models"), "saved a server without a choice");
    document.querySelector("dialog[open]").close();

    $("#models-add-provider-btn").click();
    const cards = [...document.querySelectorAll("#models-add-wizard [data-provider]")];
    check(["codex", "claude", "agy", "openrouter", "openrouter_free", "anthropic", "gemini", "deepseek", "xai", "vertex", "local_gguf"]
      .every(id => cards.some(c => c.dataset.provider === id)) && cards.every(c => c.querySelector(".choice-card-desc")?.textContent) &&
      cards.some(c => c.innerText.includes("Ollama")), "missing account choices");
    check($("#models-add-wizard").scrollWidth <= $("#models-add-wizard").clientWidth + 1, "chooser overflow");
    check(!unexpected.length, "unexpected request " + unexpected);
    return "ok";
  } finally { release(); window.fetch = original; }
})()
