// What a setup still needs from the person: a sign-in, a connected app, a first run. Eva keeps the
// steps with the agent and the routine, so Chat, Overview, Agents and Routines all show the same
// ones, and each can be done again at any time.
import { el, announce } from "./dom.js";
import { request, runCustomRoutine } from "./api.js";
import { screensHere } from "./agent-screen.js";
import { signInBrowserFirst } from "./sign-in-browser.js";
import { smallBrowserFirst } from "./small-browser.js";
import { action, failure, flash, link, list, note, row, send, stack, sub } from "./studio.js";
import { agentChanged, chromeButtons, chromeInstead, chromeOffer, chromeSteps, elsewhere, readsIn } from "./routine-browser.js";

const FRESH = 5000, FOLLOW = 3000;
let known = null, reading = null, readAt = 0, timer = 0;
const views = new Set(), viewOf = new WeakMap();
// What a part is doing. Pages build their parts anew all the time, so this outlives them.
const states = new Map();
const drawAll = () => {
  for (const view of views) if (view.box.isConnected) view.draw();
  // A part inside another one may have come onto the page only now.
  for (const view of views) if (view.box.isConnected && view.seen !== known) view.draw();
};

// Read the steps. After a change a read that already runs may be too old, so wait for it first.
export async function refreshSetups(changed = false) {
  if (changed) await reading;
  reading ||= request("/api/agents/setup").then(now => {
    if (JSON.stringify(now) === JSON.stringify(known)) return;
    known = now;
    for (const state of states.values()) state.problem = "";
    drawAll();
    window.dispatchEvent(new Event("eva:steps"));
  }).catch(() => { /* The steps that are known stay. The next look tries again. */ })
    .finally(() => { reading = null; readAt = Date.now(); watch(); });
  return reading;
}

// While a run or a sign-in window is open somewhere, the page follows it.
function watch() {
  clearTimeout(timer);
  for (const view of views) if (!view.box.isConnected) views.delete(view);
  const moving = known && (Object.values(known.routines).some(r => r.last?.outcome === "running") ||
    Object.values(known.agents).some(a => a.signing_in));
  if (moving && views.size) timer = setTimeout(refreshSetups, FOLLOW);
}

export const setups = () => known;

// Keep this part up to date for as long as it is on the page. Call it again after it was away.
export function follow(box) {
  const view = viewOf.get(box);
  views.add(view);
  if (known && view.seen !== known) view.draw();
  if (Date.now() - readAt > FRESH) void refreshSetups();
  return box;
}

// A part of a page that draws itself anew whenever a step changes. It is hidden while it has
// nothing to say. `early` draws it before the steps are read.
export function live(cls, key, content, early = false) {
  const box = el("div", { class:cls, hidden:true });
  const view = { box, seen:null };
  if (!states.has(key)) states.set(key, { busy:false, problem:"", again:"" });
  view.state = states.get(key);
  view.draw = () => {
    const focus = box.contains(document.activeElement) ? document.activeElement.textContent : null;
    view.seen = known;
    const nodes = known || early ? content(view).filter(Boolean) : [];
    box.hidden = !nodes.length;
    box.replaceChildren(...nodes, ...(view.state.problem && nodes.length ? [note(view.state.problem,"error")] : []));
    if (focus === null) return;
    const buttons = [...box.querySelectorAll("button:enabled, a[href]")];
    (buttons.find(b => b.textContent === focus) || buttons[0])?.focus({ preventScroll:true });
  };
  view.task = async work => {
    const { state } = view;
    if (state.busy) return;
    state.busy = true; state.problem = ""; drawAll();
    let problem = "";
    try { await work(); } catch (e) { problem = failure(e); }
    await refreshSetups(true);
    state.busy = false; state.problem = problem;
    drawAll();
  };
  view.button = (text, work, kind = "") => {
    const b = action(text, () => view.task(work), kind);
    b.disabled = view.state.busy;
    return b;
  };
  viewOf.set(box, view);
  if (early) view.draw();
  return follow(box);
}

const screen = (agent, body) => send("/api/agents/" + encodeURIComponent(agent) + "/screen", body);

async function openSignIn(agent, sites) {
  // Eva looks at the sites afterwards, without a window.
  await smallBrowserFirst();
  // An open window goes on in the browser it has.
  if (!known.agents[agent]?.signing_in) await signInBrowserFirst();
  const { revision } = await send("/api/agents/setup", { op:"sign_in", agent });
  // The agent keeps sign-ins from now on.
  await agentChanged(known.agents[agent]?.revision, revision);
  await screen(agent, { op:"sign_in", revision, sites });
}

// Eva opens each site once in the agent's own browser and sees whether it still asks.
async function closeSignIn(view, agent, sites) {
  view.state.doing = "Checking " + list(sites) + ". This can take a minute.";
  drawAll();
  try {
    const { sites:seen } = await screen(agent, { op:"signed_in", sites });
    const asks = seen.filter(s => s.state === "asks").map(s => s.host);
    announce(asks.length ? list(asks) + (asks.length > 1 ? " still ask" : " still asks") + " for a sign-in." : "The sign-in to " + list(sites) + " is saved.");
  } finally { view.state.doing = ""; }
}

const isOpen = step => step.state !== "done";
const opened = step => step.note === "opened";
const sitesOf = steps => steps.map(s => s.what);

// The buttons for a sign-in, the same in a list and in one line.
function signInButtons(view, agent, steps, kind = "primary") {
  const sites = sitesOf(steps);
  if (!screensHere) return [elsewhere()];
  if (!steps.some(opened)) return [view.button("Sign in", () => openSignIn(agent,sites), kind)];
  return [view.button("I’ve signed in", () => closeSignIn(view,agent,sites), "primary"),
    view.button("Open it again", () => openSignIn(agent,sites), "quiet")];
}

const lookAgain = view => view.button("Check again", () => send("/api/agents/setup",{ op:"check" }), "quiet");
const connectButtons = view => screensHere ? [link("Open Connections","#/connections"), lookAgain(view)] : [elsewhere()];

// Nothing can be signed in or run for a routine whose agent is archived.
const archived = routine => {
  const r = known.routines[routine];
  return r && !known.agents[r.agent] && [sub("Its agent is archived. Restore it in Agents, under Archived."),
    link("Open Agents","#/agents","quiet")];
};

const item = (done, title, ...body) => el("li", { class:done === true ? "ok" : typeof done === "string" ? done : "" }, stack(el("strong", { text:title }), ...body.filter(Boolean)));

function signInItems(view, agent, steps, routine) {
  const who = known.agents[agent], open = steps.filter(isOpen), out = [];
  if (!who) return out;
  if (open.length) {
    const sites = list(sitesOf(open)), asks = open.find(s => s.note && !opened(s));
    const why = asks && (open.length > 1 ? asks.what + ": " : "") + asks.note;
    const r = known.routines[routine], instead = chromeInstead(r,known.has_chrome) && !open.some(opened) && !view.state.doing;
    if (instead) {
      const offer = chromeOffer(view,routine,r,who);
      out.push(item(false, "Sign in to " + sites, sub("In your own Chrome you may be signed in already. " +
        "You can also sign in once in " + who.name + "’s own browser window. Eva never sees your password."),
        ...(view.state.asking ? offer : [row(...offer, ...signInButtons(view,agent,open,""))])));
    } else out.push(item(false, "Sign in to " + sites, sub(view.state.doing || (!open.some(opened)
      ? (why ? why + " " : "") + "This opens " + who.name + "’s own browser window. Eva never sees your password."
      : who.signing_in ? "A browser window is open for " + who.name + ". Sign in to " + sites + " there, then come back here."
      : "Its window is closed. Press I’ve signed in if you did, or open it again.")), row(...signInButtons(view,agent,open))));
  }
  for (const step of steps.filter(s => !isOpen(s))) {
    out.push(item(true, "Signed in to " + step.what, step.note && sub(step.note), screensHere && row(
      view.state.again === step.what && who.signing_in
        ? view.button("I’ve signed in", async () => { await closeSignIn(view,agent,[step.what]); view.state.again = ""; }, "primary")
        : view.button("Sign in again", async () => { await openSignIn(agent,[step.what]); view.state.again = step.what; }, "quiet"))));
  }
  return out;
}

const day = at => new Date(at).toLocaleString([], { weekday:"short", hour:"numeric", minute:"2-digit" });

function firstRun(view, id, r, step, first) {
  const run = (label, kind) => row(view.button(label, () => runCustomRoutine(id), kind));
  if (r.last?.outcome === "running") return item(false, "Running now", sub("The answer appears in Routines and in the routine’s own chat."));
  if (step.state === "done") return item("ran", "It ran, not checked" + (step.changed ? ", " + day(step.changed) : ""), run("Try it once now","quiet"));
  if (step.state === "failed") {
    const later = r.steps.some(s => s !== step && s.state === "done" && s.changed > step.changed);
    const why = !first ? "Finish the step above first." : later ? "That was before the step above was done." : step.note?.replaceAll("**","");
    return item(false, "The last try did not work", why && sub(why), run("Try it again",first ? "primary" : ""));
  }
  return item(false, "Try it once now", run("Run now", first ? "primary" : ""));
}

function items(view, agent, routine) {
  const mine = Object.entries(known.routines).filter(([id,r]) => routine ? id === routine : r.agent === agent);
  if (routine && !mine.length) return [];
  const own = routine ? mine[0][1] : known.agents[agent];
  const out = signInItems(view, routine ? own.agent : agent, (own?.steps || []).filter(s => s.kind === "sign_in"), routine);
  for (const [id,r] of mine) {
    // A list for a whole agent says which routine a step belongs to.
    const add = node => {
      if (!routine) node.querySelector("strong").prepend(r.name + ": ");
      out.push(node);
    };
    for (const step of chromeSteps(view,id,r,known.agents[r.agent],known.has_chrome)) add(item(...step));
    for (const step of r.steps) {
      if (step.kind === "connect") add(isOpen(step)
        ? item(false, "Connect " + step.what, step.note && sub(step.note), row(...connectButtons(view)))
        : item(true, step.what + " is connected", screensHere && row(lookAgain(view))));
      if (step.kind === "first_run" && r.enabled) add(firstRun(view,id,r,step,!r.missing));
    }
  }
  return out;
}

// Every step with its button. With a title it folds away once everything is done.
export function setupList(agent, routine = "", title = "") {
  return live("studio setup-list", "list " + agent + "/" + routine, view => {
    const gone = archived(routine);
    if (gone) return gone;
    const nodes = items(view, agent, routine);
    if (!nodes.length) return [];
    const steps = el("ol",{class:"setup-steps"},...nodes);
    if (!title) return [steps];
    const left = nodes.filter(n => !n.classList.contains("ok") && !n.classList.contains("ran")).length;
    const fold = el("details",{open:view.state.open ?? left > 0},
      el("summary",{text:title + (left ? " · " + left + " to do" : " · done")}), steps);
    fold.querySelector("summary").addEventListener("click",() => { view.state.open = !fold.open; });
    return [fold];
  });
}

// One line for a list or a message: what is missing and the button that does it. Empty when
// nothing is missing, unless it stands for a message that said so with this text.
export function setupLine(agent, routine = "", text = "") {
  return live("studio setup-todo", "line " + agent + "/" + routine, view => {
    if (!known) return [el("span",{text})];
    const r = known.routines[routine];
    if (routine && !r) return text ? [sub("This routine was deleted.")] : [];
    const gone = archived(routine);
    if (gone) return gone;
    const who = r?.agent || agent;
    if (r?.steps.some(s => s.kind.startsWith("chrome") && isOpen(s))) {
      return [el("span",{text:"Setup not finished: " + r.missing + "."}), ...chromeButtons(view,routine,r,known.agents[who],known.has_chrome),
        view.state.doing && sub(view.state.doing)];
    }
    const steps = (r ? r.steps : [...known.agents[who]?.steps || [],
      ...Object.values(known.routines).filter(x => x.agent === who).flatMap(x => x.steps.filter(s => s.kind === "connect"))])
      .filter(s => s.kind !== "first_run" && isOpen(s));
    if (!steps.length) {
      if (!text) return [];
      if (r?.last?.outcome === "running") return [sub(r.name + " is running now.")];
      return [el("span",{text:"Nothing is missing any more."}), r?.enabled && view.button("Try it once now",() => runCustomRoutine(routine))];
    }
    const sites = steps.filter(s => s.kind === "sign_in"), apps = [...new Set(sitesOf(steps.filter(s => s.kind === "connect")))];
    const todo = list([sites.length && "sign in to " + list(sitesOf(sites)), apps.length && "connect " + list(apps)].filter(Boolean));
    const instead = chromeInstead(r,known.has_chrome) && !sites.some(opened) && !view.state.doing;
    return [el("span",{text:"Setup not finished: " + todo + "."}), ...(instead ? chromeOffer(view,routine,r,known.agents[who]) : []),
      ...(!sites.length ? connectButtons(view) : instead && view.state.asking ? [] : signInButtons(view,who,sites,instead ? "" : "primary"))];
  }, Boolean(text));
}

// Which browser a routine reads in, with the button that changes or ends it.
export const routineBrowser = (agent, routine) => live("studio setup-browser", "browser " + routine, view => {
  const r = known.routines[routine], who = known.agents[agent];
  return r && who ? readsIn(view,routine,r,who,known.has_chrome) : [];
});

// Open the chat in which this was made, so it can be changed by talking.
export function changeInChat(agent, routine = "", kind = "") {
  if (!screensHere || known && !known.agents[agent]) return null;
  const button = action("Change in chat", async () => {
    button.disabled = true;
    try {
      const place = await send("/api/agents/setup", { op:"discuss", agent, routine });
      window.dispatchEvent(new CustomEvent("eva:discuss", { detail:place }));
    } catch (e) { flash(failure(e)); }
    button.disabled = false;
  }, kind);
  return button;
}
