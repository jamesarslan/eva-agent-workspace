// End-to-end verification of categorized model routing, Active Right Now banner,
// OpenRouter Change Model unlock (PATCH /api/local/model-router/provider/{id}),
// Chat inline model + effort rail, and Work launcher model/effort + Turbo status.
(async () => {
  const expect = (ok, reason) => { if (!ok) throw new Error(reason); };
  const wait = async (probe, reason) => {
    const until = performance.now() + 6000;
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

  // 1. Models Hub: Active Right Now banner, Detected Subscriptions, and Change Model unlock.
  location.hash = "#/models";
  await wait(() => document.querySelector("#models-active-summary") && action(row("Federated Router"), "Change model"), "Models hub banner and Change model");
  const banner = document.querySelector("#models-active-summary");
  expect(/New chats/.test(banner.innerText) && /New projects/.test(banner.innerText), "scope of model defaults: " + banner.innerText);
  expect(banner.querySelectorAll("[data-active-slot]").length === 2, "Chat and Work defaults");
  expect(banner.querySelector("#models-quick-default-select"), "quick default switcher");
  expect(document.querySelector("#models-detected-subscriptions"), "detected subscriptions panel");
  expect(document.querySelector("#models-detected-subscriptions").innerText.includes("Claude Code"), "detected CLI entry");
  expect(row("Federated Router").innerText.includes("Free model selected"), "free model guidance");
  noOverflow("models hub");

  // Open Change model dialog and unlock from openrouter/free -> openrouter/auto (xhigh) via PATCH.
  const manage = row("Federated Router").querySelector(".model-account-manage");
  expect(manage && !manage.open, "secondary actions should start closed");
  manage.querySelector("summary").click();
  expect(manage.open, "account actions unavailable");
  action(row("Federated Router"), "Change model").click();
  await wait(() => document.querySelector("#account-change-model-dialog[open]"), "change model dialog");
  const changeDlg = document.querySelector("#account-change-model-dialog[open]");
  expect(changeDlg.scrollWidth <= changeDlg.clientWidth + 1, "change model dialog overflow");
  const quickAuto = action(changeDlg, "Switch to openrouter/auto");
  expect(quickAuto, "1-click switch to openrouter/auto button");
  quickAuto.click();
  expect(document.getElementById("account-change-id").value === "openrouter/auto", "quick auto filled model");
  setSelect("account-change-effort", "xhigh");
  document.getElementById("account-change-save").click();
  await wait(
    () => !document.querySelector("#account-change-model-dialog[open]") &&
      row("Federated Router")?.innerText.includes("openrouter/auto") &&
      row("Federated Router")?.innerText.includes("xhigh"),
    "account updated via PATCH",
  );
  expect(!row("Federated Router").innerText.includes("Free model selected"), "free hint cleared after upgrade");

  // Verify non-free Add model is now unlocked on that account!
  action(row("Federated Router"), "Add model").click();
  await wait(() => document.querySelector(".model-account-dialog[open]"), "add model dialog after unlock");
  const addId = document.getElementById("account-model-id");
  const addLabel = document.getElementById("account-model-label");
  addId.value = "demo/pro";
  addId.dispatchEvent(new Event("input", { bubbles: true }));
  addLabel.value = "Federated Pro";
  addLabel.dispatchEvent(new Event("input", { bubbles: true }));
  document.getElementById("account-model-save").click();
  await wait(() => action(row("Federated Pro"), "Remove model"), "non-free child model saved after unlock");
  noOverflow("models hub after unlock");

  // 2. Chat Composer: categorized inline OMP model + thinking effort rail & no opaque "Agent default".
  location.hash = "#/chat";
  await wait(() => document.querySelector('#chat-composer-engine option[value="omp"]'), "chat engine picker");
  setSelect("chat-composer-engine", "omp");
  await wait(() => document.getElementById("chat-model-connection"), "chat account select");
  // Switch from pinned shared account to OMP subscription models (empty connection value).
  setSelect("chat-model-connection", "");
  await wait(() => document.getElementById("chat-omp-model") && document.getElementById("chat-omp-thinking"), "chat OMP model and effort pills");
  const connText = document.querySelector("#chat-model-connection")?.selectedOptions?.[0]?.textContent || "";
  expect(!connText.includes("Agent default") && connText.includes("claude-sonnet-4"), "real OMP model shown instead of Agent default: " + connText);
  setSelect("chat-omp-model", "openai/gpt-5");
  await wait(() => document.getElementById("chat-omp-model")?.value === "openai/gpt-5", "selected OMP chat model");
  setSelect("chat-omp-thinking", "high");
  await wait(() => document.getElementById("chat-omp-thinking")?.value === "high", "selected OMP chat thinking");
  noOverflow("chat OMP model rail");

  // Switch back to Eva Native and verify no overflow.
  setSelect("chat-composer-engine", "harness");
  await wait(() => document.getElementById("chat-composer-engine")?.value === "harness", "chat Eva Native");
  noOverflow("chat Eva Native");

  // 3. Work Launcher: side-by-side Model / preset + Thinking effort, real OMP default model,
  // frictionless switch from API account to direct OMP model, and armed Turbo status indicator.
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

  // Arm Turbo bypass button and verify unmistakable status pill + preserved exact #work-launch-level text.
  const turboBtn = dlg.querySelector("#work-turbo-bypass-btn");
  expect(turboBtn && !dlg.querySelector("#work-turbo-bypass").hidden, "turbo bypass box visible");
  turboBtn.click();
  await wait(
    () => !dlg.querySelector("#work-turbo-status-pill").hidden &&
      dlg.querySelector("#work-turbo-bypass").classList.contains("is-armed"),
    "turbo armed status pill",
  );
  expect(dlg.querySelector("#work-launch-level").textContent === "Level: Turbo", "exact level label preserved");
  expect(dlg.querySelector(".work-access").classList.contains("is-turbo-armed"), "access section marked armed");
  expect(dlg.scrollWidth <= dlg.clientWidth + 1, "work launcher dialog overflow");
  noOverflow("work launcher");
  return "ok";
})()
