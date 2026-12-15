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
  let releaseRouter;
  const delayed = new Promise(resolve => { releaseRouter = resolve; });
  window.fetch = (url, opts = {}) => {
    const target = new URL(url, location.href);
    if (target.origin !== location.origin) throw new Error("unexpected remote request");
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
    $("#models-add-wizard .wizard-foot .primary").click();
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
    await wait(() => $(".models-router-list"), "router");
    check(Array.from(document.querySelectorAll(".models-router-list .row-end"))
      .filter(el => el.textContent.includes("Default")).length === 1, "several defaults");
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
    return "ok";
  } finally { releaseRouter(); window.fetch = original; }
})()
