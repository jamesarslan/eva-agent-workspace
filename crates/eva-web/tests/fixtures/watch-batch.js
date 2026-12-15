// A read-only local list on the public preview shell. No launch, mutation or timer is needed.
(async () => {
  const { stopWatch, renderWatch } = await import("/ui/view-watch.js");
  const { batchFlow } = await import("/ui/watch-flow.js");
  const host = document.querySelector(".watch-view").parentElement;
  const $ = sel => host.querySelector(sel);
  const all = sel => [...host.querySelectorAll(sel)];
  const check = (v, why) => { if (!v) throw new Error(why + " at " + innerWidth); };
  const wait = async (test, why) => {
    for (let i = 0; i < 160; i++) {
      if (test()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error(why + " at " + innerWidth);
  };
  const step = n => $('.fa-node[data-step="task-' + n + '"]');
  const current = () => $('.fa-node[aria-pressed=true]')?.dataset.step;
  const details = () => $(".fa-detail").textContent;
  const links = () => all(".fa-detail a").map(a => a.hash);
  const click = label => $('button[aria-label="' + label + '"]').click();
  const select = value => {
    const picker = $("#fa-source");
    picker.value = value;
    check(picker.value === value, "missing " + value);
    picker.dispatchEvent(new Event("change"));
  };
  const checkMap = () => {
    const sheet = $(".fa-sheet");
    const steps = all(".fa-node");
    check(steps.length === 10 && all(".fa-route").length === 9, "incomplete list");
    check(sheet.scrollWidth <= sheet.clientWidth + 1 && document.documentElement.scrollWidth <= innerWidth + 1 &&
      steps.every(s => s.clientHeight >= 44 && s.scrollHeight <= s.clientHeight + 1 && s.clientWidth >= 86),
      "task map overflow");
  };
  const task = i => ({ task: i === 9 ? "Confirm <labels> " + "x".repeat(3980) : "Check screen " + (i + 1),
    status: i ? "pending" : "running" });
  const tasks = Array.from({ length: 10 }, (_, i) => task(i));
  const batch = { id: "list-1", status: "running", worker: "auto", tasks };
  const report = { name: "notes", folder: "/workspace/notes", worker: "changed-worker", batch };
  const local = { name: report.name, folder: report.folder, batch_supported: true,
    batch: { id: batch.id, status: "running", total: 10 } };
  const remote = { ...local, name: "paired", machine: "remote" };
  const fakes = [{ ...local, name: "legacy", batch_supported: false }, { ...local, name: "../bad" },
    { ...local, name: "duplicate" }, { ...local, name: "duplicate", folder: "/other", batch: { id: "another" } }];
  const root = "/api/local/factories";
  const url = root + "/notes/batch";
  const id = "run-20261203-150000-c3d4";
  const raw = window.fetch;
  let broad = 0, narrow = 0, writes = 0, other = 0;
  window.fetch = async (input, init) => {
    const path = new URL(input.url || input, location.href).pathname;
    if ((init?.method || input.method || "GET") !== "GET") { writes++; return Response.json({}); }
    if (path === root || path === "/api/runs") broad++;
    if (path === root) return Response.json({ factories: [remote, local, ...fakes] });
    if (path === url) { narrow++; return Response.json(report); }
    if (path.endsWith("/batch")) { other++; return Response.json({}); }
    return raw(input, init);
  };
  const refresh = async () => {
    const count = narrow;
    document.dispatchEvent(new Event("visibilitychange"));
    await wait(() => narrow > count && !$('button[aria-label="Refresh automation"]').disabled, "list read");
  };
  try {
    $(".wf-nav a.wf-automation").click();
    await wait(() => $('.fa-board[data-source=batch] .fa-lines'), "no active list");
    checkMap();
    check($("#fa-source").value === "batch:notes:list-1" && all('#fa-source option[value^="batch:"]').length === 1,
      "paired or disabled list exposed");
    check(location.hash.includes("factory=notes") && location.hash.includes("batch=list-1") &&
      !location.hash.includes("run=") && $(".fa-scope a").hash === "#/factories?factory=notes&batch=list-1", "identity lost");
    check(current() === "task-1" && !links().length && !details().includes("changed-worker") &&
      details().includes("verified Workbench result"), "guessed worker or premature run");
    click("Studio");
    checkMap();
    check(location.hash.includes("style=studio") && location.hash.includes("batch=list-1"), "style lost identity");
    step(1).focus();
    step(1).dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true }));
    check(document.activeElement === step(10) && current() === "task-1", "task keyboard navigation");
    step(10).click();
    check(details().includes("Waiting for task 9") && !links().length && !$(".fa-detail label"), "wrong dependency");
    $(".fa-detail summary").click();
    checkMap();
    const before = broad;
    Object.assign(tasks[0], { status: "completed", run_id: id, worker: "replay",
      started_at: "2026-03-20T14:00:00Z", finished_at: "2026-03-20T14:00:04Z", message: "Checks passed." });
    Object.assign(tasks[1], { status: "running", run_id: "run-guessed", worker: "guess", request: "input" });
    await refresh();
    check(current() === "task-10" && $(".fa-detail details").open && $(".fa-caption").textContent === "1 of 10 verified",
      "poll lost pinned task");
    check(step(1).querySelector(".fa-worker")?.textContent === "Offline replay" &&
      !step(2).querySelector(".fa-worker") && !$(".fa-activity a"), "Studio mislabeled workers or linked a live guess");
    click("Follow current step");
    check(current() === "task-2" && document.activeElement === step(2) &&
      !links().length && !details().includes("guess"), "follow guessed a live result");
    step(1).click();
    check(links().join(",") === "#/runs/" + id + ",#/watch-factory?view=automation&run=" + id + "&style=studio" &&
      details().includes("Offline replay") && details().includes("4s"), "wrong proof links or elapsed time");
    $(".fa-detail a").focus();
    Object.assign(tasks[1], { status: "blocked", run_id: "run-question", worker: "review", request: "approval" });
    for (const t of tasks.slice(2)) t.status = "skipped";
    batch.status = "blocked";
    await refresh();
    check(broad === before && current() === "task-1" && document.activeElement === $(".fa-detail a"),
      "poll fetched all runs or moved focus");
    check($(".fa-activity a")?.hash === "#/runs/run-question" && $(".fa-activity").textContent.includes("review requested approval") &&
      $(".fa-scope > .fa-ref")?.hash === "#/factories?factory=notes&batch=list-1",
      "pinned step hid the stopped task's reviewed run or displaced Build");
    $(".fa-activity a").focus();
    await refresh();
    check(document.activeElement === $(".fa-activity a"), "poll moved focus away from the requested run");
    click("Follow current step");
    check($(".fa-scope").textContent.includes("review requested approval") &&
      step(2).dataset.state === "waiting" && details().includes("Approval") && links()[0] === "#/runs/run-question",
      "attributed approval to the wrong worker");
    check(!all('.fa-node[data-state=skipped] .fa-duration:not(:empty)').length, "invented duration");
    // A replacement or daemon restart can never follow another list with the same factory name.
    batch.id = "list-2";
    await refresh();
    check(!$(".fa-board") && $(".fa-empty").textContent.includes("task list changed"), "silently switched lists");
    local.batch.id = batch.id;
    click("Refresh automation");
    await wait(() => $('#fa-source option[value="batch:notes:list-2"]'), "replacement not selectable");
    check(!$(".fa-board"), "lost explicit selection on refresh");
    tasks[1].request = "input";
    select("batch:notes:list-2");
    await wait(() => $(".fa-scope")?.textContent.includes("review requested input"), "missing question");
    check(location.hash.includes("batch=list-2"), "replacement not pinned");
    select("run:" + id);
    await wait(() => $('.fa-board[data-source=run] .fa-lines'), "could not choose a run");
    check(!location.hash.includes("batch=") && !location.hash.includes("factory=") && location.hash.includes("run=" + id),
      "left a stale list in the address");
    // Deep links do not fall back to another run, a remote factory or its static plan.
    const count = narrow;
    for (const params of [{ factory: "notes", batch: "list-1" }, { factory: "paired", batch: "list-2" },
      { factory: "notes", batch: "list-2", run: id }]) {
      renderWatch(host, { view: "automation", ...params }, {});
      await wait(() => $(".fa-empty"), "accepted unavailable or ambiguous list");
    }
    check(narrow === count && !writes && !other, "unexpected access");
    tasks[1].run_id = id;
    check(!batchFlow(report), "accepted duplicate proof");
    tasks[1].run_id = "../bad";
    const uncertain = batchFlow(report);
    check(!uncertain.requestedRun && !uncertain.nodes[1].run && !uncertain.nodes[1].worker && uncertain.nodes[1].state === "blocked",
      "unmatched result identified a worker");
    const partial = { ...report, batch: { ...batch, status: "completed", message: "All tasks verified",
      tasks: [tasks[0], { task: "New", status: "completed" }] } };
    const missing = batchFlow(partial);
    check(missing.caption === "1 of 2 verified" && missing.nodes[1].state === "recorded" &&
      !missing.activity.includes("All tasks verified"), "claimed completion without proof");
    return "ok";
  } finally {
    window.fetch = raw;
    stopWatch();
  }
})()
