(async () => {
  const expect = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const until = performance.now() + 7000;
    while (!probe()) {
      if (performance.now() > until) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const q = selector => document.querySelector(selector);
  const action = label => Array.from(document.querySelectorAll("dialog[open] button, .library-heading button"))
    .find(b => b.textContent === label);
  const prior = window.fetch;
  const posts = [];
  let work = "";
  const json = data => new Response(JSON.stringify(data), { headers: { "Content-Type": "application/json" } });
  window.fetch = async (path, opts = {}) => {
    // OMP can be configured while the first-run Native setup is still empty.
    if (path === "/api/local/lanes") return json({ lanes: [] });
    if (path === "/api/local/setup-package") {
      const body = JSON.parse(opts.body);
      posts.push(body);
      return json({ add: ["OMP config.yml · Evening · default = vendor/large, task = vendor/fast · high"],
        keep: [], reconnect: ["Connect account"], applied: body.apply, review: "preview" });
    }
    if (path === "/api/local/harness-defaults/omp-work") {
      const body = JSON.parse(opts.body);
      expect(body.expected === work, "stale Work preference");
      work = body.preset;
      return json({ omp_work_preset: work });
    }
    const result = await prior(path, opts);
    if (path === "/api/local/presets") return json({ ...await result.json(), omp_work_preset: work });
    if (path !== "/api/local/model-router") return result;
    const router = await result.json();
    const sample = router.catalog.find(item => item.kind === "omp_model");
    router.catalog.push({ ...sample, kind: "omp_preset", selector: "moved-preset",
      model: "elsewhere/mini", ready: false, detail: "Connect this provider in OMP.",
      can_use_in_chat: false, can_use_in_work: false });
    router.catalog.push(...Array.from({ length: 250 }, (_, i) => ({
      ...sample, provider: "openrouter", provider_label: "OpenRouter", selector: "openrouter/vendor/model-" + i,
      model: "vendor/model-" + i, model_label: "Demo " + i, default_thinking: "", is_work_default: false,
    })));
    return json(router);
  };
  location.hash = "#/models";
  await wait(() => q("#models-search"), "no library");
  const search = text => {
    q("#models-search").value = text;
    q("#models-search").dispatchEvent(new Event("input", { bubbles: true }));
  };
  expect(document.querySelectorAll(".library-item").length <= 8, "catalog rendered every model");
  search("moved-preset");
  expect(q(".library-item").disabled && q(".library-item").textContent.includes("Connect this provider in OMP."),
    "unmatched preset should explain the missing provider");
  q(".library-item").click();
  expect(!q(".library-dialog[open]"), "an unavailable preset can be applied");
  search("vendor/model-249");
  q(".library-item").click();
  expect(q(".library-model-id").textContent.includes("openrouter/vendor/model-249"), "selector lost");
  q(".library-dialog select").value = "high";
  action("Set for new OMP projects").click();
  await wait(() => work === "openrouter/vendor/model-249:high" && !q(".library-dialog[open]"), "wrong Work default");
  await wait(() => q(".models-hub-view").textContent.includes("Saved Demo 249"), "work refresh");
  expect(q("#models-search").value === "vendor/model-249", "search reset on refresh");
  q(".library-item").click();
  action("Save as preset").click();
  const inputs = document.querySelectorAll(".library-dialog[open] input");
  inputs[0].value = "Evening";
  expect(inputs[1].value === "openrouter/vendor/model-249", "preset used display name");
  action("Review preset").click();
  await wait(() => action("Save preset"), "missing preview");
  expect(posts.length === 1 && !posts[0].apply && !posts[0].review, "wrote before review");
  expect(posts[0].package.omp_presets[0].name === "Evening", "preset name lost");
  expect(q(".library-dialog[open]").textContent.includes("Connect account"), "missing reconnect step");
  const detail = q(".library-preset-change details");
  expect(detail && !detail.open && detail.innerText.includes("2 roles"), "missing role summary");
  detail.querySelector("summary").click();
  expect(detail.innerText.includes("task = vendor/fast"), "role details missing");
  action("Edit preset").click();
  expect(inputs[0].isConnected && inputs[0].value === "Evening", "edit lost input");
  action("Review preset").click();
  await wait(() => action("Save preset"), "missing second preview");
  action("Save preset").click();
  await wait(() => posts.length === 3 && !q(".library-dialog[open]"), "apply did not finish");
  expect(!posts[1].apply && posts[2].apply && posts[2].review === "preview", "missing review binding");
  search("gpt-5");
  q('.library-item[data-kind="omp_model"]').click();
  q(".library-dialog[open] select").value = "xhigh";
  action("Use in Chat").click();
  await wait(() => q("#chat-omp-model")?.value === "openai/gpt-5", "Chat handoff");
  expect(q("#chat-omp-thinking")?.value === "xhigh", "lost thinking level");
  expect(q("#chat-composer-engine")?.value === "omp", "wrong agent");
  expect(!q("#chat-model-connection")?.value, "pinned connection overrode the selected OMP model");
  return "ok";
})()
