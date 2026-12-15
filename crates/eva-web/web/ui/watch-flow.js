// Read-only projections. A recipe describes possible steps. Run stages show
// execution. A Work exchange is scoped to the already-open session's events.
// No import from the API, no clock and no linkage by title, folder or model.
import { currentActivity, formatClockTime, formatDuration, friendlyWorkerName,
  heldBackReason, isHeldBack, runPaused, runQueued, runStageState, runStateLabel, runWantsReply, shortRunTitle } from "./dom.js";
import { handoff } from "./watch-sources.js";

const rows = value => Array.isArray(value) ? value.filter(row => row && typeof row === "object") : [];
const text = value => typeof value === "string" ? value.trim() : "";
const clock = value => {
  const ms = Date.parse(text(value));
  return Number.isFinite(ms) ? new Date(ms).toLocaleTimeString([], { hour12: false }) : "";
};
const labels = new Map(Object.entries({
  done: "Done", running: "Working", waiting: "Waiting", pending: "Pending", queued: "Queued",
  paused: "Paused", failed: "Failed", blocked: "Held back", skipped: "Skipped", stopped: "Stopped",
  not_run: "Not run", planned: "Planned", recorded: "Recorded", unknown: "Unknown",
}));
export const phase = state => labels.get(state) || "Unknown";
const join = (...parts) => parts.filter(Boolean).join(" · ");

export function stagedFlow(run) {
  const stopped = runQueued(run) || runPaused(run);
  const held = isHeldBack(run);
  const request = runWantsReply(run);
  const active = !held && !stopped && run.state === "running";
  const activity = held ? heldBackReason(run) : currentActivity(run);
  const nodes = [], links = [], events = [];
  const steps = rows(run.timeline);
  if (steps.length !== run.timeline?.length) steps.length = 0;
  for (const step of steps) {
    const id = "step-" + nodes.length;
    const raw = runStageState(run, step.state);
    const stale = (raw === "running" && !active) || (raw === "waiting" && (held || run.state !== "waiting"));
    const state = held && raw === "failed" ? "blocked" : !stale && labels.has(raw) ? raw : "unknown";
    const title = text(step.title) || text(step.id) || "Stage";
    const known = !["pending", "unknown", "queued", "paused"].includes(state);
    const stamp = known ? clock(step.finished_at) || clock(step.started_at) : "";
    const elapsed = known ? formatDuration(step.seconds) : "";
    const details = state === "blocked" ? activity : known ? text(step.detail) : "";
    const current = step.id && run.stage?.id === step.id;
    const note = current && ["waiting", "paused", "queued", "running"].includes(state) ? activity || details : details;
    const worker = known ? friendlyWorkerName(step.model) : "";
    if (nodes.length) links.push({ from: nodes.at(-1).id, to: id });
    nodes.push({ id, title, symbol: step.id, state, elapsed, worker, note,
      metadata: known ? join(step.started_at && ("Started " + formatClockTime(step.started_at)),
        step.finished_at && ("Ended " + formatClockTime(step.finished_at))) : "" });
    if (state !== "pending" && state !== "unknown") {
      events.push({ id, stamp, label: title, text: join(phase(state), elapsed, details) });
    }
  }
  const current = nodes.find(n => ["waiting", "running", "queued", "paused", "blocked", "failed"].includes(n.state)) ||
    nodes.findLast(n => n.state !== "pending" && n.state !== "skipped") || nodes[0];
  if (active) {
    for (const step of rows(run.live?.recent).slice(0, 5).reverse()) {
      // Workbench can include steps from an earlier stage. Do not assign them to a node.
      if (text(step.line)) events.push({ stamp: clock(step.at), label: text(step.tool) || "Activity", text: step.line });
    }
  }
  return {
    kind: "run", title: run.title || run.id, caption: join(runStateLabel(run),
      !stopped && run.state !== "waiting" && formatDuration(run.elapsed_s),
      run.harness !== "agent" && friendlyWorkerName(run.harness)), activity, current: current?.id, nodes, links,
    events: events.reverse(), relation: "Stage order", log: "Run activity",
    request, action: { href: "#/runs/" + encodeURIComponent(run.id), label: request ? "Review in Runs" : "Open run" },
  };
}

export function factoryFlow(graph, inspection) {
  const nodes = [], links = [], events = [], ids = new Set();
  for (const step of rows(graph.nodes)) {
    if (!text(step.id) || ids.has(step.id)) return null;
    ids.add(step.id);
    nodes.push({ id: step.id, title: text(step.label) || step.id, state: "planned",
      symbol: step.id, note: text(step.summary), reason: text(step.why), risk: text(step.risk) });
  }
  for (const { from, to } of rows(graph.links)) {
    if (!ids.has(from) || !ids.has(to) || from === to) return null;
    links.push({ from, to });
  }
  // Factory command records have a different identity and lifetime from
  // Workbench runs. They cannot establish that any individual step ran.
  const active = rows(inspection?.active_runs).filter(row => row.status === "running");
  for (const row of active) {
    events.push({ stamp: clock(row.started_at), label: join("Started", friendlyWorkerName(row.worker)),
      text: text(row.task_summary) || "Factory command running" });
  }
  const last = inspection?.latest_result;
  if (last && ["finished", "failed"].includes(last.status)) {
    events.push({ stamp: clock(last.finished_at), label: "Last command " + last.status, text: formatClockTime(last.finished_at) });
  }
  return {
    kind: "factory", title: graph.name, caption: join("Factory plan", graph.effective_level || graph.level,
      graph.worker !== "auto" && friendlyWorkerName(graph.worker),
      active.length && active.length + (active.length === 1 ? " active command" : " active commands")),
    current: nodes[0]?.id, nodes, links, events,
    relation: "Recipe order", log: "Factory commands",
    activity: graph.level_note || "These are planned steps. Choose a staged run to see execution.",
    empty: Array.isArray(inspection?.active_runs) ? "No current command or recent result reported." : "Command status unavailable.",
    action: { href: "#/factories/" + encodeURIComponent(graph.name), label: "Open factory" },
  };
}

const listStates = new Map(Object.entries({
  running: "Running", stopping: "Stopping", completed: "Finished",
  stopped: "Stopped", failed: "Failed", blocked: "Blocked",
}));
const taskStates = new Map(Object.entries({
  pending: "pending", running: "running", completed: "done", blocked: "blocked", failed: "failed", skipped: "skipped",
}));
const workerName = name => name === "replay" ? "Offline replay" : name === "auto" ? "" : text(name);

// Task order is explicit. Never infer a live Workbench ID from titles, timestamps or
// folder names. In particular, a configured worker can resolve to a different profile.
export function batchFlow(report) {
  const batch = report?.batch;
  const tasks = rows(batch?.tasks);
  if (!listStates.has(batch?.status) || tasks.length !== batch.tasks?.length ||
      tasks.length < 2 || tasks.length > 10) return null;
  const live = ["running", "stopping"].includes(batch.status);
  const runs = new Set(), nodes = [], links = [], events = [];
  for (const [i, task] of tasks.entries()) {
    let state = taskStates.get(task.status);
    const title = text(task.task);
    if (!title || !state || (live ? !["done", "running", "pending"].includes(state) :
        ["running", "pending"].includes(state)) || (batch.status === "completed" && state !== "done") ||
        (!["pending", "skipped"].includes(state) && i && tasks[i - 1].status !== "completed")) return null;
    const settled = ["done", "blocked", "failed"].includes(state);
    const run = settled && typeof task.run_id === "string" && /^run-[A-Za-z0-9_-]{5,76}$/.test(task.run_id) && task.run_id;
    if (run && runs.has(run)) return null;
    if (run) runs.add(run);
    const request = run && state === "blocked" && ["input", "approval"].includes(task.request) && task.request;
    if (request) state = "waiting";
    if (!run && state === "done") state = "recorded";
    const id = "task-" + (i + 1), number = "Task " + (i + 1);
    const worker = run && workerName(task.worker);
    const configured = !settled && state !== "skipped" && (batch.worker === "auto" ? "Auto" : workerName(batch.worker));
    const started = (settled || state === "running") && clock(task.started_at);
    const ended = settled && clock(task.finished_at);
    const ms = started && ended ? Date.parse(task.finished_at) - Date.parse(task.started_at) : -1;
    const elapsed = ms < 0 ? "" : ms > 0 && ms < 1000 ? "<1s" : formatDuration(ms / 1000);
    const waiting = state === "pending" && i && tasks[i - 1].status !== "completed";
    const badge = request === "approval" ? "Approval" : request ? "Question" :
      state === "done" ? "Verified" : state === "blocked" ? "Blocked" : waiting ? "Waiting" : phase(state);
    let note = text(task.message);
    if (request) note = "Open the run to check whether it still needs you. The list stays stopped.";
    if (settled && started && !run) note = join(note, "No matching run ID was confirmed.");
    if (state === "running") note = "Waiting for a verified Workbench result.";
    if (state === "pending") note = batch.status === "stopping" ? "Eva will skip this task." :
      waiting ? "Waiting for task " + i + " to finish and pass its checks." : "Checking the factory before launch.";
    if (state === "recorded") note = "The list reported completion without a matching run ID.";
    const symbol = request ? "approval" : state === "running" ? "build" : state === "done" ? "review" :
      settled ? "reproduce" : "plan";
    if (i) links.push({ from: nodes.at(-1).id, to: id });
    nodes.push({
      id, title, symbol, state, elapsed, badge, note, run, request,
      worker: worker || (configured && "Configured worker · " + configured) || "",
      role: join(number, worker), short: number,
      metadata: join(started && ("Started " + started), ended && ("Ended " + ended)),
    });
    if (settled || state === "running") {
      events.push({ id, stamp: ended || started || "", label: join(number, badge, worker), text: shortRunTitle(title) });
    }
  }
  const verified = nodes.filter(n => n.state === "done").length;
  const current = nodes.find(n => ["waiting", "running", "blocked", "failed"].includes(n.state)) ||
    nodes.find(n => n.state === "pending") || nodes.findLast(n => n.state !== "skipped") || nodes[0];
  const missing = nodes.some(n => n.state === "recorded");
  const status = batch.status === "completed" && missing ? "Check results" : listStates.get(batch.status);
  const skipped = nodes.filter(n => n.state === "skipped").length;
  let activity = text(batch.message) || status;
  if (current.request) activity = join(current.short, (current.worker || "The worker") + " requested " + current.request);
  else if (batch.status === "running") activity = join(current.short, shortRunTitle(current.title, 64));
  else if (["blocked", "failed"].includes(current.state)) {
    activity = join(current.short + " " + current.state, skipped && skipped + " skipped");
  } else if (missing) activity = "Some tasks have no matching run ID.";
  const target = new URLSearchParams({ factory: report.name, batch: batch.id });
  return {
    kind: "batch", title: report.name, caption: verified + " of " + nodes.length + " verified",
    relation: status, activity, current: current.id, nodes, links, events: events.reverse(),
    // This is a recorded request. Only the run itself can confirm that it's still open.
    requestedRun: current.request ? current.run : null,
    log: "Task activity", empty: "No tasks have started.", action: { href: "#/factories?" + target, label: "Manage in Build" },
  };
}

// A peer's name is a display label, never an identity. Only the exact IDs in
// one turn can connect a reply or tool call. An orphan is still worth reading.
export function helperFlow(session, events) {
  const nodes = [], links = [], log = [], helpers = new Map(), refs = new Map();
  const messageKeys = new Map();
  function record(key, id) {
    if (key) refs.set(key, refs.has(key) ? null : id);
  }
  const own = events.filter(e => e && (!e.session_id || e.session_id === session.id));
  const lastTurn = own.findLastIndex(e => e.kind === "user_message");
  const turn = own.slice(Math.max(0, lastTurn));
  const tools = new Map();
  for (const e of turn) {
    const p = e.payload || {}, d = p.detail || {};
    const id = "event-" + e.seq;
    if (!Number.isSafeInteger(e.seq) || e.seq <= 0) continue;
    const stamp = clock(e.created_at);
    if (e.kind === "tool_start" && text(p.tool_call_id)) {
      record("tool:" + p.tool_call_id, id);
      tools.set(id, { id, title: text(p.tool_name) || "Tool call", state: "recorded", symbol: "build",
        note: "This tool call started a helper.", seq: e.seq, metadata: stamp });
      continue;
    }
    const relay = e.kind === "status" && handoff(p);
    if (!relay) continue;
    if (relay.kind === "activity") {
      if (!text(d.id)) continue;
      const start = p.state === "helper_start";
      let n = helpers.get(d.id);
      const parent = text(d.parent_tool_call_id) ? "tool:" + d.parent_tool_call_id : "";
      if (!n || start || n.agent !== d.agent || (parent && n.parent && parent !== n.parent)) {
        if (n?.state === "running") n.state = "recorded";
        n = { id, seq: e.seq, title: relay.from, worker: relay.from, symbol: "build" };
        n.agent = d.agent;
        helpers.set(d.id, n);
        nodes.push(n);
      }
      n.latest = e.seq;
      n.note ||= relay.text;
      n.metadata = join(stamp, n.note !== relay.text && relay.text);
      if (start) n.began = Date.parse(text(e.created_at));
      // Only a second, later observation can establish a duration.
      const duration = Date.parse(text(e.created_at)) - n.began;
      n.elapsed = duration > 0 ? duration < 1000 ? "<1s" : formatDuration(duration / 1000) : "";
      if (p.state === "helper_done") {
        n.state = d.status === "completed" ? "done" : d.status === "failed" ? "failed" :
          d.status === "aborted" ? "stopped" : "unknown";
        helpers.delete(d.id);
      } else {
        n.state = session.live && ["running", "starting", "needs_you"].includes(session.status) ? "running" : "recorded";
      }
      if (parent) n.parent = parent;
      log.push({ id: n.id, seq: e.seq, stamp, label: join(relay.from, start ? "Started" : ""), text: relay.text });
    } else {
      const kind = { answer: "Reply", advice: "Advice", question: "Question", message: "Message" }[relay.kind];
      const who = [relay.from, relay.to].filter(Boolean).join(" → ");
      const n = { id, seq: e.seq, title: kind || "Message", worker: who, note: relay.text,
        symbol: "message", state: "recorded", metadata: stamp };
      if (relay.from && relay.to) n.parties = [relay.from, relay.to];
      n.exchange = ["question", "message", "answer"].includes(relay.kind);
      if (n.exchange && text(d.message_id)) {
        const key = "msg:" + d.message_id;
        record(key, id);
        if (!text(d.reply_to)) messageKeys.set(id, key);
      }
      if (n.exchange && text(d.reply_to)) n.parent = "msg:" + d.reply_to;
      nodes.push(n);
      log.push({ id, seq: e.seq, stamp, label: join(who, kind), text: relay.text });
    }
  }
  if (!nodes.length) return null;
  const parents = new Set(nodes.map(n => refs.get(n.parent)).filter(Boolean));
  for (const id of parents) if (tools.has(id)) nodes.push(tools.get(id));
  // Counts describe the session. Do not assign a person's decision to a
  // particular helper or copy the raw approval payload onto the map.
  const count = (n, kind) => Number.isSafeInteger(n) && n > 0 && n + " " + kind + (n === 1 ? "" : "s");
  const requests = join(count(session.pending_questions_count, "question"), count(session.pending_approvals_count, "approval"));
  const pending = Boolean(session.live && (session.status === "needs_you" || requests));
  if (pending) nodes.push({ id: "request", seq: Number.MAX_SAFE_INTEGER, title: "Needs you", symbol: "approval",
    worker: "Work session", state: "waiting", metadata: requests, note: "Open the session to review the request." });
  // Bound DOM work on a streaming tail. Do not draw arrows to missing events.
  const shown = nodes.sort((a, b) => (a.latest || a.seq) - (b.latest || b.seq)).slice(-12).sort((a, b) => a.seq - b.seq);
  for (const child of shown) {
    const parent = shown.find(n => n.id === refs.get(child.parent));
    if (parent && parent.seq < child.seq) links.push({ from: parent.id, to: child.id });
  }
  // A message can be informational. Even a question mark does not establish
  // that an agent is blocked. Describe only what the recorded IDs can prove.
  for (const n of shown) {
    const key = messageKeys.get(n.id);
    if (key && refs.get(key) === n.id && !links.some(l => l.from === n.id)) {
      n.metadata = join(n.metadata, "No linked reply in recent events.");
    }
  }
  const exchange = shown.find(n => n.exchange && n.id === log.at(-1)?.id);
  const active = shown.filter(n => n.state === "running").length;
  const period = lastTurn < 0 ? "Recent events" : session.live && ["starting", "running", "needs_you"].includes(session.status) ? "Current turn" : "Latest turn";
  return {
    kind: "work", title: "Agent activity", request: pending, caption: active ? active + " working" : period,
    relation: pending ? requests || "Needs you" : active ? period : "Calls & replies",
    activity: "Arrows show matched tool calls and replies.",
    current: pending ? "request" : exchange?.id || shown.find(n => n.state === "running")?.id || shown.at(-1).id,
    nodes: shown, links,
    action: { label: pending ? "Review in Work" : "Open in Work", href: "#/work/s/" + encodeURIComponent(session.id) },
    log: "Recent exchanges", events: log.reverse().slice(0, 20),
  };
}

// A fixed, local teaching example. Its elapsed times are positions in the
// script, never wall-clock estimates or telemetry from a project.
const tasks = [
  ["plan", "Find the cause", "Planner", "Trace the disappearing day in a saved filter.", []],
  ["approval", "Choose a rule", "You", "Decide how existing dates should behave.", ["plan"]],
  ["build", "Fix the filter", "Builder", "Keep a calendar day separate from a timestamp.", ["approval"]],
  ["reproduce", "Reproduce", "Tester", "Show the failure before applying the fix.", ["approval"]],
  ["review", "Review code", "Reviewer", "Check the change against the date rule.", ["build"]],
  ["gate", "Test the fix", "Tester", "Compare the old and new results in three time zones.", ["build", "reproduce"]],
  ["deliver", "Hand over", "Planner", "Prepare a preview once both checks return.", ["review", "gate"]],
];

// Seconds, focused task, sender, recipient, message, state changes.
const story = [
  [0, "plan", "Planner", "", "After a refresh, Friday turns into Thursday. I’ll trace the saved filter.", { plan: "running" }],
  [12, "approval", "Planner", "You", "Saving midnight as UTC can move the date back. Should old searches keep their original day too?", { plan: "done", approval: "waiting" }],
  [34, "approval", "You", "Planner", "Yes. Preserve the chosen day in new and saved filters. Keep timestamps in UTC.", { approval: "done" }],
  [38, "build", "Planner", "Builder", "Store the filter as a calendar day. Leave time entries alone.", { build: "running" }],
  [41, "reproduce", "Planner", "Tester", "While the fix is in progress, reproduce the bug on the old version.", { reproduce: "running" }],
  [58, "reproduce", "Tester", "Builder", "Stockholm fails at month-end. I’ve saved a case for the regression suite.", { reproduce: "done" }],
  [75, "build", "Builder", "Planner", "The filter now keeps the selected day. The change is ready for checks.", { build: "done" }],
  [79, "gate", "Builder", "Tester", "Run the new case alongside the saved searches in all three zones.", { gate: "running" }],
  [82, "review", "Builder", "Reviewer", "Please check that the change stays inside the filter.", { review: "running" }],
  [104, "review", "Reviewer", "Builder", "Do timed events still use UTC? I need that answer before I can sign off.", { review: "waiting" }],
  [112, "review", "Builder", "Reviewer", "Yes. Only the date filter changed. The time entry code is untouched.", { review: "running" }],
  [138, "review", "Reviewer", "Planner", "I checked the change. It’s ready for preview once the tests pass.", { review: "done" }],
  [160, "gate", "Tester", "Planner", "All six cases passed, including leap day and the saved month-end search.", { gate: "done", deliver: "running" }],
  [174, "deliver", "Planner", "You", "The preview is ready for your review. Nothing has shipped.", { deliver: "done" }],
];

export const replayLength = story.length;
export const replayPeak = story.findIndex(row => row[5].review === "waiting");
export const replayClock = index => {
  const seconds = story[index][0];
  return Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
};

export function replayFlow(index) {
  const nodes = [], links = [], events = [];
  for (const [id, title, worker, note, requires] of tasks) {
    nodes.push({ id, title, symbol: id, worker, note, state: "pending" });
    for (const from of requires) links.push({ from, to: id });
  }
  for (let i = 0; i <= index; i++) {
    const [at, id, from, to, line, changes] = story[i];
    for (const node of nodes) {
      if (changes[node.id]) {
        node.began ??= at;
        node.state = changes[node.id];
        // The script explicitly identifies who asked and who can answer.
        // Clear the pair on the reply without changing the task owner.
        node.parties = node.state === "waiting" && from && to ? [from, to] : null;
        if (node.state === "done") node.ended = at;
      }
      node.elapsed = formatDuration((node.ended ?? at) - node.began);
    }
    events.push({ id, stamp: replayClock(i), label: [from, to].filter(Boolean).join(" → "), text: line, seek: i });
  }
  const review = nodes.find(n => n.id === "review");
  if (review.state === "waiting") review.note = "The reviewer needs an answer from the builder. Testing can continue in parallel.";
  if (nodes.at(-1).state === "pending") {
    const missing = nodes.filter(n => ["review", "gate"].includes(n.id) && n.state !== "done");
    nodes.at(-1).note = "The planner needs " + missing.map(n => n.id === "review" ? "the review" : "the test results").join(" and ") + " before preparing a preview.";
  }
  return {
    kind: "example", title: "Keep the selected date after refresh", caption: "Simulation only",
    current: story[index][1], nodes, links, events: events.reverse(),
    relation: "Dependencies", log: "Team messages",
  };
}
