// What the system of Eva's computer lets her do. The state comes from the system each time, so a
// change made in its settings shows here by itself.
import { ApiError, request } from "./api.js";
import { chip, notice, panel } from "./components.js";
import { el } from "./dom.js";

const PATH = "/api/this-computer/permissions";
const LATER = "eva.permissions.later";
const EVERY = 3000;
const STATES = {
  on: ["On", "ok"],
  off: ["Off", "warn"],
  not_asked: ["Not asked yet", ""],
  unknown: ["Not visible to Eva", ""],
};

function later(add) {
  try {
    const ids = (localStorage.getItem(LATER) || "").split(" ").filter(Boolean);
    if (add) localStorage.setItem(LATER, [...ids, add].join(" "));
    return ids;
  } catch (_err) {
    return [];
  }
}

function valid(data) {
  return Array.isArray(data?.permissions) && data.permissions.every((one) => one?.id && one.name && STATES[one.state]);
}

function build(setup) {
  const list = el("div", { class: "this-computer" });
  const frame = setup ? null : panel("This computer", { id: "settings-this-computer-panel" });
  frame?.body.append(list);
  const root = frame?.el || el("section", { class: "this-computer-setup", attrs: { "aria-label": "This computer" } },
    el("h2", { text: "This computer" }), list);
  root.hidden = true;
  let shown = "";
  let asking = "";
  let problem = "";
  let last = null;
  let running = false;

  function draw(data) {
    last = data;
    const waits = setup ? later() : [];
    // The first steps name only what can be done there. A line that is on stays as an answer to its press.
    const rows = data.permissions.filter((one) => !waits.includes(one.id) && (!setup || one.button || one.state === "on"));
    const open = rows.filter((one) => one.state !== "on" && one.button);
    // Once it stands in the first steps it stays, so that a press visibly turns "Off" into "On".
    if (setup && root.hidden && !open.length) return;
    const now = JSON.stringify([rows, data.at_first_use, data.here, asking, problem]);
    if (now === shown) return;
    shown = now;
    const focused = list.contains(document.activeElement) ? document.activeElement.dataset.permission : "";
    // There the button for the first model stands out, so none does here.
    const first = setup ? "" : open.find((one) => one.needed)?.id;
    const lines = rows.map((one) => line(one, one.id === first));
    if (problem) lines.push(notice("warn", problem));
    if (data.at_first_use) lines.push(el("p", { class: "hint", text: data.at_first_use }));
    if (!data.here && rows.some((one) => one.state !== "on")) {
      lines.push(el("p", { class: "hint", text: "To change this, open Eva on the computer she runs on." }));
    }
    list.replaceChildren(...lines);
    root.hidden = false;
    if (focused) list.querySelector(`[data-permission="${CSS.escape(focused)}"]`)?.focus();
  }

  function line(one, primary) {
    const [word, tone] = STATES[one.state];
    const press = one.button ? el("button", {
      class: primary ? "btn primary" : "btn", type: "button", disabled: Boolean(asking),
      text: asking === one.id ? "Answer on the screen…" : one.button,
      attrs: { "data-permission": one.id, "aria-label": one.button + ": " + one.name },
      on: { click: () => ask(one.id) },
    }) : null;
    const wait = setup && !one.needed && one.state !== "on" ? el("button", {
      class: "btn quiet", type: "button", text: "Later", attrs: { "aria-label": "Later: " + one.name },
      on: { click: () => { later(one.id); draw(last); } },
    }) : null;
    return el("div", { class: "this-computer-row", attrs: { "data-state": one.state } },
      el("div", {}, el("strong", { text: one.name }), el("p", { class: "hint", text: one.why })),
      el("div", { class: "this-computer-side" }, chip(word, tone), wait, press));
  }

  async function ask(id) {
    asking = id;
    problem = "";
    draw(last);
    try {
      await request(PATH + "/ask", { method: "POST", body: { id } });
    } catch (error) {
      problem = error instanceof ApiError ? error.message : "That did not work. Try again.";
    }
    asking = "";
    draw(last);
    await look();
  }

  async function look() {
    try {
      const data = await request(PATH);
      if (valid(data) && !asking) draw(data);
    } catch (_error) {
      // An older Eva does not know this, and a lost connection shows elsewhere.
    }
  }

  async function run() {
    if (!root.isConnected) {
      running = false;
      return;
    }
    const visible = !document.hidden && root.parentElement.checkVisibility?.() !== false;
    if (visible && !asking) await look();
    setTimeout(run, EVERY);
  }

  return {
    root,
    start() {
      if (running) return;
      running = true;
      setTimeout(run);
    },
  };
}

const made = {};

/** One line per permission. With `setup` it comes only when something is open there. */
export function thisComputer({ setup = false } = {}) {
  const view = made[setup ? "setup" : "settings"] ||= build(setup);
  view.start();
  return view.root;
}
