// One answer that is still being written. A question sent from this page and an answer picked
// up again later, after a reload or a look at another chat, are read by the same code.
//
// The daemon finishes an answer whether or not a page is reading it. So leaving a chat only
// closes this page's reader, and coming back opens a new one.
import { formatDuration } from "./dom.js";
import { helperDetails, MODEL_WAIT } from "./step-groups.js";

// After this long without a word from the model or a tool, the live line says how long it has been.
const QUIET = 15_000;
const waits = (one) => String(one.status || "pending").toLowerCase() === "pending";

const FINISHED_STEP_KINDS = new Set(["tool_done", "tool_failed", "source_done", "source_failed"]);

// Older services report just the number and a short status in the worker event.
function workerUpdate(event) {
  const legacy = event.worker_id == null && /^Worker ([1-9]\d?) (.+)$/.exec(event.text);
  const number = legacy ? Number(legacy[1]) : event.worker_id;
  if (!Number.isSafeInteger(number) || number < 1) return null;
  switch (legacy ? legacy[2] : event.worker_state) {
    case "started": case "working": case "works": return { number, state: "working" };
    case "waiting": case MODEL_WAIT: return { number, state: "waiting" };
    case "finished": return { number, state: "done" };
    case "incomplete": case "reached the step limit": return { number, state: "incomplete" };
    case "failed": case "stopped without a result": return { number, state: "missing" };
    default: return null;
  }
}

function finishedStep(item) {
  const kind = String(item?.kind || "").toLowerCase();
  const label = String(item?.label || "").trim();
  if (!label || (kind && !FINISHED_STEP_KINDS.has(kind)) || /^you said no to:/i.test(label)) return null;
  return {
    name: item.tool || item.name || "",
    label,
    summary: label,
    kind,
    failed: kind === "tool_failed" || kind === "source_failed" || Boolean(item.failed),
    secs: typeof item.secs === "number" ? item.secs : null,
    duration_ms: typeof item.duration_ms === "number" ? item.duration_ms : null,
  };
}

/**
 * @param chat {dot, thread, key} the conversation this answer belongs to
 * @param question the message it answers
 * @param host what the page does with it:
 *   paint(answer, full), started(answer), loadApproval(id, again), reconcile(card), onQuestion(batch),
 *   mood(answer, name) what the companion does: think, type or wait
 */
export function createAnswer(chat, question, host) {
  const steps = new Map();
  // A number is unique within this answer only. A resumed stream may start with
  // helper 3, which tells us nothing about the first two.
  const helpers = new Map();
  let helperTurn = question.turn_id, helpersEnded = false;
  const askedFor = new Set();
  // Cards read again because the turn went on without a decision here.
  const settled = new Set();
  const loading = [];
  let outcome = "";
  let frame = null;

  const view = {
    activityText: "Starting…",
    text: "",
    finishedSteps: [],
    runs: [],
    helpers: [],
    approval: null,
    approvals: [],
    questions: [],
    todos: [],
  };
  const answer = {
    ...chat,
    question,
    view,
    controller: new AbortController(),
    // Set once the daemon saved the question. Until then only this page knows about it.
    saved: false,
    // The person looked at another chat. This reader is closed; the answer goes on.
    left: false,
  };

  const endHelpers = () => {
    if (helpersEnded) return;
    helpersEnded = true;
    if (helpers.size) view.helpers = view.helpers.map(row =>
      row.state === "working" || row.state === "waiting" ? { ...row, state: "unknown" } : row);
  };

  let heard = Date.now();
  const hear = () => { heard = Date.now(); view.quiet = ""; };
  const clock = window.setInterval(() => {
    const asks = view.approvals.some(waits) || view.questions.some(waits);
    const quiet = Date.now() - heard;
    if (asks || quiet < QUIET) return;
    view.quiet = formatDuration(Math.floor(quiet / 1000));
    paint();
  }, 5000);

  const paint = (full = false) => {
    if (full) return host.paint(answer, true);
    if (frame !== null) return;
    frame = window.requestAnimationFrame(() => {
      frame = null;
      host.paint(answer, false);
    });
  };

  // The page writes a decision into the same list, so a card that was decided stays decided.
  const showApproval = (card) => {
    const old = view.approvals.find((c) => c.id === card.id);
    if (!old) view.approvals = [...view.approvals, card];
    else if (old.status === "pending" || card.status !== "pending") {
      view.approvals = view.approvals.map((c) => (c === old ? card : c));
    }
    view.approval = view.approvals.at(-1);
  };
  const loadApproval = (id, again = false) => {
    const seen = again ? settled : askedFor;
    if (seen.has(id)) return;
    seen.add(id);
    const readLater = () => again && settled.delete(id);
    loading.push(host.loadApproval(id, again).then((card) => {
      if (!card || card.status === "pending") readLater();
      if (!card) return;
      showApproval(card);
      paint(true);
    }).catch(readLater)); // Keep streaming quietly without the card.
  };

  const showQuestion = (raw) => {
    const batch = raw?.batch || raw;
    if (!batch || typeof batch !== "object" || !batch.id) return;
    host.onQuestion(batch);
    const entry = { status: "pending", ...batch };
    const at = view.questions.findIndex((b) => String(b.id) === String(batch.id));
    view.questions = at === -1 ? [...view.questions, entry]
      : view.questions.map((b, i) => (i === at ? { ...b, ...entry } : b));
    if (String(entry.status || "pending").toLowerCase() === "pending") {
      view.activityText = "Waiting for your answers…";
    }
  };

  answer.handlers = {
    signal: answer.controller.signal,
    onStarted: (info) => {
      answer.saved = true;
      if (info.turn_id && info.turn_id !== helperTurn) {
        helperTurn = info.turn_id;
        helpers.clear();
        view.helpers = [];
        view.helpersOpen = undefined;
        helpersEnded = view.partialHelpers = false;
      }
      if (info.turn_id) question.turn_id = info.turn_id;
      if (question.local && Number.isSafeInteger(info.message_id)) question.id = info.message_id;
      host.started(answer);
    },
    onSteer: (info) => {
      if (info.turn_id && info.turn_id === question.turn_id && question.local) {
        view.canSteer = info.ready === true;
        paint(true);
      }
    },
    onSteered: (info) => host.steered(answer, info),
    onWorkbench: ({ runs }) => {
      if (answer.left || !Array.isArray(runs)) return;
      view.runs = runs;
      hear();
      paint();
    },
    onActivity: (snap) => {
      if (snap.running === false && (!helperTurn || !snap.turn_id || snap.turn_id === helperTurn)) endHelpers();
      hear();
      // A page that came later reads from the snapshot how long it has been quiet already.
      const since = Date.parse(snap.quiet_since || "");
      if (since < heard) heard = since;
      if (snap.turn_id) question.turn_id = snap.turn_id;
      if (typeof snap.outcome === "string" && snap.outcome) outcome = snap.outcome;
      if (snap.running !== false) {
        const asks = snap.state === "approval" || snap.pending_questions?.length;
        host.mood(answer, asks ? "wait" : snap.state === "tool" ? "type" : "think");
        if (snap.step) view.activityText = snap.step;
      }
      if (Array.isArray(snap.recent)) {
        for (const item of [...snap.recent].reverse()) {
          const step = finishedStep(item);
          if (step) steps.set(step.kind + "::" + step.label, step);
        }
        view.finishedSteps = [...steps.values()];
      }
      if (Array.isArray(snap.todos)) view.todos = snap.todos;
      for (const batch of snap.pending_questions || []) showQuestion(batch);
      const approval = String(snap.state || "").toLowerCase() === "approval" ? String(snap.approval_id || "").trim() : "";
      if (approval) loadApproval(approval);
      // Decided elsewhere, out of time, or the person took over the screen.
      for (const card of view.approvals) {
        if (card.status === "pending" && card.id !== approval) loadApproval(card.id, true);
      }
      if (snap.pending_questions?.length) host.paint(answer, false);
      else paint();
    },
    onStatus: (st) => {
      hear();
      if (st.stage === "worker") {
        if (helpersEnded || answer.left || (st.turn_id && helperTurn && st.turn_id !== helperTurn)) return;
        const row = workerUpdate(st);
        if (row) {
          const old = helpers.get(row.number);
          // A short activity notice can arrive just before its detailed snapshot.
          // Only enrich that same outcome. A late start or success cannot replace it.
          if (old && old.state !== "working" && old.state !== "waiting"
              && (old.state !== row.state || old.report || st.helper_calls == null)) return;
          const detail = helperDetails(st);
          row.calls = Math.max(old?.calls || 0, detail.calls || 0);
          row.task = typeof st.helper_task === "string" ? st.helper_task : old?.task;
          row.model = detail.model || old?.model;
          if (row.state === "done" || row.state === "incomplete") row.report = detail.report;
          if (!question.local && st.worker_id == null) view.partialHelpers = true;
          helpers.set(row.number, row);
          view.helpers = [...helpers.values()];
          view.helperActivity = st.text;
        }
      }
      if (st.stage === "failover" && st.text) {
        view.switched = st.text;
        paint(true);
      }
      if (host.backups && st.stage === "failover") {
        view.backup = true;
        view.model_used = st.model || "";
        paint(true);
      } else if (view.backup && st.stage === "routing" && st.model && st.model !== view.model_used) {
        view.model_used = st.model;
        paint(true);
      }
      if (st.text) view.activityText = st.text;
      paint();
    },
    onQuestions: (payload) => {
      showQuestion(payload);
      paint(true);
    },
    onTodo: (payload) => {
      view.todos = Array.isArray(payload) ? payload : Array.isArray(payload.items) ? payload.items : [];
      paint();
    },
    onChunk: (piece) => {
      hear();
      view.text += piece;
      paint();
    },
  };

  const shown = () => {
    endHelpers();
    const cards = view.approvals.map((card) => host.reconcile(card));
    return {
      sender: "assistant",
      turn_id: question.turn_id,
      helpers: view.helpers,
      partialHelpers: view.partialHelpers,
      steps: steps.size ? [...steps.values()] : null,
      approval: cards.at(-1) || null,
      approvals: cards.length ? cards : null,
      questions: view.questions.length ? view.questions.map((b) => ({ ...b })) : null,
    };
  };
  const worthKeeping = (message) => message.content || message.approval || message.questions || message.helpers?.some(row => row.report);

  // The finished message for this conversation, or null when there is nothing to show.
  answer.finish = async (result) => {
    await Promise.allSettled(loading);
    const reply = result?.reply;
    if (!reply || (reply.turn_id && question.turn_id && reply.turn_id !== question.turn_id)) return { missing: true };
    if (reply.turn_id) question.turn_id = reply.turn_id;
    const content = typeof reply.content === "string" ? reply.content : "";
    question.turn_outcome = content.trim() ? reply.turn_outcome || outcome : "empty";
    const last = String(outcome || reply.outcome || "").toLowerCase();
    const reason = String(reply.finish_reason || "").toLowerCase();
    const stopped = Boolean(reply.stopped || last === "stopped");
    const tools = reply.tools_used?.length ? reply.tools_used : result.tools_used?.length ? result.tools_used : null;
    const message = {
      ...shown(),
      id: reply.id || "local-eva-" + Date.now(),
      model_used: reply.model_used,
      backup: Boolean(view.backup),
      content,
      tools_used: tools,
      tools_used_omitted: reply.tools_used_omitted ?? result.tools_used_omitted ?? 0,
      notices: Array.isArray(reply.notices) ? reply.notices : null,
      created_at: reply.created_at,
      stopped,
      cutOff: !stopped && Boolean(reply.cut_off || reply.truncated || reason === "length" ||
        reason === "max_tokens" || last === "interrupted"),
    };
    return { message: worthKeeping(message) ? message : null, missing: !content.trim() };
  };

  // What was on screen when the person pressed Stop.
  answer.partial = () => {
    const message = { ...shown(), id: "local-eva-" + Date.now(), content: view.text, stopped: true };
    return worthKeeping(message) ? message : null;
  };

  answer.close = () => {
    window.clearInterval(clock);
    if (frame !== null) window.cancelAnimationFrame(frame);
    frame = null;
  };
  return answer;
}
