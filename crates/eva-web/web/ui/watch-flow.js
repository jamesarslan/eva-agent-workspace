// Read-only projections. A recipe describes possible steps. Run stages show
// execution. A Work exchange is scoped to the already-open session's events.
// No import from the API, no clock and no linkage by title, folder or model.
import { currentActivity, formatClockTime, formatDuration, friendlyWorkerName,
  heldBackReason, isHeldBack, runPaused, runQueued, runStageState, runStateLabel } from "./dom.js";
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
  const active = !held && !stopped && run.state === "running";
  const activity = held ? heldBackReason(run) : currentActivity(run);
  const nodes = [], links = [], events = [];
  for (const step of rows(run.timeline)) {
    const id = "step-" + nodes.length;
    const raw = runStageState(run, step.state);
    const state = held && raw === "failed" ? "blocked" : labels.has(raw) ? raw : "unknown";
    const title = text(step.title) || text(step.id) || "Stage";
    const known = !["pending", "unknown", "queued", "paused"].includes(state);
    const stamp = known ? clock(step.finished_at) || clock(step.started_at) : "";
    const elapsed = known ? formatDuration(step.seconds) : "";
    const details = state === "blocked" ? activity : raw !== step.state ? "" : text(step.detail);
    const current = step.id && run.stage?.id === step.id;
    const note = details || (current ? activity : "");
    const worker = known ? friendlyWorkerName(step.model) : "";
    if (nodes.length) links.push({ from: nodes.at(-1).id, to: id });
    nodes.push({ id, title, symbol: step.id, state, elapsed, worker, note,
      metadata: known ? join(step.started_at && formatClockTime(step.started_at),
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
    kind: "run", title: run.title || run.id, caption: join(runStateLabel(run), formatDuration(run.elapsed_s),
      friendlyWorkerName(run.harness)), activity, current: current?.id, nodes, links,
    events: events.reverse(), relation: "Stage order", log: "Run activity",
    action: { href: "#/runs/" + encodeURIComponent(run.id), label: "Open run" },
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
      friendlyWorkerName(graph.worker)), current: nodes[0]?.id, nodes, links, events,
    relation: "Recipe order", log: "Factory commands",
    activity: graph.level_note || "Planned steps only. Choose a staged run to see execution.",
    empty: Array.isArray(inspection?.active_runs) ? "No current command or recent result reported." : "Command status unavailable.",
    action: { href: "#/factories/" + encodeURIComponent(graph.name), label: "Open factory" },
  };
}

// A peer's name is a display label, never an identity. Only the exact IDs in
// one turn can connect a reply or tool call. An orphan is still worth reading.
export function helperFlow(session, events) {
  const nodes = [], links = [], log = [], helpers = new Map(), refs = new Map();
  function record(key, id) {
    if (key) refs.set(key, refs.has(key) ? null : id);
  }
  const lastTurn = events.findLastIndex(e => e?.kind === "user_message");
  const turn = events.slice(Math.max(0, lastTurn));
  const tools = new Map();
  for (const e of turn) {
    if (!e || e.session_id && e.session_id !== session.id) continue;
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
      if (!n || start || n.worker !== relay.from) {
        n = { id, seq: e.seq, title: relay.from, worker: relay.from, symbol: "build" };
        helpers.set(d.id, n);
        nodes.push(n);
      }
      n.note = relay.text;
      n.metadata = stamp;
      if (start) n.began = Date.parse(text(e.created_at));
      if (p.state === "helper_done") {
        n.state = new Map([["completed", "done"], ["failed", "failed"], ["aborted", "stopped"]]).get(d.status) || "unknown";
        n.elapsed = formatDuration((Date.parse(text(e.created_at)) - n.began) / 1000);
      } else {
        n.state = session.live && ["running", "starting", "needs_you"].includes(session.status) ? "running" : "recorded";
      }
      if (text(d.parent_tool_call_id)) n.parent = "tool:" + d.parent_tool_call_id;
      log.push({ id: n.id, stamp, label: join(relay.from, start ? "Started" : ""), text: relay.text });
    } else {
      const kind = { answer: "Reply", advice: "Advice", question: "Question", message: "Message" }[relay.kind];
      const who = [relay.from, relay.to].filter(Boolean).join(" → ");
      const n = { id, seq: e.seq, title: kind || "Message", worker: who, note: relay.text,
        symbol: "message", state: "recorded", metadata: stamp };
      if (text(d.message_id)) record("msg:" + d.message_id, id);
      if (text(d.reply_to)) n.parent = "msg:" + d.reply_to;
      nodes.push(n);
      log.push({ id, stamp, label: join(who, kind), text: relay.text });
    }
  }
  if (!nodes.length) return null;
  const parents = new Set(nodes.map(n => refs.get(n.parent)).filter(Boolean));
  for (const id of parents) if (tools.has(id)) nodes.push(tools.get(id));
  // Bound DOM work on a streaming tail. Do not draw arrows to missing events.
  const shown = nodes.sort((a, b) => a.seq - b.seq).slice(-12);
  for (const child of shown) {
    const parent = shown.find(n => n.id === refs.get(child.parent));
    if (parent && parent.seq < child.seq) links.push({ from: parent.id, to: child.id });
  }
  return {
    kind: "work", title: "Agent activity", caption: "Latest turn", relation: "Calls & replies",
    activity: "Lines connect matching tool calls and replies in this session’s recent events.",
    current: shown.find(n => n.state === "running")?.id || shown.at(-1).id, nodes: shown, links,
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
        if (node.state === "done") node.ended = at;
      }
      node.elapsed = formatDuration((node.ended ?? at) - node.began);
    }
    events.push({ id, stamp: replayClock(i), label: [from, to].filter(Boolean).join(" → "), text: line, seek: i });
  }
  return {
    kind: "example", title: "Keep the selected date after refresh", caption: "Example replay · No live actions",
    current: story[index][1], nodes, links, events: events.reverse(),
    relation: "Dependencies", log: "Team messages",
  };
}
