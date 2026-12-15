(async () => {
  const { stopWatch, renderWatch, mountEmbeddedWatch } = await import("/ui/view-watch.js");
  const { projectRows, belongsToProject, projectForFactory, projectForSession, lastOmpUsage, readingText } = await import("/ui/watch-sources.js");
  const { renderFactories } = await import("/ui/view-factories.js");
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
    status: "running", harness: "omp", live: true, created_at: "2026-01-02T03:01:00Z" };
  const sessions = [{ ...task, project_id: null, cwd: project.folder + "/components" },
    { ...task, id: "two", status: "idle" },
    { ...task, id: "shared", title: "Model", harness: "eva" },
    { ...task, id: "three", title: "Second project", project_id: "q", cwd: second.folder },
  ];
  const hub = { projects: [project, second], sessions, checked_at: "2026-01-02T03:04:24Z",
    progress: { one: { total: 3, done: 1, current: "Check size" } } };
  const sameName = { ...project, id: "another", folder: "/other/one" };
  check(projectForFactory(project.folder + "/", [sameName, project]) === project, "exact factory folder");
  check(projectForFactory("C:/demo/one", [{ ...project, folder: "C:\\demo\\one" }])?.id === "p", "Windows factory path");
  for (const options of [[sameName], [{ ...project, machine: "paired" }], [{ ...project, shown: false }],
    [{ ...project, folder_exists: false }], [project, { ...project, id: "ambiguous" }]]) {
    check(!projectForFactory(project.folder, options), "substituted a different or unavailable project");
  }
  check(!projectForFactory(project.folder + "/nested", [project]), "parent project substitution");
  check(!projectRows(project, [project], {}, { runs: [{ repo: project.folder, machine: "paired" }] }, {}, {}).length,
    "paired runs substituted for local");
  check(readingText("cpu", 0.02) === "<0.1%" && readingText("cpu", 0) === "0%", "positive CPU rounded to zero");
  const usage = (totalTokens, total) => ({ kind: "turn_end", payload: { status: "turn_end", usage: { totalTokens, cost: { total } } } });
  check(lastOmpUsage([usage(17, 0.012), usage(0, 0)]) === "Cost unavailable", "zeroed or stale estimate");
  check(lastOmpUsage([usage(1, 0.000002)]).includes("under $0.0001"), "rounded estimate to zero");
  check(lastOmpUsage([usage(1, 0.25), usage(14, 0.12)]).includes("14 tokens · Est. $0.12"), "usage scope");
  const sample = { source: "Work", session_id: "one", pid: 112, processes: 2, work_instance: "turn-a",
    cpu_percent: 124.5, rss_bytes: 32 * 1024 ** 2, gpu_percent: 0 };
  const snapshot = { project: "p", folder: project.folder, supported: true,
    sampled_at: "2026-01-02T03:04:05Z",
    sessions: [{ id: "agent", cwd: project.folder, pid: 456, harness: "codex" }],
    resources: [ { ...sample, children: { cpu_percent: 120, rss_bytes: 30 * 1024 ** 2, gpu_percent: 0 } },
      { ...sample, session_id: "two", pid: 113, cpu_percent: 0, rss_bytes: 1024 ** 3, gpu_percent: null },
      { ...sample, source: "Outside", session_id: "agent", pid: 456, gpu_percent: 63 },
      { ...sample, source: "Saved", session_id: "archive" } ],
  };
  const parse = change => projectRows(project, hub.projects, hub, {}, { ...snapshot, ...change }, {});
  const nested = { id: "private", folder: project.folder + "/private", shown: false };
  check(projectForSession("one", sessions, hub.projects) === project, "folder-only session missing");
  check(!projectForSession("one", [...sessions, sessions[0]], hub.projects), "duplicate session IDs");
  check(!projectRows(project, [project], { sessions: [task, { ...task, machine: "paired" }] }, {}, {}, {}).length,
    "ambiguous session still selectable");
  check(!projectForSession("one", [{ ...sessions[0], machine: "paired" }], hub.projects), "paired Work session");
  check(!projectForSession("one", [{ ...sessions[0], cwd: nested.folder }], [project, nested]), "hidden project substituted");
  check(!projectForSession("two", sessions, [sameName]), "project name substitution");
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
  const recycled = parse({ resources: [{ ...sample, work_instance: "turn-b" }], sampled_at: "2026-01-02T03:04:12Z" });
  check(recordSamples(recycled, series).get("Work:one").length === 1, "history joined two turns at the same PID");
  const direct = { ...snapshot, work_process_only: true, outside_unavailable: true, sessions: [],
    resources: [{ ...sample, processes: 1, direct_instance: "a1", cpu_percent: 36.5 }] };
  const replaced = { ...direct, sampled_at: "2026-01-02T03:04:12Z",
    resources: [{ ...direct.resources[0], direct_instance: "a2" }] };
  const windowsSeries = recordSamples(parse(direct), new Map());
  check(recordSamples(parse(replaced), windowsSeries).get("Work:one").length === 1, "Windows PID reuse joined two children");
  check(!parse({ ...direct, resources: [sample] })[0].reading, "missing direct process identity");
  let reading = snapshot, previews = 0, writes = 0, onlyWork = false;
  const watched = [];
  const transcripts = [];
  const original = window.fetch;
  const $ = sel => host.querySelector(sel);
  const rows = () => [...host.querySelectorAll(".wf-row")];
  const key = (node, name) => node.dispatchEvent(new KeyboardEvent("keydown", {
    key: name, bubbles: true, cancelable: true,
  }));
  const refresh = () => $('.wf-bar button[aria-label="Refresh"]').click();
  const metric = (id, name) => $('.wf-row[data-row="' + id + '"] [data-metric="' + name + '"]').lastChild.textContent;
  window.fetch = async (input, init) => {
    const url = new URL(input.url || input, location.href);
    if (init?.method && init.method !== "GET") { writes++; return Response.json({}); }
    if (url.pathname === "/api/local/work-sessions") return Response.json(hub);
    if (url.pathname === "/api/local/watch") {
      watched.push(url.searchParams.get("project"));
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
    if (url.pathname.startsWith("/api/local/work-sessions/")) {
      const id = url.pathname.split("/").pop();
      transcripts.push(id);
      return Response.json({ session: sessions.find(s => s.id === id),
        events: [
          { kind: "user_message", payload: { message: "Earlier prompt" } },
          { kind: "assistant_text", payload: { text: "Earlier reply" } },
          { kind: "user_message", payload: { message: "Current prompt" } },
          { kind: "assistant_text", payload: { text: "Current reply" } },
        ] });
    }
    if (url.pathname.startsWith("/api/local/watch/") || url.pathname.startsWith("/api/local/sessions/")) {
      previews++;
      return Response.json({});
    }
    return original(input, init);
  };
  try {
    // Two identically named agents, with the requested idle agent ranked below a running one.
    renderWatch(host, { project: "p", session: "two" }, {});
    await wait(() => $(".wf-composer input"), "linked inspector");
    check($('.wf-row[aria-pressed="true"]')?.dataset.row === "Work:two" &&
      $(".wf-readout").textContent.includes("PID 113") && transcripts.join(",") === "two" &&
      $('.wf-inspector a[href="#/work/s/two"]'), "opened another session or process");
    if (innerWidth < 500) {
      check($(".wf-inspector").getBoundingClientRect().top < $(".wf-roster").getBoundingClientRect().top,
        "linked usage hidden below the roster");
    }
    key($(".wf-inspector"), "Escape");
    check(document.activeElement.dataset.row === "Work:two", "return to selected row");
    key(document.activeElement, "End");
    check(document.activeElement.dataset.row === "Saved:archive", "End moved to the wrong row");
    key(document.activeElement, "ArrowUp");
    check(document.activeElement === rows().at(-2), "previous row");
    key(document.activeElement, "Home");
    key(document.activeElement, "ArrowDown");
    check(document.activeElement === rows()[1] && transcripts.length === 1 && !previews && !writes,
      "keyboard browsing selected an agent or opened history");
    check(!$(".wf-readout canvas"), "chart without two readings");
    const address = location.href;
    window.history.replaceState(null, "", "#/watch-factory?project=p&session=two");
    for (const id of ["one", "two"]) {
      $('.wf-row[data-row="Work:' + id + '"]').click();
      await wait(() => transcripts.at(-1) === id && $('.wf-inspector a[href="#/work/s/' + id + '"]'), "manual switch");
      check(location.hash === "#/watch-factory?project=p&session=" + id, "reload would select a different agent");
    }
    window.history.replaceState(null, "", address);
    check(transcripts.join(",") === "two,one,two", "unexpected transcript on manual selection");
    hub.sessions = sessions.filter(s => s.id !== "two");
    refresh();
    await wait(() => $(".wf-inspector").textContent.includes("Session unavailable"), "removed target");
    check(!$(".wf-readout") && !$(".wf-composer") && transcripts.length === 3, "auto-selected another agent");
    hub.sessions = sessions;
    for (const id of ["three", "absent", ""]) {
      renderWatch(host, { project: "p", session: id }, {});
      await wait(() => rows().length === 5, "invalid target should keep the list");
      check(!$(".wf-readout") && !$(".wf-composer") && transcripts.length === 3,
        "absent or cross-project session substituted");
    }
    mountEmbeddedWatch(host, { sessionId: "one" });
    await wait(() => $(".wf-composer input"), "folder-only target");
    check(transcripts.join(",") === "two,one,two,one" && $(".wf-readout").textContent.includes("PID 112"), "wrong folder session");
    watched.length = 0;
    mountEmbeddedWatch(host, { projectId: "p" });
    await wait(() => rows().length === 5 && $(".wf-composer input"), "initial rows");
    check(metric("Work:one", "cpu") === "124.5%" && metric("Work:one", "memory") === "32 MiB", "CPU and RSS");
    check(metric("Work:one", "gpu") === "0%" && metric("Outside:agent", "gpu") === "63%", "GPU");
    check(metric("Work:two", "gpu") === "—" && metric("Work:two", "cpu") === "0%", "missing vs zero");
    check(metric("Saved:archive", "cpu") === "—" && metric("Work:shared", "cpu") === "—", "unmeasured rows");
    check($(".wf-readout").textContent.includes("PID 112 · 2 processes"), "sample source");
    check($('.wf-row[data-row="Work:one"] .wf-same-title')?.textContent.includes("PID 112") &&
      $('.wf-row[data-row="Work:two"] .wf-same-title')?.textContent.includes("PID 113"), "indistinguishable sessions");
    check($(".wf-readout").textContent.includes("Session age 3m 5s"), "wrong session age");
    check($(".wf-activity h3").textContent === "Current turn" && $(".wf-lines").textContent.includes("Current reply") &&
      !$(".wf-lines").textContent.includes("Earlier prompt") &&
      $(".wf-earlier").textContent.includes("Earlier reply") && !$(".wf-earlier").open, "wrong activity scope");
    check(!$('.wf-row[data-row="Saved:archive"] .wf-value:not([hidden])'), "empty saved-session metrics");
    check($(".wf-list").innerText.includes("1/3 tasks") && $(".wf-list").innerText.includes("Check size"), "reported task progress");
    const filter = $('.wf-toolbar input[type="search"]');
    filter.value = "PID 11";
    filter.dispatchEvent(new Event("input"));
    check(!rows().length, "partial process ID selected a different process");
    for (const value of ["Check size", "components", "pid 112", ""]) {
      filter.value = value;
      filter.dispatchEvent(new Event("input"));
      check(rows().length === (value ? 1 : 5) && rows()[0].dataset.row === "Work:one", "folder or task filter");
    }
    check(document.documentElement.scrollWidth <= innerWidth + 1 &&
      [$(".wf-grid"), $(".wf-list"), ...rows()].every(n => n.scrollWidth <= n.clientWidth + 1), "Watch overflow");
    $(".wf-explain").open = true;
    check($(".wf-child-use").innerText.includes("1 child process included · CPU 120% · Memory 30 MiB · GPU 0%"),
      "child usage does not match the sample");
    await wait(() => $(".wf-composer input"), "Work composer reopened after no filter matches");
    $(".wf-composer input").value = "Draft";
    sessions[0].title = "Renamed task";
    reading = { ...snapshot, sampled_at: "2026-01-02T03:04:12Z", resources: [{ ...sample, cpu_percent: 4.5 }, ...snapshot.resources.slice(1)] };
    refresh();
    await wait(() => metric("Work:one", "cpu") === "4.5%", "refresh");
    check($(".wf-readout canvas") && $(".wf-explain").open && $(".wf-composer input").value === "Draft", "refresh lost detail");
    check($(".wf-metric[data-metric=cpu] canvas")?.getAttribute("aria-label")?.includes("Latest 4.5%") &&
      $(".wf-metric[data-metric=gpu] canvas")?.getAttribute("aria-label")?.includes("Latest 0%") &&
      $(".wf-window").textContent.includes("Last 7 s"), "missing current value, zero, or time span");
    check(!$(".wf-child-use").textContent, "old child usage remained");
    check($(".wf-inspector .wf-head").textContent.includes("Renamed task"), "old title remained");
    $('.wf-sort[data-metric="memory"]').click();
    check(rows()[0].dataset.row === "Work:two" && rows().at(-1).dataset.row === "Saved:archive", "sort");
    $('.wf-key[data-state="saved"]').click();
    check(rows().length === 1 && rows()[0].dataset.row === "Saved:archive" && !$(".wf-readout"), "saved filter");
    check($(".wf-columns").hidden && $(".wf-keynote").hidden && !$(".wf-sort") &&
      !$(".wf-value:not([hidden])"), "empty process columns or misleading controls");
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
    check(!$('.wf-sort[data-metric="gpu"]') && !$('.wf-metric[data-metric="gpu"] canvas') &&
      $('.wf-window [data-metric="gpu"]').textContent.includes("No data"), "unavailable GPU shown as measured");
    check($(".wf-readout").textContent.includes("Direct process only") &&
      $(".wf-explain").textContent.includes("child’s usage is excluded") &&
      host.textContent.includes("Windows measures only"), "Direct process scope");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "Windows readings overflow");
    reading = { ...direct, resources: [] };
    refresh();
    await wait(() => $(".wf-resources").textContent.includes("Child processes are excluded"), "Windows missing process");
    check(!$(".wf-readout") && $(".wf-resources").textContent.includes("Session age 3m 24s"),
      "missing Windows reading left a stale chart or lost session age");
    check(!$(".wf-sort") && !$(".wf-value:not([hidden])"), "stale metric controls");
    reading = snapshot;
    localStorage.setItem("eva.watch.outside", "0");
    refresh();
    await wait(() => onlyWork && rows().length === 4, "outside discovery opt-out");
    const select = $("#wf-project-picker");
    select.value = "q";
    select.dispatchEvent(new Event("change"));
    await wait(() => rows().length === 1 && rows()[0].dataset.row === "Work:three", "project switch");
    check(!$(".wf-readout") && !host.textContent.includes("PID 112"), "stale reading after switch");
    // The title of the factory is unrelated to any task title. The other
    // project has active work, and the paired device has an identical name.
    const localFactory = { name: "nightly", folder: second.folder };
    const paired = { ...localFactory, machine: "paired" };
    const build = { activeTab: "watch", wizard: { open: false }, machine: "all",
      data: { machine: "all", factories: [paired, localFactory] },
      watchFactoryName: "nightly", watchFactoryFolder: second.folder };
    reading = { ...snapshot, project: second.id, folder: second.folder, platform: "macos", sessions: [],
      resources: [{ ...sample, session_id: "three", gpu_percent: 40 }] };
    watched.length = 0;
    renderFactories(host, build);
    await wait(() => $(".wf-readout") && $(".wf-composer input"), "factory matched its project");
    check($(".wf-project-label")?.textContent === second.name && !$("#wf-project-picker") &&
      rows().length === 1 && rows()[0].dataset.row === "Work:three" &&
      watched.length === 1 && watched[0] === second.id, "wrong or name-filtered factory session");
    check($(".wf-grid.is-single") && $(".wf-inspector").innerText.includes("Cost unavailable") &&
      $('.wf-metric[data-metric="gpu"]').innerText.includes("No data"), "missing single-session readings");
    check($(".wf-explain").textContent.includes("no per-session GPU reading on macOS"), "macOS GPU scope");
    check($(".wf-inspector").scrollWidth <= $(".wf-inspector").clientWidth + 1 &&
      document.documentElement.scrollWidth <= innerWidth + 1, "single-session overflow");
    hub.projects = [project, { ...second, id: "replacement" }];
    refresh();
    await wait(() => host.textContent.includes("matching saved project"), "replaced project not closed");
    check(!$(".wf-readout") && !$(".wf-composer") && watched.length === 1, "reused project path");
    for (const factories of [[paired], [localFactory, localFactory], [{ ...localFactory, folder: project.folder }]]) {
      renderFactories(host, { ...build, data: { machine: "all", factories } });
      check(!$(".watch-view") && host.textContent.includes("Select it again"), "stale or ambiguous factory match");
    }
    renderFactories(host, { ...build, machine: "paired" });
    check(!$(".watch-view") && host.textContent.includes("local projects"), "paired device used local Work");
    hub.projects = [];
    renderWatch(host, {}, {});
    await wait(() => $(".wf-first-project:not([hidden])"), "first project guidance");
    check(!$(".wf-bar .custom-select").offsetWidth && $('.wf-first-project a[href="#/work"]') &&
      $('.wf-first-project a[href="#/watch-factory?view=automation&demo=1"]') && !$(".wf-status").textContent,
      "first visit repeated disabled controls");
    hub.projects = [second];
    refresh();
    await wait(() => $(".wf-first-project[hidden]") && $(".wf-bar .custom-select").offsetWidth && rows().length,
      "no sessions after adding a project");
    // Enter Watch directly, not through an existing link. A deliberate selection
    // should survive reload and an Automation round trip, even if an earlier
    // session still sorts first. Do not copy transcript or process identifiers.
    hub.projects = [project, second];
    reading = snapshot;
    const visit = hash => {
      stopWatch();
      window.history.replaceState(null, "", hash);
      renderWatch(host, Object.fromEntries(new URLSearchParams(hash.split("?")[1])), {});
    };
    for (const hash of ["#/watch-factory", "#/watch-factory?project=p"]) {
      visit(hash);
      await wait(() => $('.wf-inspector a[href="#/work/s/one"]'), "first sorted agent");
      $('.wf-row[data-row="Work:two"]').click();
      await wait(() => $('.wf-inspector a[href="#/work/s/two"]'), "explicit agent");
      const selected = "#/watch-factory?project=p&session=two";
      check(location.hash === selected, "ordinary selection would reload the first agent");
      visit(location.hash);
      await wait(() => $('.wf-inspector a[href="#/work/s/two"]'), "lost selection on reload");
      const destination = $(".wf-nav a.wf-automation").hash;
      check(!destination.includes("demo/") && !destination.includes("PID") && !destination.includes("archive"),
        "non-session detail in URL");
      visit(destination);
      check($(".wf-nav a.wf-sessions").hash === selected, "return route lost the chosen project or agent");
      visit($(".wf-nav a.wf-sessions").hash);
      await wait(() => $('.wf-inspector a[href="#/work/s/two"]'), "changed agent after Automation");
    }
    window.history.replaceState(null, "", address);
    check(!writes && !previews, "unexpected external action or preview");
    return "ok";
  } finally {
    window.fetch = original;
    localStorage.removeItem("eva.watch.outside");
    stopWatch();
  }
})()
