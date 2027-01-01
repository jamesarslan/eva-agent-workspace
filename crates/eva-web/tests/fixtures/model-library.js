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
  let pluginWrites = 0;
  let work = "";
  const json = data => new Response(JSON.stringify(data), { headers: { "Content-Type": "application/json" } });
  window.fetch = async (path, opts = {}) => {
    // OMP can be configured while the first-run Native setup is still empty.
    if (path === "/api/local/lanes") return json({ lanes: [] });
    if (String(path).startsWith("/api/local/plugins") && (opts.method || "GET") !== "GET") pluginWrites++;
    if (path === "/api/local/setup-package") {
      const body = JSON.parse(opts.body);
      posts.push(body);
      if (body.package.plugins) return json({
        add: body.package.omp_presets ? ["OMP config.yml · Evening · default = vendor/large"] : [],
        keep: [], reconnect: ["Plugin · gmail", "Plugin · calendar", "Plugin · missing-app",
          "Account · My server · demo (OpenAI-compatible) · add it in Models, then import again"],
        applied: body.apply, review: "transfer",
      });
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
  await wait(() => q("#models-advanced"), "Models");
  q('#models-advanced a[href="#/models?tab=library"]').click();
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
  const addRole = q('.library-dialog[open] [aria-label="Add a model role"]');
  const add = role => {
    addRole.value = role;
    addRole.dispatchEvent(new Event("change", { bubbles: true }));
    return q(".library-role:last-child input");
  };
  const task = add("task");
  expect(task && task.list.querySelector('option[value="openrouter/vendor/model-249"]'), "missing OMP choices");
  expect(addRole.querySelector('option[value="task"]').disabled, "duplicate task role allowed");
  action("Review preset").click();
  expect(!posts.length, "an empty role passed review");
  task.value = "vendor/fast";
  add("vision").value = "vendor/image";
  q(".library-role:last-child button").click();
  expect(!addRole.querySelector('option[value="vision"]').disabled, "cannot add a removed role");
  action("Review preset").click();
  await wait(() => action("Save preset"), "missing preview");
  expect(posts.length === 1 && !posts[0].apply && !posts[0].review, "wrote before review");
  expect(posts[0].package.omp_presets[0].name === "Evening", "preset name lost");
  const roles = posts[0].package.omp_presets[0].model_roles;
  expect(roles.default === inputs[1].value && roles.task === "vendor/fast" && !roles.vision, "wrong role map");
  expect(q(".library-dialog[open]").textContent.includes("Connect account"), "missing reconnect step");
  const detail = q(".library-preset-change details");
  expect(detail && detail.open && detail.innerText.includes("2 roles"), "the review hides the assigned models");
  expect(detail.innerText.includes("task = vendor/fast"), "role details missing");
  action("Edit preset").click();
  expect(inputs[0].isConnected && inputs[0].value === "Evening", "edit lost input");
  expect(task.isConnected && task.value === "vendor/fast", "edit lost task role");
  expect(!q("#preset-plan-hint"), "plan note shown for unrelated roles");
  add("plan").value = "vendor/large:high";
  expect(q("#preset-plan-hint")?.innerText.includes("main model"), "missing Work planning limitation");
  action("Review preset").click();
  await wait(() => action("Save preset"), "missing second preview");
  action("Save preset").click();
  await wait(() => posts.length === 3 && !q(".library-dialog[open]"), "apply did not finish");
  expect(!posts[1].apply && posts[2].apply && posts[2].review === "preview", "missing review binding");
  expect(posts[2].package.omp_presets[0].model_roles.plan === "vendor/large:high" &&
    JSON.stringify(posts[1].package) === JSON.stringify(posts[2].package), "save changed the reviewed roles");
  search("gpt-5");
  q('.library-item[data-kind="omp_model"]').click();
  q(".library-dialog[open] select").value = "xhigh";
  action("Use in Chat").click();
  await wait(() => menuKit.shown("chat-model-picker") === "GPT-5 · Extra high", "Chat handoff or its thinking level");
  expect(boxKit.agent() === "omp", "wrong agent");
  expect(!boxKit.account(), "pinned connection overrode the selected OMP model");
  location.hash = "#/models";
  await wait(() => q("#models-transfer"), "transfer action");
  const review = async presets => {
    q("#models-transfer").click();
    const data = { format: "eva-setup-v1", plugins: ["gmail", "calendar", "missing-app"], omp_presets: presets };
    const file = new File([JSON.stringify(data)], "example.json", { type: "application/json" });
    const transfer = new DataTransfer();
    transfer.items.add(file);
    const input = q("dialog[open] input[type=file]");
    input.files = transfer.files;
    input.dispatchEvent(new Event("change"));
    const dialog = input.closest("dialog");
    await wait(() => dialog.open && dialog.querySelector('.library-plugin-change [aria-label="Set up Gmail"]'), "missing catalog actions");
    const labels = [...dialog.querySelectorAll(".library-plugin-change button")].map(b => b.getAttribute("aria-label"));
    expect(labels.sort().join(",") === "Set up Calendar,Set up Gmail" &&
      dialog.innerText.includes("missing-app"), "wrong setup actions " + labels.join(","));
  };
  await review([{ name: "Evening", model_roles: { default: "vendor/large" } }]);
  expect(q(".library-plugin-change button").hidden && action("Apply changes"), "setup would discard pending changes");
  action("Apply changes").click();
  await wait(() => q(".library-plugin-change button:not([hidden])"), "setup hidden after apply");
  const firstReview = q("dialog[open]");
  action("Close").click();
  await wait(() => !firstReview.isConnected, "old transfer dialog retained");
  await review();
  expect(!action("Apply changes") && !q(".library-plugin-change button").hidden, "service list needs no writes");
  q('.library-plugin-change [aria-label="Set up Gmail"]').click();
  await wait(() => q('[data-plugin-id="gmail"][open]'), "Gmail not open");
  expect(q("#plugins-filter")?.value === "transfer" &&
    document.querySelectorAll("#plugin-catalog [data-plugin-id]").length === 2, "wrong plugin filter");
  expect(!posts.at(-1).apply && !pluginWrites, "preview connected a service or applied an import");
  q("#plugins-filter").value = "";
  q("#plugins-filter").dispatchEvent(new Event("change"));
  q("#plugins-search-input").value = "github";
  q("#plugins-search-input").dispatchEvent(new Event("input", { bubbles: true }));
  // GitHub is already saved in this preview. It must reappear with a working Manage link.
  const github = await wait(() => q('#plugin-catalog [data-your-plugin="a1b2c3d4e5f60001"]'), "could not return to all plugins");
  expect(github.querySelector('a[aria-label="Manage GitHub work"][href="#/plugins?app=a1b2c3d4e5f60001"]'),
    "the saved account has no Manage link");
  location.hash = "#/models";
  await wait(() => q("#models-transfer"), "Models again");
  await review();
  expect(q("dialog[open]").innerText.includes("Nothing is added yet."), "a review without changes reads as done");
  action("Add an account").click();
  await wait(() => q("#models-add-wizard"), "no way to add the missing account");
  return "ok";
})()
