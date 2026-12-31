// The page owns its timer, requests and visibility listener together.
import { el, announce, friendlyWorkerName, formatDateTime } from "./dom.js";
import { icon } from "./components.js";
import { request } from "./api.js";
import { leftLines } from "./work-tidy.js";
import { byAttention, lifeFacts } from "./agent-life.js";
import { avatar } from "./companions.js";
import { otherEvaRequests, view } from "./other-evas.js";
import { hrefOf, worksHere } from "./one-list.js";

let mounted;
export function stopToday() {
  mounted?.stop();
  mounted = null;
}
export function refreshToday() {
  mounted?.refresh();
}
export function renderToday(host, options) {
  if (mounted && host.contains(mounted.page)) return;
  stopToday();
  const page = el("div", { class: "view today" });
  host.replaceChildren(page);
  mounted = mount(page, options);
  mounted.refresh();
}

const tag = (text, tone = "quiet") => el("span", { class: "td-tag td-" + tone, text });
const line = (text, cls = "") => el("span", { class: cls, text });
const group = (cls, ...children) => el("div", { class: "td-" + cls }, ...children);
const link = (text, href) => el("a", { class: "td-link", text, href });
const title = text => el("h2", { text });
const plural = (n, word) => n + " " + word + (n === 1 ? "" : "s");
const isText = value => typeof value === "string" && value.trim().length > 0;
const isCount = value => Number.isSafeInteger(value) && value >= 0;
const list = (items, valid) => Array.isArray(items) && items.every(item => item && valid(item)) ? items : null;
const workLink = id => "#/work/s/" + encodeURIComponent(id);
const runLink = id => "#/runs/" + encodeURIComponent(id);
const shortId = id => id.length > 10 ? "…" + id.slice(-8) : id;
const stages = new Map([
  ["intake", "Intake"], ["spec", "Plan"], ["spec_review", "Plan review"],
  ["build", "Build"], ["gate", "Checks"], ["guardrails", "Safety checks"], ["distil", "Wrap-up"],
]);
const stageOf = r => stages.get(r.stage) || "Local run";
const dateTime = value => {
  const ms = Date.parse(value);
  return Number.isFinite(ms) ? new Date(ms).toLocaleString(undefined, {
    month: "short", day: "numeric", hour: "numeric", minute: "2-digit",
  }) : "";
};

// Timing describes a recorded event, never a guess about a stalled worker.
function timestamp(value) {
  return isText(value) && /^\d{4}-\d{2}-\d{2}T/.test(value) ? Date.parse(value) : NaN;
}
function when(value, label = "Updated") {
  const age = Math.floor((Date.now() - timestamp(value)) / 60000);
  if (!Number.isFinite(age) || age < 0) return null;
  const text = age < 1 ? "just now" : age < 60 ? age + "m ago"
    : age < 1440 ? Math.floor(age / 60) + "h ago" : formatDateTime(value);
  return el("time", { text: label + " " + text, attrs: { datetime: value, title: dateTime(value) } });
}
const context = (...parts) => parts.filter(Boolean).join(" · ");
const worker = name => isText(name) ? friendlyWorkerName(name) : "";
const runContext = r => context(worker(r.harness), "Run " + shortId(r.id));
const direct = r => r.state === "waiting" && ["awaiting_approval", "needs_input"].includes(r.status);
const queued = r => r.state === "running" && r.status === "queued";

function row(key, mark, name, subtitle, action, target, tone = "quiet", time = null) {
  const props = { class: "td-row", attrs: { "data-item": key } };
  if (typeof target === "function") {
    props.type = "button";
    props.on = { click: target };
  } else {
    props.href = target;
  }
  return el(props.href ? "a" : "button", props,
    el("span", { class: "td-icon" }, icon(mark)),
    el("span", { class: "td-copy" }, line(name, "td-name"),
      subtitle && el("span", { class: "td-sub" }, line(subtitle), time)),
    action && tag(action, tone), icon("forward"));
}

function summary(data) {
  const sessions = list(data?.sessions, s => isText(s.id) && typeof s.live === "boolean" && isText(s.status));
  const requests = list(data?.needs_you, r => isText(r.session_id) && ["question", "approval"].includes(r.kind));
  const thread = q => isText(q.dot_id) && typeof q.thread_id === "string" && isCount(q.count);
  const chats = list(data?.question_threads, thread);
  const tools = list(data?.approval_threads ?? [], thread);
  const runs = list(data?.runs, r => isText(r.id) && isText(r.state));
  const pending = isCount(data?.pending) ? data.pending : null;
  const missing = [];
  if (!sessions || !requests) missing.push("Work");
  if (!chats || !tools || pending == null) missing.push("Chat");
  if (!runs) missing.push("local runs");
  const live = (sessions || []).filter(s => s.live);
  const projects = new Map(live.map(s => [s.id, s]));
  const tasks = new Map();
  for (const r of requests || []) {
    const item = tasks.get(r.session_id) || { approval: 0, question: 0 };
    item[r.kind]++;
    if (!item.harness) item.harness = worker(r.harness);
    if (Number.isFinite(timestamp(r.created_at)) &&
        (!item.oldest || timestamp(r.created_at) < timestamp(item.oldest))) item.oldest = r.created_at;
    tasks.set(r.session_id, item);
  }
  return { live, sessions, requests, chats, tools, runs, pending, projects, tasks, missing };
}

function decisions(s, onOpenThread) {
  const items = [];
  const toolCount = (s.tools || []).reduce((total, t) => total + t.count, 0);
  if (s.pending > toolCount) {
    items.push(row("approvals", "notice-approval", plural(s.pending - toolCount, "approval"), "Chat",
      "Review", "#/chat?focus=approvals", "attention"));
  }
  const threadName = t => context(t.dot_id === "eva" ? "Eva" : t.dot_id,
    t.thread_id ? shortId(t.thread_id) : "Default chat");
  for (const t of s.tools || []) {
    if (!t.count) continue;
    items.push(row("tool-" + JSON.stringify([t.dot_id, t.thread_id]), "notice-approval",
      plural(t.count, "tool approval"), threadName(t),
      "Review", () => onOpenThread(t.dot_id, t.thread_id, "tool"), "attention"));
  }
  for (const [id, counts] of s.tasks) {
    const text = ["question", "approval"].filter(k => counts[k]).map(k => plural(counts[k], k)).join(" · ");
    const session = s.projects.get(id);
    const name = session?.project_name || "Work · " + shortId(id);
    const source = counts.harness || worker(session?.harness);
    items.push(row("work-" + id, "work", name, context(source, text),
      counts.approval ? "Review" : "Answer", workLink(id), "attention", when(counts.oldest, "Asked")));
  }
  for (const q of s.chats || []) {
    if (!q.count) continue;
    items.push(row("thread-" + JSON.stringify([q.dot_id, q.thread_id]), "chat",
      plural(q.count, "question"), threadName(q),
      "Answer", () => onOpenThread(q.dot_id, q.thread_id, "question"), "attention"));
  }
  for (const r of s.runs || []) {
    if (!direct(r)) continue;
    const prompt = r.status === "needs_input" ? "Input needed" : "Approval needed";
    items.push(row("run-" + r.id, "factories", context(stageOf(r), prompt), runContext(r),
      r.status === "needs_input" ? "Answer" : "Review", runLink(r.id), "attention", when(r.updated_at)));
  }
  return items;
}

// On older hosts “waiting” alone does not tell us who can move a run forward.
function waitingRuns(s) {
  return (s.runs || []).filter(r => queued(r) || (r.state === "waiting" && !direct(r))).map(r => {
    const label = queued(r) ? "Queued" : r.status === "paused" ? "Paused" : "Waiting";
    return row("run-" + r.id, "factories", stageOf(r), runContext(r), label, runLink(r.id),
      "quiet", when(r.updated_at));
  });
}

// Sessions that still have open tasks or wait for an answer, from what the agents reported.
function openWork(data) {
  return (list(data?.open_work, w => isText(w.session_id) && w.left && isText(w.left.next)) || []).map(w =>
    el("section", { class: "td-left", attrs: { "data-item": "left-" + w.session_id } },
      group("left-head", el("a", { class: "td-link", href: workLink(w.session_id), text: w.project_name || "Work session" }),
        line(context(worker(w.harness), w.left.reported_at && "Tasks reported " + dateTime(w.left.reported_at)), "td-sub")),
      leftLines(w.left)));
}

const chatsAtWork = () => worksHere().filter(one => one.kind === "chat");

function activity(s) {
  const items = chatsAtWork().map(one => row("chat-" + one.agent + one.id, "chat", one.title || "Conversation", "Chat",
    "Working", hrefOf(one), "ok", when(one.updated, "Since")));
  for (const w of s.live) {
    const status = new Map([["starting", "Starting"], ["running", "Working"], ["idle", "Idle"],
      ["needs_you", "Needs you"]]).get(w.status);
    if (s.tasks.has(w.id)) continue;
    items.push(row("live-" + w.id, "work", w.project_name || "Work session", worker(w.harness) || "Work",
      status || "Live", workLink(w.id), w.status === "running" ? "ok" : "quiet", when(w.updated_at)));
  }
  for (const r of s.runs || []) {
    if (r.state === "running" && !queued(r)) {
      items.push(row("live-run-" + r.id, "factories", stageOf(r), runContext(r),
        "Running", runLink(r.id), "ok", when(r.updated_at)));
    }
  }
  return items;
}

function history(s) {
  const past = (s.runs || []).filter(r => !["running", "waiting"].includes(r.state));
  const order = r => timestamp(r.updated_at) || 0;
  return past.sort((a, b) => order(b) - order(a)).map(r => {
    const label = new Map([["failed", "Failed"], ["done", "Finished"], ["stopped", "Stopped"]]).get(r.state);
    return row("past-" + r.id, "runs", stageOf(r), runContext(r),
      r.status === "blocked" ? "Held back" : label || "Unknown", runLink(r.id),
      r.state === "failed" ? "failed" : r.state === "done" ? "ok" : "quiet", when(r.updated_at));
  });
}

function proofRows(proofs) {
  return proofs.map((p, index) => {
    const tone = p.status === "verified" ? "ok" : p.status === "failed" ? "failed" : "attention";
    const label = p.status === "verified" ? "Verified" : p.status === "failed" ? "Failed" : "Unproven";
    const ref = isText(p.candidate_sha) ? p.candidate_sha.slice(0, 9) : "No revision";
    return row("proof-" + (p.id || index), "notice-task", ref, dateTime(p.created_at),
      label, "#/factories?focus=proofs" + (p.id ? "&proof=" + encodeURIComponent(p.id) : ""), tone);
  });
}

function briefRows(snapshot, onOpenThread) {
  if (!Array.isArray(snapshot?.routine_runs) || snapshot.custom_routines_enabled === false) return [];
  const seen = new Set(), rows = [];
  for (const run of snapshot.routine_runs) {
    if (!isText(run?.routine_id) || !isText(run.name) || seen.has(run.routine_id)) continue;
    const ready = run.outcome === "done" && isText(run.thread_id) && isText(run.agent);
    if (!ready && !["failed","interrupted"].includes(run.outcome)) continue;
    seen.add(run.routine_id);
    rows.push(row("brief-" + run.routine_id, "routines", run.name,
      ready ? "Ready in Chat" : run.outcome === "failed" ? "Run failed" : "Run interrupted",
      ready ? "Read" : "Review", ready ? () => onOpenThread(run.agent, run.thread_id)
        : "#/routines?routine=" + encodeURIComponent(run.routine_id),
      ready ? "quiet" : "attention", when(run.finished_at, "Finished")));
  }
  return rows;
}

function routineRows(routines) {
  const order = r => r.enabled && r.next_run_at ? Date.parse(r.next_run_at) || Infinity : Infinity;
  return [...routines].sort((a, b) => order(a) - order(b)).map((r, index) => {
    const outcome = r.last_run?.outcome;
    const problem = ["failed", "interrupted", "missed"].includes(outcome);
    const status = !r.enabled ? "Paused" : problem ? (outcome === "failed" ? "Failed" : "Check") : outcome === "running" ? "Running" : "On";
    const when = r.enabled && dateTime(r.next_run_at);
    const context = problem ? "Last run " + outcome : when || "No next run scheduled";
    return row("routine-" + (r.id || index), "routines", r.name, context, status,
      r.id ? "#/routines?routine=" + encodeURIComponent(r.id) : "#/routines",
      !r.enabled ? "quiet" : problem ? "failed" : outcome === "running" ? "ok" : "quiet");
  });
}

function greeting(hour) {
  return hour < 5 ? "Hello" : hour < 12 ? "Good morning" : hour < 18 ? "Good afternoon" : "Good evening";
}

// One true sentence about now. Empty while a source is missing, because then Eva cannot know.
function headline(waiting, live, elsewhere) {
  const working = live ? plural(live, "job") + (live === 1 ? " is" : " are") + " running." : "Nothing else is running.";
  if (waiting) return (waiting === 1 ? "One thing needs you. " : waiting + " things need you. ") + working;
  if (elsewhere) return "Nothing here needs you." + (live ? " " + working : "");
  return live ? "Nothing needs you. " + working : "All quiet. Nothing needs you.";
}

// Every single request, also when one row stands for several of them.
function requestCount(s) {
  const work = [...s.tasks.values()].reduce((n, t) => n + t.approval + t.question, 0);
  const questions = (s.chats || []).reduce((n, q) => n + q.count, 0);
  return (s.pending || 0) + work + questions + (s.runs || []).filter(direct).length;
}

function agentRow(agent, prefs, life, open) {
  const [fact] = lifeFacts(agent, life);
  return el("button", { class: "td-row td-agent", type: "button", attrs: { "data-item": "agent-" + agent.id }, on: { click: open } },
    avatar(agent, prefs, "sm"),
    el("span", { class: "td-copy" }, line(agent.name, "td-name"), el("span", { class: "td-sub" }, line(fact.text), fact.when && line(fact.when, "td-when"))),
    icon("forward"));
}

function starters(team) {
  const starter = (id, name, mark) => row(id, mark, name, "", "", "#/templates/" + id);
  return el("aside", { class: "td-rail", attrs: { "aria-label": "Agents and starting points" } }, team,
    el("section", { class: "td-card td-starters" },
      group("section", title("Start a task"), link("All templates", "#/templates")),
      starter("meeting-actions", "Turn notes into actions", "chat"),
      starter("bug-to-regression", "Reproduce a bug", "work"),
      starter("release-evidence", "Check a release", "notice-task")),
    el("section", { class: "td-watch" },
      group("track", ...["Plan", "Build", "Check"].map((item, i) =>
        el("div", {}, icon(["notice-draft", "work", "notice-task"][i]), line(item)))),
      title("Watch your agents work"),
      el("p", { text: "See each step of a run as it happens, or play an example first." }),
      group("actions", link("Open live view", "#/watch-factory"), link("Play an example", "#/watch-factory?demo=1"))));
}

function mount(page, { onOpenThread, onRequests, onPending, onSessions, pinned, onPin }) {
  const status = line("Checking…", "td-status");
  const pin = el("button", { class: "btn sm quiet td-pin", type: "button", text: "Open Eva on this page",
    attrs: { "aria-pressed": pinned, title: "Show Today first in this browser. Otherwise Eva opens Chat." },
    on: { click: () => {
      const was = pin.getAttribute("aria-pressed") === "true";
      const next = onPin(!was);
      pin.setAttribute("aria-pressed", String(next));
      announce(was === next ? "Could not save your preference in this browser."
        : next ? "Today is now your start page." : "Chat is now your start page.");
    } } });
  const date = line("", "td-date");
  const requests = el("div", { class: "td-requests", attrs: { role: "region", "aria-labelledby": "td-needs-title" } });
  const waitingList = group("waiting-list");
  const waitingTitle = el("h2", { id: "td-wait-title", text: "Waiting" });
  const waitingCount = line("", "td-status");
  const waitingGroup = el("section", { class: "td-waiting", attrs: { "aria-labelledby": "td-wait-title" } },
    group("section", waitingTitle, waitingCount), waitingList);
  const queue = group("queue", requests, waitingGroup);
  const notice = group("notice");
  notice.hidden = true;
  notice.setAttribute("role", "status");
  const others = otherEvaRequests(row);
  const inbox = el("div", { class: "td-card td-needs" },
    group("section", el("h2", { id: "td-needs-title", text: "Needs you" }), status), notice, queue, others);
  const briefs = group("briefs");
  const results = el("section", { class:"td-card", hidden:true, attrs:{"aria-labelledby":"td-results-title"} },
    group("section", el("h2", {id:"td-results-title", text:"Routine results"}), link("All routines", "#/routines")), briefs);
  const leftList = group("left-list");
  const leftCard = el("section", { class: "td-card", hidden: true, attrs: { "aria-labelledby": "td-left-title" } },
    group("section", el("h2", { id: "td-left-title", text: "What is left" }), link("Open Work", "#/work")), leftList);
  const tabs = group("tabs");
  tabs.setAttribute("role", "group");
  tabs.setAttribute("aria-label", "Show activity");
  const feed = group("feed");
  const footer = group("footer");
  const workspace = el("section", { class: "td-card td-workspace", attrs: { "aria-label": "Activity" } },
    tabs, feed, footer);
  const sample = tag("Sample data", "attention");
  sample.hidden = true;
  const hello = el("h1", { text: "Today", tabIndex: -1 });
  const now = line("", "td-now");
  const teamList = group("team");
  const team = el("section", { class: "td-card", hidden: true, attrs: { "aria-labelledby": "td-team-title" } },
    group("section", el("h2", { id: "td-team-title", text: "Your agents" }), link("All agents", "#/agents")), teamList);
  page.append(group("head", group("heading", date, hello, sample, now), pin),
    group("grid", group("primary", inbox, results, leftCard, workspace), starters(team)));

  let dead = false, snapshot, details, checkedAt = 0, checkedDetails = 0;
  const expanded = new Set();
  let section = "Live", current = null, timer;
  let recent;
  const labels = ["Live", "Recent", "Proofs", "Routines"];
  for (const label of labels) {
    const button = el("button", { type: "button", text: label, attrs: { "aria-pressed": label === section },
      on: { click: () => {
        section = label;
        expanded.delete(feed);
        for (const node of tabs.children) node.setAttribute("aria-pressed", String(node === button));
        paint();
        if (section === "Proofs" || section === "Routines") refresh(false);
      } } });
    if (label === "Recent") recent = button;
    tabs.append(button);
  }

  function show(container, items, empty, max = 6) {
    const open = expanded.has(container);
    const nodes = items.length ? items.slice(0, open ? items.length : max)
      : empty ? [el("p", { class: "td-empty", text: empty })] : [];
    if (items.length > max) {
      nodes.push(el("button", { class: "td-expand", type: "button",
        attrs: { "data-item": "more", "aria-expanded": open },
        text: open ? "Show fewer" : "Show " + (items.length - max) + " more",
        on: { click: () => {
          if (open) expanded.delete(container);
          else expanded.add(container);
          paint();
        } } }));
    }
    const focused = container.contains(document.activeElement) && document.activeElement?.dataset.item;
    container.replaceChildren(...nodes);
    if (focused) {
      const fallback = container !== feed ? pin : tabs.querySelector('[aria-pressed="true"]');
      const target = Array.from(container.children).find(n => n.dataset.item === focused);
      (target || fallback).focus({ preventScroll: true });
    }
  }

  function paint() {
    const s = summary(snapshot);
    const loading = snapshot === undefined;
    sample.hidden = !snapshot?.preview;
    hello.textContent = greeting(new Date().getHours());
    date.textContent = new Date().toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long" });
    status.textContent = loading ? "Checking…" : !snapshot ? "Unavailable" : "Checked " +
      new Date(checkedAt).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
    const warning = loading || !s.missing.length ? "" : !snapshot ? "Couldn’t load the workspace. Try Refresh."
      : "Unavailable · " + s.missing.join(", ");
    if (notice.textContent !== warning) notice.textContent = warning;
    notice.hidden = !warning;
    const issues = (s.runs || []).filter(r => r.state === "failed").length;
    if (issues) {
      recent.dataset.issues = plural(issues, "issue");
      const label = "Recent · " + plural(issues, "failed or blocked run");
      recent.setAttribute("aria-label", label);
      recent.title = label;
    } else {
      delete recent.dataset.issues;
      recent.removeAttribute("aria-label");
      recent.removeAttribute("title");
    }
    const waitingRows = waitingRuns(s);
    const working = s.live.filter(w => w.status === "running").length + (s.runs || []).filter(r => r.state === "running" && !queued(r)).length + chatsAtWork().length;
    now.textContent = loading || !snapshot || s.missing.length ? "" : headline(requestCount(s), working, !others.hidden);
    const asked = decisions(s, onOpenThread);
    show(requests, asked, loading ? "Looking for requests…" : warning && others.hidden ? "No requests in the available sources." : "", 5);
    show(waitingList, waitingRows, "", 3);
    waitingGroup.hidden = !waitingRows.length;
    waitingCount.textContent = plural(waitingRows.length, "local run");
    // The line under the greeting says already that nothing waits.
    inbox.hidden = !loading && !warning && !asked.length && !waitingRows.length && others.hidden;

    const latest = briefRows(snapshot, onOpenThread);
    results.hidden = !latest.length;
    show(briefs, latest, "", 3);
    const open = openWork(snapshot);
    leftCard.hidden = !open.length;
    if (open.length) show(leftList, open, "", 2);

    const waiting = details === undefined ? "Checking…" : "Unavailable. Try Refresh.";
    let rows = [], empty, action, note;
    if (section === "Live") {
      rows = activity(s);
      empty = loading ? "Checking active work…" : !s.sessions || !s.runs ? "No other live work to show."
        : waitingRows.length || s.tasks.size ? "Nothing else is running." : "Nothing is running.";
      action = link("Open Work", "#/work");
      note = s.tasks.size || waitingRows.length || s.runs?.some(direct) ? "Other live work" : "Chats, sessions and local runs";
    } else if (section === "Recent") {
      rows = history(s);
      empty = loading ? "Checking runs…" : s.runs ? "No finished local runs." : "Local runs unavailable.";
      action = link("All runs", "#/runs");
      note = isCount(snapshot?.runs_age_seconds) ? "Local runs · " + snapshot.runs_age_seconds + "s old at refresh" : "Local runs";
    } else if (section === "Proofs") {
      const proofs = list(details?.proofs, p => ["verified", "failed", "unproven"].includes(p.status));
      rows = proofs ? proofRows(proofs) : [];
      empty = proofs ? "No proof records yet." : waiting;
      action = link("Proof ledger", "#/factories?focus=proofs");
      note = "Up to 20 recent checks";
    } else {
      const routines = list(details?.routines, r => isText(r.name) && typeof r.enabled === "boolean");
      const off = (snapshot?.custom_routines_enabled ?? details?.custom_routines_enabled) === false;
      rows = !off && routines ? routineRows(routines) : [];
      empty = off ? "Custom routines are switched off." : routines ? "No routines set up." : waiting;
      action = link("Manage routines", "#/routines");
      note = "Custom schedules";
    }
    show(feed, rows, empty);
    const restore = footer.contains(document.activeElement);
    footer.replaceChildren(line(note), action);
    if (restore) action.focus({ preventScroll: true });
  }

  // The team changes slowly, so it is read when the page opens or Refresh is pressed.
  async function loadTeam() {
    const data = await request("/api/agents").catch(() => null);
    if (dead || !Array.isArray(data?.dots)) return;
    const settings = data.agent_settings || {}, life = data.life || {};
    const known = data.dots.filter(d => isText(d?.id) && d.enabled !== false && !settings[d.id]?.archived).sort(byAttention(life)).slice(0, 4);
    team.hidden = !known.length;
    teamList.replaceChildren(...known.map(d => agentRow(d, settings[d.id], life[d.id],
      () => onOpenThread(d.id, life[d.id]?.chat?.thread_id || ""))));
  }

  function schedule() {
    clearTimeout(timer);
    if (!dead && !document.hidden) timer = setTimeout(() => refresh(false), 20000);
  }

  async function refresh(force = true) {
    if (dead || document.hidden) return;
    if (force) current?.abort();
    else if (current) return;
    clearTimeout(timer);
    const controller = new AbortController();
    current = controller;
    const signal = controller.signal;
    const timeout = setTimeout(() => controller.abort(), 9000);
    page.setAttribute("aria-busy", "true");
    if (force) void loadTeam();
    const needsDetails = () => section === "Proofs" || section === "Routines";
    try {
      if (force || Date.now() - checkedAt >= 18000) {
        const data = await request("/api/today", { signal }).catch(() => null);
        if (dead || current !== controller) return;
        snapshot = data;
        if (!data) {
          details = null;
          checkedDetails = 0;
        }
        checkedAt = Date.now();
        const s = summary(data);
        onRequests(s.requests?.length ?? 0);
        onPending(s.pending ?? 0);
        onSessions(s.sessions || []);
        paint();
      }
      if (snapshot && !signal.aborted && needsDetails() && (force || Date.now() - checkedDetails >= 60000)) {
        const extra = await request("/api/today/details", { signal }).catch(() => null);
        if (dead || current !== controller) return;
        details = extra;
        checkedDetails = Date.now();
        paint();
      }
    } finally {
      clearTimeout(timeout);
      if (current === controller) {
        current = null;
        page.setAttribute("aria-busy", "false");
        schedule();
      }
    }
  }

  function visibility() {
    if (document.hidden) {
      clearTimeout(timer);
      current?.abort();
      current = null;
    } else refresh();
  }
  // Drawn again with every news of the list, so both say the same.
  view(page, paint);
  document.addEventListener("visibilitychange", visibility);
  return { page, refresh, stop() {
    dead = true;
    clearTimeout(timer);
    current?.abort();
    document.removeEventListener("visibilitychange", visibility);
    page.remove();
  } };
}
