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
    const divider = q("#rail-divider");
    const width = () => q("#rail").getBoundingClientRect().width;
    const before = width();
    const key = value => divider.dispatchEvent(new KeyboardEvent("keydown", { key: value, bubbles: true }));
    key("ArrowRight");
    expect(width() > before, "thread width did not change");
    key("Enter");
    expect(Math.abs(width() - before) < 1, "thread width did not reset");
  }
  // Apps and the web follow the mode as well, so a chat without a project has the same choices.
  await boxKit.open("chat-composer-mode");
  for (const mode of ["plan", "strict", "ask", "edits", "smart"]) expect(boxKit.row("chat-composer-mode", mode) && !boxKit.off("chat-composer-mode", mode), "missing mode " + mode + ": " + boxKit.entries("chat-composer-mode"));
  await boxKit.close("chat-composer-mode");
  await boxKit.pick("chat-composer-project", "p_notes");
  // In a project the mode alone decides about changes.
  await boxKit.open("chat-composer-mode");
  for (const mode of ["plan", "strict", "ask", "edits", "smart"]) expect(boxKit.row("chat-composer-mode", mode), "missing mode " + mode + ": " + boxKit.entries("chat-composer-mode"));
  await boxKit.pick("chat-composer-mode", "ask");
  await wait(() => boxKit.value("chat-composer-mode") === "ask", "the mode is not used");
  const task = "Check the folder.";
  draft().value = task;
  draft().dispatchEvent(new Event("input", { bubbles: true }));
  // The helpers stand in the draft as a word that the person sees.
  await boxKit.pick("chat-plus", "helpers");
  await wait(() => boxKit.on("chat-plus", "helpers"), "helpers do not look on");
  expect(draft().value === "orchestrate " + task && !sends, "changed or sent the draft: " + draft().value);
  await boxKit.pick("chat-plus", "helpers");
  await wait(() => !boxKit.on("chat-plus", "helpers"), "helpers do not look off");
  expect(draft().value === task, "shortcut is irreversible");
  await boxKit.pick("chat-plus", "plan");
  await wait(() => boxKit.value("chat-composer-mode") === "plan" && boxKit.on("chat-plus", "plan"), "Plan first is not on");
  await boxKit.close("chat-plus");
  await boxKit.use("omp");
  const plus = await boxKit.list("chat-plus");
  expect(!plus.includes("helpers") && !plus.includes("plan") && !plus.includes("backups"), "Native controls leaked to OMP: " + plus);
  const model = "openai/gpt-5";
  await menuKit.level("chat-model-picker", "GPT-5", "High");
  await wait(() => q("#chat-send-btn:not(:disabled)"), "Chat target isn't ready");
  await boxKit.pick("chat-plus", "work");
  await wait(() => q("#work-launch-model") && !q("[data-launcher-submit]").disabled, "could not review in Work");
  expect(!sends && q("#work-launch-prompt").value === task && q("#work-launch-project").value === "p_notes" &&
    q("#work-launch-model").value === model && q("#work-launch-thinking").value === "high", "lost Chat model or draft");
  return "ok";
})();
