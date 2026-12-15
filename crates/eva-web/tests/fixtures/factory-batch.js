// Public preview shell. Every list action below is an in-memory reply, never a worker.
(async () => {
  const q = s => document.querySelector(s);
  const check = (v, why) => { if (!v) throw new Error(why); };
  async function wait(fn, why) {
    for (let i = 0; i < 250; i++) {
      const result = fn();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 16));
    }
    throw new Error("Missing " + why + ". " + q(".factory-batch")?.textContent.slice(0, 180));
  }
  const find = s => wait(() => q(s), s);
  const click = async s => (await find(s)).click();
  const open = name => click('[data-action="run-task"][data-factory="' + name + '"]');
  const seen = text => q(".factory-batch")?.textContent.includes(text);
  const fill = (value, selector = "#batch-input") => {
    const field = q(selector);
    field.value = value;
    field.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const fits = () => {
    for (const host of [document.documentElement, q("#view-host"), q(".factory-batch")]) {
      if (host) check(host.scrollWidth <= host.clientWidth + 1, "list overflow at " + innerWidth);
    }
  };
  const raw = window.fetch.bind(window);
  const base = "/api/local/factories";
  const revision = "a".repeat(64);
  const recipe = {
    name: "notes", folder: "/workspace/notes", worker: "review", level: "autonomous",
    effective_level: "autonomous", checks: ["cargo test"], checks_proven: true, batch_supported: true,
  };
  const legacy = { ...recipe, name: "legacy", batch_supported: false };
  const demo = { ...recipe, name: "sample", batch_supported: false, batch_preview: true };
  const remote = { ...recipe, name: "paired", machine: "build-box", batch: {
    status: "running", completed: 0, total: 3,
  } };
  const state = {
    name: recipe.name, worker: recipe.worker, folder: recipe.folder, recipe_revision: revision,
    batch_revision: "before", max_tasks: 10, max_task_chars: 4000, remaining_today: 3, batch: null,
    can_start: false, work_level: "balanced", reason: "The computer must already be in Turbo.",
    deliver: { mode: "branch" }, limits: { minutes_per_run: 15, runs_per_day: 4, runs_at_once: 1 },
  };
  const json = (v, status = 200) =>
    new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
  const posts = [];
  let reads = 0, policyReads = 0, release, fail, lost, pause;
  window.fetch = async (target, options = {}) => {
    const { pathname, searchParams } = new URL(target, location.href);
    if (pathname === "/api/local/work-level" && options.method === "GET") policyReads++;
    if (!pathname.startsWith(base)) return raw(target, options);
    if ((options.method || "GET") !== "GET") {
      const data = JSON.parse(options.body);
      posts.push({ path: pathname, data });
      if (pathname !== base + "/notes/batch") return json({ error: "Unexpected post" }, 400);
      if (fail) return json({ error: "List changed. Review it again." }, 409);
      if (data.action === "start") return new Promise(ok => {
        release = () => {
          state.can_start = false;
          state.batch_revision = "started";
          state.batch = { id: "list-1", status: "running",
            tasks: data.tasks.map((task, i) => ({ task, status: i ? "pending" : "running" })) };
          ok(json(state, 202));
        };
      });
      state.batch.status = "stopping";
      return json(state);
    }
    if (pathname === base) return json({
      factories: searchParams.get("machine") === "all" ? [recipe, demo, legacy, remote] : [recipe, demo, legacy],
      machines: ["build-box"],
    });
    if (pathname === base + "/notes/batch") {
      reads++;
      if (lost) throw new Error("Connection interrupted");
      if (pause) return new Promise(ok => { release = () => ok(json(state)); });
      return json(state);
    }
    const current = [recipe, demo, legacy].find(f => pathname === base + "/" + f.name);
    return json({ recipe: current, recipe_revision: revision, active_runs: [] });
  };
  try {
    location.hash = "#/factories";
    await open("legacy");
    await find("#factory-run-submit:enabled");
    check(!q("#batch-list"), "legacy host exposed a list");
    Array.from(document.querySelectorAll(".machine-switcher button")).find(b => b.textContent === "All machines").click();
    const paired = await find('[data-factory-name="paired"]');
    check(!paired.querySelector('.factory-batch-snapshot,[data-action="run-task"]'), "remote run controls");
    await open("sample");
    await click("#batch-list");
    await click("#batch-practice");
    await click("#batch-stop");
    await click("#batch-next");
    check(seen("Practice only") && seen("Stopped") && seen("Skipped"), "practice must stay labeled");
    await open("notes");
    await find("#factory-run-submit:enabled");
    check(!reads && !posts.length && q("#factory-run-dry-run").checked, "preview or single task made a request");
    fill("Keep my single task", "#factory-run-task-input");
    await click("#batch-list");
    await wait(() => seen("Turbo"), "lower-level reason");
    check(!q("#batch-input") && !q("#batch-start"), "ineligible start");
    const before = policyReads;
    Object.assign(state, { can_start: true, work_level: "turbo", reason: "", recipe_revision: "b".repeat(64) });
    await click("#batch-refresh:enabled");
    await wait(() => seen("factory changed"), "changed recipe");
    await wait(() => policyReads > before, "recheck safety banner on a changed policy");
    state.recipe_revision = revision;
    await click("#batch-refresh:enabled");
    await find("#batch-input");
    for (const value of ["First", "A\n A ", "-A\nB", "A\nB\nC\nD", "A\u0001B\nC", "X".repeat(4001) + "\nY"]) {
      fill(value);
      check(q("#batch-review").disabled, "invalid list accepted");
    }
    fill("A\n$$TOKEN_1234ABCD:L$$");
    check(!q("#batch-input").value.includes(":L$$") && seen("Remove secrets"), "stored a secret placeholder");
    const tasks = ["Fix <label> wrapping", "Test the export view", "Summarize " + "abc".repeat(50)];
    fill("   " + tasks.join("\n \n") + " ");
    await click("#batch-single");
    check(q("#factory-run-task-input").value === "Keep my single task" && q("#factory-run-dry-run").checked, "single draft lost");
    await click("#batch-list");
    await wait(() => q("#batch-review:enabled") && reads >= 4, "list draft preserved");
    await click("#batch-review:enabled");
    q(".factory-batch-checks summary").click();
    check(document.activeElement.id === "batch-heading" && seen("own branch") && seen("change in place") && seen(recipe.folder) &&
      seen("cargo test") && seen("3 left today") && seen(tasks[0]) &&
      !q(".factory-batch-rows label") && !posts.length, "incomplete review");
    fits();
    await click("#batch-edit");
    check(document.activeElement.id === "batch-input", "edit focus");
    state.deliver = { mode: "merge", target_branch: "integration" };
    fail = true;
    await click("#batch-review");
    await click("#batch-start");
    await wait(() => seen("List changed"), "stale list rejection");
    check(!q("#batch-start"), "offered stale retry");
    fail = false;
    state.batch_revision = "after";
    await click("#batch-refresh:enabled");
    await click("#batch-review:enabled");
    check(seen("merge into integration"), "merge destination not shown");
    await click("#batch-start");
    await wait(() => release, "confirmation sent");
    q("#batch-start")?.click();
    const sent = posts[1]?.data;
    check(posts.length === 2 && sent.action === "start" && sent.confirm === true &&
      sent.expected_recipe_revision === revision && sent.expected_batch_revision === "after" &&
      JSON.stringify(sent.tasks) === JSON.stringify(tasks), "request differed from the reviewed list");
    await open("notes");
    check(q(".factory-batch-snapshot")?.textContent === "Check list status", "assumed pending start succeeded");
    release();
    await open("notes");
    await find("#batch-stop:enabled");
    check(seen("Running") && seen("Waiting") && !q("#batch-start"), "active status");
    check(q("#batch-watch")?.hash === "#/watch-factory?view=automation&factory=notes&batch=list-1",
      "missing exact Watch list destination");
    fits();
    await open("notes");
    await open("notes");
    await find("#batch-stop:enabled");
    check(q("#batch-list").getAttribute("aria-pressed") === "true", "lost list on reopen");
    lost = true;
    await click("#batch-refresh:enabled");
    await wait(() => seen("out of date"), "lost status");
    check(seen("Running") && !q("#batch-input") && !q("#batch-watch"), "offered stale list on disconnect");
    lost = false;
    state.recipe_revision = "";
    await click("#batch-refresh:enabled");
    await wait(() => !seen("out of date") && q("#batch-stop:enabled"), "stop after recipe removal");
    await click("#batch-stop:enabled");
    await wait(() => seen("Stopping after current"), "stop acknowledgment");
    check(!q("#batch-stop") && posts.length === 3 &&
      JSON.stringify(posts[2].data) === JSON.stringify({ action: "stop", id: "list-1" }), "wrong stop");
    state.batch.status = "stopped";
    state.recipe_revision = revision;
    state.batch.tasks.forEach((row, i) => row.status = i ? "skipped" : "completed");
    state.can_start = true;
    await click("#batch-refresh:enabled");
    await wait(() => seen("Stopped") && seen("1 of 3 finished") && seen("Skipped"), "final status");
    state.batch.status = "blocked";
    state.batch.tasks[1].status = "blocked";
    state.batch.tasks[1].message = "A check needs attention.";
    state.batch.tasks[1].run_id = "run-81706";
    state.can_start = false;
    state.reason = "Host approval required.";
    await click("#batch-refresh:enabled");
    await wait(() => seen("Blocked") && seen("Host approval") && seen("needs attention"), "host block");
    check(!q("#batch-start") && !q("#batch-new"), "host block ignored");
    check(q(".factory-batch-rows a")?.getAttribute("href") === "#/runs/run-81706", "missing blocked run link");
    state.batch.status = state.batch.tasks[1].status = "failed";
    state.batch.tasks[1].message = "Review the linked run.";
    await click("#batch-refresh:enabled");
    await wait(() => seen("Review the linked run."), "confirmed failure");
    check(q("#batch-run-1")?.hash === "#/runs/run-81706" && !seen("Browse all runs"), "lost verified link");
    for (const id of [undefined, ["run-81706"], "run-81706?other"]) {
      state.batch.tasks[1].run_id = id;
      state.batch.tasks[1].message = "Check Runs. " + JSON.stringify(id);
      await click("#batch-refresh:enabled");
      await wait(() => seen(state.batch.tasks[1].message), "missing or invalid run ID");
      check(!q("#batch-run-1") && q(".factory-batch-rows a")?.hash === "#/runs" &&
        seen("Browse all runs") && !seen("View run"), "inferred a failed run ID");
      fits();
    }
    const last = state.batch;
    state.batch = null;
    await click("#batch-refresh:enabled");
    await wait(() => seen("no longer has the last list"), "cleared host memory");
    check(!q("#batch-start") && !q(".factory-batch-rows"), "invented final state after restart");
    state.batch = last;
    release = null;
    pause = true;
    await click("#batch-refresh:enabled");
    await wait(() => release, "paused status read");
    await open("sample");
    await click("#batch-list");
    release();
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    check(!seen("Host approval") && seen("Practice only") && !q("#batch-watch") && posts.length === 3,
      "late status, live link in practice or hidden retry");
    // Visit from an unrelated panel. A detail GET must still match the exact
    // list in the address, even when the catalog was fetched just beforehand.
    pause = false;
    recipe.batch = { id: "list-1", status: "running", total: 3, completed: 0 };
    state.batch = { id: "list-1", status: "running",
      tasks: tasks.map((task, i) => ({ task, status: i ? "pending" : "running" })) };
    location.hash = "#/factories?factory=notes&batch=list-1";
    await find("#batch-stop:enabled");
    check(seen(tasks[0]) && !seen("Practice only") && !q("#batch-start"), "deep link missed active list");
    fill("Unsaved single task", "#factory-run-task-input");
    await click("#batch-watch");
    await find(".fa-board[data-source=batch]");
    check(q(".fa-scope a").hash === "#/factories?factory=notes&batch=list-1", "lost Build link");
    const recorded = reads;
    await click(".fa-scope a");
    await find("#batch-stop:enabled");
    check(reads > recorded && q("#factory-run-task-input").value === "Unsaved single task" &&
      q("#batch-list").getAttribute("aria-pressed") === "true", "return lost draft or used stale status");
    await click("#batch-watch");
    await find(".fa-board[data-source=batch]");
    state.batch.id = "list-2";
    await click(".fa-scope a");
    await wait(() => seen("no longer available"), "replacement warning");
    check(!q("#batch-stop") && !q("#batch-watch") && !q("#batch-start") && !q(".factory-batch-rows") &&
      posts.length === 3, "offered controls or sent a request for a replacement list");
    return "ok";
  } finally { window.fetch = raw; }
})()
