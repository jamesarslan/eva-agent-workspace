// A project is identified by its registered id or a complete path segment.
// Never infer a live terminal from a session file, a title, or a nearby PID.
import { el, runPaused, runQueued, runStateLabel } from "./dom.js";

const preferences = {
  outside: ["Discover agents started outside Eva", true],
  floor: ["Show the session overview in Watch", true],
};

export function preference(key) {
  try {
    const value = localStorage.getItem("eva.watch." + key);
    if (value !== null) return value === "1";
  } catch { /* Private browsing. */ }
  return preferences[key][1];
}

export function watchSettings() {
  const panel = el("section", { class: "watch-prefs", attrs: { "aria-label": "Live monitor" } },
    el("strong", { text: "Live monitor" }),
    el("a", { href: "#/watch-factory", text: "Watch factory →" }));
  for (const [key, [title]] of Object.entries(preferences)) {
    const input = el("input", { type: "checkbox", checked: preference(key),
      on: { change: () => {
        try { localStorage.setItem("eva.watch." + key, input.checked ? "1" : "0"); }
        catch { input.checked = preference(key); panel.append(" This browser blocks local preferences."); }
      } },
    });
    panel.append(el("label", {}, input, title));
  }
  panel.append(el("small", { text: "On this browser. Open a verified pane to see terminal output." }));
  return panel;
}

export function inside(path, folder) {
  if (typeof path !== "string" || typeof folder !== "string" || !path || !folder) return false;
  // Accept Windows drive and UNC paths. A backslash is a legal filename
  // character on Unix, so keep Unix project boundaries unchanged.
  if (/^(?:[a-z]:[\\/]|\\\\)/i.test(folder)) {
    path = path.replaceAll("\\", "/");
    folder = folder.replaceAll("\\", "/");
  }
  if (/(?:^|\/)\.\.?(?:\/|$)/.test(path)) return false;
  const root = folder.replace(/\/+$/, "");
  return path === folder || path === root || path.startsWith(root + "/");
}

function stateOf(status) {
  if (["queued", "paused", "interrupted"].includes(status)) return status;
  if (["running", "starting"].includes(status)) return "active";
  if (["needs_you", "waiting", "blocked"].includes(status)) return "waiting";
  if (["ended", "done", "completed"].includes(status)) return "done";
  if (status === "failed") return "failed";
  return "idle";
}

// Never infer ownership from a title, a basename or a historical process id.
// A measured zero is different from an unavailable counter.
function processReadings(project, external) {
  const index = new Map();
  const time = Date.parse(external.sampled_at);
  if (external.project !== project.id || external.folder !== project.folder ||
    external.supported !== true || !Number.isFinite(time) || !Array.isArray(external.resources)) return index;
  const direct = external.work_process_only === true;
  const platform = direct ? "windows" : external.platform;
  function counters({ cpu_percent: cpu, rss_bytes: memory, gpu_percent: gpu }) {
    return {
      cpu: Number.isFinite(cpu) && cpu >= 0 ? cpu : null,
      memory: Number.isSafeInteger(memory) && memory >= 0 ? memory : null,
      gpu: !direct && platform !== "macos" && Number.isFinite(gpu) && gpu >= 0 && gpu <= 100 ? gpu : null,
    };
  }
  for (const sample of external.resources) {
    if (!sample || !["Work", "Outside"].includes(sample.source) ||
      typeof sample.session_id !== "string" || !sample.session_id ||
      !Number.isSafeInteger(sample.pid) || sample.pid < 1 ||
      !Number.isSafeInteger(sample.processes) || sample.processes < 1) continue;
    if (direct && (sample.source !== "Work" || sample.processes !== 1 ||
      typeof sample.direct_instance !== "string" || !sample.direct_instance)) continue;
    const key = sample.source + ":" + sample.session_id;
    index.set(key, index.has(key) ? null : {
      time, platform, pid: sample.pid, processes: sample.processes,
      directInstance: direct ? sample.direct_instance : null,
      workInstance: !direct && typeof sample.work_instance === "string" ? sample.work_instance : null,
      ...counters(sample),
      children: !direct && sample.processes > 1 && sample.children ? counters(sample.children) : null,
    });
  }
  return index;
}

export function readingText(key, value) {
  if (!Number.isFinite(value)) return "—";
  if (key !== "memory") return value > 0 && value < 0.1 ? "<0.1%" : Number(value.toFixed(1)) + "%";
  if (value >= 1024 ** 3) return (value / 1024 ** 3).toFixed(2) + " GiB";
  if (value >= 1024 ** 2) return Number((value / 1024 ** 2).toFixed(1)) + " MiB";
  return value > 0 && value < 1024 ? "<1 KiB" : Math.round(value / 1024) + " KiB";
}

// OMP can emit an all-zero object when a provider omits accounting.
// Events are a tail of the transcript, so never sum them into a bill.
export function lastOmpUsage(events) {
  const last = events.findLast(e => e.kind === "turn_end" && e.payload?.status === "turn_end");
  const usage = last?.payload?.usage;
  const count = usage?.totalTokens;
  const cost = usage?.cost?.total;
  const tokens = Number.isSafeInteger(count) && count > 0
    ? count.toLocaleString() + (count === 1 ? " token" : " tokens") : "";
  const estimate = !Number.isFinite(cost) || cost <= 0 ? "" :
    cost < 0.0001 ? "under $0.0001" : "$" + Number(cost.toFixed(4));
  if (!tokens && !estimate) return "Cost unavailable";
  return ["Last OMP step", tokens, estimate ? "Est. " + estimate : "Cost unavailable"].filter(Boolean).join(" · ");
}

function entry(source, data, status, stage) {
  // A chat of a terminal rests. Nothing broke.
  if (data.kept_by === "terminal") {
    status = stage = data.open_in_terminal ? "In a terminal" : data.status === "done" ? "Done" : "Interrupted";
  }
  return {
    id: source + ":" + data.id, source, data, stage: stage || status || "Idle",
    state: stateOf(status), harness: data.harness || data.profile || source,
    label: data.title || data.name || data.harness || "Untitled", cwd: data.cwd || data.repo,
  };
}

export function belongsToProject(path, project, projects) {
  return inside(path, project.folder) && !projects.some(p => p.id !== project.id &&
    inside(p.folder, project.folder) && inside(path, p.folder));
}

// A direct link identifies one local Work session, even when several agents
// share the same folder and task title. Never use a basename to resolve it.
export function projectForSession(id, sessions, projects) {
  if (!id) return null;
  const matches = sessions.filter(s => s.id === id);
  if (matches.length !== 1 || matches[0].machine) return null;
  const session = matches[0];
  const owners = projects.filter(p => !p.machine && p.folder && (session.project_id
    ? p.id === session.project_id : belongsToProject(session.cwd, p, projects)));
  const owner = owners[0];
  return owners.length === 1 && owner.shown !== false && owner.folder_exists !== false ? owner : null;
}

// Factories and projects have separate names. Only an exact, unambiguous
// local folder can connect them. A parent project may own unrelated files.
export function projectForFactory(folder, projects, expectedId) {
  if (typeof folder !== "string" || !/^(?:\/|[a-z]:[\\/]|\\\\)/i.test(folder)) return;
  const found = projects.filter(p => !p.machine && inside(p.folder, folder) && inside(folder, p.folder));
  const project = found.length === 1 && found[0];
  if (!project?.id || project.shown === false || project.folder_exists === false ||
      (expectedId && project.id !== expectedId)) return;
  return project;
}

export function projectRows(project, projects, hub, runs, external, history) {
  const rows = [];
  const workTitles = new Map();
  const samples = processReadings(project, external);
  const belongs = path => belongsToProject(path, project, projects);
  const sessionCounts = new Map();
  for (const { id } of hub.sessions || []) sessionCounts.set(id, (sessionCounts.get(id) || 0) + 1);
  for (const session of hub.sessions || []) {
    if (session.machine || !session.id || sessionCounts.get(session.id) !== 1) continue;
    if (session.project_id ? session.project_id !== project.id : !belongs(session.cwd)) continue;
    const pending = session.pending_questions_count || session.pending_approvals_count;
    const status = pending ? "needs_you" : session.status;
    const row = entry("Work", session, status, pending ? "Needs input" : status?.replaceAll("_", " "));
    row.checkedAt = hub.checked_at;
    const same = workTitles.get(row.label);
    if (same) same.duplicateTitle = row.duplicateTitle = true;
    else workTitles.set(row.label, row);
    if (session.live === true && ["active", "waiting", "idle"].includes(row.state)) {
      row.reading = samples.get(row.id);
      row.directOnly = external.work_process_only === true;
      const progress = hub.progress?.[session.id];
      if (row.state !== "idle" && Number.isSafeInteger(progress?.total) && progress.total > 0 &&
          Number.isSafeInteger(progress.done) && progress.done >= 0 && progress.done <= progress.total) {
        row.progress = progress;
      }
    }
    rows.push(row);
  }
  for (const proc of external.sessions || []) {
    if (!belongs(proc.cwd)) continue;
    const row = entry("Outside", proc, "running", proc.pane ? "tmux " + proc.pane : "Process only");
    const sample = samples.get(row.id);
    if (sample?.pid === proc.pid) row.reading = sample;
    const rel = proc.cwd?.slice(external.folder?.length || project.folder.length).replace(/^\/+/, "");
    row.label = (rel || project.name) + " · " + proc.pid;
    rows.push(row);
  }
  for (const run of runs.runs || []) {
    if (run.machine) continue;
    // Older runs sometimes only record a basename. Require a unique registration.
    const short = !run.repo?.includes("/") && projects.filter(p =>
      p.folder?.replace(/\/+$/, "").split("/").pop() === run.repo);
    if (!belongs(run.repo) && !(short && short.length === 1 && short[0].id === project.id)) continue;
    const waiting = runQueued(run) || runPaused(run);
    rows.push(entry("Run", run, waiting ? run.status : run.state,
      waiting ? runStateLabel(run) : run.stage?.title || runStateLabel(run)));
  }
  const rank = { waiting: 0, active: 1, paused: 2, queued: 3, idle: 4, failed: 5, done: 6 };
  rows.sort((a, b) => rank[a.state] - rank[b.state] ||
    String(b.data.updated_at || "").localeCompare(String(a.data.updated_at || "")));
  if (!belongs(history.folder)) return rows;
  // A Work session is listed above. Its agent saves the same conversation in its own history.
  const inWork = new Set((hub.sessions || []).map(session => session.harness_session_id).filter(Boolean));
  for (const file of history.sessions || []) {
    if (inWork.has(file.session_id)) continue;
    const row = entry("Saved", file, "idle", file.when || "History");
    row.state = "saved";
    row.cwd = history.folder;
    rows.push(row);
  }
  return rows;
}

// Only turn text and public tool activity are echoed in the compact monitor.
export function workLines(events) {
  const lines = [], calls = new Map();
  for (const { kind, payload: p = {} } of events) {
    if (!p) continue;
    const last = lines.at(-1);
    if (kind === "status") {
      const relay = handoff(p);
      if (relay) lines.push({ name: relay.from, text: relay.text, relay });
      if (p.state === "question_answered") lines.push({ name: "You", text: "Question answered" });
      if (p.state === "approval_decided") lines.push({ name: "Review", text: "Decision recorded" });
    }
    if (kind === "approval_request") lines.push({ name: "Review", text: "Approval requested" });
    if (kind === "question") lines.push({ name: "Agent", text: "Waiting for your answer" });
    if (kind === "proof") lines.push({ name: "Evidence", text: "Proof attached in Work" });
    if (kind === "user_message") lines.push({ name: "You", text: p.message });
    if (kind === "text_delta" || kind === "assistant_text") {
      const partial = kind === "text_delta";
      const text = partial ? p.delta : p.text;
      if (typeof text !== "string") continue;
      if (last?.partial && (!p.message_id || p.message_id === last.id)) {
        last.text = partial ? last.text + text : text;
        last.partial = partial;
      } else lines.push({ name: "Agent", id: p.message_id, text, partial });
    }
    if (["tool_start", "tool_update", "tool_end"].includes(kind)) {
      let line = p.tool_call_id && calls.get(p.tool_call_id);
      if (!line) {
        line = { name: p.tool_name || "Tool" };
        if (p.tool_call_id) calls.set(p.tool_call_id, line);
        lines.push(line);
      }
      line.text = kind === "tool_end" ? (p.is_error ? "Failed" : "Finished") :
        (typeof p.partial_result === "string" && p.partial_result.slice(-320)) || p.intent || "Working…";
    }
  }
  return lines.filter(line => line.text).slice(-12);
}

// This example has no tool, terminal, or API handle. Each task can be stopped,
// steered and advanced independently, including the review checkpoint.
const sample = [
  ["Fix date filter", "OMP", "A date disappears after a refresh.", "Found a timezone conversion before saving.", "Keep the local date in the filter.", "Midnight and daylight saving tests passed."],
  ["Review the fix", "Advisor", "Check the change against the brief.", "Only the list and saved filters are affected.", "Should saved searches keep their current dates?", "Existing searches still return the same results."],
  ["Add regression tests", "Codex", "Reproduce the error in two time zones.", "The old version fails one case.", "Add a test for the last day of the month.", "All six date cases pass."],
  ["Check mobile layout", "Claude", "Check the filter on a narrow phone.", "The label wraps at 320 pixels.", "Let the label use the next line.", "All three viewport checks passed."],
  ["Prepare the preview", "OMP", "Build an isolated preview.", "The sample data is ready.", "Wait for the reviewer before packaging.", "Preview built for the sample project."],
  ["Write release notes", "Pi", "Describe the visible change.", "Verified which filters changed.", "Keep the note to one sentence.", "Date filters now keep the day you picked."],
];
export const exampleStages = ["Brief", "Investigate", "Review", "Verify", "Ready"];
export function examples() {
  return sample.map(([label, harness, ...story], index) => {
    const step = [1, 2, 1, 0, 0, 4][index];
    return { id: "demo:" + index, label, harness, source: "Demo", advisor: index === 1, step, story,
      stage: exampleStages[step], state: step === 4 ? "done" : step === 2 ? "waiting" : "active",
      lines: story.slice(0, step + 1).map((text, i) => ({ name: exampleStages[i], text })) };
  });
}
export function advance(row, action = "tick", message = "") {
  if (action === "interrupt") {
    row.state = "idle";
    row.stage = "Paused";
    row.lines.push({ name: "You", text: "Interrupted this task." });
  } else if (message) {
    row.lines.push({ name: "You", text: message }, { name: row.harness, text: "Added to the example brief." });
  } else if (row.state === "idle" && action === "resume") {
    row.state = "active";
    row.stage = exampleStages[row.step];
  } else if (row.state === "active" || (row.state === "waiting" && action === "approve")) {
    if (row.state === "waiting") row.lines.push({ name: "You", text: "Approved the sample change." });
    row.step++;
    row.stage = exampleStages[row.step];
    row.state = row.step === 4 ? "done" : row.step === 2 ? "waiting" : "active";
    row.lines.push({ name: row.stage, text: row.story[row.step] || "Example ready for handover." });
  }
}

// A scripted rehearsal, not a reconstruction of another session.
export const rehearsal = [
  [0, 2, "question", "Can you make the missing day happen again?"],
  [2, 0, "answer", "Yes. Pick Friday in Stockholm, refresh, and it’s Thursday."],
  [0, 1, "question", "Should I change how we store every date?"],
  [1, 0, "advice", "Keep it smaller. This filter needs a day, not the time of day."],
  [0, 3, "question", "Does the narrow phone view keep Friday too?"],
  [3, 0, "answer", "It does now. The label still wraps on small screens."],
  [1, 2, "advice", "Check month-end before we trust this. February is sneaky."],
  [2, 1, "answer", "Six cases pass, including leap day. Saved searches are unchanged."],
  [1, 4, "decision", "Keep the fix in preview. A person decides whether it ships."],
];

export function handoff(payload) {
  const p = payload || {}, info = p.detail || {};
  const name = typeof info.agent === "string" ? info.agent.slice(0, 50) : "";
  const from = typeof info.from === "string" ? info.from.slice(0, 50) : "";
  const to = typeof info.to === "string" ? info.to.slice(0, 50) : "";
  const text = typeof p.text === "string" ? p.text : "";
  if (p.state === "advisor_note" && text) return { from: "Advisor", to: "Agent", kind: "advice", text,
    severity: ["nit", "concern", "blocker"].includes(info.severity) ? info.severity : "" };
  if (p.state === "helper_message" && text && from) {
    // A reply marker does not imply the original message was visible to this session.
    const reply = typeof info.reply_to === "string" && !!info.reply_to.trim();
    return { from, to, kind: reply ? "answer" : "message", reply, text };
  }
  if (p.state === "helper_question" && text) return { from: name || "Helper", to, kind: "question", text };
  if (["helper_start", "helper_progress", "helper_done"].includes(p.state)) {
    const status = p.state === "helper_start" ? "Started" : p.state === "helper_done" ? "Finished" : "Working";
    return { from: name || "Helper", to: "", kind: "activity", text: text || status };
  }
  return null;
}

export function relayCard(item) {
  const icon = { question: "?", answer: "↩", advice: "✦", decision: "◆", message: "→", activity: "⋯" };
  return el("div", { class: "wf-relay", attrs: { "data-kind": item.kind } },
    el("span", { class: "wf-emote", text: icon[item.kind] || "·", attrs: { "aria-hidden": "true" } }),
    el("div", { class: "wf-quote" },
      el("strong", { text: item.from + (item.to ? "  →  " + item.to : "") + (item.reply ? " · Reply" : "") }),
      item.severity ? el("small", { text: item.severity }) : null,
      el("span", { text: item.text })));
}
