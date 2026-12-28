// Finished steps of an agent fold into one line, such as "Read 6 files, ran 3 commands · 1 min 12 s".
// The step that runs and a step that failed keep a line of their own.
import { el } from "./dom.js";
import { icon } from "./components.js";

const plural = (n, one, many) => n + " " + (n === 1 ? one : many);

// The words for steps of one kind. A kind that is not here counts as "other steps".
const WORDS = {
  read: (n) => "read " + plural(n, "file", "files"),
  change: (n) => "changed " + plural(n, "file", "files"),
  command: (n) => "ran " + plural(n, "command", "commands"),
  search: (n) => "searched " + plural(n, "time", "times"),
  websearch: (n) => "searched the web " + plural(n, "time", "times"),
  fetch: (n) => "opened " + plural(n, "page", "pages"),
  ask: (n) => "asked you " + plural(n, "question", "questions"),
  helper: (n) => "used " + plural(n, "helper", "helpers"),
  other: (n) => "took " + plural(n, "other step", "other steps"),
};
const SAME = { edit: "change", write: "change", files: "change", list: "search", script: "command" };

/** What a group of finished steps did. `kind(item)` names one step, `file(item)` the file it is about. */
export function groupWords(items, kind, file) {
  const seen = new Map();
  for (const item of items) {
    if (kind(item) === "todo") continue;
    const name = SAME[kind(item)] || (WORDS[kind(item)] ? kind(item) : "other");
    const what = name === "read" || name === "change" ? file(item) || item.callId : item.callId;
    seen.set(name, (seen.get(name) || new Set()).add(what));
  }
  // Helpers of Eva Native have a line each, and the step that starts them all is none.
  const each = [...(seen.get("helper") || [])].filter((id) => String(id).startsWith("helper_"));
  if (each.length) seen.set("helper", new Set(each));
  const words = [...seen].map(([name, what]) => WORDS[name](what.size)).join(", ") || "updated the task list";
  return words[0].toUpperCase() + words.slice(1);
}

/** How long a group took, from the times of its first start and its last end. */
export function groupTime(items) {
  const time = (value) => Date.parse(value || "");
  const seconds = Math.round((Math.max(...items.map((item) => time(item.endedAt))) - Math.min(...items.map((item) => time(item.startedAt)))) / 1000);
  if (!(seconds >= 1)) return "";
  return seconds < 60 ? seconds + " s" : Math.floor(seconds / 60) + " min" + (seconds % 60 ? " " + (seconds % 60) + " s" : "");
}

/**
 * Split steps into lines, each an array: several finished steps that share one line, or one step that
 * shows by itself. `fine(item)` tells a step that ended well. `more`: the agent is still at it, so the
 * newest step stays visible until the next one starts.
 */
export function foldSteps(items, fine, more) {
  const lines = [];
  let run = [];
  const close = () => { if (run.length) lines.push(run); run = []; };
  items.forEach((item, at) => {
    if (fine(item) && !(more && at === items.length - 1)) return run.push(item);
    close();
    lines.push([item]);
  });
  close();
  return lines;
}

// Only the daemon's helper events carry these states. Keep an unfinished step distinct
// from a helper that explicitly reported it stopped without returning a result.
export const MODEL_WAIT = "waits for a free place at the model server";
export const HELPER_STATES = {
  working: "Working", waiting: "Waiting", done: "Done", stopped: "Stopped",
  failed: "Failed", incomplete: "Incomplete", missing: "No result", unknown: "Unconfirmed",
};

export function helperCounts(states) {
  const counts = new Map();
  for (const state of states) counts.set(state, (counts.get(state) || 0) + 1);
  return Object.keys(HELPER_STATES).filter(state => counts.has(state))
    .map(state => counts.get(state) + " " + (state === "missing" ? "without a result" : HELPER_STATES[state].toLowerCase()));
}

// Native only sends a scrubbed final report. Never fall back to a tool result,
// arguments, streamed text or a thinking block to populate this view.
export function helperDetails(event) {
  const calls = event.helper_calls;
  return {
    calls: Number.isSafeInteger(calls) && calls >= 0 ? calls : undefined,
    model: typeof event.model === "string" ? event.model : "",
    report: typeof event.helper_report === "string" ? event.helper_report : "",
  };
}

function helperRow(row, held) {
  const name = "Helper " + row.number;
  const report = (row.state === "done" || row.state === "incomplete") && row.report;
  const calls = row.calls > 0 ? plural(row.calls, "tool call", "tool calls") : "";
  const facts = [row.model, calls].filter(Boolean).join(" · ");
  const label = row.state === "incomplete" ? "Partial report" : "Report";
  const old = held?.querySelector('[data-helper-number="' + row.number + '"] details');
  return el("li", { attrs: { "data-helper-state": row.state, "data-helper-number": row.number, "data-tool-call-id": row.callId } },
    el("strong", { text: name }),
    row.task && el("span", { class: "helper-task", text: row.task }),
    el("span", { class: "helper-state", text: HELPER_STATES[row.state] }),
    report ? el("details", { class: "helper-detail", open: old?.open },
      el("summary", {}, el("span", { class: "sr-only", text: name + " " }), label,
        facts && el("span", { text: " · " + facts })),
      el("div", { class: "helper-report", text: report }))
      : facts && el("span", { class: "helper-detail", text: facts }));
}

// Keep the summary mounted while helpers report, including when someone has keyboard focus.
export function helperProgress(rows, { previous, held = previous, open, partial } = {}) {
  const states = rows.map(row => row.state);
  const details = previous || el("details", { class: "helper-progress", open: open ?? states.some(state => state !== "done") },
    el("summary", {}, icon("people"), el("strong", { text: "Helpers" }),
      el("span", { class: "helper-counts", attrs: { role: "status" } }), icon("chevron")));
  const summary = details.querySelector(".helper-counts");
  const counts = helperCounts(states);
  if (summary.textContent !== counts.join(" · ")) {
    summary.replaceChildren(...counts.flatMap((text, i) => [i ? " · " : "", el("span", { text })]));
  }
  const focused = previous?.contains(document.activeElement)
    && document.activeElement.closest("[data-helper-number]")?.dataset.helperNumber;
  const list = el("ol", {}, [...rows].sort((a, b) => a.number - b.number).map(row => helperRow(row, held)));
  const note = [
    states.includes("waiting") && "Waiting for a free place on the model server.",
    states.includes("incomplete") && "A helper reached its step limit.",
    states.includes("unknown") && "The turn ended before a result was confirmed.",
    partial && "Only updates available after reopening this chat are shown.",
  ].filter(Boolean).join(" ");
  const body = el("div", {}, list, note && el("p", { text: note }));
  if (previous) details.lastElementChild.replaceWith(body);
  else details.append(body);
  if (focused) list.querySelector('[data-helper-number="' + focused + '"] summary')?.focus({ preventScroll: true });
  return details;
}
