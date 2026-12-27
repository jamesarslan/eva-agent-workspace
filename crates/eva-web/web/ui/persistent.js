// Persistent: Eva Native works on by itself until a goal is reached. The round button and its limits
// stand in the panel of the level, the line about a running goal in the message box, and the report
// in the conversation. Eva itself keeps the goal and its limits, so this page only shows and asks.
import { icon } from "./components.js";
import { el, formatNextTime } from "./dom.js";

const HOURS = [1, 2, 4, 8, 24];
const MONEY = [1, 5, 10, 25, 100];
const USUAL = 4;

const clock = (at) => formatNextTime(at).replace(/^today /, "");
const hours = (n) => n + (n === 1 ? " hour" : " hours");
const atWork = (goal) => goal?.state === "running" || goal?.state === "paused";

/** One goal of one session, or the choice for a new one. `act(action, limits)` asks Eva for a change of
 * a goal that runs, `changed()` draws the page again. */
export function persistence({ act = null, changed }) {
  const chosen = { on: false, hours: USUAL, money: 0 };
  let goal = null, why = "";
  const round = el("button", { type: "button", class: "box-persist", title: "Persistent", attrs: { "aria-label": "Persistent", "aria-pressed": "false" },
    on: { click: () => { if (atWork(goal)) act("off"); else { chosen.on = !chosen.on; changed(); } } } }, icon("infinite"));
  const choice = (label, set) => el("select", { class: "box-limit", attrs: { "aria-label": label }, on: { change: (ev) => set(Number(ev.target.value)) } });
  const time = choice("Work for", (n) => { if (atWork(goal)) act("limits", { hours: n }); else { chosen.hours = n; changed(); } });
  const money = choice("Spend", (n) => { if (atWork(goal)) act("limits", { money: n }); else { chosen.money = n; changed(); } });
  const limits = el("div", { class: "box-limits" }, time, money);
  const text = el("span", { text: "Works on until the goal is reached and checked." });
  const line = el("div", { class: "box-persist-line" }, el("div", {}, el("strong", { text: "Persistent" }), text), limits);

  /** What the panel shows for a model. A limit on money needs a model whose price Eva knows. */
  const panel = (model) => {
    const priced = model?.price?.input != null && model.price.output != null;
    const works = atWork(goal), on = works || chosen.on;
    round.setAttribute("aria-pressed", String(on));
    limits.hidden = !on;
    options(time, works ? [["", "Until " + clock(goal.until)], ...HOURS.map((n) => [n, hours(n) + " from now"])] : HOURS.map((n) => [n, "Up to " + hours(n)]), works ? "" : chosen.hours);
    money.hidden = !priced && !goal?.money;
    const amount = works ? goal.money || 0 : chosen.money;
    options(money, [[0, "Any amount"], ...[...new Set([...MONEY, amount])].filter(Boolean).sort((a, b) => a - b).map((n) => [n, "Up to $" + n])], amount);
    return { button: round, line, on };
  };

  const said = el("span", { class: "work-goal-text", attrs: { role: "status" } });
  const press = (label, action) => el("button", { class: "work-goal-button", type: "button", text: label, attrs: { "data-goal": action }, on: { click: () => act(action) } });
  const pause = press("Pause", "pause"), go = press("Go on", "go_on"), stop = press("Stop", "stop"), off = press("Switch off", "off");
  const bar = el("div", { class: "work-goal", hidden: true, attrs: { "data-work-goal": "true" } }, icon("infinite"), said, pause, go, stop, off);
  const draw = () => {
    bar.hidden = !atWork(goal) && !why;
    const paused = goal?.state === "paused";
    const words = why || goalWords(goal);
    if (said.textContent !== words) said.textContent = words;
    pause.hidden = stop.hidden = goal?.state !== "running";
    go.hidden = off.hidden = !paused;
  };
  return {
    panel, bar,
    /** The goal as Eva told it last. */
    follow(next) {
      // The page reads the same goal again now and then. The reason for a refusal stays meanwhile.
      if (JSON.stringify(next || null) !== JSON.stringify(goal)) why = "";
      goal = next || null;
      if (atWork(goal)) chosen.on = false;
      draw();
    },
    failed(message) { why = message; draw(); },
    working: () => goal?.state === "running",
    /** Whether the next message is a goal. */
    armed: () => chosen.on && !atWork(goal),
    limits: () => ({ hours: chosen.hours, ...(chosen.money ? { money: chosen.money } : {}) }),
    sent() { chosen.on = false; },
  };
}

function options(select, list, value) {
  const key = JSON.stringify(list);
  if (select.dataset.shown !== key) {
    select.dataset.shown = key;
    select.replaceChildren(...list.map(([id, label]) => el("option", { value: String(id), text: label })));
  }
  if (select.value !== String(value)) select.value = String(value);
}

/** One calm line about a goal. */
export function goalWords(goal) {
  if (goal?.state === "paused") return "Paused" + (goal.note ? ". " + goal.note : "");
  if (goal?.state !== "running") return "";
  if (goal.note) return goal.note + (goal.again ? " Next try at " + clock(goal.again) + "." : "");
  return "Working until the goal is reached, until " + clock(goal.until);
}

/** The one report at the end: what is done and with which check, what is open, and why. */
export function goalReport({ reached, why, done = [], open = [], left_out: out = [], unanswered = [], minutes = 0 }) {
  const list = (label, items) => items.length ? el("div", { class: "work-report-part" }, el("h4", { text: label }), el("ul", {}, items)) : null;
  const item = (title, small, code) => el("li", {}, title, small ? el("small", {}, small, code ? el("code", { text: code }) : null) : null);
  return el("section", { class: "work-report", attrs: { "data-reached": String(Boolean(reached)), "aria-label": "Report" } },
    el("header", {}, icon(reached ? "check" : "infinite"), el("strong", { text: reached ? "Goal reached" : "Not finished" }), minutes ? el("span", { text: lasted(minutes) }) : null),
    el("p", { text: why }),
    list("Done", done.map((task) => item(task.title, task.proof ? "Checked with " : "", task.proof))),
    list("Open", open.map((title) => item(title))),
    list("Left out", out.map((title) => item(title))),
    list("Waits for your answer", unanswered.map((title) => item(title))));
}

const lasted = (minutes) => minutes < 60 ? minutes + " min" : Math.floor(minutes / 60) + " h " + (minutes % 60 ? minutes % 60 + " min" : "");

/** Up to three next steps under an answer. A press sends the words of the button. */
export function nextSteps(steps, send) {
  return el("div", { class: "next-steps", attrs: { role: "group", "aria-label": "Next steps" } },
    steps.map((step) => el("button", { class: "next-step", type: "button", text: step, on: { click: () => send(step) } })));
}
