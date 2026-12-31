(async () => {
  const q = sel => document.querySelector(sel);
  const wait = async (probe, reason) => {
    const stop = performance.now() + 6000;
    while (!probe()) {
      if (performance.now() > stop) throw Error(reason);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const writes = [], original = window.fetch;
  window.fetch = (input, init = {}) => {
    const path = new URL(input.url || input, location.href).pathname;
    if (init.method === "POST" && path === "/api/routines/custom") {
      writes.push(JSON.parse(init.body));
      return Response.json({error:"Preview only"},{status:409});
    }
    return original(input, init);
  };
  try {
    location.hash = "#/routines?agent=eva";
    (await wait(() => q("#routine-templates-btn"), "templates")).click();
    (await wait(() => [...document.querySelectorAll(".routine-example")].find(el => el.textContent.includes("Replies for review")), "briefing")).click();
    await wait(() => q("#routine-save-btn"), "editor");
    if (q("#routine-field-sites") || q(".routine-plugins-list input:checked")) throw Error("unexpected access");
    q("#routine-save-btn").click();
    await wait(() => document.body.textContent.includes("Choose an account for this briefing"), "missing account");
    if (writes.length) throw Error("started without a selection");
    q("#routine-save-paused-btn").click();
    await wait(() => writes.length, "paused save");
    const [body] = writes;
    if (writes.length !== 1 || !body.apps_only || body.enabled || body.plugins.length || body.send_result ||
        body.schedule.kind !== "every_hours" || body.schedule.hours !== 2) throw Error("wrong briefing scope " + JSON.stringify(body));
    return "ok";
  } finally { window.fetch = original; }
})();
