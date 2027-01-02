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
  const select = (id, value) => {
    const field = q("#work-launch-" + id);
    expect([...field.options].some(o => o.value === value && !o.disabled), "no option " + value);
    field.value = value;
    field.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const prior = window.fetch;
  const creates = [];
  let release;
  let inventories = 0;
  const gate = new Promise(resolve => { release = resolve; });
  const primary = "openai/gpt-5";
  window.fetch = async (path, opts = {}) => {
    const url = new URL(path, location.href);
    expect(url.origin === location.origin, "external request");
    if (url.pathname === "/api/local/presets") {
      inventories++;
      await gate;
      const report = await (await prior(path, opts)).json();
      const fast = report.presets.find(p => p.harness === "omp" && p.name === "fast");
      fast.model += ":low";
      return Response.json(report);
    }
    if (url.pathname === "/api/local/work-sessions/omp-plugins") {
      return Response.json({
        accounts: [{ id: "account-0", label: "Studio", service: "demo", tools: ["inspect_4"] }],
        revision: "ok", saved: [{ account_id: "account-0", tools: ["inspect_4"] }],
      });
    }
    if (url.pathname === "/api/local/work-sessions" && opts.method === "POST") {
      creates.push(JSON.parse(opts.body));
      return new Response(JSON.stringify({ error: "Review this session again." }),
        { status: 409, headers: { "Content-Type": "application/json" } });
    }
    return prior(path, opts);
  };
  location.hash = "#/work";
  const start = await wait(() => q('[data-work-launcher="p_notes"]'), "slow inventory blocked Work");
  start.click();
  const draft = await wait(() => q("#work-launch-prompt"), "Start must open a review");
  const submit = q("[data-launcher-submit]");
  expect(submit.disabled && !creates.length, "can submit before checking the catalog");
  expect(!q("#work-launch-preset") && !q("#work-launch-connection"),
    "offered a guessed model or an incomplete account list before the catalog arrived");
  expect(submit.getAttribute("aria-busy") === "true" && submit.textContent === "Checking setup…", "no progress while checking");
  submit.click();
  expect(!creates.length, "started without checking the catalog");
  draft.value = "Keep the draft with this folder.";
  draft.dispatchEvent(new Event("input", { bubbles: true }));
  release();
  await wait(() => q('#work-launch-preset option[value="fast"]') && !submit.disabled, "missing OMP choices");
  expect(submit.getAttribute("aria-busy") === "false", "launch still busy after the catalog arrived");
  expect(inventories === 1 && draft.isConnected && draft.value.startsWith("Keep"), "late inventory reset the editor");
  select("preset", "fast");
  const description = q("#work-launch-preset-uses").textContent;
  expect(description.includes("low thinking") && !description.includes(":low"), "duplicate effort in model name");
  expect(!menuKit.shown("work-launch-pick").includes(":low") && menuKit.shown("work-launch-pick").endsWith(" · Low"),
    "the model button lost or repeated the preset level: " + menuKit.shown("work-launch-pick"));
  select("model", primary);
  select("thinking", "medium");
  expect(q("#work-launch-preset").value === "fast", "primary change replaced the preset");
  const reset = q(".work-primary-field .work-field-head button");
  expect(!reset.hidden, "missing reset");
  reset.click();
  expect(!q("#work-launch-model").value && !q("#work-launch-thinking").value, "reset lost inheritance");
  select("model", primary);
  select("thinking", "medium");
  submit.click();
  await wait(() => q("[data-launcher-error]")?.textContent.includes("Review this session"), "review error missing");
  const body = creates[0];
  expect(creates.length === 1 && body.preset === "fast" && body.harness === "omp" && body.project_id === "p_notes" &&
    body.omp_primary?.selector === primary && body.omp_primary.effort === "medium", "wrong session override");
  expect(draft.isConnected && draft.value.startsWith("Keep") && q("#work-launch-model").value === primary,
    "a rejected launch lost the chosen model or draft");
  const remember = q("#work-launch-remember");
  expect(remember && !remember.checked && !remember.disabled && body.session_only === true, "saved a launch without permission");
  expect(remember.closest("label").innerText.includes("This session only"), "unclear scope");
  const plugins = q("#work-launch-plugins");
  const apply = async () => {
    expect(!plugins.hidden, "missing project tools");
    plugins.querySelector("summary").click();
    const input = await wait(() => plugins.querySelector('input[value="inspect_4"]'), "missing plugin tool");
    expect(!input.checked, "saved list enabled without review");
    expect(plugins.innerText.includes(primary), "missing model pin");
    const use = [...plugins.querySelectorAll("button")].find(b => b.textContent === "Use saved list · 1");
    expect(use && !use.hidden, "missing saved list");
    use.click();
    expect(input.checked, "saved choice not applied");
  };
  await apply();
  select("thinking", "high");
  // The pick stays, but it cannot be used or left out before Eva checks it for the new choice.
  expect(!plugins.open && !plugins.querySelector("input[type=checkbox]") && submit.disabled, "changed effort used old tools");
  submit.click();
  await wait(() => plugins.querySelector('input[value="inspect_4"]')?.checked && !submit.disabled, "tools checked again");
  expect(creates.length === 1, "started without the picked tool");
  submit.click();
  await wait(() => creates.length === 2 && !submit.disabled, "launch with tools missing");
  const pinned = creates[1];
  expect(pinned.session_only === true && pinned.trust_mode === body.trust_mode, "one session changed access");
  expect(pinned.harness === "omp" && pinned.preset === "fast" && pinned.model_connection === "" &&
    pinned.omp_primary?.selector === primary && pinned.omp_primary.effort === "high" && pinned.omp_tool_model === primary &&
    pinned.omp_plugins?.[0]?.account_id === "account-0" && pinned.omp_plugins[0].tools.join() === "inspect_4",
    "tool launch did not pin the reviewed model");
  remember.click();
  expect(submit.textContent === "Start and save settings", "save not disclosed at launch");
  submit.click();
  await wait(() => creates.length === 3 && !submit.disabled, "explicit save");
  expect(!("session_only" in creates[2]) && creates[2].trust_mode === body.trust_mode, "project opt-in lost or changed access");
  q("#work-trust-strict").click();
  expect(!remember.checked && submit.textContent === "Start session", "opt-in followed an access change");
  return "ok";
})();
