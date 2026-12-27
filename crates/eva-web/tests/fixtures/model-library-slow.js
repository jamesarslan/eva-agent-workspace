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
  const report = await (await prior("/api/local/model-router")).json();
  const json = body => new Response(JSON.stringify(body), { headers: { "Content-Type": "application/json" } });
  let release, libraryHeader = "", calls = 0;
  const gate = new Promise(resolve => { release = resolve; });
  window.fetch = async (path, opts = {}) => {
    if (path === "/api/local/presets") {
      const presets = await (await prior(path, opts)).json();
      return json({ ...presets, catalog: report.catalog });
    }
    if (path !== "/api/local/model-router") return prior(path, opts);
    calls++;
    libraryHeader = new Headers(opts.headers).get("X-Eva-Model-View");
    await gate;
    const example = report.catalog.find(r => r.kind === "omp_model");
    report.catalog.push({ ...example, model_label: "Late result", selector: "demo/late" });
    return json(report);
  };
  location.hash = "#/models?tab=library";
  const search = await wait(() => q("#models-search"), "slow account lookup blocked search");
  search.focus();
  search.value = "Late result";
  search.dispatchEvent(new Event("input", { bubbles: true }));
  search.setSelectionRange(2, 5);
  expect(!q(".library-item"), "unexpected result before release");
  release();
  await wait(() => q(".library-item")?.innerText.includes("Late result"), "missing late results");
  const field = q("#models-search");
  expect(calls === 1 && libraryHeader === "library", "duplicate or full discovery on the library page");
  expect(field === document.activeElement && field.selectionStart === 2 && field.selectionEnd === 5 &&
    field.value === "Late result", "lost focus, selection or filter on refresh");
  return "ok";
})();
