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
  const writes = [], unexpected = [];
  window.fetch = async (input, options) => {
    const { origin, pathname } = new URL(input, location.href);
    const method = options?.method || "GET";
    if (origin !== location.origin ||
        (method !== "GET" && !pathname.startsWith(provider + "/") && pathname !== api + "/default")) {
      unexpected.push(method);
      throw new Error("Unexpected request");
    }
    if (method !== "GET") writes.push({ path: pathname, method, body: JSON.parse(options.body || "{}") });
    return original(input, options);
  };
  const find = id => document.querySelector("#account-model-" + id);
  const row = label => document.querySelector('.model-account-row[aria-label="' + label + '"]');
  const dialog = () => document.querySelector(".model-account-dialog[open]");
  const action = (root, label) => Array.from(root?.querySelectorAll("button") || [])
    .find(el => el.textContent === label && !el.disabled);
  const start = name => {
    action(row(name), "Add model").click();
    expect(dialog().innerText.includes(name) && dialog().innerText.includes("Preview only"), "wrong source");
    expect(!dialog().querySelector("input[type=password],input[type=file],input[type=url],input[type=checkbox],a[href^='http']"),
      "private or unrelated model fields");
    expect(!find("label").value && (!find("effort") || find("effort").value === "auto"), "carried over settings");
    expect(dialog().scrollWidth <= dialog().clientWidth + 1, "dialog overflows");
  };
  const enter = (field, value) => {
    const input = find(field);
    input.value = value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const cancel = () => action(dialog(), "Cancel").click();
  const settings = () => request("/api/local/model-connections");
  try {
    location.hash = "#/models";
    await wait(() => action(row("Studio Router"), "Add model"), "saved account action");
    start("Grok");
    expect(!find("effort").querySelector('[value="max"]'), "Grok allowed max");
    cancel();
    start("Direct");
    expect(find("id").value === "deepseek-v4-pro" && find("id").options.length === 2, "DeepSeek picker");
    expect(Array.from(find("effort").options, option => option.value).join() === "auto,low,high,max", "DeepSeek effort");
    cancel();
    start("Lab");
    expect(find("effort").options.length === 6 && !find("id").value, "local model options");
    cancel();
    start("Hosted");
    expect(!find("effort"), "hosted effort override");
    enter("id", "sample/new");
    enter("label", "Test");
    cancel();
    expect(!writes.length, "cancellation saved a model");
    start("Studio Router");
    enter("id", "https://openrouter.ai/demo/quick?reasoningEffort=max");
    enter("label", "Personal");
    expect(find("id").value === preset.model && find("effort").value === "max", "link and effort");
    find("save").click();
    await wait(() => dialog()?.innerText.includes("name is taken"), "duplicate label recovery");
    enter("label", preset.label);
    find("save").click();
    await wait(() => action(row(preset.label), "Remove model"), "updated model actions");
    expect(row(preset.label).dataset.modelAccount === source && row(preset.label).previousElementSibling === row("Studio Router"),
      "model misplaced or unrelated");
    expect(row(preset.label).innerText.includes("Via Studio Router") && !action(row(preset.label), "Add model") &&
      !action(row(preset.label), "Check") && !action(row(preset.label), "Reconnect"), "model acted as a credential");
    expect(writes.length === 2 && writes.every(x => x.method === "POST" && x.path === models) &&
      JSON.stringify(writes[1].body) === JSON.stringify(preset), "unexpected request fields");
    const report = await settings();
    const child = report.model_connections.find(r => r.label === preset.label);
    expect(child.account_id === source && child.account_label === "Studio Router", "lost Chat source");
    expect(JSON.stringify(report.default_harnesses) === JSON.stringify(seed.default_harnesses), "default changed on save");
    const childRoute = (await request(api)).routes.find(r => r.connection_id === child.id);
    expect(childRoute.account_id === source && !childRoute.can_add_model, "model can create accounts");
    const work = (await request("/api/local/presets")).presets.find(r => r.label === preset.label);
    expect(work?.account_id === source && work?.account_label === "Studio Router", "lost Work source");
    expect((await request(provider + "/" + childRoute.id + "/models", preset, 409)).code === "account_unavailable",
      "accepted nested account");
    expect((await request(provider + "/" + source, undefined, 409, "DELETE")).code === "models_attached", "parent removed");
    action(row("Studio Router"), "Remove").click();
    expect(action(dialog(), "Close") && !action(dialog(), "Remove"), "destructive action on parent");
    action(dialog(), "Close").click();
    start("Studio Router");
    enter("id", preset.model);
    enter("effort", preset.reasoning_effort);
    enter("label", "Studio fast");
    find("save").click();
    await wait(() => dialog()?.innerText.includes("already saved"), "duplicate model recovery");
    cancel();
    start("Personal");
    enter("id", preset.model);
    enter("effort", preset.reasoning_effort);
    enter("label", "Personal quick");
    find("save").click();
    await wait(() => action(row("Personal quick"), "Remove model"), "same model on a second account");
    expect(writes.at(-1).path === provider + "/" + other.id.slice("shared:".length) + "/models", "wrong second account");
    action(row(preset.label), "Make default").click();
    await wait(() => row(preset.label)?.classList.contains("is-default"), "default after switch");
    action(row("Personal quick"), "Remove model").click();
    expect(dialog().innerText.includes("Personal and its other models"), "ambiguous removal");
    action(dialog(), "Remove model").click();
    await wait(() => !row("Personal quick") && action(row("Personal"), "Add model"), "model-only deletion");
    const left = await settings();
    for (const key of ["eva", "omp", "pi", "freehand"]) {
      expect(left.default_harnesses[key]?.connection_id === child.id, "default lost on " + key);
    }
    const before = writes.length;
    for (const label of ["Free router", "Free example"]) {
      start(label);
      enter("id", "demo/paid");
      enter("label", "Free choice");
      find("save").click();
      expect(dialog().innerText.includes("ending in :free") && writes.length === before, "tried to send a paid choice");
      if (label === "Free router") cancel();
    }
    enter("id", "openrouter/free");
    find("save").click();
    await wait(() => action(row("Free choice"), "Remove model"), "allowed free model");
    start("Free router");
    enter("id", "demo/fast:free");
    enter("label", "Fast free");
    find("save").click();
    await wait(() => action(row("Fast free"), "Remove model"), "allowed free suffix");
    start("Lab");
    await request(provider + "/" + local.id, undefined, 200, "DELETE");
    enter("id", "sample/test");
    enter("label", "Removed source");
    find("save").click();
    await wait(() => !dialog() && !row("Lab") && row("Studio Router"), "refresh after account disappeared");
    expect(!row("Removed source") && !unexpected.length, "saved to another account or external request");
    expect(document.documentElement.scrollWidth <= innerWidth + 1, "model list overflows");
    const count = writes.length;
    const select = (id, value) => {
      const field = document.getElementById(id);
      expect([...field.options].some(o => o.value === value && !o.disabled), "missing account choice in " + id);
      field.value = value;
      field.dispatchEvent(new Event("change", { bubbles: true }));
    };
    const pick = async id => {
      const choices = () => document.getElementById(id);
      const hint = () => document.getElementById(id + "-hint");
      await wait(() => choices() && [...choices().options].some(o => o.value === child.id &&
        o.textContent.includes("Studio Router")), "saved model source in " + id);
      select(id, "shared:" + source);
      await wait(() => choices()?.value === "shared:" + source, "parent account in " + id);
      select(id, child.id);
      await wait(() => choices()?.value === child.id && hint()?.textContent.includes("via Studio Router") &&
        hint().textContent.includes("max"), "child model in " + id);
    };
    location.hash = "#/chat";
    await wait(() => document.querySelector('#chat-composer-engine option[value="omp"]'), "Chat picker");
    select("chat-composer-engine", "omp");
    await pick("chat-model-connection");
    location.hash = "#/work";
    const project = '[data-work-launcher="p_notes"]';
    await wait(() => document.querySelector(project), "Work project");
    document.querySelector(project).click();
    const agent = 'dialog[data-work-dialog="launcher"] [data-harness="omp"]';
    await wait(() => document.querySelector(agent), "Work agent");
    document.querySelector(agent).click();
    await pick("work-launch-connection");
    expect(count === writes.length && !unexpected.length, "selecting a model sent a request");
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
