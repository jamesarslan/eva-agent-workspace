(async () => {
  const { stopWatch, mountEmbeddedWatch } = await import("/ui/view-watch.js");
  const { projectRows, belongsToProject } = await import("/ui/watch-sources.js");
  const { recordSamples } = await import("/ui/factory-floor.js");
  const host = document.querySelector(".watch-view").parentElement;
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (test, why) => {
    for (let i = 0; i < 80; i++) {
      if (test()) return;
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    throw new Error(why);
  };
  const project = { id: "p", name: "One", folder: "/demo/one" };
  const second = { id: "q", name: "Two", folder: "/demo/two" };
  const task = { id: "one", project_id: "p", title: "Test layout", cwd: project.folder,
    status: "running", harness: "omp", live: true };
  const sessions = [{ ...task, project_id: null, cwd: project.folder + "/components" },
    { ...task, id: "two", title: "Check format", status: "idle" },
    { ...task, id: "shared", title: "Model", harness: "eva" },
    { ...task, id: "three", title: "Second project", project_id: "q", cwd: second.folder },
  ];
  const hub = { projects: [project, second], sessions, progress: { one: { total: 3, done: 1, current: "Check size" } } };
  const sample = { source: "Work", session_id: "one", pid: 112, processes: 2,
    cpu_percent: 124.5, rss_bytes: 32 * 1024 ** 2, gpu_percent: 0 };
  const snapshot = { project: "p", folder: project.folder, supported: true,
    sampled_at: "2026-01-02T03:04:05Z",
    sessions: [{ id: "agent", cwd: project.folder, pid: 456, harness: "codex" }],
    resources: [ sample, { ...sample, session_id: "two", pid: 113, cpu_percent: 0, rss_bytes: 1024 ** 3, gpu_percent: null },
      { ...sample, source: "Outside", session_id: "agent", pid: 456, gpu_percent: 63 },
      { ...sample, source: "Saved", session_id: "archive" } ],
  };
  const parse = change => projectRows(project, hub.projects, hub, {}, { ...snapshot, ...change }, {});
  const nested = { id: "private", folder: project.folder + "/private", shown: false };
  const folderRows = projectRows(project, [...hub.projects, nested], {
    sessions: [sessions[0], ...["/private", "/private/task", "-extra", "/../two"].map((suffix, index) =>
      ({ ...sessions[0], id: "other-" + index, cwd: project.folder + suffix }))],
    progress: { one: { total: 3, done: 4, current: "Invalid" } },
  }, {}, { ...snapshot, sessions: [] }, {});
  check(folderRows.length === 1 && folderRows[0].reading && !folderRows[0].progress, "folder boundaries or invalid progress");
  for (const invalid of [{ project: "q" }, { folder: second.folder }, { supported: false },
    { sampled_at: null }, { resources: [sample, sample] }, { resources: [{ ...sample, pid: -1 }] }]) {
    check(!parse(invalid)[0].reading, "unverified process");
  }
  for (const root of ["C:\\Demo\\One", "\\\\?\\C:\\Demo\\One", "\\\\server\\share\\One"]) {
    const win = { ...project, folder: root };
    const roots = [win, { ...nested, folder: root + "\\nested" }];
    check(belongsToProject(root + "\\src", win, roots), "Windows folder session missing");
    for (const suffix of ["-other", "\\..\\other", "\\nested", "\\nested\\src", "/nested/src"]) {
      check(!belongsToProject(root + suffix, win, roots), "Windows project boundary");
    }
  }
  check(!belongsToProject(project.folder + "\\src", project, [project]), "Unix backslash changed scope");
  const mismatch = parse({ sessions: [{ ...snapshot.sessions[0], pid: 999 }] });
  check(!mismatch.find(s => s.source === "Outside").reading, "reused outside PID");
  const bad = parse({ resources: [{ ...sample, cpu_percent: -1, rss_bytes: "10", gpu_percent: 101 }] })[0].reading;
  check([bad.cpu, bad.memory, bad.gpu].every(v => v == null), "invented counter");
  const series = recordSamples(parse({}), new Map());
  const restarted = parse({ resources: [{ ...sample, pid: 114 }], sampled_at: "2026-01-02T03:04:12Z" });
  check(recordSamples(restarted, series).get("Work:one").length === 1, "history joined two processes");
  const direct = { ...snapshot, work_process_only: true, outside_unavailable: true, sessions: [],
    resources: [{ ...sample, processes: 1, direct_instance: "a1", cpu_percent: 36.5 }] };
  const replaced = { ...direct, sampled_at: "2026-01-02T03:04:12Z",
    resources: [{ ...direct.resources[0], direct_instance: "a2" }] };
  const windowsSeries = recordSamples(parse(direct), new Map());
  check(recordSamples(parse(replaced), windowsSeries).get("Work:one").length === 1, "Windows PID reuse joined two children");
  check(!parse({ ...direct, resources: [sample] })[0].reading, "missing direct process identity");
  let reading = snapshot, previews = 0, writes = 0, onlyWork = false;
  const original = window.fetch;
  const $ = sel => host.querySelector(sel);
  const rows = () => [...host.querySelectorAll(".wf-row")];
  const refresh = () => [...host.querySelectorAll(".wf-bar button")].find(b => b.textContent === "Refresh").click();
  const metric = (id, name) => $('.wf-row[data-row="' + id + '"] [data-metric="' + name + '"]').lastChild.textContent;
  window.fetch = async (input, init) => {
    const url = new URL(input.url || input, location.href);
    if (init?.method && init.method !== "GET") { writes++; return Response.json({}); }
    if (url.pathname === "/api/local/work-sessions") return Response.json(hub);
    if (url.pathname === "/api/local/watch") {
      onlyWork = url.searchParams.get("work_only") === "true";
      return Response.json(reading);
    }
    if (url.pathname === "/api/runs") return Response.json({ runs: [] });
    if (url.pathname === "/api/local/sessions") return Response.json({
      folder: project.folder, sessions: [{ id: "archive", title: "History" }],
    });
    if (url.pathname.endsWith("/events")) {
      return new Response(new ReadableStream({
        start(controller) { init.signal.addEventListener("abort", () => controller.close()); },
      }), { headers: { "Content-Type": "text/event-stream" } });
    }
    if (url.pathname.startsWith("/api/local/work-sessions/")) return Response.json({
      session: sessions.find(s => s.id === url.pathname.split("/").pop()), events: [],
    });
    if (url.pathname.startsWith("/api/local/watch/") || url.pathname.startsWith("/api/local/sessions/")) {
      previews++;
      return Response.json({});
    }
    return original(input, init);
  };
  try {
    mountEmbeddedWatch(host, { projectId: "p" });
    await wait(() => rows().length === 5 && $(".wf-composer input"), "initial rows");
    check(metric("Work:one", "cpu") === "124.5%" && metric("Work:one", "memory") === "32 MiB", "CPU and RSS");
    check(metric("Work:one", "gpu") === "0%" && metric("Outside:agent", "gpu") === "63%", "GPU");
    check(metric("Work:two", "gpu") === "—" && metric("Work:two", "cpu") === "0%", "missing vs zero");
    check(metric("Saved:archive", "cpu") === "—" && metric("Work:shared", "cpu") === "—", "unmeasured rows");
    check($(".wf-readout").textContent.includes("PID 112 · 2 processes"), "sample source");
    check($(".wf-list").innerText.includes("1/3 tasks") && $(".wf-list").innerText.includes("Check size"), "reported task progress");
    const filter = $('.wf-toolbar input[type="search"]');
    for (const value of ["Check size", "components", ""]) {
      filter.value = value;
      filter.dispatchEvent(new Event("input"));
      check(rows().length === (value ? 1 : 5) && rows()[0].dataset.row === "Work:one", "folder or task filter");
    }
    check(document.documentElement.scrollWidth <= innerWidth + 1 &&
      [$(".wf-grid"), $(".wf-list"), ...rows()].every(n => n.scrollWidth <= n.clientWidth + 1), "Watch overflow");
    $(".wf-explain").open = true;
    $(".wf-composer input").value = "Draft";
    reading = { ...snapshot, sampled_at: "2026-01-02T03:04:12Z", resources: [{ ...sample, cpu_percent: 4.5 }, ...snapshot.resources.slice(1)] };
    refresh();
    await wait(() => metric("Work:one", "cpu") === "4.5%", "refresh");
    check($(".wf-readout canvas") && $(".wf-explain").open && $(".wf-composer input").value === "Draft", "refresh lost detail");
    $('.wf-sort[data-metric="memory"]').click();
    check(rows()[0].dataset.row === "Work:two" && rows().at(-1).dataset.row === "Saved:archive", "sort");
    $('.wf-key[data-state="saved"]').click();
    check(rows().length === 1 && rows()[0].dataset.row === "Saved:archive" && !$(".wf-readout"), "saved filter");
    $('.wf-key[data-state=""]').click();
    reading = { ...snapshot, outside_unavailable: true };
    refresh();
    await wait(() => host.textContent.includes("Outside discovery unavailable"), "outside failure");
    check(rows().length === 4 && metric("Work:one", "cpu") === "124.5%", "outside failure hid Work readings");
    $('.wf-row[data-row="Work:one"]').click();
    await wait(() => $(".wf-readout")?.textContent.includes("PID 112"), "return to Work before testing Windows");
    reading = direct;
    refresh();
    await wait(() => metric("Work:one", "cpu") === "36.5%", "direct Windows reading");
    check(metric("Work:one", "memory") === "32 MiB" && metric("Work:one", "gpu") === "—", "Windows working set or GPU");
    check($(".wf-readout").textContent.includes("Direct process only") &&
      $(".wf-explain").textContent.includes("child’s usage is excluded") &&
      host.textContent.includes("Windows measures only"), "Direct process scope");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "Windows readings overflow");
    reading = snapshot;
    localStorage.setItem("eva.watch.outside", "0");
    refresh();
    await wait(() => onlyWork && rows().length === 4, "outside discovery opt-out");
    const select = $("#wf-project-picker");
    select.value = "q";
    select.dispatchEvent(new Event("change"));
    await wait(() => rows().length === 1 && rows()[0].dataset.row === "Work:three", "project switch");
    check(!$(".wf-readout") && !host.textContent.includes("PID 112"), "stale reading after switch");
    check(!writes && !previews, "unexpected external action or preview");
    return "ok";
  } finally {
    window.fetch = original;
    localStorage.removeItem("eva.watch.outside");
    stopWatch();
  }
})()
