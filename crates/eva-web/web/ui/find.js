// One Search for everything: words in all chats and in Work, the chats of other computers by their
// title, every page, and what can be switched. What this page knows is there at once. What eva-d
// finds in the messages comes a moment later, and never takes the chosen line away.
import { request } from "./api.js";
import { withoutLinks } from "./chat-references.js";
import { $, announce, el, formatDateTime } from "./dom.js";
import { rowsThere } from "./hub.js";
import { hrefOf } from "./one-list.js";
import { known, mine } from "./other-evas.js";

const PAUSE = 200;
const SHORTEST = 2;
const FEW = 6; // Chats that are offered before anything is typed.
const MOST = 40;

let host = null;
let words = "", items = [], chosen = 0, moreChats = false;
let found = { words: "", rows: [], more: false, failed: false, reading: false };
let timer = 0, reading = null;

const terms = () => words.toLowerCase().split(/\s+/).filter(Boolean);
const has = text => terms().every(term => text.toLowerCase().includes(term));
const safeId = text => String(text ?? "").replace(/[^A-Za-z0-9_-]/g, "_");
// Work sessions are keyed without their agent, because the list and /api/search may spell it differently.
const chatKey = row => row.kind === "session" ? ["chat", "session", row.id].join("-") : ["chat", row.kind, row.agent, row.id].join("-");

/** Show which words were found. The text itself is only ever added as text. */
export function marked(line, wanted) {
  const parts = wanted.map(word => word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (!parts.length) return [line];
  return line.split(new RegExp("(" + parts.join("|") + ")", "giu")).map((part, at) => at % 2 ? el("mark", { text: part }) : part);
}

const chatItem = (row, line = "", fromServer = false) => ({ id: chatKey(row), group: "Chats", label: row.title || "Conversation", line, fromServer,
  hint: [row.project, row.archived && "Archived", formatDateTime(row.at || row.said || row.updated)].filter(Boolean).join(" · "), href: hrefOf(row), open: () => host.open(row, row.message_id) });

/** The lines for these words, in the order of the box. */
function look() {
  const rows = mine()?.rows || [];
  let chats;
  if (!words) {
    chats = rows.slice(0, FEW).map(row => chatItem(row));
  } else {
    const localById = new Map(rows.map(row => [chatKey(row), row]));
    const seen = new Set();
    chats = [];
    // What the server found by words comes before rows that fit only by their project's name.
    for (const row of found.words === words ? found.rows : []) {
      const id = chatKey(row);
      if (seen.has(id)) continue;
      seen.add(id);
      const local = localById.get(id);
      const merged = local ? { ...local, ...row, project: row.project || local.project || "" } : row;
      const said = row.id === words ? row.id : row.line && row.line !== row.title ? withoutLinks(row.line) : "";
      chats.push(chatItem(merged, said ? (row.by === "you" ? "You: " : "") + said : "", true));
    }
    const byProject = [];
    for (const row of rows) {
      const id = chatKey(row);
      if (seen.has(id)) continue;
      if (row.id === words) { seen.add(id); chats.unshift(chatItem(row, row.id)); }
      else if (has(row.title || "")) { seen.add(id); chats.push(chatItem(row)); }
      else if (has([row.title, row.project].join(" "))) { seen.add(id); byProject.push(chatItem(row)); }
    }
    chats.push(...byProject);
  }
  moreChats = chats.length > MOST;
  const shownChats = chats.slice(0, MOST);
  const there = rowsThere().filter(row => has([row.label, row.group, row.hint].join(" "))).map(row => ({ ...row, group: "On " + row.group }));
  const pages = host.pages().filter(item => has([item.label, item.group, item.hint, item.keywords].join(" "))).map(item => ({ ...item, kind: item.group, group: "Pages and settings" }));
  // Somebody who types the name of a page wants that page.
  const named = words && pages.findIndex(item => item.label.toLowerCase().startsWith(words.toLowerCase()));
  if (named > 0) pages.unshift(...pages.splice(named, 1));
  const first = words && named >= 0 && !shownChats.some(item => item.label.toLowerCase().startsWith(words.toLowerCase())) && !found.rows.length;
  const all = first ? [...pages, ...shownChats, ...there] : [...shownChats, ...(words ? there : []), ...pages];
  // Only when the messages were read: Enter must not start a chat in front of what is about to come.
  if (words && !found.reading) all.push({ id: "ask-eva", group: all.length ? "Not here?" : "Nothing with “" + words + "”", label: "Ask Eva in a new chat", hint: "", open: () => host.ask(words) });
  return all;
}

function draw() {
  const list = $("cmd-palette-list");
  const nodes = [];
  let group = "";
  items.forEach((item, at) => {
    if (item.group !== group) nodes.push(el("p", { class: "palette-group", text: group = item.group, attrs: { role: "presentation" } }));
    nodes.push(el("button", { type: "button", class: "palette-item", id: "cmd-opt-" + safeId(item.id), tabIndex: -1,
      attrs: { role: "option", "aria-selected": String(at === chosen) },
      on: { click: () => run(item), mousemove: () => { if (chosen !== at) { chosen = at; choose(); } } } },
    el("span", { class: "palette-item-text" }, el("span", { class: "palette-item-label" }, ...marked(item.label, terms())),
      item.line ? el("span", { class: "palette-item-line" }, ...marked(item.line, terms())) : null),
    item.hint ? el("span", { class: "palette-item-hint", text: item.hint }) : null));
  });
  const say = !words ? "" : found.failed ? "Could not search the messages. Try again." : found.reading ? "Looking in the messages…"
    : found.more || moreChats ? "There are more. One more word finds the right one." : "";
  if (say) nodes.push(el("p", { class: "palette-note", text: say }));
  if (words && known().length) nodes.push(el("p", { class: "palette-note", text: "On other computers Eva looks at titles only." }));
  list.replaceChildren(...nodes);
  choose();
}

function choose(scroll = false) {
  const input = $("cmd-palette-input");
  $("cmd-palette-list").querySelectorAll('[role="option"]').forEach((node, at) => {
    node.setAttribute("aria-selected", String(at === chosen));
    if (at !== chosen) return;
    input.setAttribute("aria-activedescendant", node.id);
    if (scroll) node.scrollIntoView({ block: "nearest" });
  });
  if (!items.length) input.removeAttribute("aria-activedescendant");
}

/** The lines again. The chosen one stays, also when others come before it. `typed`: the words are new. */
function refresh(typed = false) {
  const before = typed ? "" : items[chosen]?.id;
  items = look();
  chosen = Math.max(0, before ? items.findIndex(item => item.id === before) : 0);
  draw();
}

function search(value) {
  words = value.trim();
  clearTimeout(timer);
  reading?.abort();
  found = { words, rows: [], more: false, failed: false, reading: words.length >= SHORTEST };
  refresh(true);
  if (!found.reading) return;
  const asked = words;
  timer = setTimeout(async () => {
    const controller = reading = new AbortController();
    const next = { words: asked, rows: [], more: false, failed: false, reading: false };
    try {
      const answer = await request("/api/search", { method: "POST", body: { q: asked }, signal: controller.signal });
      next.rows = answer?.found || [];
      next.more = Boolean(answer?.more);
    } catch {
      if (controller.signal.aborted) return;
      next.failed = true;
    }
    if (controller.signal.aborted || asked !== words) return;
    found = next;
    refresh();
    const shown = items.filter(item => item.fromServer).length;
    if (shown) announce(shown + (shown === 1 ? " chat has" : " chats have") + " these words.");
  }, PAUSE);
}

function run(item) {
  if (!item) return;
  closeFind({ restoreFocus: false });
  if (item.open) item.open();
  else host.run(item);
}

export function openFind(opener = null, start = "") {
  if (!host.ready()) return;
  $("cmd-palette-input").value = start;
  search(start);
  host.show($("cmd-palette"), opener);
  $("cmd-palette-input").focus();
}

export function closeFind(options) {
  clearTimeout(timer);
  reading?.abort();
  host.hide($("cmd-palette"), options);
}

/** Another person: nothing of the last one stays. */
export function forgetFind() {
  closeFind({ restoreFocus: false });
  $("cmd-palette-input").value = "";
  $("cmd-palette-list").replaceChildren();
  words = "";
  items = [];
  moreChats = false;
  found = { words: "", rows: [], more: false, failed: false, reading: false };
}

/**
 * `on` is what the page can do: ready(), pages() with { id, group, label, hint, href or action, keywords },
 * run(page), open(row, messageId), ask(words), show(dialog, opener), hide(dialog, options).
 */
export function wireFind(on) {
  host = on;
  const button = $("cmd-palette-btn"), input = $("cmd-palette-input"), dialog = $("cmd-palette");
  if (/Mac|iPhone|iPad/.test(navigator.platform)) button.querySelector(".kbd").textContent = "⌘K";
  button.addEventListener("click", () => openFind(button));
  $("cmd-palette-close").addEventListener("click", () => closeFind());
  input.addEventListener("input", () => search(input.value));
  input.addEventListener("keydown", event => {
    const by = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (by && items.length) {
      chosen = (chosen + by + items.length) % items.length;
      choose(true);
    } else if (event.key === "Enter" && !event.isComposing) run(items[chosen]);
    else if (event.key === "Escape") closeFind();
    else return;
    event.preventDefault();
  });
  document.addEventListener("keydown", event => {
    if (!(event.ctrlKey || event.metaKey) || event.altKey || String(event.key || "").toLowerCase() !== "k" || !host.ready()) return;
    event.preventDefault();
    if (dialog.open) closeFind();
    else openFind(document.activeElement);
  });
}
