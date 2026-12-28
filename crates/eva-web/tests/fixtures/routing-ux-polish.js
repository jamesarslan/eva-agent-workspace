// End-to-end: the default models, another main model for one OpenRouter account
// (PATCH /api/local/model-router/provider/{id}), model and effort in Chat, and the
// model, the effort and the Turbo status when a Work session starts.
(async () => {
  const expect = (ok, reason) => { if (!ok) throw new Error(reason); };
  const wait = async (probe, reason) => {
    // The limit only ends a check that never comes true. A busy computer may take long for one step.
    const until = performance.now() + 30000;
    while (!probe()) {
      if (performance.now() > until) throw new Error("Missing " + reason);
      await new Promise((resolve) => requestAnimationFrame(resolve));
    }
  };
  const request = async (path, body, status = 200, method = body ? "POST" : "GET") => {
    const res = await fetch(path, {
      method,
      headers: body ? { "Content-Type": "application/json" } : {},
      body: body ? JSON.stringify(body) : undefined,
    });
    expect(res.status === status, path + " returned " + res.status);
    return res.json();
  };
  const row = (label) => document.querySelector('.model-account-row[aria-label="' + label + '"]');
  const action = (root, label) =>
    Array.from(root?.querySelectorAll("button") || []).find((el) => el.textContent === label && !el.disabled);
  const noOverflow = (where) => {
    expect(document.documentElement.scrollWidth <= innerWidth + 1, "horizontal overflow on " + where);
  };
  const setSelect = (id, value) => {
    const el = document.getElementById(id);
    expect(el, "missing select #" + id);
    el.value = value;
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };

  // Seed an OpenRouter account saved with openrouter/free (simulating a free-default federated sign-in).
  const freeAcc = await request("/api/preview/openrouter-account", {
    label: "Federated Router",
    model: "openrouter/free",
    reasoning_effort: "auto",
    set_default: true,
  }, 201);
  expect(freeAcc.id && freeAcc.id.startsWith("shared:"), "seeded openrouter account");

  // 1. Models: the two defaults, the sign-ins found here, and another model for one account.
  location.hash = "#/models";
  await wait(() => document.querySelector("#models-defaults") && action(row("Federated Router"), "Edit models"), "default models and accounts");
  const defaults = document.querySelector("#models-defaults");
  expect(/Chats/.test(defaults.innerText) && /Work sessions/.test(defaults.innerText), "scope of model defaults: " + defaults.innerText);
  expect(defaults.querySelectorAll(".model-trigger.is-wide").length === 2, "Chat and Work defaults");
  // The default and what can be done with the account come from two more answers of the server.
  await wait(() => row("Federated Router").matches(".is-default") && action(row("Federated Router"), "Change main model"),
    "the row of the default account with its actions");
  expect(document.querySelectorAll(".model-account-row.is-default").length === 1 &&
    row("Federated Router").innerText.includes("Default for chats"), "one account is the default, and its row says so");
  expect(row("Federated Router").innerText.includes("Free models only"), "free model guidance");
  noOverflow("models hub");

  // The default changes in one step, for Chat and Work apart. Agents found here are in the menu, too.
  await menuKit.open("models-default-chat");
  expect(menuKit.menu("models-default-chat").innerText.includes("runs in Claude Code"), "detected CLI entry");
  document.getElementById("models-default-chat").click();
  await menuKit.level("models-default-work", "GPT-5", "High");
  await wait(() => menuKit.shown("models-default-work") === "GPT-5 · High", "the default for Work: " + menuKit.shown("models-default-work"));
  expect(!menuKit.shown("models-default-chat").includes("GPT-5"), "the default for Work changed the one for Chat");
  const program = place => document.getElementById("models-default-" + place).closest(".models-default").querySelector(".row-meta").textContent;
  expect(program("chat").includes("Eva Native") && program("work").includes("OMP"), "unclear programs: " + [program("chat"), program("work")]);

  // Open Change model dialog and unlock from openrouter/free -> openrouter/auto (xhigh) via PATCH.
  const manage = row("Federated Router").querySelector(".model-account-manage");
  expect(manage && !manage.open, "secondary actions should start closed");
  manage.querySelector("summary").click();
  expect(manage.open, "account actions unavailable");
  action(row("Federated Router"), "Change main model").click();
  await wait(() => document.querySelector("#account-change-model-dialog[open]"), "change model dialog");
  const changeDlg = document.querySelector("#account-change-model-dialog[open]");
  expect(changeDlg.scrollWidth <= changeDlg.clientWidth + 1, "change model dialog overflow");
  const quickAuto = action(changeDlg, "Switch to openrouter/auto");
  expect(quickAuto, "1-click switch to openrouter/auto button");
  quickAuto.click();
  expect(document.getElementById("account-change-id").value === "openrouter/auto", "quick auto filled model");
  setSelect("account-change-effort", "xhigh");
  document.getElementById("account-change-save").click();
  const saved = async () => (await request("/api/local/model-connections")).model_connections.find(a => a.id === freeAcc.id);
  await wait(() => !document.querySelector("#account-change-model-dialog[open]"), "account updated via PATCH");
  const now = await saved();
  expect(now.model === "openrouter/auto" && now.reasoning_effort === "xhigh", "wrong main model: " + JSON.stringify(now));

  // The account is no longer limited to free models.
  // The list of models and the row of the account come from two answers of the server.
  await wait(() => /of 24\d models on/.test(row("Federated Router")?.innerText) &&
    !row("Federated Router").innerText.includes("Free models only"), "the full list without the free hint after the change");
  action(row("Federated Router"), "Edit models").click();
  await wait(() => document.querySelector("#model-edit[open] [data-model]"), "the models of the account");
  const button = (id, text) => [...document.querySelectorAll("#" + id + " button")].find(el => el.textContent.trim() === text);
  button("model-edit", "Add custom model…").click();
  await wait(() => document.querySelector("#model-add[open] #model-add-account"), "add custom model");
  const added = document.getElementById("model-add-id");
  added.value = "demo/pro";
  added.dispatchEvent(new Event("input", { bubbles: true }));
  button("model-add", "Add model").click();
  await wait(() => document.querySelector('#model-edit[open] [data-model="demo/pro"]')?.checked, "a model that costs money, added after the change");
  button("model-edit", "Done").click();
  noOverflow("models hub after unlock");

  // 2. Chat: OMP's own models with their level, and the way back to Eva Native.
  location.hash = "#/chat";
  await wait(() => document.getElementById("chat-model-picker"), "chat model button");
  await menuKit.level("chat-model-picker", "GPT-5", "High");
  await wait(() => menuKit.shown("chat-model-picker") === "GPT-5 · High", "selected OMP chat model");
  expect(boxKit.agent() === "omp" && !boxKit.account(), "OMP kept another account");
  noOverflow("chat OMP model");
  await menuKit.pick("chat-model-picker", "Auto", freeAcc.id);
  await wait(() => boxKit.agent() === "harness", "chat Eva Native");
  expect(menuKit.shown("chat-model-picker") === "Auto · Extra high", "wrong model or level: " + menuKit.shown("chat-model-picker"));
  noOverflow("chat Eva Native");

  // 3. Work Launcher: side-by-side Model / preset + Thinking effort, real OMP default model,
  // frictionless switch from API account to direct OMP model, and the warning of "Allow everything".
  await request("/api/preview/work-level", { level: "turbo" }, 200, "POST");
  location.hash = "#/work";
  await wait(() => document.querySelector('[data-work-launcher="p_notes"]'), "work project card");
  document.querySelector('[data-work-launcher="p_notes"]').click();
  await wait(() => document.querySelector('dialog[data-work-dialog="launcher"] [data-harness="omp"]'), "work launcher");
  const dlg = document.querySelector('dialog[data-work-dialog="launcher"]');
  dlg.querySelector('[data-harness="omp"]').click();
  await wait(() => dlg.querySelector("#work-launch-preset") && dlg.querySelector("#work-launch-thinking"), "side-by-side model and effort");

  // Frictionless switch: pin a shared API connection, then pick a direct OMP model -> clears connection!
  await wait(
    () => dlg.querySelector('#work-launch-connection option[value="' + freeAcc.id + '"]'),
    "shared account option in work launcher",
  );
  setSelect("work-launch-connection", freeAcc.id);
  await wait(() => dlg.querySelector("#work-launch-connection")?.value === freeAcc.id, "pinned shared account");
  setSelect("work-launch-preset", "openai/gpt-5");
  await wait(
    () => dlg.querySelector("#work-launch-connection")?.value === "" &&
      dlg.querySelector("#work-launch-preset")?.value === "openai/gpt-5",
    "direct OMP model cleared pinned connection",
  );
  expect(!dlg.querySelector("#work-launch-thinking").disabled, "thinking effort enabled on OMP model");
  setSelect("work-launch-thinking", "xhigh");
  expect(dlg.querySelector("#work-launch-thinking").value === "xhigh", "work launcher thinking set to xhigh");

  // Verify OMP default option names the real underlying model (claude-sonnet-4) and keeps thinking enabled.
  setSelect("work-launch-preset", "default");
  const defOpt = Array.from(dlg.querySelectorAll("#work-launch-preset option")).find((o) => o.value === "default");
  expect(defOpt && defOpt.textContent.includes("claude-sonnet-4"), "OMP default shows real model: " + defOpt?.textContent);
  expect(!dlg.querySelector(".work-thinking-field").hidden, "thinking effort stays available on OMP default");

  // "Allow everything" shows its warning, and the level of the computer keeps its exact name.
  await wait(() => dlg.querySelector(".work-everything:not([hidden]) input"), "the choice that allows everything");
  dlg.querySelector(".work-everything input").click();
  // The button says "Checking setup…" until Eva has looked at this computer.
  await wait(() => dlg.querySelector("[data-launcher-submit]").textContent === "Start with everything allowed", "the button that starts with everything allowed");
  expect(dlg.querySelectorAll(".work-launch-footer input[data-box]").length === 2, "warning with two boxes");
  expect(dlg.querySelector("#work-launch-level").textContent === "Level: Turbo", "exact level label preserved");
  expect(dlg.scrollWidth <= dlg.clientWidth + 1, "work launcher dialog overflow");
  noOverflow("work launcher");
  return "ok";
})()
