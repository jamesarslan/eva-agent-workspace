// Real local preview, then intercept production-shaped requests in this page.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, task) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      check(performance.now() < end, task);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const fields = suffix => $("#wizard-provider-" + suffix);
  const write = (suffix, value) => {
    const field = fields(suffix);
    field.value = value;
    field.dispatchEvent(new Event(field.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
  };
  const accounts = "/api/local/model-connections";
  const api = "/api/local/model-router/provider";
  let mock = false;
  const writes = [], unexpected = [];
  window.fetch = (url, opts = {}) => {
    const target = new URL(url, location.href);
    check(target.origin === location.origin, "external contact");
    const path = target.pathname;
    if ((opts.method || "GET") === "GET") {
      if (mock && path === accounts) return Response.json({ model_connections: [], connection_support: {} });
      return original(url, opts);
    }
    if (path === api && opts.method === "POST") {
      const { api_key, ...body } = JSON.parse(opts.body);
      writes.push({ body, keyed: api_key === "synthetic input", noKey: api_key === undefined });
      if (mock) return Response.json({ ok: true, model: body.model });
      return original(url, opts);
    }
    unexpected.push(path);
    return Response.json({}, { status: 405 });
  };
  const open = async () => {
    await wait(() => $("#models-add-provider-btn"), "Models");
    $("#models-add-provider-btn").click();
    $('[data-provider="openai_compat"]').click();
    await wait(() => fields("service"), "missing service selector");
    check(fields("service").value === "custom" && Boolean(fields("url")) === mock &&
      Boolean(fields("keyless")) === mock, "wrong manual entry");
  };
  const save = async () => {
    fields("save-btn").click();
    await wait(() => $("#models-add-wizard")?.innerText.includes("Saved "), "save failed");
    $("#models-add-wizard .actions button").click();
  };
  try {
    location.hash = "#/models";
    await open();
    write("service", "groq");
    check(!fields("key") && !fields("keyless") && !fields("url") &&
      fields("save-btn").textContent === "Add example", "preview requested a key");
    write("model", "demo/model");
    await save();
    const [sample] = writes;
    check(sample.noKey && Object.keys(sample.body).length === 5 && sample.body.provider === "groq", "private sample input");
    const [account] = (await (await original(accounts)).json()).model_connections;
    check(account.example && account.provider === "Groq" && account.model === "demo/model", "missing example");
    const rejected = await original(api, { method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ ...sample.body, api_key: "unsupported" }) });
    check(rejected.status === 400, "preview accepted a private field");
    for (const id of ["openai_compat", "xai", "deepseek"]) {
      $("#models-add-provider-btn").click();
      $('[data-provider="' + id + '"]').click();
      await wait(() => fields("model"), "legacy example");
      const dialog = $("#models-add-wizard");
      check(!dialog.querySelector("input[type=password],input[type=file],input[type=url]") &&
        !fields("keyless") && dialog.innerText.includes("Preview only") &&
        fields("save-btn").textContent === "Add example", "legacy sample asked for credentials");
      if (id === "openai_compat") write("model", "demo/server");
      await save();
      const { body, noKey } = writes.at(-1);
      check(noKey && Object.keys(body).length === 5 && body.provider === id, "private legacy payload");
      const [row] = (await (await original(accounts)).json()).model_connections;
      check(row.example && row.label === body.label && row.model === body.model, "legacy example was not saved");
    }
    location.hash = "#/settings";
    await wait(() => $("#settings-guide-open"), "leave preview");
    mock = true;
    location.hash = "#/models";
    for (const [id, name, url] of [
      ["openai_api", "OpenAI", "https://api.openai.com/v1"],
      ["groq", "Groq", "https://api.groq.com/openai/v1"],
      ["mistral", "Mistral", "https://api.mistral.ai/v1"],
      ["together", "Together", "https://api.together.ai/v1"],
    ]) {
      await open();
      write("url", "https://example.com/v1");
      fields("url").dispatchEvent(new Event("change"));
      write("model", "discard");
      write("key", "discard");
      const manual = fields("key");
      write("url", "https://example.org/v1");
      fields("url").dispatchEvent(new Event("change"));
      check(!manual.value && !fields("key").value && !fields("model").value &&
        !fields("apply-all").checked && fields("url").value === "https://example.org/v1", "manual address kept prior settings");
      write("effort", "high");
      write("label", "A different account");
      write("model", "previous");
      write("key", "discard");
      const previous = fields("key");
      if (!fields("apply-all").checked) fields("apply-all").click();
      write("service", id);
      const target = fields("target");
      check(target.querySelector("code").textContent === url && !fields("url") && !fields("keyless") &&
        !fields("effort") && !fields("key").value && !previous.value && !fields("model").value &&
        !fields("apply-all").checked && fields("label").value === name, "wrong or stale settings");
      if (id === "openai_api") check(target.innerText.includes("separate from ChatGPT"), "missing billing note");
      check($("#models-add-wizard").scrollWidth <= $("#models-add-wizard").clientWidth + 1, "overflow");
      write("key", "discard");
      write("model", "discard");
      write("service", "custom");
      check(!fields("url").value && !fields("keyless").checked && fields("effort").value === "auto" &&
        !fields("model").value && !fields("key").value, "manual server inherited private settings");
      write("service", id);
      write("model", "demo/name");
      write("key", "synthetic input");
      await save();
      const { keyed, body } = writes.at(-1);
      check(keyed && body.label === name && body.provider === id && body.model === "demo/name" &&
        body.reasoning_effort === "auto" && !body.keyless && !body.set_default && !body.apply_to_all_agents &&
        body.base_url === "", "wrong destination or options");
    }
    // These two have a card of their own and start with an editable model.
    for (const [id, name, url, note] of [
      ["anthropic", "Anthropic", "https://api.anthropic.com/v1", "separate from a Claude plan"],
      ["gemini", "Google Gemini", "https://generativelanguage.googleapis.com/v1beta/openai", "separate from Antigravity"],
    ]) {
      await wait(() => $("#models-add-provider-btn"), "Models");
      $("#models-add-provider-btn").click();
      $('[data-provider="' + id + '"]').click();
      await wait(() => fields("target"), "missing " + name);
      check(fields("target").querySelector("code").textContent === url && fields("target").innerText.includes(note) &&
        !fields("service") && !fields("url") && !fields("keyless") && !fields("effort") &&
        fields("model").value && fields("label").value === name, "wrong " + name + " form");
      write("model", "demo/name");
      write("key", "synthetic input");
      await save();
      const { keyed, body } = writes.at(-1);
      check(keyed && body.provider === id && body.model === "demo/name" && body.base_url === "" &&
        body.reasoning_effort === "auto" && !("api_key_env" in body), "wrong " + name + " request");
    }
    check(writes.length === 10 && !unexpected.length, "extra request");
    return "ok";
  } finally { window.fetch = original; }
})()
