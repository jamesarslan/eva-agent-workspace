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
  const pick = async (name, value) => {
    const field = "#chat-" + name;
    await wait(() => q(field + ' option[value="' + value + '"]'), "missing " + name + " " + value);
    q(field).value = value;
    q(field).dispatchEvent(new Event("change", { bubbles: true }));
  };
  const prior = window.fetch;
  let sends = 0;
  window.fetch = (input, options = {}) => {
    const url = new URL(input, location.href);
    expect(url.origin === location.origin, "external request");
    if (options.method === "POST" && /\/(chat\/stream|threads|work-sessions)$/.test(url.pathname)) sends++;
    return prior(input, options);
  };
  location.hash = "#/";
  const draft = () => q("#chat-input");
  await wait(draft, "no chat");
  if (innerWidth > 1000) {
    const divider = q(".chat-divider");
    const width = () => q(".chat-sidebar").getBoundingClientRect().width;
    const before = width();
    const key = value => divider.dispatchEvent(new KeyboardEvent("keydown", { key: value, bubbles: true }));
    key("ArrowRight");
    expect(width() > before, "thread width did not change");
    key("Enter");
    expect(Math.abs(width() - before) < 1, "thread width did not reset");
  }
  await pick("composer-project", "p_notes");
  const access = () => q(".chat-project-access")?.textContent || "";
  await wait(() => access().includes("Read-only"), "no read-only summary");
  await pick("composer-mode", "freeform");
  await wait(() => access().includes("approval"), "missing access notice");
  const task = "Check the folder.";
  draft().value = task;
  draft().dispatchEvent(new Event("input", { bubbles: true }));
  const toggle = name => q('[data-chat-keyword="' + name + '"]').click();
  toggle("orchestrate");
  toggle("ultrathink");
  expect(draft().value === "ultrathink orchestrate " + task && !sends, "changed or sent the draft");
  toggle("orchestrate");
  toggle("ultrathink");
  expect(draft().value === task, "shortcut is irreversible");
  await pick("composer-mode", "plan");
  await wait(() => access().includes("Read-only"), "editing remained on in Plan");
  await pick("composer-engine", "omp");
  expect(!q(".chat-native-bar"), "Native controls leaked to OMP");
  const model = "openai/gpt-5";
  await pick("omp-model", model);
  await pick("omp-thinking", "high");
  await wait(() => q("#chat-send-btn:not(:disabled)"), "Chat target isn't ready");
  q("#chat-open-work").click();
  await wait(() => q("#work-launch-model") && !q("[data-launcher-submit]").disabled, "could not review in Work");
  expect(!sends && q("#work-launch-prompt").value === task && q("#work-launch-project").value === "p_notes" &&
    q("#work-launch-model").value === model && q("#work-launch-thinking").value === "high", "lost Chat model or draft");
  return "ok";
})();
