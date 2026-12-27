// The installation of Computer Use. It goes on in Eva when the window or the page is closed, so
// every place that shows it reads the same state.
import { request } from "./api.js";
import { el } from "./dom.js";

export const post = (body, signal) => request("/api/local/plugins/desktop", {
  method: "POST", redirect: "error", headers: { "X-Eva-Local-Desktop": "review" }, signal, body,
});

// What Eva said last: { installing }, { ready }, { problem } or null.
let job = null;
let asking = false;
const views = new Map();

export const installation = () => job;

export function learn(now) {
  job = now || null;
  for (const [node, paint] of [...views]) if (node.isConnected) paint(job); else views.delete(node);
}

// Paint the state into this node for as long as it is on the page.
export function follow(node, paint) {
  views.set(node, paint);
  paint(job);
  if (job?.installing) ask();
}

// The list of apps carries the state too, but it can be older than what this page heard since.
export function learnFromList(state) {
  if (!job) job = state || null;
  if (state?.installing) ask();
}

async function ask() {
  if (asking) return;
  asking = true;
  let missed = 0;
  do {
    await new Promise(next => setTimeout(next, 1000));
    if (![...views.keys()].some(node => node.isConnected)) break;
    try {
      learn((await post({ action: "status" })).job);
      missed = 0;
    } catch { missed += 1; }
  } while (job?.installing && missed < 20);
  asking = false;
}

export function inOneLine(otherwise) {
  if (job?.installing) {
    const { megabytes, stopping } = job.installing;
    return stopping ? "Stopping the installation" : "Installing" + (megabytes ? ", " + megabytes + " MB" : "");
  }
  return job?.ready ? "Ready. " + otherwise : job?.problem ? "The installation failed" : otherwise;
}

const steps = { getting: "Step 1 of 3: getting the parts", checking: "Step 2 of 3: checking the parts", starting: "Step 3 of 3: first start" };

// `ended` hears how it ended. A stopped installation leaves nothing, so it ends with null.
export function installingView(ended) {
  const step = el("p", { attrs: { role: "status" } });
  const size = el("p", { class: "hint" });
  const bar = el("progress", { attrs: { "aria-label": "On disk so far" } });
  const cancel = el("button", { class: "btn", type: "button", text: "Cancel installation", on: { click: () => {
    cancel.disabled = true;
    post({ action: "cancel" }).then(data => learn(data.job), () => { cancel.disabled = false; });
  } } });
  const node = el("div", { class: "desktop-installing" }, step, bar, size,
    el("p", { class: "hint", text: "You can close this window. The installation goes on, and Plugins shows how far it is." }),
    el("div", { class: "desktop-actions" }, cancel));
  const start = () => follow(node, now => {
    if (!now?.installing) {
      views.delete(node);
      return ended(now);
    }
    const { megabytes, of_megabytes: whole, stopping } = now.installing;
    const text = stopping ? "Stopping and removing the unfinished copy" : steps[now.installing.step];
    if (step.textContent !== text) step.textContent = text;
    size.textContent = whole ? megabytes + " of about " + whole + " MB" : megabytes ? megabytes + " MB so far" : "";
    bar.hidden = !whole;
    if (whole) { bar.max = whole; bar.value = megabytes; }
    cancel.disabled = stopping;
  });
  return { node, start };
}
