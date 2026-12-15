// An open Tasks panel owns its draft. The local host owns the running list.
import { currentSessionRevision, request } from "./api.js";
import { notice } from "./components.js";
import { el, formatClockTime } from "./dom.js";
import { guardSavedText } from "./secrets.js";

const panels = new WeakMap();
const snapshots = new WeakMap();
const phases = {
  running: "Running", stopping: "Stopping after current", completed: "Finished",
  stopped: "Stopped", blocked: "Blocked", failed: "Failed",
};
const steps = {
  pending: "Waiting", running: "Running", completed: "Finished",
  failed: "Failed", blocked: "Blocked", skipped: "Skipped",
};
const active = batch => batch?.status === "running" || batch?.status === "stopping";
const finished = batch => batch.tasks.filter(t => t.status === "completed").length;
const phase = batch => {
  if (batch.status !== "running") return phases[batch.status];
  const index = batch.tasks.findIndex(t => t.status === "running");
  return index < 0 ? "Preparing" : "Running task " + (index + 1);
};
const note = text => el("span", { class: "factory-task-meta", text });
const action = (id, text, click, kind = "", disabled = false) => el("button", {
  id: "batch-" + id, type: "button", class: "btn sm " + kind, text, disabled, on: { click },
});

function snapshot(factory) {
  const local = snapshots.get(factory);
  return local && local.session === currentSessionRevision() ? local.batch : factory.batch;
}

export function batchSnapshot(factory) {
  if (factory.machine || factory.batch_supported !== true) return null;
  const last = snapshot(factory);
  return el("span", {
    class: "factory-task-meta factory-batch-snapshot", hidden: !last,
    text: !last ? "" : last.needsCheck ? "Check list status" :
      "Last check · " + (phases[last.status] || "List") + " · " + last.completed + "/" + last.total + " finished",
  });
}

function validReport(data, name) {
  const batch = data?.batch;
  // A removed recipe can still have an active list. Keep stop available.
  return data?.name === name &&
    (/^[\da-f]{64}$/.test(data.recipe_revision) || (data.recipe_revision === "" && !data.can_start && batch)) &&
    typeof data.batch_revision === "string" && data.batch_revision &&
    typeof data.can_start === "boolean" &&
    Number.isInteger(data.max_tasks) && data.max_tasks >= 2 && data.max_tasks <= 10 &&
    Number.isInteger(data.max_task_chars) && data.max_task_chars > 0 && data.max_task_chars <= 4000 &&
    (data.remaining_today === null || (Number.isInteger(data.remaining_today) && data.remaining_today >= 0)) &&
    (batch === null || (typeof batch?.id === "string" && batch.id && Object.hasOwn(phases, batch.status) &&
      Array.isArray(batch.tasks) && batch.tasks.length >= 2 && batch.tasks.length <= 10 &&
      batch.tasks.every(row => typeof row?.task === "string" && Object.hasOwn(steps, row.status))));
}

function resultLink(row, i) {
  if (!["completed", "failed", "blocked"].includes(row.status)) return null;
  if (typeof row.run_id === "string" && /^run-[A-Za-z0-9_-]{5,76}$/.test(row.run_id)) {
    return el("a", {
      id: "batch-run-" + i,
      href: "#/runs/" + row.run_id, class: "link", text: "View run",
      attrs: { "aria-label": "View run for task " + (i + 1) },
    });
  }
  if (row.status === "failed" || (row.status === "blocked" && row.started_at)) {
    return el("a", { href: "#/runs", class: "link", text: "Browse all runs" });
  }
  return null;
}

function listRows(tasks) {
  return el("ol", { class: "factory-batch-rows" }, tasks.map((row, i) => el("li", {
    attrs: { "data-step": row.status },
  }, el("span", { class: "factory-batch-index", text: i + 1 }),
  el("div", { class: "factory-batch-item" },
    el("span", { class: "factory-batch-task", dir: "auto", text: row.task }),
    row.status ? el("strong", { text: steps[row.status] }) : null,
    row.message && row.status !== "skipped" ? note(row.message) : null,
    resultLink(row, i),
  ))));
}

function editor(state, report, redraw, run) {
  const cap = Math.min(report.max_tasks, report.remaining_today ?? report.max_tasks);
  const input = el("textarea", {
    id: "batch-input", rows: 4, value: state.draft,
    attrs: {
      placeholder: "Add a keyboard shortcut to Search\nTest the empty state in Reports",
      autocomplete: "off", "aria-describedby": "batch-hint batch-count",
    },
  });
  const guard = guardSavedText(input);
  const count = el("span", { id: "batch-count", class: "factory-task-meta", attrs: { role: "status" } });
  const review = action("review", "Review list", () => {
    if (!guard.valid() || !validate()) return;
    state.review = { tasks: lines(), report };
    redraw("batch-heading");
  }, "primary");
  const lines = () => input.value.split(/[\n\u2028\u2029]/).map(line => line.trim()).filter(Boolean);
  function validate() {
    const tasks = lines();
    let issue = "";
    if (tasks.length > cap) issue = "Keep " + cap + " tasks or fewer.";
    else if (new Set(tasks).size !== tasks.length) issue = "Remove duplicate tasks.";
    else if (tasks.some(t => t.startsWith("-"))) issue = "Remove leading dashes.";
    else if (tasks.some(t => /[\u0000-\u0008\u000B-\u001F\u007F-\u009F]/.test(t))) issue = "Remove control characters.";
    else if (tasks.some(t => Array.from(t).length > report.max_task_chars)) {
      issue = "Limit each task to " + report.max_task_chars + " characters.";
    }
    count.textContent = issue || tasks.length + " of " + cap + " tasks";
    count.className = issue ? "field-error" : "factory-task-meta";
    review.disabled = !!issue || tasks.length < 2;
    return !review.disabled;
  }
  input.addEventListener("input", () => {
    state.draft = input.value;
    run.hasListDraft = Boolean(state.draft);
    validate();
  });
  validate();
  return el("div", { class: "factory-batch-editor" },
    el("label", { attrs: { for: input.id }, text: "One task per line" }),
    el("span", { id: "batch-hint", class: "factory-task-meta", text:
      "Choose " + (cap === 2 ? "2" : "2 to " + cap) + " distinct tasks. Eva runs them in order." }),
    input, guard.warning, el("div", { class: "factory-batch-line" }, count, review),
  );
}

function reviewNotes(factory, report) {
  const { limits, deliver } = report;
  return el("div", { class: "factory-batch-review" },
    el("strong", { text: "Worker " + factory.worker + " · Autonomous · Turbo" }),
    el("code", { text: factory.folder }),
    note(limits.minutes_per_run + " min per task · " + limits.runs_per_day + " runs per day" +
      (report.remaining_today === null ? "" : " · " + report.remaining_today + " left today")),
    el("details", { class: "factory-batch-checks" },
      el("summary", { text: "Checks for each task" }),
      factory.checks.map(text => el("code", { text }))),
    note(deliver.mode === "merge" ? "Each task can merge into " + deliver.target_branch + " after checks."
      : "In Git, each task uses its own branch and may miss earlier edits. Other folders may change in place."),
    note("Tasks can edit files and use provider credits. Eva stops the list if a task fails or needs review."),
  );
}

// Practice is entirely local to this panel. There is no request or worker.
function practice(state, panel, redraw) {
  const tasks = ["Label the search field", "Check the empty state", "Update the help page"];
  const demo = state.demo;
  const line = el("div", { class: "actions" });
  if (active(demo)) {
    line.append(action("next", "Finish sample task", () => {
      const current = demo.tasks.findIndex(t => t.status === "running");
      demo.tasks[current].status = "completed";
      if (demo.status === "stopping") {
        demo.status = "stopped";
        for (const row of demo.tasks.slice(current + 1)) row.status = "skipped";
      } else if (current + 1 === demo.tasks.length) demo.status = "completed";
      else demo.tasks[current + 1].status = "running";
      redraw("batch-heading");
    }, "primary"));
    if (demo.status === "running") line.append(action("stop", "Stop after current", () => {
      demo.status = "stopping";
      redraw("batch-next");
    }));
  } else line.append(action("practice", demo ? "Practice again" : "Start practice", () => {
    state.demo = { status: "running", tasks: tasks.map((task, i) => ({ task, status: i ? "pending" : "running" })) };
    redraw("batch-next");
  }, "primary"));
  panel.append(note("Practice only. No worker starts or files change."),
    demo ? progress(demo, line) : listRows(tasks.map(task => ({ task }))));
  if (!demo) panel.append(line);
}

function progress(batch, actions, stale = false) {
  const done = finished(batch);
  const label = done + " of " + batch.tasks.length + " finished";
  return el("div", { class: "factory-batch-progress" },
    el("div", { class: "factory-batch-line", attrs: { role: "status" } },
      el("strong", { text: (stale ? "Last check · " : "") + phase(batch) }), note(label)),
    el("progress", { value: done, max: batch.tasks.length, attrs: { "aria-label": label } }),
    actions,
    !active(batch) && batch.message && !batch.tasks.some(t => t.message === batch.message) ? note(batch.message) : null,
    listRows(batch.tasks),
  );
}

// Re-rendering a factory must not submit or retry anything. Keep one request
// and one status timer per panel, including across redraws of the same owner.
export function withTaskList(single, factory, run, props) {
  const demo = factory.batch_preview === true;
  if (factory.machine || (!demo && factory.batch_supported !== true)) return single;
  const session = currentSessionRevision();
  let state = panels.get(run);
  if (state?.session !== session) {
    state = { session, list: Boolean(run.prepareList || (!run.task && snapshot(factory))),
      focusList: Boolean(run.prepareList), draft: "" };
    delete run.prepareList;
    panels.set(run, state);
  }
  if (run.watchList && !demo) {
    // Re-enter from Watch on a fresh GET. Preserve local drafts but never
    // restore an earlier review or give controls for a replacement list.
    state.expected = run.watchList;
    delete run.watchList;
    state.focusList = state.list = true;
    state.editing = false;
    state.error = "";
    state.report = state.review = null;
    if (!state.posting) {
      state.request?.abort();
      state.request = null;
    }
  }
  const panel = el("section", { class: "factory-subpanel factory-batch", attrs: { "aria-labelledby": "batch-heading" } });
  const switcher = el("div", { class: "segmented factory-task-modes", attrs: { role: "group", "aria-label": "Run mode" } });
  const root = el("div", { class: "factory-task-panel" }, switcher, panel, single);
  const mounted = () => root.isConnected && state.redraw === redraw && currentSessionRevision() === session;
  const endpoint = "/api/local/factories/" + encodeURIComponent(factory.name) + "/batch";
  const singleMode = mode(false, "One task");
  const listMode = mode(true, "Run a list");
  switcher.append(singleMode, listMode);

  function mode(list, text) {
    return el("button", {
      type: "button", class: "seg-btn", text, id: list ? "batch-list" : "batch-single",
      on: { click: () => {
        if (!mounted() || state.list === list) return;
        state.list = list;
        state.review = null;
        redraw();
        if (list && !demo) update();
        if (!list && state.report?.batch) props.onRefreshTasks(run);
      } },
    });
  }

  async function update(body) {
    if (!mounted() || demo || !state.list || state.posting || (state.request && body?.action !== "stop")) return;
    clearTimeout(state.timer);
    state.request?.abort();
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 12000);
    state.request = controller;
    state.posting = body?.action;
    run.listPosting = Boolean(body);
    const silent = !body && !state.error && active(state.report?.batch);
    let unchanged = false;
    if (!silent) redraw();
    try {
      const data = await request(endpoint, {
        method: body ? "POST" : "GET", body, signal: controller.signal, redirect: "error",
      });
      if (state.request !== controller || session !== currentSessionRevision()) return;
      if (!validReport(data, factory.name) ||
          (body?.action === "stop" && data.batch?.id !== body.id) ||
          (body?.action === "start" && JSON.stringify(data.batch?.tasks.map(t => t.task)) !== JSON.stringify(body.tasks))) {
        throw new Error();
      }
      if (state.expected && !body && (data.machine || data.batch?.id !== state.expected ||
          (data.folder != null && data.folder !== factory.folder))) {
        state.report = null;
        state.error = "This task list is no longer available. Close Tasks and runs and reopen it to see the latest list.";
        return;
      }
      unchanged = silent && JSON.stringify(data) === JSON.stringify(state.report);
      // The shell can have loaded just before a local safety change. Compare
      // the host's current level even on the first list read after a reload.
      const policyChanged = data.work_level && data.work_level !== props.workLevel?.level &&
        state.report?.work_level !== data.work_level;
      state.lostList = Boolean(state.report?.batch && !data.batch);
      state.error = "";
      state.report = data;
      if (data.batch && (body || active(data.batch))) {
        state.editing = false;
        if (body?.action === "start") {
          state.draft = "";
          if (state.expected) state.expected = data.batch.id;
          run.hasListDraft = false;
        }
      }
      if (policyChanged && state.mounted()) props.onListPolicyChange?.();
    } catch (err) {
      if (state.request !== controller || session !== currentSessionRevision()) return;
      state.error = err.status ? err.message : body ? "Couldn’t confirm the request. Refresh before trying again."
        : "Couldn’t check the list. The last status may be out of date.";
    } finally {
      clearTimeout(timer);
      if (state.request === controller && session === currentSessionRevision()) {
        run.listPosting = false;
        state.posting = state.request = state.review = null;
        if (unchanged && mounted()) state.timer = setTimeout(() => update(), 2000);
        else if (state.mounted()) state.redraw(body ? "batch-heading" : null);
      }
    }
  }

  function blocked(report) {
    if (!report.can_start) return report.reason || "This factory can only run one task at a time.";
    if (run.changed || run.revision !== report.recipe_revision) return "The factory changed. Review it under One task.";
    if (run.loading) return "A single task is in progress.";
    if (report.folder !== factory.folder || report.worker !== factory.worker ||
        (factory.effective_level || factory.level) !== "autonomous" || report.work_level !== "turbo" ||
        factory.checks_proven !== true || !Array.isArray(factory.checks) || !factory.checks.length ||
        !factory.checks.every(c => typeof c === "string" && c.trim()) || report.remaining_today === null ||
        !report.limits?.minutes_per_run || !report.limits?.runs_per_day || !report.limits?.runs_at_once ||
        !(report.deliver?.mode === "branch" || (report.deliver?.mode === "merge" && report.deliver.target_branch))) {
      return "Refresh Build to review the current factory before starting.";
    }
    if (report.remaining_today !== null && report.remaining_today < 2) return "Fewer than two runs remain today.";
    return "";
  }

  function showReport(report) {
    const batch = report.batch;
    const running = active(batch);
    const refresh = action("refresh", "Refresh", () => update(), "quiet", Boolean(state.request));
    const actions = el("div", { class: "actions" });
    if (state.error) panel.append(notice("warn", state.error));
    else if (state.lostList) panel.append(notice("warn", "Eva no longer has the last list. Check individual runs before starting again."));
    const reason = blocked(report);
    if (batch && (!state.editing || running || reason || state.error)) {
      if (batch.status === "running") {
        actions.append(action("stop", state.posting === "stop" ? "Requesting stop…" : "Stop after current",
          () => update({ action: "stop", id: batch.id }), "", Boolean(state.posting)));
      }
      if (!running && !state.error && !reason) actions.append(action("new", "New list", () => {
        state.editing = true;
        redraw("batch-input");
      }, "", Boolean(state.request)));
      if (!state.error && !state.posting && /^[a-zA-Z0-9_-]{1,64}$/.test(factory.name) && /^[a-zA-Z0-9_-]{1,80}$/.test(batch.id)) {
        actions.append(el("a", { id: "batch-watch", class: "btn sm quiet", text: "Watch list",
          href: "#/watch-factory?view=automation&factory=" + encodeURIComponent(factory.name) +
            "&batch=" + encodeURIComponent(batch.id) }));
      }
      actions.append(refresh);
      panel.append(progress(batch, actions, !!state.error));
      if (running && !state.error) panel.append(note(batch.status === "stopping" ? "Eva will skip the remaining tasks."
        : "You can close this page. Restarting Eva clears the list."));
      if (!running && !state.error && reason && reason !== batch.message &&
          !batch.tasks.some(row => row.message === reason)) panel.append(notice("warn", reason));
      if (batch.updated_at) panel.append(note("Updated " + formatClockTime(batch.updated_at)));
      return;
    }
    if (state.error || reason) {
      if (!state.error) panel.append(notice("warn", reason));
      if (!state.error && factory.level !== "autonomous") panel.append(note("See Setup → Change level for this factory’s options."));
      actions.append(refresh);
    } else if (state.review?.report === report) {
      const review = state.review;
      panel.append(listRows(review.tasks.map(task => ({ task }))), reviewNotes(factory, report));
      actions.append(action("start", state.posting ? "Starting…" : "Start " + review.tasks.length + " tasks", () => {
        if (state.review !== review || state.report !== report || blocked(report) ||
            run.checking || !run.checkedAt || state.error) return;
        update({ action: "start", confirm: true, expected_recipe_revision: report.recipe_revision,
          expected_batch_revision: report.batch_revision, tasks: review.tasks });
      }, "primary", Boolean(state.request || props.loading)), action("edit", "Edit list", () => {
        state.review = null;
        redraw("batch-input");
      }, "quiet", Boolean(state.request)));
    } else {
      panel.append(editor(state, report, redraw, run));
      if (batch) actions.append(action("back", "Back to last list", () => {
        state.editing = false;
        redraw("batch-heading");
      }, "quiet"));
    }
    if (actions.children.length) panel.append(actions);
  }

  function redraw(focus) {
    clearTimeout(state.timer);
    const prior = focus || (panel.contains(document.activeElement) && document.activeElement.id);
    panel.hidden = !state.list;
    single.hidden = state.list;
    listMode.setAttribute("aria-pressed", String(state.list));
    singleMode.setAttribute("aria-pressed", String(!state.list));
    const batch = state.report?.batch;
    if (state.report) {
      // Reopen on the list if the owner hid the panel before start returned.
      // A pending request is never evidence that a worker started.
      const last = state.posting === "start" || (state.error && !batch) ? { needsCheck: true }
        : batch && { status: batch.status, completed: finished(batch), total: batch.tasks.length };
      snapshots.set(factory, { session, batch: last });
      root.closest(".factory-card")?.querySelector(".factory-batch-snapshot")?.replaceWith(batchSnapshot(factory));
    }
    if (!state.list) return;
    const heading = el("h3", { id: "batch-heading", tabIndex: -1, class: "factory-subpanel-title",
      text: (demo ? "Practice" : state.review ? "Review tasks" : "Task list") + " · " + factory.name });
    panel.replaceChildren(heading);
    if (demo) practice(state, panel, redraw);
    else if (!state.report || ((run.checking || (state.request && !state.posting)) && (!batch || state.editing))) {
      panel.append(state.error ? notice("warn", state.error) : note("Checking the factory…"));
      if (state.error) panel.append(action("refresh", "Refresh", () => update(), "", Boolean(state.request)));
    } else if (!run.checkedAt && !batch) {
      panel.append(notice("warn", run.error || "Couldn’t verify this factory. Refresh under One task."));
    } else showReport(state.report);
    if (mounted() && prior) (panel.querySelector("#" + prior) || heading).focus({ preventScroll: !focus });
    if (state.focusList) queueMicrotask(() => {
      if (!mounted() || !state.list || (!batch && !state.error && (!state.report || run.checking))) return;
      state.focusList = false;
      if (document.activeElement === document.body || document.activeElement?.tagName === "H1") {
        (panel.querySelector("#batch-input") || heading).focus({ preventScroll: true });
        heading.scrollIntoView({ block: "start", behavior: "instant" });
      }
    });
    if (active(batch) && !state.error && !state.request && mounted()) state.timer = setTimeout(() => update(), 2000);
  }

  state.redraw = redraw;
  state.mounted = mounted;
  redraw();
  queueMicrotask(() => {
    if (!mounted() || demo || !state.list || state.request || state.error) return;
    if (!state.report) update();
    else if (active(state.report.batch)) state.timer = setTimeout(() => update(), 2000);
  });
  return root;
}
