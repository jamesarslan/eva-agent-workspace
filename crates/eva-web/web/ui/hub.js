// All computers in one side bar: the list of this Eva (one-list.js) is one group, and every other
// computer whose Eva answers is one more. A group moves and folds, and this Eva keeps how. As long
// as the own list is the first one it needs no name.
import { announce, el, formatDateTime } from "./dom.js";
import { icon } from "./components.js";
import { menuFor, moreButton } from "./menu.js";
import { agentsThere, ask, can, copyTo, findSession, groupOrder, known, lookAtScreen, mine, moveGroup, onForget, rowsOf, stopShowing, thereHref, turn, turned, wayIn } from "./other-evas.js";
import { rowNode } from "./one-list.js";
import { shownComputer } from "./visit.js";
import { atHome } from "./add-computer.js";
import { renameComputer } from "./view-machines.js";

const FEW = 5;
const WEEK = 7 * 24 * 3600 * 1000;
// The built-in agent has this id on every computer. Its chats need no heading of their own.
const MAIN = "eva";
const DRAG = 6; // A press that moves further than this many pixels takes the group along.

const all = new Set(); // Lists that show more than the newest few, for as long as the page is open.
const first = new Map(); // When each chat had last changed as this page first saw it, or was last open.
let dragged = null;
onForget(() => { all.clear(); first.clear(); });

const time = row => Date.parse(row.updated) || 0;
// By what the owner wrote last, so nothing jumps while an agent works.
const said = row => Date.parse(row.said) || time(row);
/** The rows of the week before the newest one there. The clock of that computer may be wrong. */
function lately(rows) {
  const newest = Math.max(0, ...rows.map(time));
  return row => !row.updated || newest - time(row) < WEEK;
}
const waits = row => row.state === "needs_you";

/** The sign and the word of a computer: the first that fits. `listed`: what needs the owner there
 * already stands above all computers. */
export function stateOf(eva, listed = false) {
  const code = eva.problem?.code;
  if (!code && !listed && (eva.chats?.needs_you ?? eva.overview?.needs_you)) return { sign: "!", word: "Needs you", kind: "warn" };
  if (!code) return { sign: "●", word: "Connected", kind: "ok" };
  if (["not_signed_in", "host_key"].includes(code)) return { sign: "!", word: "Sign in again", kind: "warn", away: true };
  if (code === "not_running") return { sign: "○", word: "Eva is off there", kind: "off", away: true };
  if (code !== "not_reachable") return { sign: "!", word: "Needs a look", kind: "warn", away: true };
  const last = new Date(eva.answered_at), today = last.toDateString() === new Date().toDateString();
  return { sign: "○", word: "Away", since: "since " + (today ? last.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) : formatDateTime(eva.answered_at)), kind: "off", away: true };
}

export const signed = ({ sign, word, since }) => [el("span", { text: sign, attrs: { "aria-hidden": "true" } }), el("span", { text: word }), since && el("span", { text: since })].filter(Boolean);

function rowOf(eva, row, away, name = "") {
  const href = thereHref(eva.id, row), active = location.hash === href, key = eva.id + " " + row.agent + " " + row.id;
  if (active || !first.has(key)) first.set(key, row.updated);
  const works = row.state === "running" || row.state === "starting", asks = waits(row);
  const fresh = !asks && !works && time(row) > (Date.parse(first.get(key)) || 0);
  const word = away ? "" : asks ? (name ? "" : "needs you") : works ? "working" : fresh ? "new answer" : "";
  const node = rowNode({ href, title: row.title || "Conversation", small: name && "on " + name, word, active, key: (name && "ask ") + "row " + key,
    live: asks ? "needs" : works && !away ? "answering" : fresh ? "new" : null,
    tip: [name, row.project, row.kind === "session" && row.agent, asks && "Needs you", word, row.updated && formatDateTime(row.updated)] });
  const link = node.firstChild;
  link.classList.add("hub-row");
  link.classList.toggle("is-away", !!away);
  // Whoever wants something from a computer that is away gets a new try at once.
  if (away) link.addEventListener("click", () => void ask(eva.name));
  return node;
}

const moreOf = (key, draw) => el("button", { type: "button", class: "agent-chats-more", text: all.has(key) ? "Less" : "More",
  attrs: { "data-key": "more " + key, "aria-expanded": String(all.has(key)) }, on: { click: () => { all.has(key) ? all.delete(key) : all.add(key); draw(); } } });

/** The newest few that `fits`, or all. */
function some(key, rows, draw, fits = () => true) {
  const every = all.has(key), shown = every ? rows : rows.filter(fits).slice(0, FEW);
  return { shown, more: shown.length < rows.length || every ? moreOf(key, draw) : null };
}

/** The chats and sessions of the other computers for the box that finds everything. */
export const rowsThere = () => known().flatMap(eva => rowsOf(eva).map(row => ({
  id: "there-" + eva.id + "-" + row.id, group: eva.name, label: row.title || "Conversation", hint: row.project || (row.kind === "session" ? "Session" : "Chat"),
  href: thereHref(eva.id, row), keywords: "chat session conversation " + (eva.nicknames || []).join(" "),
})));

function foldedLine(key, text, ...extra) {
  const open = turned(key);
  return el("button", { type: "button", class: "hub-line", attrs: { "data-key": key, "aria-expanded": String(open) }, on: { click: () => turn(key) } },
    icon("chevron"), el("span", { text }), ...extra);
}

function agentPart(eva, agent, rows, away, draw) {
  const key = eva.id + " agent " + agent, open = turned(key);
  const name = eva.overview?.agents?.find(a => a.id === agent)?.name || agent;
  const { shown, more } = open ? some(key, rows, draw) : { shown: [] };
  return [foldedLine(key, name, el("span", { class: "hub-count", text: String(rows.length) })),
    shown.length ? el("div", { class: "hub-inner" }, shown.map(row => rowOf(eva, row, away)), more) : null];
}

/** Programs that Eva did not start there. What they were asked for is nobody's business here. */
function othersPart(eva) {
  const others = eva.overview?.others?.filter(who => !who.service) || [], count = others.length + (eva.overview?.left_out?.others || 0);
  if (!count) return [];
  const key = eva.id + " others";
  return [foldedLine(key, count === 1 ? "1 other program" : count + " other programs"),
    turned(key) ? el("div", { class: "hub-inner" }, others.map(who => {
      const text = [who.program, who.project].filter(Boolean).join(" · ");
      return who.screen ? el("button", { type: "button", class: "hub-other", text, title: "Look at its screen", attrs: { "data-key": "other " + eva.id + who.id },
        on: { click: () => lookAtScreen(eva, who) } }) : el("p", { class: "hub-other", text });
    })) : null];
}

function content(eva, draw) {
  const { away } = stateOf(eva), rows = rowsOf(eva).filter(row => !waits(row)).sort((a, b) => said(b) - said(a));
  const main = rows.filter(row => row.kind === "session" || row.agent === MAIN), teams = new Map(), recent = lately(rows);
  for (const row of rows) if (!main.includes(row)) teams.set(row.agent, [...teams.get(row.agent) || [], row]);
  const { shown, more } = some(eva.id, main, draw, recent);
  const parts = [...teams].filter(([, of]) => all.has(eva.id) || of.some(recent));
  return [
    shown.map(row => rowOf(eva, row, away)),
    !rowsOf(eva).length && el("p", { class: "agent-chats-note", text: eva.overview ? "No chats yet" : "Asking " + eva.name + "…" }),
    parts.flatMap(([agent, of]) => agentPart(eva, agent, of, away, draw)),
    more || (parts.length < teams.size ? moreOf(eva.id, draw) : null),
    othersPart(eva),
  ].flat().filter(Boolean);
}

/** What needs the owner, once and above all computers: `here` are the rows of this one. */
function asksPart(here, others) {
  const there = others.flatMap(eva => rowsOf(eva).filter(waits).map(row => [eva, row])).sort(([, a], [, b]) => said(b) - said(a));
  const count = here.length + there.length;
  return count ? el("section", { class: "hub-asks", attrs: { "aria-label": "Needs you" } },
    el("p", { class: "list-day is-asks" }, "Needs you", el("span", { class: "list-count", text: String(count) })),
    here, there.map(([eva, row]) => rowOf(eva, row, stateOf(eva).away, eva.name))) : null;
}

/** How many rows stand under "Needs you", and one for each older Eva that only says a number. */
export const waitingEverywhere = () => (mine()?.asks.length || 0) + known().reduce((sum, eva) =>
  sum + (rowsOf(eva).filter(waits).length || Math.min(1, eva.chats?.needs_you ?? eva.overview?.needs_you ?? 0)), 0);

const nameOf = id => id ? known().find(eva => eva.id === id)?.name : shownComputer;

function move(id, step) {
  const order = groupOrder(), at = order.indexOf(id), to = at + step;
  if (to < 0 || to >= order.length) return;
  moveGroup(id, step < 0 ? order[to] : order[to + 1] ?? null);
  announce(nameOf(id) + " is now number " + (to + 1) + " of " + order.length);
}

function headOf(id, eva) {
  const name = nameOf(id), open = !turned(id), state = eva && stateOf(eva, rowsOf(eva).some(waits));
  const fold = el("button", { type: "button", class: "hub-fold", attrs: { "data-key": "fold " + id, "aria-expanded": String(open), "aria-keyshortcuts": "Alt+ArrowUp Alt+ArrowDown",
    title: eva?.problem?.text || null }, on: {
    click: () => turn(id),
    keydown: event => {
      if (!event.altKey || !["ArrowUp", "ArrowDown"].includes(event.key)) return;
      event.preventDefault();
      move(id, event.key === "ArrowUp" ? -1 : 1);
    },
  } }, icon("chevron"), el("strong", { text: eva ? "On " + name : name }),
  state && el("span", { class: "hub-state is-" + state.kind },
    signed(state)));
  const add = eva && el("a", { class: "btn icon sm quiet", href: thereHref(eva.id), title: "New chat on " + name,
    attrs: { "aria-label": "New chat on " + name, "data-key": "plus " + id } }, icon("plus"));
  const more = moreButton("Options for " + name);
  more.id = "hub-menu-" + (id || "here");
  more.dataset.key = "hub-menu " + id;
  return el("div", { class: "hub-head", attrs: { "data-hub": id }, on: { pointerdown: event => drag(event, id) } }, fold, add, more);
}

menuFor(".hub-head", node => {
  const id = node.dataset.hub, eva = known().find(one => one.id === id), order = groupOrder(), at = order.indexOf(id);
  const open = eva && wayIn(eva);
  return { name: "Options for " + nameOf(id), items: [
    eva && { label: "New chat", mark: "plus", run: () => { location.hash = thereHref(eva.id); } },
    eva && can(eva, "look") && { label: "Find an earlier session…", mark: "search", run: () => findSession(eva, one => { location.hash = thereHref(eva.id, { kind: one.id.startsWith("ws_") ? "session" : "earlier", id: one.id }); }) },
    eva?.overview && { label: "Copy an agent from there…", mark: "agents", run: () => agentsThere(eva) },
    eva && "-",
    open && { label: "Open its Eva", mark: "forward", run: open },
    eva && { label: "Ask it again now", mark: "refresh", run: () => ask(eva.name) },
    { label: eva ? "Connection and nicknames" : "All computers", mark: "computer", run: () => {
      if (eva && atHome) renameComputer({ name: eva.name, target: eva.id }, next => ask(next || eva.name));
      else location.hash = "#/machines";
    } },
    "-",
    { label: "Move up", disabled: !at, run: () => move(id, -1) },
    { label: "Move down", disabled: at === order.length - 1, run: () => move(id, 1) },
    eva && { label: "Leave out of this list", run: () => stopShowing(eva.name) },
  ] };
});

/** Take a group by its head. A finger scrolls instead, and has the menu. */
function drag(event, id) {
  if (event.button || event.pointerType === "touch" || event.target.closest("a,.btn")) return;
  const list = event.currentTarget.closest(".hub"), start = event.clientY;
  const paint = () => {
    for (const group of list.querySelectorAll(".hub-group")) {
      group.classList.toggle("is-dragged", dragged?.id === group.dataset.group);
      group.classList.toggle("is-before", Boolean(dragged) && dragged.before === group.dataset.group);
    }
    list.classList.toggle("is-last", dragged?.before === null);
  };
  const onMove = now => {
    if (!dragged && Math.abs(now.clientY - start) < DRAG) return;
    const under = [...list.querySelectorAll(".hub-group")].find(group => {
      const box = group.getBoundingClientRect();
      return now.clientY < box.top + box.height / 2;
    });
    dragged = { id, before: under ? under.dataset.group : null };
    paint();
  };
  const end = now => {
    for (const [name, run] of [["pointermove", onMove], ["pointerup", end], ["pointercancel", end], ["keydown", escape]]) removeEventListener(name, run, true);
    const to = dragged;
    dragged = null;
    paint();
    if (!to) return;
    // Letting go is not a press on the head.
    const swallow = click => { click.preventDefault(); click.stopPropagation(); };
    addEventListener("click", swallow, { capture: true, once: true });
    setTimeout(() => removeEventListener("click", swallow, true));
    if (now.type === "pointerup" && to.before !== id) moveGroup(id, to.before);
  };
  const escape = key => { if (key.key === "Escape") { key.preventDefault(); key.stopPropagation(); end(key); } };
  for (const [name, run] of [["pointermove", onMove], ["pointerup", end], ["pointercancel", end], ["keydown", escape]]) addEventListener(name, run, true);
}

/** Put what needs somebody above `own`, the list of this computer, and the other computers around it. */
export function placeComputers(own, asks) {
  const node = el("div", { class: "hub studio" });
  const draw = () => {
    // Moving the local list into its new group resets its scroll position.
    const top = own.scrollTop;
    const before = node.contains(document.activeElement) ? document.activeElement : null, key = before?.dataset.key;
    const others = known(), order = groupOrder(), named = others.length > 0 && order[0] !== "";
    node.classList.toggle("has-peers", others.length > 0);
    const parts = [asksPart(asks(), others), ...order.map(id => {
      const eva = others.find(one => one.id === id), open = !turned(id);
      if (!id) {
        own.hidden = named && !open;
        return el("section", { class: "hub-group", attrs: { "data-group": "", "aria-label": nameOf("") } }, named && headOf(id), own);
      }
      return el("section", { class: "hub-group" + (stateOf(eva).away ? " is-away" : ""), attrs: { "data-group": id, "aria-label": nameOf(id) } },
        headOf(id, eva), open && el("div", { class: "hub-rows" }, content(eva, draw)));
    })].filter(Boolean);
    node.replaceChildren(...parts);
    if (top) own.scrollTop = top;
    if (!before) return;
    const again = before.isConnected ? before : key && [...node.querySelectorAll("[data-key]")].find(one => one.dataset.key === key);
    again?.focus({ preventScroll: true });
  };
  return { node, draw };
}

/** "Copy to…" in the menu of an agent of this Eva, while there is another computer to copy it to. */
export const copyItem = agent => known().length ? { label: "Copy to another computer…", mark: "computer", run: () => copyTo(agent) } : null;
