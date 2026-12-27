// Real preview state, no credentials. Exercise the exact account/model contract.
(async () => {
  const expect = (ok, reason) => { if (!ok) throw new Error(reason); };
  const wait = async (probe, reason) => {
    const until = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > until) throw new Error("Missing " + reason);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const original = window.fetch;
  const menu = "/api/local/model-menu";
  const api = "/api/local/model-router";
  const provider = api + "/provider";
  const request = async (path, body, status = 200, method = body ? "POST" : "GET") => {
    const response = await original(path, {
      method, headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
    });
    expect(response.status === status, path + " returned " + response.status);
    return response.json();
  };
  const seed = await request("/api/preview/shared-model", {});
  const source = "studio-router";
  const models = provider + "/" + source + "/models";
  const preset = { label: "Studio quick", model: "demo/quick", reasoning_effort: "max" };
  const other = await request("/api/preview/openrouter-account", {
    label: "Personal", model: "demo/quick", reasoning_effort: "auto", set_default: false,
  }, 201);
  for (const [label, model] of [["Free router", "openrouter/free"], ["Free example", "demo/sample:free"]]) {
    const free = await request("/api/preview/openrouter-account", {
      label, model, reasoning_effort: "auto", set_default: false,
    }, 201);
    const path = provider + "/" + free.id.slice("shared:".length) + "/models";
    expect((await request(path, preset, 400)).code === "bad_request", "free account allowed a paid model");
  }
  const connect = (label, providerId, model) => request(provider, {
    label, provider: providerId, model, reasoning_effort: "auto", set_default: false,
  }, 201);
  const hosted = await connect("Hosted", "groq", "test/small");
  const direct = await connect("Direct", "deepseek", "deepseek-flash");
  const grok = await connect("Grok", "xai", "grok-test");
  const local = await connect("Lab", "openai_compat", "local/small");
  for (const extra of [{ set_default: true }, { provider: "groq" }, { api_key: "example" }, { base_url: "example" }]) {
    await request(models, { ...preset, ...extra }, 400);
  }
  await request(models, { label: "Missing effort", model: "demo/quick" }, 400);
  await request(provider + "/unavailable/models", preset, 404);
  for (const row of [hosted, direct, grok]) await request(provider + "/" + row.id + "/models", preset, 400);
  // A second model with its own name and effort, as the terminal and other apps save it.
  await request(models, preset, 201);
  const writes = [], unexpected = [];
  window.fetch = async (input, options) => {
    const { origin, pathname } = new URL(input, location.href);
    const method = options?.method || "GET";
    if (origin !== location.origin ||
        (method !== "GET" && !pathname.startsWith(provider + "/") && pathname !== menu)) {
      unexpected.push(method);
      throw new Error("Unexpected request");
    }
    if (method !== "GET") writes.push({ path: pathname, method, body: JSON.parse(options.body || "{}") });
    return original(input, options);
  };
  const row = label => document.querySelector('.model-account-row[aria-label="' + label + '"]');
  const dialog = () => [...document.querySelectorAll("dialog[open]")].pop();
  const action = (root, label) => Array.from(root?.querySelectorAll("button") || [])
    .find(el => el.textContent.trim() === label && !el.disabled && !el.hidden);
  const count = label => row(label)?.querySelector(".account-models").textContent;
  const asked = name => writes.filter(w => w.path === menu && w.body.action === name).map(w => w.body);
  const edit = async label => {
    action(row(label), "Edit models").click();
    await wait(() => dialog()?.id === "model-edit" && dialog().querySelector("[data-model]") &&
      dialog().querySelector("#model-edit-account").selectedOptions[0].textContent.startsWith(label), "models of " + label);
    expect(dialog().scrollWidth <= dialog().clientWidth + 1, "dialog overflows");
  };
  const box = id => dialog().querySelector('[data-model="' + id + '"]');
  const enter = (field, value) => {
    const input = document.getElementById(field);
    input.value = value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const done = () => action(dialog(), "Done").click();
  const settings = () => request("/api/local/model-connections");
  try {
    location.hash = "#/models";
    await wait(() => action(row("Studio Router"), "Edit models"), "saved account action");
    expect(!row(preset.label) && count("Studio Router") === "4 of 244 models on", "saved models are not part of their account: " + count("Studio Router"));

    // One switch, a search, and all or none of what the search finds.
    await edit("Studio Router");
    expect(box(preset.model).checked && box("demo/coder").checked && !box("studio/model-7").checked, "wrong first choice");
    box("demo/coder").click();
    await wait(() => asked("show").length === 1, "a switch");
    expect(JSON.stringify(asked("show")[0]) === JSON.stringify({ action: "show", account: "shared:" + source, models: ["demo/coder"], on: false }), "wrong switch");
    enter("model-edit-search", "studio model 24");
    await wait(() => dialog().querySelectorAll("[data-model]").length === 4, "the search");
    action(dialog(), "Switch these on").click();
    await wait(() => asked("show").length === 2 && box("studio/model-24").checked, "switching on what was found");
    expect(asked("show")[1].models.join() === "studio/model-24,studio/model-124,studio/model-224,studio/model-240", "switched on more than was found");
    done();
    await wait(() => count("Studio Router") === "7 of 244 models on", "the number of models: " + count("Studio Router"));

    // A model that no list names: checked only on request, and on the account that was open.
    await edit("Studio Router");
    action(dialog(), "Add custom model…").click();
    await wait(() => dialog().id === "model-add" && document.getElementById("model-add-account")?.value === "shared:" + source, "the form for another model");
    expect(!dialog().querySelector("input[type=password],input[type=file],input[type=url]"), "private or unrelated model fields");
    enter("model-add-id", "https://openrouter.ai/demo/missing?tab=api");
    action(dialog(), "Check").click();
    await wait(() => dialog().innerText.includes("not found"), "the answer of a check");
    expect(asked("check")[0].model === "demo/missing" && !asked("add").length, "a check saved the model");
    enter("model-add-id", "demo/rare");
    action(dialog(), "Add model").click();
    await wait(() => dialog().id === "model-edit" && box("demo/rare")?.checked, "the added model");
    expect(asked("add").length === 1 && asked("add")[0].account === "shared:" + source, "added to another account");
    action(dialog(), "Remove").click();
    await wait(() => !box("demo/rare"), "the removed model");
    done();

    // An account for free models takes no other model.
    await edit("Free router");
    expect([...dialog().querySelectorAll("[data-model]")].every(n => n.dataset.model === "openrouter/free"), "offered a paid model");
    action(dialog(), "Add custom model…").click();
    await wait(() => document.getElementById("model-add-id") && document.getElementById("model-add-account"), "the form on a free account");
    enter("model-add-id", "demo/paid");
    action(dialog(), "Add model").click();
    await wait(() => dialog().innerText.includes("ends in :free"), "free only");
    enter("model-add-id", "demo/fast:free");
    action(dialog(), "Add model").click();
    await wait(() => dialog().id === "model-edit" && box("demo/fast:free"), "a free model");
    done();

    // Saved models keep their account in every list of the server.
    const report = await settings();
    const child = report.model_connections.find(r => r.label === preset.label);
    expect(child.account_id === source && child.account_label === "Studio Router", "lost Chat source");
    expect(JSON.stringify(report.default_harnesses) === JSON.stringify(seed.default_harnesses), "a default changed");
    const childRoute = (await request(api)).routes.find(r => r.connection_id === child.id);
    expect(childRoute.account_id === source && !childRoute.can_add_model, "model can create accounts");
    const work = (await request("/api/local/presets")).presets.find(r => r.label === preset.label);
    expect(work?.account_id === source && work?.account_label === "Studio Router", "lost Work source");
    expect((await request(provider + "/" + childRoute.id + "/models", preset, 409)).code === "account_unavailable",
      "accepted nested account");
    expect((await request(provider + "/" + other.id.slice("shared:".length) + "/models", { ...preset, label: "Personal quick", model: "demo/second" }, 201)).ok, "second account");
    expect((await request(provider + "/" + other.id.slice("shared:".length), undefined, 409, "DELETE")).code === "models_attached", "parent removed by an older client");

    // Removing an account says what goes with it.
    window.dispatchEvent(new CustomEvent("eva:models-changed"));
    document.getElementById("refresh-btn").click();
    await wait(() => count("Personal")?.startsWith("5 of"), "the second model of the other account: " + count("Personal"));
    action(row("Personal"), "Remove").click();
    await wait(() => dialog()?.innerText.includes("The other model saved for it goes too"), "what is removed");
    expect(!writes.some(w => w.method === "DELETE"), "removed without confirmation");
    action(dialog(), "Remove").click();
    await wait(() => !dialog() && !row("Personal"), "the removed account");
    expect(!(await settings()).model_connections.some(r => r.label === "Personal quick") && row("Studio Router"), "removed too much or too little");

    // An account that is gone in the meantime says so.
    await edit("Lab");
    action(dialog(), "Add custom model…").click();
    await wait(() => document.getElementById("model-add-account"), "the form of a local server");
    await request(provider + "/" + local.id, undefined, 200, "DELETE");
    enter("model-add-id", "sample/test");
    action(dialog(), "Add model").click();
    await wait(() => dialog().innerText.includes("not here any more"), "a missing account");
    while (dialog()) action(dialog(), "Done").click();
    expect(!unexpected.length && document.documentElement.scrollWidth <= innerWidth + 1, "external request or overflow");
    // Opening the menu may read lists that are older than a day again. Choosing sends nothing.
    const changes = () => writes.filter(w => w.body.action !== "refresh").length;
    const sent = changes();
    const select = (id, value) => {
      const field = document.getElementById(id);
      expect([...field.options].some(o => o.value === value && !o.disabled), "missing account choice in " + id);
      field.value = value;
      field.dispatchEvent(new Event("change", { bubbles: true }));
    };
    location.hash = "#/chat";
    await wait(() => document.getElementById("chat-model-picker"), "Chat picker");
    await menuKit.pick("chat-model-picker", "Quick", "shared:" + source);
    await wait(() => menuKit.shown("chat-model-picker") === "Quick · Max", "the model with its saved effort in Chat");
    location.hash = "#/work";
    const project = '[data-work-launcher="p_notes"]';
    await wait(() => document.querySelector(project), "Work project");
    document.querySelector(project).click();
    const agent = 'dialog[data-work-dialog="launcher"] [data-harness="omp"]';
    await wait(() => document.querySelector(agent), "Work agent");
    document.querySelector(agent).click();
    const choices = () => document.getElementById("work-launch-connection");
    await wait(() => choices() && [...choices().options].some(o => o.value === child.id && o.textContent.includes("Studio Router")), "saved model in Work");
    select("work-launch-connection", child.id);
    await wait(() => document.getElementById("work-launch-connection-hint")?.textContent.includes("via Studio Router"), "source in Work");
    expect(sent === changes() && !unexpected.length, "selecting a model sent a request");
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
