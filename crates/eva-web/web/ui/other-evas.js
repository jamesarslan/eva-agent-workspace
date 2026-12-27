// The Evas on the owner's other computers, as this Eva knows them. While a page that shows them is
// visible it waits for news with one request, and this Eva keeps up with the computers meanwhile.
import { agingText, el, announce, formatDateTime } from "./dom.js";
import { icon } from "./components.js";
import { request } from "./api.js";
import { action, chip, failure, flash, head, link, loading, note, row, send, sheet, stack, sub } from "./studio.js";
import { textDiff } from "./text-diff.js";
import { freeWorkSwitch, waitsForYes } from "./free-work.js";
import { sessionList } from "./session-list.js";
import { mayOpen, openComputer } from "./open-computer.js";

const base = "/api/local/other-evas";
// By its address where that is known: two computers can swap their names while a page is open.
const at = name => pathOf(evas.get(name)?.id) || base + "/" + encodeURIComponent(name);
/** Where a computer is asked, by its id. */
export const pathOf = id => id ? base + "/" + encodeURIComponent("id:" + id) : "";
const evas = new Map(), errors = new Map(), busy = new Map(), views = new Set(), forgotten = new Set();
const RETRY = 15000;
let groups = { order: [], folded: [] }, version = 0, pause = 180, waiting = null, timer = 0;
// The ids of the computers that the owner took out of the side bar, and whether the list has come once.
let leftOut = [], listed = false;
// The list of this computer as eva-d last sent it, and whether all of it is wanted.
let here = null, every = false;

const plural = (n, one, many) => n + " " + (n === 1 ? one : many);
const results = { running: "running now", done: "last run finished, not checked", failed: "last run failed", skipped: "last run skipped",
  missed: "last run missed", interrupted: "last run interrupted", stopped: "last run stopped" };

/** The computers whose Eva has answered at least once. */
export const known = () => [...evas.values()].filter(e => e.answered_at);
export const evaOf = name => evas.get(name);
/** The computer with this id, whatever it is called now. */
export const evaAt = id => [...evas.values()].find(eva => eva.id === id);
/** Whether this Eva has no such computer in its list. */
export const missing = id => listed && !evaAt(id);
export const can = (eva, word) => Boolean(eva?.overview?.can?.includes(word));

/** The chats and Work of this computer: { mark, rows, more, asks, archived, used }, or null before the first answer. */
export const mine = () => here;
/** More than the newest part of it. */
export function showEvery(on) {
  if (every === on) return;
  every = on;
  refreshMine();
}
/** Run `fn` when another person signs in and nothing of the last one may stay. */
export function onForget(fn) { forgotten.add(fn); }
/** This page changed something, so nobody waits for the next news. */
export function refreshMine() {
  clearTimeout(timer);
  timer = 0;
  waiting?.abort();
  waiting = null;
  void listen();
}
function emptyAll() {
  evas.clear();
  errors.clear();
  busy.clear();
  groups = { order: [], folded: [] };
  leftOut = [];
  listed = false;
  version = 0;
  here = null;
  every = false;
  for (const fn of forgotten) fn();
}
/** Another person: nothing of the last one stays. */
export function forgetMine() {
  emptyAll();
  refreshMine();
}

/** `draw` runs now and after every change, as long as `node` is on the page. */
export function view(node, draw) {
  views.add({ node, draw });
  document.addEventListener("visibilitychange", lookUp);
  draw();
  // The page puts the node in place first. Until then it does not count as visible.
  requestAnimationFrame(() => void listen());
  return node;
}

const withKey = (key, root = document) => [...root.querySelectorAll("[data-key]")].find(n => n.dataset.key === key);

export function redraw() {
  for (const v of views) {
    if (!v.node.isConnected) { views.delete(v); continue; }
    const before = v.node.contains(document.activeElement) ? document.activeElement : null, key = before?.dataset.key;
    v.draw();
    // A list that stays the same was taken out and put back, with the field somebody types in.
    const again = before?.isConnected ? before : key ? withKey(key, v.node) : null;
    again?.focus({ preventScroll: true });
  }
}

const watched = () => {
  for (const v of views) if (!v.node.isConnected) views.delete(v);
  return views.size && !document.hidden;
};

function take(seen) {
  for (const name of [...evas.keys()]) if (!busy.has(name)) evas.delete(name);
  // Something the owner chose meanwhile knows better, and its computer is left alone.
  for (const computer of seen.computers) if (!busy.has(computer.name)) evas.set(computer.name, computer);
  if (seen.groups) groups = seen.groups;
  leftOut = seen.left_out || [];
  listed = true;
  redraw();
}

/** One request that waits for news, again and again while somebody looks. */
async function listen() {
  if (waiting || !watched()) return;
  clearTimeout(timer);
  const now = waiting = new AbortController();
  let rest = 1000;
  try {
    const asked = "?seen=" + version + "&mine=" + (here?.mark || "") + (every ? "&every=true" : "");
    const seen = await request(base + asked, { signal: now.signal });
    if (now.signal.aborted) return;
    pause = Math.max(60, seen.ask_again_seconds || pause);
    // Without a number nobody waits for news on the other side.
    if (!seen.version) rest = pause * 1000;
    else version = seen.version;
    if (seen.here) {
      here = seen.here;
      if (seen.version) rest = 300;
      if (!seen.computers) redraw();
    }
    if (seen.computers) take(seen);
  } catch { rest = RETRY; }
  if (waiting === now) waiting = null;
  if (now.signal.aborted) return;
  timer = setTimeout(() => void listen(), rest);
}
function lookUp() {
  if (document.hidden) {
    waiting?.abort();
    waiting = null;
    return clearTimeout(timer);
  }
  void listen();
  // The owner may come back from the computer where they said the yes that was missing.
  if (watched()) for (const { name } of known()) if (waitsForYes(name)) void ask(name);
}

// ---------------------------------------------------------------------------
// The order of the computers in the side bar, and what is folded. It is the same on every page.
// ---------------------------------------------------------------------------

function keep(next) {
  groups = { ...groups, ...next };
  redraw();
  request("/api/local/hub", { method: "PUT", body: groups }).catch(error => flash(failure(error)));
}

/** The groups in their order: `""` is this computer, the others have their id. */
export function groupOrder() {
  const all = ["", ...known().map(eva => eva.id)];
  const placed = groups.order.filter(id => all.includes(id));
  return [...placed, ...all.filter(id => !placed.includes(id))];
}
/** Put a group before another one, or at the end. */
export function moveGroup(id, before = null) {
  const order = groupOrder().filter(other => other !== id), to = before === null ? -1 : order.indexOf(before);
  order.splice(to < 0 ? order.length : to, 0, id);
  keep({ order });
}
/** What the owner turned round: a group is open and a part inside it is folded until then. */
export const turned = key => groups.folded.includes(key);
export const turn = key => keep({ folded: turned(key) ? groups.folded.filter(one => one !== key) : [...groups.folded, key] });

// ---------------------------------------------------------------------------
// Asking and changing one computer
// ---------------------------------------------------------------------------

const changing = name => busy.get(name)?.asks === false;

/** One thing at a time for each computer. A change goes before a question (`asks`), whose answer is
 * then not used. */
async function during(name, what, work, asks = false) {
  if (asks ? busy.has(name) : changing(name)) return;
  const mine = { what, asks }, current = () => busy.get(name) === mine;
  busy.set(name, mine);
  errors.delete(name);
  redraw();
  try {
    const card = await work();
    if (current() && card?.name) evas.set(card.name, card);
  } catch (e) {
    if (current()) errors.set(name, failure(e));
  } finally {
    if (current()) busy.delete(name);
    redraw();
  }
}

export const ask = (name, soft = false) => during(name, "Asking…", () => send(at(name), { soft }), true);

const act = (name, what, id, done) => during(name, "Working…", async () => {
  const card = await send(at(name) + "/act", { do: what, id });
  flash(done);
  return card;
});

const button = (key, label, click, kind = "", mark = "") => {
  const node = action(label, click, kind, mark);
  node.dataset.key = key;
  return node;
};

// A button for something that changes the other Eva. It keeps the focus while it has to wait.
function change(name, ...about) {
  const node = button(...about);
  if (changing(name)) node.setAttribute("aria-disabled", "true");
  return node;
}

// "just now", "3 min ago", "yesterday 14:02", for the middle of a line.
const when = time => formatDateTime(time).replace(/^(Just|Today|Yesterday)/, word => word.toLowerCase());

function age(eva) {
  if (busy.has(eva.name)) return busy.get(eva.name).what;
  return eva.answered_at ? "Answered " + when(eva.answered_at) : "";
}

function ageNode(eva, before = []) {
  const text = () => [...before, age(eva)].filter(Boolean).join(" · ");
  return !busy.has(eva.name) && eva.answered_at ? agingText(sub(""), text) : sub(text());
}

/** Where a computer is and what runs it. Its address is not said twice when it is its name too. */
export const whereabouts = ({ name, address, system }) => [address !== name && address, system].filter(Boolean);

function problems(eva, told = false) {
  const nodes = [];
  if (eva.problem && !told) nodes.push(note(eva.problem.text + (eva.overview ? " This is what it said before." : ""), "warn"));
  if (errors.has(eva.name)) nodes.push(note(errors.get(eva.name), "error"));
  return nodes;
}

function away(label, address, key) {
  const node = link(label, address);
  Object.assign(node, { target: "_blank", rel: "noopener noreferrer" });
  node.dataset.key = key;
  return node;
}

/** What opens the whole Eva of this computer, or null when nothing here can. */
export function wayIn(eva) {
  if (mayOpen) return () => void openComputer(eva.name);
  const address = eva.overview?.web_address;
  return URL.canParse(address ?? "") && new URL(address).protocol === "https:" ? () => void window.open(address, "_blank", "noopener,noreferrer") : null;
}
function openEva(eva) {
  const open = wayIn(eva);
  return open && button("open " + eva.name, "Open its Eva", open);
}

// ---------------------------------------------------------------------------
// What the menu of a computer opens
// ---------------------------------------------------------------------------

/** What the terminal of an agent shows, as text. Nothing can be typed into it. */
export function lookAtScreen(eva, who) {
  const about = [eva.name, who.project].filter(Boolean).join(" · "), ui = sheet(who.program, { size: "wide" }), there = at(eva.name);
  const again = action("Look again", () => void look());
  const look = async () => {
    again.disabled = true;
    ui.body.replaceChildren(sub(about), loading("Looking at " + eva.name + "…"));
    let seen;
    try {
      const { text } = await send(there + "/look", { do: "screen_text", id: who.id });
      seen = text.trim() ? el("pre", { class: "other-eva-screen", text, tabIndex: 0, attrs: { role: "region", "aria-label": "Its terminal" } })
        : note("Its terminal is empty.");
    } catch (e) {
      seen = note(failure(e), "error");
      if (e?.code === "gone") void ask(eva.name);
    }
    again.disabled = false;
    ui.body.replaceChildren(sub(about), seen);
    // The newest lines of a terminal are at its end.
    seen.scrollTop = seen.scrollHeight;
  };
  ui.foot.append(again, action("Close", ui.close, "primary"));
  void look();
}

/** Every earlier session there, also of programs that Eva did not start. `open(session)` shows one. */
export function findSession({ name }, open) {
  const ui = sheet("Earlier sessions on " + name, { size: "wide" }), there = at(name);
  ui.body.append(sessionList({ also: ["Eva Native"], load: asked => send(there + "/look", { do: "sessions_find", limit: 20, ...asked }),
    open: session => { ui.close(); open(session); } }));
}

/** The agents there, to copy one here. */
export function agentsThere(eva) {
  const ui = sheet("Agents on " + eva.name, { center: true }), { agents, left_out: out } = eva.overview;
  const about = agent => [agent.engine, agent.model, agent.last_used ? "last used " + when(agent.last_used) : "not used yet"].filter(Boolean).join(" · ");
  ui.body.append(...agents.map(agent => el("div", { class: "studio-line other-eva-line" }, stack(el("strong", { text: agent.name }), sub(about(agent))),
    row(action("Copy here", () => { ui.close(); void copyAgent(eva.name, agent, "there"); })))),
  ...agents.length ? [] : [sub("No agents.")], ...out.agents ? [sub(out.agents + " more. Open its Eva to see them.")] : []);
}

/** The button for that on the Agents page. Empty while no other computer has an Eva. */
export function copyAction(agent) {
  const node = el("span");
  return view(node, () => node.replaceChildren(...known().length ? [button("copy " + agent.id, "Copy to…", () => copyTo(agent))] : []));
}

/** Copy an agent of this Eva to another computer. */
export function copyTo(agent) {
  const ui = sheet("Copy " + agent.name + " to…", { center: true });
  ui.body.append(...known().map(eva => el("div", { class: "studio-line other-eva-line" }, stack(el("strong", { text: eva.name }), sub(whereabouts(eva).join(" · "))),
    row(action("Compare", () => { ui.close(); void copyAgent(eva.name, agent, "here"); })))));
}

// ---------------------------------------------------------------------------
// The pages Computers, Routines and Today
// ---------------------------------------------------------------------------

/** Forget what is known about the Eva on a computer that was removed or has another name now. */
export function forgetEva(name) {
  evas.delete(name);
  errors.delete(name);
  // The request that waits would only answer to the next change.
  version = 0;
  waiting?.abort();
  waiting = null;
  void listen();
}

/** Whether there was an answer about the Eva on this computer, so that checking asks it again. */
export const askedBefore = name => evas.has(name);

/** What a computer's card says about the Eva there: its version in `said`, up to two buttons in
 * `buttons` unless the computer needs something first, and the switch for free work in `more`.
 * `heard` hears whether it answered after the last check, or null when nobody asked it since. */
export function evaOnCard(card, machine, { said, buttons, more, first, heard }) {
  const { name } = machine;
  return view(card, () => {
    const eva = evas.get(name) || { name }, seen = eva.overview, there = eva.basics;
    const none = eva.problem?.code === "no_eva";
    const version = there?.version || seen?.version || (none ? "" : machine.eva_version);
    said.textContent = [version ? "Eva there: " + version + (there?.running === false || eva.problem?.code === "not_running" ? ", not running" : "") : none ? "No Eva there" : "",
      eva.nicknames?.length && "also " + eva.nicknames.join(", ")].filter(Boolean).join(" · ");

    const asks = busy.has(name);
    const look = () => button("look " + name, asks ? "Looking…" : "Look for Eva", () => void ask(name));
    const answers = !eva.problem && Date.parse(eva.answered_at) > (Date.parse(machine.last_check?.checked_at) || 0);
    const needed = first(answers), out = leftOut.includes(machine.target);
    buttons.replaceChildren(...(out ? [button("show " + name, asks ? "Looking…" : "Show in the side bar again", () => void ask(name)), needed] : needed ? [mayOpen && !machine.last_check && openEva(eva), needed] : eva.answered_at ? [openEva(eva)]
      : eva.problem?.code === "too_old" && there?.update && !asks ? [away("See the latest version", there.update, "update " + name)] : [mayOpen && openEva(eva), look()]).filter(Boolean));

    // A computer that cannot be reached has its reason on the card already.
    const told = !answers && machine.last_check?.reachable === false, nodes = problems(eva, told);
    heard(answers || (!told && eva.problem?.code === "not_reachable" ? false : null));
    if (eva.answered_at) {
      const free = freeWorkSwitch(eva, redraw, () => void ask(name));
      if (free) nodes.push(free);
    }
    more.replaceChildren(...nodes);
    more.hidden = !nodes.length;
  });
}

/** Leave a computer out of the side bar. */
export const stopShowing = name => during(name, "Working…", async () => {
  const { id } = evas.get(name) || {};
  await request(at(name), { method: "DELETE" });
  if (id) leftOut = [...leftOut, id];
  evas.delete(name);
  flash(name + " is out of the side bar. Computers has a button that brings it back.");
});

function routine(eva, r) {
  const next = r.on && r.next_run ? "next " + formatDateTime(r.next_run) : "";
  const text = [r.schedule, r.on ? "on" : "off", next, results[r.last_result]].filter(Boolean).join(" · ");
  const flip = r.on ? ["routine_off", "Turn off", "Turned off "] : ["routine_on", "Turn on", "Turned on "];
  return el("div", { class: "studio-line other-eva-line" }, stack(el("strong", { text: r.name }), sub(text)), row(
    change(eva.name, "flip " + r.id, flip[1], () => void act(eva.name, flip[0], r.id, flip[2] + r.name + " on " + eva.name + ".")),
    change(eva.name, "run " + r.id, "Run now", () => void act(eva.name, "routine_run", r.id, "Started " + r.name + " on " + eva.name + "."))));
}

/** The routines of the other computers, each under the name of its computer. */
export function otherEvaRoutines() {
  const node = el("div", { class: "studio other-eva-routines" });
  return view(node, () => node.replaceChildren(...known().filter(eva => eva.overview?.routines.length).flatMap(eva => {
    const { routines, left_out: out } = eva.overview;
    return [head(eva.name, ageNode(eva)), ...problems(eva), ...routines.map(r => routine(eva, r)),
      ...out.routines ? [sub(out.routines + " more. Open its Eva to see them.")] : []];
  })));
}

/** The address of a chat (`chat`), a session of the Eva there (`session`) or an earlier one of any
 * program (`earlier`) on the computer with the id `there`. Without one it is the page for a new chat. */
export const thereHref = (there, { kind, id, agent } = {}) => "#/there/" + [there, kind, id, kind === "chat" && agent].filter(Boolean).map(encodeURIComponent).join("/");

/** Chats and sessions there, the newest first. An older Eva names only its sessions. */
export const rowsOf = eva => eva.chats?.rows || (eva.overview?.sessions || []).map(({ id, agent, title, project, state }) =>
  ({ kind: "session", id, agent, title: title || agent, project, state, updated: "" }));

/** How many things wait for the owner on each other computer: [[eva, count]], without the others. */
export const waitingThere = () => known().map(eva => [eva, eva.chats?.needs_you ?? eva.overview?.needs_you ?? 0]).filter(([, count]) => count);

/** Every chat on another computer that waits for the owner, for the Today page. */
export function otherEvaRequests(item) {
  const node = el("div", { class: "td-requests td-queue", hidden: true, attrs: { role: "region", "aria-label": "Other computers" } });
  return view(node, () => {
    const lines = waitingThere().flatMap(([eva, count]) => {
      const asks = rowsOf(eva).filter(one => one.state === "needs_you");
      if (asks.length) return asks.map(one => ["eva-" + eva.id + one.id, one.title || "Conversation", "Needs you on " + eva.name, thereHref(eva.id, one)]);
      // Something else than a chat, so its own Eva has to show it.
      return [["eva-" + eva.id, eva.name, plural(count, "thing needs you", "things need you") + " · " + age(eva), "#/machines"]];
    });
    node.hidden = !lines.length;
    node.replaceChildren(...lines.map(([key, title, about, href]) => {
      const line = item(key, "machines", title, about, "Look", href, "attention");
      line.dataset.key = key;
      return line;
    }));
  });
}

const changes = { new: ["New", "ok"], changed: ["Changed", "warn"], same: ["Same", ""], skipped: ["Not copied", ""] };
const details = (title, open, node) => el("details", { class: "studio-details", open }, el("summary", { text: title }), node);
// What arrives or changes is open. The rest is folded away.
const arrives = change => change === "new" || change === "changed";
const text = value => el("pre", { class: "agent-export", text: value });

function part(title, change, ...nodes) {
  return el("section", { class: "other-eva-part" }, row(el("h3", { text: title }), chip(...changes[change])), ...nodes.filter(Boolean));
}

// A changed text shows the lines that go and come. Everything else is shown as it is sent.
const compared = (title, change, now, next, place) => now && now !== next
  ? details(title + " · compared with " + place, arrives(change), textDiff(now, next))
  : details(title, change === "new", text(next));

function review(plan) {
  const { agent, place } = plan, next = agent.new, now = agent.now;
  const routineText = r => r.when + "\n\n" + r.prompt;
  return [
    part(agent.name, agent.change,
      agent.parts.length ? sub("Changes on " + place + ": " + agent.parts.join(", ") + ".") : null,
      now && now.name !== next.name ? sub("Its name on " + place + " is " + now.name + " now.") : null,
      sub("Role: " + next.role + (now && now.role !== next.role ? " (now: " + now.role + ")" : "")),
      sub("Look and style: " + [next.avatar, next.color, next.style].join(", ")),
      next.instructions || now?.instructions ? compared("Instructions", agent.change, now?.instructions, next.instructions, place) : sub("No instructions.")),
    ...plan.skills.map(s => part("Skill: " + s.name, s.change, s.why && sub(s.why),
      s.used_by.length ? sub("The new text also applies to: " + s.used_by.join(", ") + ".") : null,
      ...Object.entries(s.files).map(([file, body]) => details(file, arrives(s.change), text(body))))),
    ...plan.routines.map(r => part("Routine: " + r.name, r.change, r.why && sub(r.why),
      sub(r.new.when),
      r.switches_off ? sub("It is on now. This copy switches it off on " + place + ".") : null,
      compared("Request", r.change, r.now && routineText(r.now), r.now ? routineText(r.new) : r.new.prompt, place))),
  ];
}

const todos = (title, list) => list.length
  ? el("section", { class: "other-eva-part" }, el("h3", { text: title }), el("ul", {}, list.map(t => el("li", { text: t })))) : null;

async function copyAgent(name, agent, from, onCopied = () => {}) {
  const here = from === "there", ui = sheet(`Copy ${agent.name} ${here ? "from" : "to"} ${name}`, { size: "wide" });
  const path = at(name) + "/copy", wanted = { from, agent: agent.id };
  const close = action("Close", ui.close, "quiet");
  const show = (nodes, ...feet) => {
    if (!ui.dialog.open) return;
    ui.body.replaceChildren(...nodes.filter(Boolean));
    ui.foot.replaceChildren(...feet);
  };
  const compare = async () => {
    show([loading("Comparing with " + name + "…")], close);
    try {
      const plan = await send(path, wanted);
      if (plan.nothing_to_do) {
        show([note("Everything that can be copied is already on " + plan.place + ".", "ok"), ...review(plan)], close);
        return;
      }
      show([sub("This is everything that is copied. Chats, notes, keys, sign-ins, connected accounts, models and project folders stay where they are."),
        ...review(plan), todos("Left for you to do", plan.todo)],
      action("Cancel", ui.close, "quiet"), action(here ? "Copy here" : "Copy to " + name, () => void copy(plan.stamp), "primary"));
    } catch (e) {
      show([note(failure(e), "error")], close, action("Try again", () => void compare()));
    }
  };
  const copy = async stamp => {
    show([loading("Copying " + agent.name + "…")]);
    try {
      const done = await send(path, { ...wanted, stamp });
      // The copy goes on when this window is closed. Its end is then said on the page.
      (ui.dialog.open ? announce : flash)(done.text);
      show([note(done.text, done.complete ? "ok" : "warn"), todos("Left for you to do", done.todo)],
        ...done.complete ? [action("Close", ui.close, "primary")] : [close, action("Copy the rest", () => void compare(), "primary")]);
      if (here) onCopied();
      else void ask(name);
    } catch (e) {
      if (!ui.dialog.open) flash(failure(e));
      show([note(failure(e), "error")], close, action("Compare again", () => void compare(), "primary"));
    }
  };
  void compare();
}
