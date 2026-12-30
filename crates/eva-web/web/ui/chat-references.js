// Mentions in the message box. "@" offers chats, Work sessions, agents, files, projects and computers. In the
// box a mention reads @Garden plan. A sent message keeps it as a plain link, [Garden plan](#/chat/…),
// which Eva reads for the model. The names used in this tab are remembered, so a draft stays text.
import { el } from "./dom.js";
import { fetchReferences } from "./api.js";
import { icon } from "./components.js";
import { send } from "./studio.js";
import { known } from "./other-evas.js";
import { computerChips } from "./computer-names.js";

const KEPT = "eva.chat.mentions"; // In this tab only.
const MARKS = { chat: "chat", session: "work", agent: "agents", project: "folder", file: "notice-page", computer: "computer" };
const WORDS = { chat: "Chat", session: "Work session", agent: "Agent", project: "Project", file: "File", computer: "Computer" };
const PAUSE = 160;
const FEW = 4;

export const chatHref = (agent, id) => "#/chat/" + encodeURIComponent(agent) + "/" + encodeURIComponent(id);
const hrefOf = ({ kind, id, agent }) => ({
  chat: () => chatHref(agent, id), session: () => "#/work/s/" + id, project: () => "#/work/p/" + id, agent: () => "#/agents?id=" + id,
  computer: () => "#/machines?id=" + id,
}[kind]?.() || "");

/**
 * The thing that an address of Eva stands for: { kind, id, agent }, or null. IDs have only letters,
 * digits and "-_.", here and in chat_references.rs.
 */
export function refOf(address) {
  const [, path] = String(address).match(/#\/([\w./?=-]+)(?:&maybe=1)?$/) || [];
  const [, kind, first, id] = path?.match(/^(chat|work)\/([\w.-]+)\/([\w.-]+)$/) || [];
  if (kind === "chat") return { kind, agent: first, id };
  if (kind === "work" && first === "s") return { kind: "session", id };
  if (kind === "work" && first === "p") return { kind: "project", id };
  const [, page, one] = path?.match(/^(agents|machines)\?id=([\w.-]+)$/) || [];
  return page ? { kind: page === "agents" ? "agent" : "computer", id: one } : null;
}

let named = null;
function names() {
  if (named) return named;
  try { named = new Map(JSON.parse(sessionStorage.getItem(KEPT)) || []); } catch { named = new Map(); }
  return named;
}
/** Another person may sign in next. */
export function forgetMentions() {
  named = null;
  try { sessionStorage.removeItem(KEPT); } catch { /* storage is off */ }
}
/** Remember a thing and answer the name it has in the message box. Two chats can have one title. */
function nameOf(ref) {
  const clean = String(ref.title || ref.id).replace(/[[\]()<>`*_@\s]+/g, " ").trim().slice(0, 60).trim() || WORDS[ref.kind];
  const same = known => known.kind === ref.kind && known.id === ref.id && known.agent === ref.agent;
  let name = clean;
  for (let n = 2; names().has(name) && !same(names().get(name)); n++) name = clean + " " + n;
  names().delete(name);
  names().set(name, { kind: ref.kind, id: ref.id, ...(ref.agent ? { agent: ref.agent } : {}) });
  try { sessionStorage.setItem(KEPT, JSON.stringify([...names()].slice(-60))); } catch { /* this tab only */ }
  return name;
}

const LINK = /\[([^\]\n]+)\]\((#\/[\w./?=-]+(?:&maybe=1)?)\)/g;
// A plain word that may be the name of a computer. The model hears of it, and the person sees the word.
const isMaybe = href => href.endsWith("&maybe=1");
function mentionPattern() {
  const all = [...names().keys()].sort((a, b) => b.length - a.length).map(n => n.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  return all.length ? new RegExp("(^|[\\s(])@(" + all.join("|") + ")(?![\\p{L}\\p{N}])", "gu") : null;
}
/** What is mentioned in a draft, each thing once: { name, kind, id, agent }. */
export function mentioned(text) {
  const pattern = mentionPattern(), found = new Map();
  if (pattern) for (const [, , name] of String(text).matchAll(pattern)) found.set(name, { name, ...names().get(name) });
  return [...found.values()];
}
/** The text that is sent. A file keeps its @path, which coding agents read by themselves. */
export function withLinks(text) {
  const pattern = mentionPattern();
  return pattern ? text.replace(pattern, (all, before, name) => {
    const href = hrefOf(names().get(name));
    return href ? before + "[" + name + "](" + href + ")" : all;
  }) : text;
}
/** A saved message, back in the message box. */
export const withNames = text => String(text || "").replace(LINK, (all, title, href) => {
  const ref = refOf(href);
  return isMaybe(href) ? title : ref ? "@" + nameOf({ ...ref, title }) : all;
});
/** A saved message as a line of plain words, for example for a title. */
export const withoutLinks = text => String(text || "").replace(LINK, (all, title, href) => refOf(href) ? title : all);

const chipLink = (title, href, kind) => el("a", { class: "ref-chip", href, title: WORDS[kind] + ": " + title }, icon(MARKS[kind]), el("span", { text: title }));
/** The text of a message of the person, with every mention as a link. */
export function mentionNodes(text) {
  const nodes = [];
  let at = 0;
  for (const match of text.matchAll(LINK)) {
    const ref = refOf(match[2]);
    if (!ref) continue;
    nodes.push(text.slice(at, match.index), isMaybe(match[2]) ? match[1] : chipLink(match[1], match[2], ref.kind));
    at = match.index + match[0].length;
  }
  nodes.push(text.slice(at));
  return nodes.filter(Boolean);
}

let insert = null;
/** The page tells how a text gets into the draft: insert(text, { fresh }). */
export const onRefer = run => { insert = run; };
export const draftMention = ref => "@" + nameOf(ref) + " ";
export const referTo = (ref, { fresh = false } = {}) => insert?.(draftMention(ref), { fresh });

// ---------------------------------------------------------------------------
// The message box: the row of chips, the list on "@", and pasted addresses
// ---------------------------------------------------------------------------

function replaceRange(input, from, to, text) {
  input.setRangeText(text, from, to, "end");
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

/** What the draft mentions, each with a button that takes it out again. */
export function mentionRow(input, agent) {
  const row = el("div", { class: "ref-row", attrs: { role: "group", "aria-label": "Mentioned in this message" } });
  const computers = computerChips(input, agent, (from, to, ref) => {
    replaceRange(input, from, to, ref ? "@" + nameOf(ref) : "");
    input.focus({ preventScroll: true });
  }, () => show());
  let shown = null;
  const show = () => { row.hidden = !shown && computers.hidden; };
  const draw = () => {
    // A computer has its chip from its name, however the name came into the text.
    const found = mentioned(input.value).filter(ref => ref.kind !== "computer"), key = found.map(f => f.name).join("\n");
    if (key === shown) return;
    shown = key;
    row.replaceChildren(...found.map(ref => el("span", { class: "ref-chip" },
      icon(MARKS[ref.kind]), el("span", { text: ref.name, title: WORDS[ref.kind] + ": " + ref.name }),
      el("button", { type: "button", class: "ref-remove", text: "×", attrs: { "aria-label": "Remove " + ref.name },
        on: { click: () => {
          const at = input.value.indexOf("@" + ref.name);
          const end = at + ref.name.length + 1;
          if (at >= 0) replaceRange(input, at, end + (input.value[end] === " " ? 1 : 0), "");
          input.focus({ preventScroll: true });
        } } }))), computers);
    show();
  };
  input.addEventListener("input", draw);
  draw();
  return row;
}

const matches = (title, words) => {
  const lower = title.toLowerCase();
  return words.every(word => lower.includes(word));
};
// Files are found folder by folder: "map" looks in the project, "src/map" in its folder src.
async function files(project, typed, signal) {
  const path = typed.split("/"), filter = path.pop();
  const { entries } = await send("/api/agents/project-files", { project, path, filter }, signal);
  return entries.slice(0, 8).map(entry => ({ kind: "file", id: [...path, entry.name].join("/"),
    title: [...path, entry.name].join("/") + (entry.folder ? "/" : ""), folder: entry.folder }));
}

/**
 * The list on "@". `here` is { agents, projects, project, agent, thread }: what the page knows.
 * Like the list on "/", it stays above the message box and keeps the focus in the text.
 */
export function mentionMenu(input, here) {
  const list = el("ul", { class: "chat-commands ref-menu", id: "chat-mentions", hidden: true, attrs: { role: "listbox", "aria-label": "Mention" } });
  let shown = [], active = 0, start = -1, timer = 0, reading = null, asked = null;

  const close = () => {
    clearTimeout(timer);
    reading?.abort();
    shown = []; start = -1; asked = null;
    if (list.hidden) return;
    list.hidden = true;
    input.setAttribute("aria-controls", "chat-commands");
    input.setAttribute("aria-expanded", "false");
    input.removeAttribute("aria-activedescendant");
  };
  const pick = ref => {
    const from = start, to = input.selectionStart;
    close();
    // A folder stays open, so the next letters look inside it.
    replaceRange(input, from, to, ref.folder ? "@" + ref.title : "@" + (ref.kind === "file" ? fileName(ref) : nameOf(ref)) + " ");
    input.focus({ preventScroll: true });
  };
  const draw = () => {
    const groups = [];
    shown.forEach((ref, i) => {
      if (ref.kind !== shown[i - 1]?.kind) groups.push(el("li", { class: "ref-group", text: ref.kind === "file" ? "Files" : WORDS[ref.kind] + "s", attrs: { role: "presentation" } }));
      groups.push(el("li", { id: "chat-mention-" + i, class: "chat-command" + (i === active ? " is-active" : ""),
        attrs: { role: "option", "aria-selected": String(i === active) },
        on: { mousedown: ev => ev.preventDefault(), click: () => pick(ref) } },
        icon(ref.folder ? "folder" : MARKS[ref.kind]), el("strong", { text: ref.title }), ref.detail ? el("span", { text: ref.detail }) : null));
    });
    list.replaceChildren(...groups);
    list.hidden = !shown.length;
    input.setAttribute("aria-expanded", String(Boolean(shown.length)));
    input.setAttribute("aria-controls", "chat-mentions");
    if (shown.length) input.setAttribute("aria-activedescendant", "chat-mention-" + active);
    list.querySelector(".is-active")?.scrollIntoView({ block: "nearest" });
  };
  async function look(typed) {
    const words = typed.toLowerCase().split(/\s+/).filter(Boolean), controller = reading = new AbortController();
    const agentName = id => here.agents.find(a => a.id === id)?.name || "";
    const agents = here.agents.filter(a => matches(a.name, words)).slice(0, FEW).map(a => ({ kind: "agent", id: a.id, title: a.name, detail: a.role }));
    const computers = known().filter(eva => [eva.name, ...eva.nicknames || []].some(name => matches(name, words))).slice(0, FEW)
      .map(eva => ({ kind: "computer", id: eva.mention, title: eva.name, detail: eva.nicknames?.join(", ") }));
    const projects = here.projects.filter(p => matches(p.name, words)).slice(0, FEW).map(p => ({ kind: "project", id: p.id, title: p.name, detail: p.folder?.split("/").slice(-2).join("/") }));
    const [found, inFolder] = await Promise.all([
      fetchReferences(typed, controller.signal).catch(() => null),
      here.project && !/\s/.test(typed) ? files(here.project, typed, controller.signal).catch(() => []) : [],
    ]);
    if (controller.signal.aborted || start < 0) return;
    const most = typed ? 6 : FEW;
    shown = [
      ...(found?.chats || []).filter(c => c.id !== here.thread).slice(0, most)
        .map(c => ({ kind: "chat", id: c.id, agent: c.agent, title: c.title, detail: agentName(c.agent) })),
      ...(found?.sessions || []).slice(0, FEW).map(s => ({ kind: "session", id: s.id, title: s.title || "Untitled session" })),
      ...inFolder.slice(0, most), ...projects, ...agents, ...computers];
    active = 0;
    draw();
  }
  const match = () => {
    const to = input.selectionStart;
    const [, , typed] = to === input.selectionEnd ? input.value.slice(0, to).match(/(^|[\s(])@([^@\n]{0,48})$/) || [] : [];
    // Nothing fits a sentence that goes on, and a finished mention needs no list.
    const over = typed === undefined || /^\s/.test(typed) || typed.split(/\s+/).length > 5 || mentioned("@" + typed).length;
    if (over) return close();
    const from = to - typed.length - 1;
    if (from === start && typed === asked) return;
    // Two words without a match: this is ordinary text, not a search.
    if (from === start && asked !== null && !shown.length && /\s/.test(typed) && typed.startsWith(asked)) return;
    start = from; asked = typed;
    clearTimeout(timer);
    reading?.abort();
    timer = setTimeout(() => look(typed), PAUSE);
  };
  input.addEventListener("input", match);
  input.addEventListener("click", match);
  input.addEventListener("blur", close);
  input.addEventListener("keydown", ev => {
    if (list.hidden || ev.isComposing || ev.keyCode === 229 || ev.shiftKey || ev.altKey || ev.ctrlKey || ev.metaKey) return;
    if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      active = (active + (ev.key === "ArrowDown" ? 1 : shown.length - 1)) % shown.length;
      draw();
    } else if (ev.key === "Enter" || ev.key === "Tab") pick(shown[active]);
    else if (ev.key === "Escape") close();
    else return;
    ev.preventDefault();
    ev.stopImmediatePropagation();
  }, true);

  // A pasted link or ID of a chat or a Work session becomes a mention when Eva knows it.
  input.addEventListener("paste", async ev => {
    const text = ev.clipboardData?.getData("text/plain").trim() || "";
    const ref = refOf(text), id = ref?.id || (/^[\da-f]{8}(-[\da-f]{4}){3}-[\da-f]{12}$/i.test(text) ? text : "");
    if (!id || (ref && !text.startsWith("#/") && !text.startsWith(location.origin + "/"))) return;
    ev.preventDefault();
    replaceRange(input, input.selectionStart, input.selectionEnd, text);
    const known = [...here.agents.map(a => ({ kind: "agent", id: a.id, title: a.name })), ...here.projects.map(p => ({ kind: "project", id: p.id, title: p.name }))]
      .find(k => k.id === id && k.kind === ref?.kind);
    const found = known ? null : await fetchReferences(id).catch(() => null);
    const chat = found?.chats?.find(c => c.id === id), session = found?.sessions?.find(s => s.id === id);
    const thing = known || (chat && { kind: "chat", ...chat }) || (session && { kind: "session", id, title: session.title || "Untitled session" });
    const box = document.getElementById(input.id), at = box ? box.value.indexOf(text) : -1;
    if (thing && at >= 0) replaceRange(box, at, at + text.length, "@" + nameOf(thing) + " ");
  });
  return list;
}
// A path keeps its own signs, which a title would lose.
function fileName(ref) {
  names().set(ref.title, { kind: "file", id: ref.id });
  return ref.title;
}
