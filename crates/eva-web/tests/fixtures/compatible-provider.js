// Confirm a vendor shortcut is just a fixed target for the compatible API.
// Intercept the write before it leaves the page. No key or external request is needed.
(async () => {
  const wait = async (probe, label) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Missing " + label);
  };
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const original = window.fetch;
  const { detectSecrets } = await import("/ui/secrets.js");
  const marker = ["xai", "A9cde".repeat(12)].join("-");
  check(detectSecrets(marker).some(hit => hit.kind === "XAI_KEY"), "key missing from paste guard");
  check(!detectSecrets("xai-grok-api").length, "ordinary text flagged");
  const writes = [];
  let probes = 0;
  const rows = ["xAI", "DeepSeek"].map((provider, i) => ({
    id: "shared:vendor" + i, provider, label: "Example " + i, ready: true, shared: true,
    managed: false, billing: provider + " sample", model: "sample",
  }));
  let releaseRouter;
  const delayed = new Promise(resolve => { releaseRouter = resolve; });
  window.fetch = (url, opts = {}) => {
    const target = new URL(url, location.href);
    if (target.origin !== location.origin) throw new Error("unexpected remote request");
    if (target.pathname === "/api/local/model-connections") {
      return Response.json({ model_connections: rows, vendor_profiles: [], connection_support: {} });
    }
    if (opts.method === "POST" && rows.some(r => target.pathname === "/api/local/model-connections/" + encodeURIComponent(r.id) + "/check")) {
      probes++;
      return Response.json({ ok: true });
    }
    if (target.pathname === "/api/local/model-router/provider" && opts.method === "POST") {
      const { api_key, ...fields } = JSON.parse(opts.body);
      writes.push({ ...fields, hasKey: api_key === marker });
      return Response.json({ ok: true, model: fields.model, label: fields.label });
    }
    if ((opts.method || "GET") !== "GET") throw new Error("unexpected write");
    if (target.pathname === "/api/local/model-router") return delayed.then(() => original.call(window, url, opts));
    return original.call(window, url, opts);
  };
  const pick = async id => {
    $('[data-provider="' + id + '"]').click();
    await wait(() => $("#wizard-provider-key"), "API input");
    const modal = $("#models-add-wizard");
    check(!modal.textContent.includes("null") && !modal.textContent.includes("undefined"), "placeholder shown");
    check(modal.scrollWidth <= modal.clientWidth + 1, "horizontal overflow");
  };
  const type = (id, value) => {
    const input = $(id);
    input.value = value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  try {
    location.hash = "#/models";
    await wait(() => $("#models-add-provider-btn"), "provider shortcut");
    $("#models-add-provider-btn").click();
    await wait(() => $('[data-provider="openai_compat"]'), "provider picker");
    check($('[data-provider="xai"]'), "first opening missed Grok during account refresh");
    releaseRouter();
    await wait(() => $("#models-takeover:not([hidden])"), "router");
    // The default is a model from the settings, so only the top names it and no key claims to be it.
    await wait(() => !["", "Loading…", "Choose a model"].includes($("#models-default-chat .model-trigger-name").textContent), "the default model");
    check([...document.querySelectorAll(".model-account-row.is-default")].every(r => ["Google Vertex", "This computer"].includes(r.getAttribute("aria-label"))), "a key claims to be the default");
    await pick("openai_compat");
    type("#wizard-provider-label", "Private");
    type("#wizard-provider-key", "example");
    type("#wizard-provider-url", "https://example.com/v1");
    $("#models-add-wizard .wizard-foot button").click();
    await pick("xai");
    const input = $("#wizard-provider-key");
    check(!input.value && input.type === "password" && !$("#wizard-provider-url") && !$("#wizard-provider-keyless"), "shared secret or incorrect endpoint");
    check($("#wizard-provider-model").value === "grok-4.7" && $("#wizard-provider-target").textContent.includes("https://api.x.ai/v1"), "wrong model or endpoint");
    check(!writes.length && $("#wizard-provider-effort").value === "auto", "early save or fixed effort");
    type("#wizard-provider-key", marker);
    $("#wizard-provider-apply-all").click();
    $("#wizard-provider-save-btn").click();
    await wait(() => $("#models-add-wizard")?.innerText.includes("Saved Grok"), "saved account");
    const [post] = writes;
    check(writes.length === 1 && post.hasKey && !input.value && !post.keyless &&
      !post.apply_to_all_agents && !post.set_default && post.reasoning_effort === "auto" &&
      post.provider === "xai" && post.base_url === "" &&
      post.model === "grok-4.7" && !document.body.innerText.includes(marker), "wrong provider payload");
    $("#models-add-wizard .dialog-head button").click();
    $("#models-add-provider-btn").click();
    await pick("deepseek");
    const secret = $("#wizard-provider-key");
    const model = $("#wizard-provider-model");
    const effort = $("#wizard-provider-effort");
    const target = $("#wizard-provider-target");
    check(!secret.value && secret.type === "password" && !$("#wizard-provider-url") && !$("#wizard-provider-keyless") &&
      target.textContent.includes("https://api.deepseek.com/v1") && target.textContent.includes("DeepSeek Harness") &&
      target.textContent.includes("OpenRouter"), "wrong DeepSeek destination or billing");
    check(model.value === "deepseek-flash" && [...model.options].map(o => o.value).join() === "deepseek-flash,deepseek-v4-pro" &&
      [...effort.options].map(o => o.value).join() === "auto,low,high,max", "wrong DeepSeek preset");
    for (const [select, value] of [[model, "deepseek-v4-pro"], [effort, "max"]]) {
      select.value = value;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    }
    type("#wizard-provider-label", "Lab");
    type("#wizard-provider-key", marker);
    if ($("#wizard-provider-apply-all").checked) $("#wizard-provider-apply-all").click();
    $("#wizard-provider-save-btn").click();
    await wait(() => $("#models-add-wizard")?.innerText.includes("Saved Lab"), "saved DeepSeek account");
    const second = writes.at(-1);
    check(writes.length === 2 && second.hasKey && !secret.value && !second.keyless && !second.apply_to_all_agents &&
      !second.set_default && second.provider === "deepseek" && second.base_url === "" &&
      second.model === "deepseek-v4-pro" && second.reasoning_effort === "max" &&
      !document.body.innerText.includes(marker), "wrong DeepSeek payload");
    $("#models-add-wizard .dialog-head button").click();
    for (const row of rows) {
      const selector = '.model-account-row[aria-label="' + row.label + '"]';
      await wait(() => $(selector) && !$("#model-accounts").inert, "provider row");
      [...$(selector).querySelectorAll("button")].find(b => b.textContent === "Check").click();
      await wait(() => $("#model-accounts")?.innerText.includes(row.label + " · The saved key is available"), "local key check");
      check(!$("#model-accounts").innerText.includes("OpenRouter accepted"), "claimed verification from the wrong provider");
    }
    check(probes === 2, "wrong probe count");
    return "ok";
  } finally { releaseRouter(); window.fetch = original; }
})()
