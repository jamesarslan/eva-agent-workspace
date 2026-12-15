// Real local preview followed by a simulated OAuth start and cancellation.
// No account credentials, approval codes, external navigation or provider calls.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  async function wait(fn, why) {
    for (let i = 0; i < 250; i++) {
      if (fn()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error(why);
  }
  const write = (sel, value) => {
    const input = $(sel);
    input.value = value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const dialog = ".model-account-dialog";
  const label = "#wizard-provider-label", model = "#wizard-provider-model";
  const prefer = "#wizard-provider-apply-all";
  const id = "deepseek/deepseek-v4.1-flash-1214";
  const api = "/api/local/model-connections", example = "/api/preview/openrouter-account";
  const writes = [], unexpected = [];
  let mock = false;
  window.fetch = async (target, opts = {}) => {
    const url = new URL(target, location.href);
    check(url.origin === location.origin, "external request");
    const path = url.pathname;
    if ((opts.method || "GET") === "GET") {
      if (mock && path === api) return Response.json({ model_connections: [], connection_support: {} });
      return original(target, opts);
    }
    const data = JSON.parse(opts.body || "{}");
    writes.push({ path, data });
    if (!mock && path === example) return original(target, opts);
    if (mock && path === api + "/authorize") return Response.json({
      request_id: "example-request", expires_in: 300,
      url: "https://openrouter.ai/auth?code_challenge=" + "a".repeat(43) + "&code_challenge_method=S256",
    });
    if (mock && path === api + "/cancel") return Response.json({ ok: true });
    unexpected.push(path);
    return Response.json({}, { status: 405 });
  };
  const open = async () => {
    await wait(() => $("#models-add-provider-btn"), "Models");
    $("#models-add-provider-btn").click();
    $('[data-provider="openrouter"]').click();
    await wait(() => $(model), "OpenRouter model");
    check(Boolean($("#wizard-provider-key")) === mock, "wrong account surface");
    const action = $("#wizard-provider-sign-in");
    const bounds = action.getBoundingClientRect();
    check(action.closest(".wizard-foot-actions") && bounds.top >= 0 && bounds.bottom <= innerHeight &&
      bounds.left >= 0 && bounds.right <= innerWidth && action.contains(document.elementFromPoint(
        bounds.x + bounds.width / 2, bounds.y + bounds.height / 2)), "account action hidden on first open");
  };
  const review = async () => {
    $("#wizard-provider-sign-in").click();
    await wait(() => $(".account-review") && !$(model), "review");
    const box = $(dialog);
    check(box.scrollWidth <= box.clientWidth + 1, "review overflow");
    if (!mock) check(!box.querySelector("a, input") && box.textContent.includes("Preview only"), "live access in example");
  };
  const pick = () => {
    write(label, "Workshop");
    write(model, "https://openrouter.ai/" + id + "?reasoningEffort=max");
    if ($(prefer).checked) $(prefer).click();
  };
  const cancel = async () => {
    $(dialog + " .model-account-actions button").click();
    await wait(() => $(model), "missing model after cancellation");
    check($(label).value === "Workshop" && $(model).value === id &&
      $("#wizard-provider-effort").value === "max" && !$(prefer).checked, "lost public settings");
  };
  try {
    location.hash = "#/models";
    await open();
    pick();
    await review();
    await cancel();
    check(!writes.length, "example wrote before confirmation");
    await review();
    $(dialog + " [type=submit]").click();
    await wait(() => $('.model-account-row[aria-label="Workshop"]'), "first example");
    check(writes.length === 1 && writes[0].path === example && Object.keys(writes[0].data).length === 4,
      "unexpected example payload");
    await open();
    pick();
    await review();
    $(dialog + " [type=submit]").click();
    await wait(() => $(dialog + " .field-error")?.textContent.includes("taken"), "duplicate example replaced a model");
    await cancel();
    write(label, "Notebook");
    write(model, "demo/writer");
    $(prefer).click();
    await review();
    $(dialog + " [type=submit]").click();
    await wait(() => $('.model-account-row[aria-label="Notebook"]'), "second example");
    const report = await (await original(api)).json();
    const [second, first] = report.model_connections;
    check(first.example && first.model === id && first.reasoning_effort === "max" && !first.preferred &&
      second.example && second.model === "demo/writer" && second.preferred && first.id !== second.id,
      "incorrect model or default");
    check(["eva", "omp", "pi", "freehand"].every(k => report.default_harnesses[k].connection_id === second.id),
      "default missed a compatible agent");
    for (const extra of [{ code: "unsupported" }, { api_key: "unsupported" }, { model: "bad?item" }]) {
      const bad = await original(example, { method: "POST", headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ ...writes[0].data, label: "Invalid", ...extra }) });
      check(bad.status === 400, "preview accepted private or invalid fields");
    }
    location.hash = "#/settings";
    await wait(() => $("#settings-guide-open"), "leave preview");
    mock = true;
    location.hash = "#/models";
    await open();
    pick();
    $("#wizard-key-entry summary").click();
    $("#wizard-provider-key").value = "discard this draft";
    await review();
    await wait(() => $(dialog + " a"), "simulated approval");
    await cancel();
    check(!$("#wizard-provider-key").value && !$("#wizard-provider-key-file").files.length &&
      !$("#wizard-key-entry").open, "cancel restored private fields");
    check(writes.at(-2).path === api + "/authorize" && writes.at(-2).data.model === id &&
      writes.at(-2).data.reasoning_effort === "max" && !writes.at(-2).data.set_default &&
      Object.keys(writes.at(-2).data).length === 4 && writes.at(-1).path === api + "/cancel" &&
      writes.at(-1).data.request_id === "example-request" && !unexpected.length, "wrong OAuth cancellation");
    return "ok";
  } finally { window.fetch = original; }
})()
