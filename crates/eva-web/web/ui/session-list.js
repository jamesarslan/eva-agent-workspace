// Earlier sessions of all agent programs with a search, for this computer and for another one.
import { announce, el, formatDateTime, friendlyWorkerName } from "./dom.js";
import { icon, notice, skeleton } from "./components.js";

const programs = ["OMP", "Claude Code", "Codex", "Pi", "opencode", "Hermes"];
const lists = new WeakMap();

// Keyboard navigation never opens a session. Enter or Space does.
export function stepThrough(event, list) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const rows = [...list.querySelectorAll("li:not([hidden]) .session-row")];
  const at = rows.indexOf(event.target);
  if (at < 0) return;
  const target = { ArrowUp: at - 1, ArrowDown: at + 1, Home: 0, End: rows.length - 1 }[event.key];
  if (!Number.isInteger(target)) return;
  event.preventDefault();
  rows[Math.max(0, Math.min(target, rows.length - 1))].focus();
}

/** Says which row of such a list is open, and what has changed about a session. */
export function tellList(node, { selected, changed } = {}) {
  lists.get(node)?.({ selected, changed });
}

/**
 * `load({ words, harness, before })` gives one page, newest first: { sessions, next }. What is not
 * chosen is left out, because an empty text is refused. A row has at least id, harness, title,
 * project, updated, running and can_continue. `open(row)` shows one. `also` are programs that only
 * this list has.
 * Returns one node that draws itself again and keeps its place.
 */
export function sessionList({ load, open, also = [] }) {
  let asked = 0, wait = 0, next = null, selected = "";
  const rows = new Map();
  const list = el("ul", { class: "sessions-list" });
  const state = el("div", { class: "session-list-state" });
  const words = el("input", { type: "search", placeholder: "Search titles, folders and first messages", autocomplete: "off",
    attrs: { "aria-label": "Search titles, folders and first messages" },
    on: { input: () => { clearTimeout(wait); wait = setTimeout(start, 300); } } });
  const harness = el("select", { attrs: { "aria-label": "Program" }, on: { change: () => start() } },
    el("option", { value: "", text: "All programs" }), [...also, ...programs].map(name => el("option", { value: name, text: name })));
  const search = el("form", { class: "session-list-search", on: { submit: event => { event.preventDefault(); start(); } } },
    el("label", {}, icon("search"), words), harness);
  const node = el("section", { class: "all-sessions", attrs: { "aria-label": "Earlier sessions" } }, search, list, state);

  // The name of the project is always there. The way to it is cut when there is no room.
  function where({ folder = "", project = "" }) {
    if (!folder && !project) return null;
    const way = project && folder.endsWith(project) ? folder.slice(0, folder.length - project.length) : "";
    return el("span", { class: "session-row-path session-place", title: folder }, way && el("span", { text: way }), el("span", { text: project || folder }));
  }

  function draw(session) {
    const active = session.id === selected;
    return el("button", { type: "button", class: "session-row" + (active ? " is-selected" : ""),
      attrs: { "data-session-id": session.id, "aria-pressed": String(active) }, on: { click: () => open(session) } },
      el("span", { class: "session-row-title", text: session.title || session.id }),
      el("span", { class: "session-row-meta" },
        [friendlyWorkerName(session.harness), formatDateTime(session.updated) || session.updated].filter(Boolean).join(" · "),
        session.running ? el("span", { class: "session-running", text: "Running" })
          : session.ended ? el("span", { text: "Ended" }) : el("span", { class: "sr-only", text: "Active in history only" })),
      where(session), icon("forward"));
  }

  function show(id) {
    const row = rows.get(id);
    if (!row) return;
    const old = row.item.firstChild, focused = old === document.activeElement;
    row.item.replaceChildren(draw(row.session));
    if (focused) row.item.firstChild.focus({ preventScroll: true });
  }

  lists.set(node, ({ selected: id, changed }) => {
    if (id !== undefined && id !== selected) {
      const before = selected;
      selected = id;
      show(before);
      show(id);
    }
    const row = changed && rows.get(changed.id);
    if (!row || Object.keys(changed).every(key => row.session[key] === changed[key])) return;
    row.session = { ...row.session, ...changed };
    show(changed.id);
  });

  const start = () => { clearTimeout(wait); void page(); };

  // Only the answer to the newest question counts.
  async function page(before) {
    const mine = ++asked;
    const find = { words: words.value.trim(), harness: harness.value, before };
    for (const key of Object.keys(find)) if (!find[key]) delete find[key];
    list.setAttribute("aria-busy", "true");
    if (!rows.size) state.replaceChildren(skeleton(4, "earlier sessions"));
    else if (before) state.replaceChildren(more(true));
    try {
      const found = await load(find);
      if (mine !== asked) return;
      const fresh = (found?.sessions || []).filter(session => session?.id && !(before && rows.has(session.id)));
      if (!before) {
        rows.clear();
        list.replaceChildren();
      }
      for (const session of fresh) {
        const item = el("li", {}, draw(session));
        rows.set(session.id, { session, item });
        list.append(item);
      }
      next = found?.next || null;
      const none = !find.words && !find.harness ? "No earlier sessions." : "No session fits.";
      const looked = find.words && " Eva looked at the newest 400 of each program.";
      state.replaceChildren(...(next ? [more()] : rows.size ? [] : [el("p", { class: "muted", text: none + (looked || "") })]));
      if (before) list.querySelector(`[data-session-id="${CSS.escape(fresh[0]?.id || "")}"]`)?.focus();
      if (find.words && !before) announce(rows.size ? rows.size + (next ? " or more" : "") + " found" : none);
    } catch (error) {
      if (mine !== asked) return;
      if (error?.unauthorized) state.replaceChildren();
      else {
        state.replaceChildren(notice("danger", error?.message || "The sessions could not be loaded.", { actions: [
          el("button", { class: "btn sm", type: "button", text: "Try again", on: { click: () => void page(before) } })] }));
      }
    } finally {
      if (mine === asked) list.removeAttribute("aria-busy");
    }
  }

  const more = busy => el("button", { class: "btn sm quiet", type: "button", disabled: Boolean(busy),
    text: busy ? "Loading…" : "Show earlier ones", on: { click: () => void page(next) } });

  list.addEventListener("keydown", event => stepThrough(event, list));
  start();
  return node;
}
