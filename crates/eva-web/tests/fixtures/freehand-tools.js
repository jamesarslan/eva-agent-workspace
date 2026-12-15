// Check both owner controls. The installer response is local and writes no files.
(async () => {
  const { freeHandTools } = await import("/ui/agent-setup.js");
  const { currentSessionRevision } = await import("/ui/api.js");
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const fetchOriginal = window.fetch;
  let finish;
  const calls = [];
  window.fetch = async (url, opts = {}) => {
    const { pathname, origin } = new URL(url, location.href);
    check(origin === location.origin, "external network");
    if (pathname.endsWith("/install-batteries")) {
      check(opts.method === "POST", "installer should be an explicit action");
      calls.push({ path: pathname, body: JSON.parse(opts.body) });
      if (calls.length > 1) await new Promise(resolve => { finish = resolve; });
      return Response.json({ ok: true, written_count: calls.length > 1 ? 8 : 0,
        updated_count: 1, unchanged_count: 10, config_updated: false, trusted_paths_added: 0 });
    }
    return fetchOriginal.call(window, url, opts);
  };
  const open = async id => {
    await wait(() => $(id), "no FreeHand tools at " + id);
    const root = $(id).closest("details");
    check(!root.open && root.querySelector("summary").textContent === "FreeHand tools", "unexpected setup");
    const outer = root.parentElement.closest("details");
    if (outer) outer.open = true;
    root.open = true;
    check(root.textContent.includes("six skills") && root.textContent.includes("five commands") &&
      $(id).textContent === "Install or update", "scope unclear");
    check($(id).offsetWidth && document.documentElement.scrollWidth <= innerWidth + 1, "control clipped");
  };
  try {
    const freehand = { id:"freehand", available:true };
    for (const settings of [{}, { harnesses:[{...freehand,available:false,ready:true}] },
      { available_agents:[freehand], agent_setup:{os:"windows"} }]) {
      check(!freeHandTools({ settings }), "unavailable action");
    }
    $("#settings-cat-models").click();
    const settings = "#settings-freehand-install-batteries";
    const models = "#models-install-batteries-btn";
    await open(settings);
    check(!calls.length, "settings wrote on open");
    $(settings).click();
    await wait(() => $(settings)?.closest("details").textContent.includes("10 unchanged."), "settings did not show update counts");
    check($(settings).closest("details").textContent.includes("No project access added."), "unexplained trust");
    check(calls.length === 1 && calls[0].path === "/api/local/freehand/install-batteries" &&
      !Object.keys(calls[0].body).length, "unexpected settings install");
    location.hash = "#/models?tab=agents";
    await open(models);
    check(calls.length === 1, "models wrote on open");
    const old = $(models);
    old.click();
    old.click();
    await wait(() => finish && $(models)?.disabled, "models action not busy");
    check(calls.length === 2 && calls[1].path === "/api/local/harnesses/install-batteries" &&
      JSON.stringify(calls[1].body) === JSON.stringify({harness:"freehand"}), "unexpected models install");
    const revision = currentSessionRevision();
    $("#signout-btn").click();
    await wait(() => revision !== currentSessionRevision(), "sign out did not end session");
    finish();
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    check(!document.body.innerText.includes("8 added") && calls.length === 2, "late update appeared on sign out");
    return "ok";
  } catch (e) {
    return e.message;
  } finally { finish?.(); window.fetch = fetchOriginal; }
})()
