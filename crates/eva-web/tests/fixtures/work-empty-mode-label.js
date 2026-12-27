// A Work project whose saved trust_mode is empty shows Smart (even if a server still lists the model
// in untested_models), never falling back to "Accept edits" or "Ask for changes".
(async () => {
  const q = sel => document.querySelector(sel);
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const until = performance.now() + 8000;
    while (!probe()) {
      check(performance.now() < until, why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    return probe();
  };
  const prior = window.fetch;
  window.fetch = async (path, opts = {}) => {
    const url = new URL(path, location.href);
    check(url.origin === location.origin, "external request");
    const res = await prior(path, opts);
    if (url.pathname === "/api/local/work-sessions" && (opts.method || "GET") === "GET") {
      const data = await res.json();
      for (const p of data.projects || []) {
        if (p.id === "p_notes") {
          p.last_profile = { project_id: "p_notes", harness: "eva", preset: "lane:demo", native_tools: true, trust_mode: "", advisor: false, worktree: false };
        }
        if (p.id === "p_web") {
          p.last_profile = { project_id: "p_web", harness: "eva", preset: "lane:untested", native_tools: true, trust_mode: "", advisor: false, worktree: false };
        }
      }
      return Response.json(data);
    }
    if (url.pathname === "/api/local/presets" && (opts.method || "GET") === "GET") {
      const data = await res.json();
      data.native_work_tools = true;
      data.untested_models = ["lane:untested"];
      data.presets.push(
        { id: "eva:lane:demo", source: "eva_lane", name: "lane:demo", harness: "eva", label: "Demo", ready: true },
        { id: "eva:lane:untested", source: "eva_lane", name: "lane:untested", harness: "eva", label: "Untested", ready: true },
      );
      return Response.json(data);
    }
    return res;
  };
  try {
    location.hash = "#/work";
    const notesRow = await wait(() => q('.work-project-row[data-project-id="p_notes"]'), "notes row");
    const webRow = await wait(() => q('.work-project-row[data-project-id="p_web"]'), "web row");
    const notesStart = await wait(() => q('[data-work-start="p_notes"]'), "notes Start now");
    const webStart = await wait(() => q('[data-work-start="p_web"]'), "web Start now");

    check(notesRow.innerText.includes("Project tools · Smart") && !notesRow.innerText.includes("Ask for changes"),
      "tested project line: " + notesRow.innerText);
    check(notesStart.title.includes("Smart") && !notesStart.title.includes("Ask for changes"),
      "tested Start now title: " + notesStart.title);

    check(webRow.innerText.includes("Project tools · Smart") && !webRow.innerText.includes("Accept edits") && !webRow.innerText.includes("Ask for changes"),
      "untested project line: " + webRow.innerText);
    check(webStart.title.includes("Smart") && !webStart.title.includes("Accept edits") && !webStart.title.includes("Ask for changes"),
      "untested Start now title: " + webStart.title);
    return "ok";
  } finally {
    window.fetch = prior;
  }
})()
