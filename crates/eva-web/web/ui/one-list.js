// The one list of the side bar: chats and Work of this Eva together, and every other computer below
// (hub.js). What needs somebody stands on top. The rest goes by what the person wrote last, so
// nothing jumps while an agent works. eva-d sends the rows (other-evas.js asks for them).
import { announce, el, formatDateTime } from "./dom.js";
import { icon } from "./components.js";
import { avatar } from "./companions.js";
import { known, mine, onForget, redraw, refreshMine, showEvery, view } from "./other-evas.js";
import { placeComputers } from "./hub.js";
import { moreButton } from "./menu.js";
import { DEFAULT_THREAD_ID, readPinnedChats } from "./chat-pins.js";
import { buildProjectHistory } from "./view-projects.js";
import { flash, readPref, writePref } from "./studio.js";

// So many rows before More. Beside other computers it is fewer, so that these stay in sight.
const FEW = 16, FEW_BESIDE = 7;
// Somebody with fewer chats may have some in another program.
const BEGINS = 6;
const first = new Map(); // When each row had last changed as this page first saw it, or was last open.
let host = null, every = false, allBots = false, drawn = "";
onForget(() => { first.clear(); every = allBots = false; drawn = ""; });

const time = text => Date.parse(text) || 0;
const works = row => row.state === "running" || row.state === "starting";
const keyOf = row => row.kind + " " + row.agent + " " + row.id;
const chatId = row => row.id || DEFAULT_THREAD_ID;

/** Where a row of this computer leads. */
export function hrefOf({ kind, agent, id }) {
  if (kind === "chat") return "#/chat/" + encodeURIComponent(agent) + "/" + encodeURIComponent(id || DEFAULT_THREAD_ID);
  if (kind === "session") return "#/work/s/" + encodeURIComponent(id);
  return kind === "run" ? "#/runs/" + encodeURIComponent(id) : "#/chat?focus=approvals";
}

/** "Today", "Yesterday" or "Earlier", by the clock of this browser. */
export function dayOf(at, now = new Date()) {
  const start = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  if (at >= start) return "Today";
  return at >= start - 24 * 3600 * 1000 ? "Yesterday" : "Earlier";
}

/** What every row of a list has: `more` is the menu button beside it. */
export function rowNode({ href, title, small = "", word = "", live = null, active = false, draft = false, tip = [], key, open, data = {}, more = null }) {
  const link = el("a", { class: "chat-thread-item" + (active ? " is-active" : ""), href,
    attrs: { "data-key": key, "data-live": live, "data-draft": draft ? "" : null, "aria-current": active ? "true" : null, title: [title, ...tip].filter(Boolean).join(" · ") },
    // The address is for a new tab. Here the row opens at once.
    on: open ? { click: event => {
      if (event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
      event.preventDefault();
      open();
    } } : {} },
  live === "needs" ? el("span", { class: "list-asks", text: "?", attrs: { "aria-hidden": "true" } })
    : live === "answering" ? el("span", { class: "list-ring", attrs: { "aria-hidden": "true" } }) : null,
  el("span", { class: "chat-thread-title" }, el("span", { class: "list-name", text: title }), small && el("small", { text: small })),
  word ? el("span", { class: "list-word", text: word }) : null);
  return el("div", { class: "chat-thread-row", attrs: data }, link, more);
}

const agentName = id => id && id !== "eva" ? host.agent(id)?.name || id : "";

function rowOf(row, drafts, pins, place = "") {
  const chat = row.kind === "chat", key = keyOf(row), active = host.isOpen(row);
  if (active || !first.has(key)) first.set(key, row.updated);
  const fresh = !active && !works(row) && row.updated && time(row.updated) > time(first.get(key));
  const draft = chat && drafts.threads.has(chatId(row));
  const title = row.title || "Conversation";
  const word = works(row) ? "working" : fresh ? "new answer" : draft ? "draft" : "";
  const id = encodeURIComponent(row.id);
  const data = chat && row.id ? { "data-chat-id": row.id, "data-chat-agent": row.agent, "data-chat-title": title }
    : row.kind === "session" ? { "data-list-session": row.id, "data-title": title, "data-live-session": (typeof row.live === "boolean" ? row.live : row.state !== "ended") ? "" : null } : {};
  const more = chat && !row.id ? null : moreButton("Options for " + title, "chat-menu-btn");
  if (more) {
    more.id = (place ? "proj-menu-" : "list-menu-") + id;
    more.dataset.key = "menu " + place + key;
  }
  return rowNode({ href: hrefOf(row), title, small: chat ? agentName(row.agent) : "", word, active, draft, key: place + key, more, data,
    live: works(row) ? "answering" : fresh ? "new" : null,
    tip: [pins.has(row.id) && "Pinned", chat ? agentName(row.agent) : "Work with " + row.agent, row.project, word, formatDateTime(row.said || row.updated)],
    open: () => host.open(row) });
}

const label = (text, working = 0) => el("p", { class: "list-day" }, text, working > 0 && " ", working > 0 && el("span", { class: "list-working", text: working + " working" }));

/** What waits for somebody here: one row for each place. */
function asksHere(asks) {
  return asks.map(ask => {
    const row = mine()?.rows.find(one => one.kind === ask.kind && one.agent === ask.agent && one.id === ask.id);
    const more = row && moreButton("Options for " + (ask.title || "Conversation"), "chat-menu-btn");
    if (more) {
      more.id = "ask-menu-" + encodeURIComponent(ask.id);
      more.dataset.key = "menu ask " + keyOf(ask);
    }
    return rowNode({ href: hrefOf(ask), title: ask.title || "Conversation", small: ask.text, live: "needs", active: host.isOpen(ask),
      key: "ask " + keyOf(ask), tip: ["Needs you", ask.text], open: () => host.open(ask),
      data: ask.kind === "chat" && ask.id ? { "data-chat-id": ask.id, "data-chat-agent": ask.agent, "data-chat-title": ask.title || "Conversation" }
        : ask.kind === "session" ? { "data-list-session": ask.id, "data-title": ask.title, "data-live-session": "" } : {},
      more });
  });
}

function fold(name, text, draw, content) {
  const open = readPref(name, false) === true;
  return [el("button", { type: "button", class: "hub-line", attrs: { "data-key": "fold " + name, "aria-expanded": String(open) },
    on: { click: () => { writePref(name, !open); draw(); } } }, icon("chevron"), el("span", { text })),
  open ? content() : null];
}

// A sidebar pin is a choice on this device. Until the person makes one, follow the agent's
// own pin. Never update a whole agent profile just to rearrange the list on a phone.
function bots(rows, drafts, draw) {
  const pins = readPref("botPins", {});
  const list = host.bots().map(bot => {
    const saved = pins[bot.dot.id];
    return { ...bot, pinned: typeof saved === "boolean" ? saved : !!bot.prefs?.options?.pinned };
  }).sort((a, b) => Number(b.pinned) - Number(a.pinned) || Number(!!b.prefs?.custom) - Number(!!a.prefs?.custom));
  const create = "#/agents?new=1";
  const box = el("section", { class: "rail-bots", attrs: { "aria-label": "Bots" } },
    el("div", { class: "rail-bots-head" },
      el("a", { href: "#/agents", text: "Bots", title: "Manage bots and agents", attrs: { "data-key": "manage bots" } }),
      el("a", { class: "rail-bot-action", href: create, title: "Create a bot", attrs: {
        "aria-label": "Create a bot", "data-key": "create bot" }, on: { click: event => {
          if (location.hash !== create || event.button || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
          event.preventDefault();
          document.getElementById("create-agent")?.click();
        } } }, icon("plus"))));
  const compact = list.filter((bot, index) => index < 3 || bot.pinned || bot.active);
  for (const { dot, prefs, active, pinned } of allBots ? list : compact) {
    const { id, name } = dot;
    const draft = drafts.fresh.find(d => d.agent === id);
    const last = rows.find(row => row.kind === "chat" && row.agent === id && !row.archived);
    const label = active ? "Return to " + name : draft ? "Resume draft with " + name :
      last ? "Resume chat with " + name : "New chat with " + name;
    const open = el("button", { class: "rail-bot-open", type: "button", title: label,
      attrs: { "aria-label": label, "aria-current": active ? "location" : null, "data-key": "bot " + id },
      on: { click: () => host.openBot(id, { last, draft }) } }, avatar(dot, prefs), el("span", { class: "rail-bot-name", text: name }));
    const action = (text, mark, click, attrs = {}) => el("button", { class: "rail-bot-action", type: "button", title: text,
      attrs: { "aria-label": text, "data-key": "bot " + mark + " " + id, ...attrs }, on: { click } }, icon(mark));
    const pin = action((pinned ? "Unpin " : "Pin ") + name + " on this device", "pin", () => {
      writePref("botPins", { ...readPref("botPins", {}), [id]: !pinned });
      if (readPref("botPins", {})[id] !== !pinned) return flash("This browser could not save the pin.");
      if (pinned && list.length > 3) allBots = true;
      draw();
      if (document.activeElement?.dataset.key === "bot pin " + id) document.activeElement.scrollIntoView({ block: "nearest" });
      announce(name + (pinned ? " unpinned" : " pinned") + " on this device.");
    }, { "aria-pressed": String(pinned) });
    box.append(el("div", { class: "rail-bot" + (active ? " is-active" : ""), attrs: { "data-bot": id } },
      open, (active || draft || last) && action("New chat with " + name, "plus", () => host.openBot(id, { fresh: true })), pin));
  }
  if (list.length > compact.length) box.append(el("button", { class: "agent-chats-more", type: "button",
    text: allBots ? "Show fewer bots" : "Show all bots", attrs: { "aria-expanded": String(allBots), "data-key": "more bots" },
    on: { click: () => { allBots = !allBots; draw(); } } }));
  return box;
}

function content(draw) {
  const seen = mine(), drafts = host.drafts(), pins = readPinnedChats();
  const nodes = [bots(seen?.rows || [], drafts, draw)];
  if (!seen) return [...nodes, el("p", { class: "agent-chats-note", text: "Reading your chats…" })];
  const asked = new Set(seen.asks.map(keyOf));
  const rows = seen.rows.filter(row => !asked.has(keyOf(row)));
  const pinned = rows.filter(row => pins.has(row.id)), rest = rows.filter(row => !pins.has(row.id));
  const few = known().length ? FEW_BESIDE : FEW;
  const kept = row => host.isOpen(row) || works(row) || drafts.threads.has(chatId(row));
  const shown = every ? rest : rest.filter((row, at) => at < few || kept(row));
  if (pinned.length) nodes.push(label("Pinned"), ...pinned.map(row => rowOf(row, drafts, pins)));
  // Only where the words would go, never what they are.
  for (const { agent, project } of drafts.fresh) {
    const name = project ? host.projects().find(p => p.id === project)?.name || "a project that is gone" : "";
    nodes.push(rowNode({ href: "#/", title: "New chat" + (name ? " in " + name : ""), small: agentName(agent), word: "draft", draft: true,
      key: "draft " + agent + " " + project, data: { "data-resume-draft": project }, open: () => host.newChat(agent, project) }));
  }
  // The first heading says how much is at work, because the rows of it can stand far apart.
  let day = "", working = worksHere().length;
  for (const row of shown) {
    const now = dayOf(time(row.said));
    if (now !== day) {
      nodes.push(label(day = now, working));
      working = 0;
    }
    nodes.push(rowOf(row, drafts, pins));
  }
  if (!rows.length && !seen.asks.length && !drafts.fresh.length) nodes.push(el("p", { class: "agent-chats-note", text: "Your chats appear here." }));
  if (every || shown.length < rest.length) nodes.push(el("button", { type: "button", class: "agent-chats-more", text: every ? "Less" : "More",
    attrs: { "data-key": "more here", "aria-expanded": String(every) }, on: { click: event => {
      const list = event.currentTarget.parentElement;
      every = !every;
      showEvery(every && seen.more > 0);
      draw();
      if (list.scrollHeight > list.clientHeight) list.querySelector('[data-key="more here"]:focus-visible')?.scrollIntoView({ block: "nearest" });
    } } }));
  const projects = host.projects();
  if (projects.length) nodes.push(...fold("listProjects", "Projects", draw, () => el("div", { class: "hub-inner" },
    buildProjectHistory({ idPrefix: "side", threads: seen.rows.filter(row => row.project_id), projects, renderItem: row => rowOf(row, drafts, pins, "proj "),
      onNewChatIn: id => host.newChat("", id), onProjectActions: (project, opener) => host.projectMenu(project, opener), onFocusProject: host.focusProject }),
    el("button", { type: "button", class: "agent-chats-more", id: "side-add-project", text: "Add project", attrs: { "data-key": "add project", "aria-haspopup": "dialog" },
      on: { click: () => host.addProject("side-add-project") } }))));
  if (seen.archived || host.archive.open()) nodes.push(host.archive.box());
  if (rows.length < BEGINS) nodes.push(el("button", { type: "button", class: "agent-chats-more chat-bring-btn", text: "Bring a chat along",
    attrs: { "data-key": "bring" }, on: { click: host.bringChat } }));
  return nodes;
}

/** Everything that the list shows: without a change it stays as it is, with an open menu and the focus. */
const picture = () => JSON.stringify([mine()?.mark, every, host.shown(), [...readPinnedChats()], [...host.drafts().threads], host.drafts().fresh,
  host.projects(), readPref("listProjects", false), host.archive.mark(), known().length > 0, new Date().toDateString(), host.dots(),
  allBots, readPref("botPins", {})]);

/** Draw it again when something on this page changed: another chat is open, a draft began. */
export function drawList() { if (host && picture() !== drawn) redraw(); }

/** After a change that this page made. */
export { refreshMine };

/** How many things work here now. */
export const worksHere = () => (mine()?.rows || []).filter(works);

/**
 * `on` is what the page can do: agent(id), dots(), projects(), drafts() as { threads, fresh }, isOpen(row),
 * shown() that names what is open, open(row), newChat(agent, project), addProject(opener),
 * projectMenu(project, opener), focusProject(id), bringChat(), archive { open(), box(), mark() }.
 */
export function placeList(place, on) {
  host = on;
  const here = el("div", { class: "chat-threads-list", attrs: { role: "group", "aria-label": "Chats and Work" } });
  const keepFocus = (root, run) => {
    const before = root.contains(document.activeElement) ? document.activeElement : null, key = before?.dataset.key, id = before?.id;
    run();
    if (!before) return;
    const again = before.isConnected ? before : key ? [...root.querySelectorAll("[data-key]")].find(node => node.dataset.key === key) : id && document.getElementById(id);
    again?.focus({ preventScroll: true });
  };
  const draw = () => {
    const now = picture();
    if (now === drawn && here.childNodes.length) return;
    drawn = now;
    keepFocus(here, () => here.replaceChildren(...content(draw).flat().filter(Boolean)));
  };
  const hub = placeComputers(here, () => asksHere(mine()?.asks || []));
  // Restore focus after both draws, because hub.draw() re-wraps `here`.
  place.replaceChildren(view(hub.node, () => keepFocus(hub.node, () => {
    draw();
    hub.draw();
  })));
}
