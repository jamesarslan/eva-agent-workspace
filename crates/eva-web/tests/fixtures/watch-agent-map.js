(async () => {
  const { stopWatch, renderWatch } = await import("/ui/view-watch.js");
  const { helperFlow } = await import("/ui/watch-flow.js");
  const host = document.querySelector(".watch-view").parentElement;
  const $ = sel => host.querySelector(sel);
  const all = sel => [...host.querySelectorAll(sel)];
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (test, why) => {
    for (let i = 0; i < 160; i++) {
      if (test()) return;
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    throw new Error(why);
  };
  const project = { id: "p", name: "Gallery", folder: "/demo/gallery" };
  const task = { id: "one", project_id: "p", title: "Check gallery controls", cwd: project.folder,
    status: "running", harness: "omp", live: true };
  const other = { ...task, id: "two", title: "Independent check", status: "ended", live: false };
  const entry = (seq, kind, payload) => ({ session_id: task.id, seq, kind, payload,
    created_at: new Date(1700000000000 + seq * 2000).toISOString() });
  const status = (seq, state, text, detail) => entry(seq, "status", { state, text, detail });
  const from = { from: "Layout", to: "Controls", message_id: "m1" };
  const answer = { from: "Controls", to: "Layout", reply_to: "m1", message_id: "m2" };
  const helper = { agent: "Layout", id: "layout-branch", parent_tool_call_id: "parent" };
  const log = [
    status(1, "helper_message", "Old message", from),
    entry(2, "user_message", { message: "New prompt" }),
    entry(3, "tool_start", { tool_name: "delegate", tool_call_id: "parent", input: "Private arguments" }),
    status(4, "helper_start", "Check small screens.", { ...helper, status: "started" }),
    status(5, "helper_progress", "read", { ...helper, status: "running", tool: "read" }),
    status(6, "helper_message", "Does zoom fit at 320 pixels?", from),
  ];
  const reply = status(7, "helper_message", "<b>All controls fit.</b>", answer);
  const finish = status(8, "helper_done", "completed", { ...helper, status: "completed" });
  const full = helperFlow(task, [...log, reply, finish]);
  const first = helperFlow(task, log);
  check(first.current === "event-6" && first.nodes.at(-1).state === "recorded",
    "latest message missing or mistaken for a blocked agent");
  check(helperFlow(task, [...log, reply]).current === "event-7", "reply hidden behind a helper");
  check(helperFlow({ ...task, status: "needs_you" }, log).current === "request", "lost a session request without counts");
  check(helperFlow({ ...task, pending_questions_count: 2, pending_approvals_count: 1 }, log).relation ===
    "2 questions · 1 approval", "combined request counts");
  check(full.links.length === 2 && full.nodes.length === 4 && full.nodes[1].elapsed === "8s", "helper lifecycle or reply lost");
  check(!JSON.stringify(full).includes("Private arguments") && !JSON.stringify(full).includes("Old message"),
    "internal or unrelated text in map");
  const orphan = helperFlow(task, [log[0], log[1], reply, { ...log[5], session_id: "other" }]);
  check(!orphan.links.length && orphan.nodes.length === 1 && orphan.nodes[0].title === "Reply", "crossed turn or session");
  const ambiguous = helperFlow(task, [log[5], { ...log[5], seq: 7 }, { ...reply, seq: 8 }]);
  check(!ambiguous.links.length && !ambiguous.nodes.some(n => n.metadata?.includes("No linked reply")),
    "made a reply claim about an ambiguous message ID");
  const incomplete = helperFlow(task, [status(3, "helper_message", "A note", { ...from, message_id: null })]);
  check(!incomplete.nodes[0].metadata?.includes("No linked reply"), "reply claim without a message ID");
  const sameRole = helperFlow(task, [log[3], status(5, "helper_start", "Different task.", { ...helper, id: "other" })]);
  check(sameRole.nodes.length === 2 && !sameRole.links.length, "merged by role name");
  check(sameRole.caption === "2 working" && sameRole.nodes.every(n => !n.elapsed), "timing from a single observation");
  check(helperFlow(other, [{ ...log[3], session_id: "two" }]).nodes[0].state === "recorded", "false live helper");
  check(!helperFlow(task, [log[0], log[1], log[2]]), "tool alone counted as delegation");
  check(helperFlow(task, [finish]).nodes[0].elapsed === "", "missing start manufactured a duration");
  const long = helperFlow(task, [...log, ...Array.from({ length: 60 }, (_, i) =>
    status(i + 10, "advisor_note", "Review " + i, {}))]);
  check(long.nodes.length === 12 && long.events.length === 20 && !long.links.length, "streaming bounds or dangling arrows");

  const original = window.fetch;
  let controller, writes = 0, streams = 0, siblingReads = 0, closed = 0;
  let missing = false, changeFolder = false, foreign = false, request = false;
  const hub = () => ({ projects: [project], sessions: [{ ...task, pending_questions_count: request ? 1 : 0 }, other] });
  const packet = e => controller.enqueue(new TextEncoder().encode("data: " + JSON.stringify(e) + "\n\n"));
  let unblock, slow, reads = 0;
  const localRun = { id: "selected", title: "Stage report", repo: "gallery", state: "running",
    timeline: [{ id: "build", title: "Implement", state: "running", seconds: 91 }] };
  const factory = { name: "gallery", folder: project.folder };
  const fake = value => Response.json(value);
  window.fetch = async (input, init) => {
    const path = new URL(input.url || input, location.href).pathname;
    if ((init?.method || input.method || "GET") !== "GET") { writes++; return fake({}); }
    if (path === "/api/local/work-sessions") return fake(hub());
    if (path === "/api/local/watch") return fake({ project: "p", folder: project.folder, supported: false });
    if (path === "/api/local/sessions") return fake({ folder: project.folder, sessions: [] });
    if (path === "/api/local/work-sessions/one") return fake({ session: hub().sessions[0], events: log });
    if (path === "/api/local/work-sessions/one/events") return new Response(new ReadableStream({
      start(c) {
        controller = c; streams++;
        init.signal.addEventListener("abort", () => { closed++; c.close(); });
      },
    }), { headers: { "Content-Type": "text/event-stream" } });
    if (path.startsWith("/api/local/work-sessions/")) { siblingReads++; return fake({ session: other }); }
    if (path === "/api/runs") return fake({ runs: missing ? [{ ...localRun, machine: "remote" }] :
      [localRun, { ...localRun, id: "sibling" }] });
    if (path === "/api/runs/selected") {
      reads++;
      if (slow) await slow;
      return fake({ run: foreign ? { ...localRun, machine: "remote" } : localRun });
    }
    if (path === "/api/local/factories") return fake({ factories: [factory] });
    if (path === "/api/local/factories/gallery") return fake({ recipe: factory, active_runs: [] });
    if (path === "/api/local/factories/gallery/graph") return fake({
      ...factory, folder: changeFolder ? "/other/gallery" : factory.folder,
      nodes: [{ id: "plan", label: "Plan", summary: "Check the folder" }], links: [],
    });
    return original(input, init);
  };
  try {
    renderWatch(host, { project: "p", session: "one" }, {});
    const agentButton = () => all(".wf-links button").find(b => b.textContent === "Agent map" && !b.hidden);
    await wait(() => controller && agentButton(), "map not offered");
    check(!$(".fa-board"), "extra surface opened automatically");
    agentButton().click();
    await wait(() => $(".fa-board[data-source=work] .fa-route"), "no linked tool");
    check(all(".fa-node").length === 3 && all(".fa-route").length === 1, "unexpected link");
    check($(".fa-detail").textContent.includes("Does zoom fit") && $(".fa-detail").textContent.includes("No linked reply") &&
      $(".fa-board .fa-ref")?.hash === "#/work/s/one" && !$('.fa-node[data-state=waiting]'), "unanswered message or Work link");
    $('.fa-switch button[aria-label="Studio"]').click();
    const parties = seq => all('.fa-node[data-step="event-' + seq + '"] .fa-parties .fa-worker').map(n => n.textContent).join(" → ");
    check(parties(6) === "Layout → Controls" && !$(".fa-heading [data-request=true]"),
      "Studio hid the participants or treated a message as a request");
    const pause = $('.fa-display button[aria-label="Pause animation"]');
    if (!pause.hidden) pause.click();
    const progress = all(".fa-log button").find(b => b.textContent.includes("read"));
    progress.focus();
    packet({ ...reply, session_id: "two", payload: { ...reply.payload, text: "Unrelated" } });
    packet(reply);
    packet(finish);
    log.push(reply, finish);
    await wait(() => $('.fa-node[data-state="done"]'), "completion missing");
    check(document.activeElement.matches(".fa-event") && document.activeElement.textContent === progress.textContent,
      "live insert moved keyboard focus onto a different event");
    check(!$(".fa-board").textContent.includes("Unrelated") && !$(".fa-log b") &&
      $(".fa-log").textContent.includes("<b>All controls fit.</b>") && all(".fa-route").length === 2, "mixed or unsafe reply");
    check(parties(6) === "Layout → Controls" && parties(7) === "Controls → Layout" &&
      all(".fa-parties .fa-worker").every(n => n.clientWidth >= 28 && n.clientHeight >= 10) &&
      !$(".fa-node[data-state=waiting]"), "Studio lost the reply direction or invented a wait");
    $('.fa-node[data-step="event-6"]').click();
    check(!$(".fa-detail").textContent.includes("No linked reply") &&
      $(".fa-jump").textContent.includes("Controls → Layout"), "matched reply not identified");
    $(".fa-jump").click();
    check($(".fa-detail").textContent.includes("All controls fit") && $(".fa-jump").textContent.includes("Layout → Controls"),
      "reply lost the original sender or message");
    $('.fa-detail button[aria-label="Follow current step"]').click();
    request = true;
    $('.wf-bar [aria-label="Refresh"]').click();
    await wait(() => $('.fa-board[data-view=studio] .fa-node[data-state=waiting]'), "lost map on waiting state");
    check($(".fa-heading [data-request=true] .fa-ref")?.hash === "#/work/s/one" &&
      $(".fa-heading .fa-ref").textContent.includes("Review in Work") && !$(".fa-route[data-to=request]") && !$(".fa-detail .fa-ref"),
      "approval falsely linked or offered outside Work");
    check($(".fa-relation").textContent === "Current turn · 1 question" && $(".fa-detail").textContent.includes("1 question"),
      "request count missing or period repeated");
    check($(".fa-board.fa-still"), "motion restarted while waiting for review");
    const footer = document.querySelector("#bottom-bar").getBoundingClientRect();
    if (footer.height) {
      $('.fa-node[data-step="event-7"]').click();
      check($(".fa-detail .fa-jump").getBoundingClientRect().bottom <= footer.top + 1,
        "message link under the phone navigation");
    }
    const longName = "AlwaysVerifyTheExpandedKeyboardAccessibleControls";
    packet(status(9, "helper_message", "A note", { from: "QA", to: longName, message_id: "m3" }));
    await wait(() => $('.fa-node[data-step="event-9"] .fa-parties'), "long name handoff");
    const [qa, peer] = all('.fa-node[data-step="event-9"] .fa-worker');
    check(qa.clientWidth >= qa.scrollWidth && peer.clientWidth >= 20 &&
      qa.closest("button").getAttribute("aria-label").includes("QA → " + longName),
      "long recipient hid its sender");
    packet(entry(10, "user_message", { message: "Next prompt" }));
    await wait(() => !$(".fa-board") && !agentButton(), "orphaned map on new turn");
    check(!siblingReads && streams === 2 && closed === 1, "unexpected session access");
    slow = new Promise(resolve => { unblock = resolve; });
    renderWatch(host, { view: "automation", run: "selected" }, {});
    await wait(() => reads === 1, "run read");
    check($(".fa-loading[role=status]")?.textContent.includes("Loading run stages") && !$(".fa-board"), "blank stage wait");
    check(closed === 2, "session stream left open");
    renderWatch(host, { view: "automation", factory: "gallery" }, {});
    await wait(() => $('.fa-board[data-source=factory] .fa-node'), "named recipe");
    unblock();
    slow = null;
    await new Promise(resolve => setTimeout(resolve, 40));
    check($(".fa-board").dataset.source === "factory" && !$(".fa-loading"), "old run replaced current recipe");
    changeFolder = true;
    $('.fa-chooser button[aria-label="Refresh automation"]').click();
    await wait(() => $(".fa-empty") && !$(".fa-board"), "same name in another folder substituted");
    missing = true;
    renderWatch(host, { view: "automation", run: "selected" }, {});
    await wait(() => $(".fa-empty"), "missing selection not reported");
    check(reads === 1 && !$(".fa-board"), "paired or sibling run substituted");
    missing = false;
    foreign = true;
    $('.fa-chooser button[aria-label="Refresh automation"]').click();
    await wait(() => reads === 2 && !$('.fa-chooser button[aria-label="Refresh automation"]').disabled, "foreign detail");
    check(!$(".fa-board"), "accepted remote run as local");
    foreign = false;
    $('.fa-chooser button[aria-label="Refresh automation"]').click();
    await wait(() => $('.fa-node[data-state="running"]'), "manual recovery");
    check(!writes && !siblingReads, "write or sibling read");
    return "ok";
  } finally {
    unblock?.();
    window.fetch = original;
    stopWatch();
  }
})()
