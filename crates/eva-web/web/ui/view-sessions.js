// Local coding history. Opening a record only reads its saved turns.
import { el, formatClockTime, formatDateTime, friendlyWorkerName } from "./dom.js";
import { commandBox, empty, icon, notice, skeleton } from "./components.js";

const views = new WeakMap();
const worker = row => friendlyWorkerName(row.tool || row.harness) || "Worker";
const when = row => row.updated || row.when || row.date || "";
const summary = (...parts) => parts.filter(Boolean).join(" · ");

function speakerLabel(raw) {
  const name = String(raw || "").trim();
  const role = name.toLowerCase();
  if (["user", "human"].includes(role)) return "You";
  if (["assistant", "worker", "model"].includes(role)) return "Worker";
  return name ? name[0].toUpperCase() + name.slice(1) : "Turn";
}

function turnsCount(count) {
  return Number.isSafeInteger(count) && count >= 0 ? count + (count === 1 ? " turn" : " turns") : "";
}

function detailPanel(item, folder, props, back) {
  const { detailData, detailLoading, detailError, endingId, resumingId, actionError, actionNotice,
    resumeResultById, onEndSession, onResumeSession } = props;
  const { id } = item;
  const response = detailData?.id === id ? detailData : null;
  const mismatch = response?.folder != null && response.folder !== folder;
  const record = mismatch ? null : response;
  const ended = Boolean(item.ended);
  const title = record?.title || item.title || id;
  const identity = el("details", { class: "session-identity" },
    el("summary", {}, summary(worker(item), formatClockTime(when(item)) || when(item), ended && "Ended")),
    el("div", {}, el("span", { text: "Folder" }), el("code", { text: folder })),
    el("div", {}, el("span", { text: "ID" }), el("code", { text: id })));
  const panel = el("section", { class: "session-detail", id: "session-detail-panel",
    attrs: { "aria-labelledby": "session-detail-title" } },
    el("button", { class: "session-list-return", type: "button", on: { click: back } },
      icon("forward"), "All sessions"),
    el("h2", { id: "session-detail-title", class: "session-detail-title", attrs: { tabindex: "-1" }, text: title }), identity);
  if (detailLoading) {
    panel.append(skeleton(4, "session turns"));
    return panel;
  }
  if (detailError || mismatch || !record) {
    panel.append(notice("danger", detailError || "The folder changed. Select this session again."));
    return panel;
  }

  const busy = Boolean(endingId || resumingId || props.loading);
  const resume = resumeResultById?.[id];
  const command = !busy && !actionError && !ended && resume?.id === id && resume.folder === folder && resume.command;
  const actions = el("div", { class: "session-detail-actions" },
    el("button", { class: "btn sm primary", type: "button", disabled: busy,
      text: resumingId === id ? "Preparing…" : ended ? "Reopen & get command" : "Get resume command",
      title: ended ? "Reopen the history entry and prepare a command" : "Prepare a command to run yourself",
      attrs: { "data-session-action": "resume", "data-session-id": id },
      on: { click: () => onResumeSession(id, folder) } }),
    ended ? null : el("button", { class: "btn sm quiet", type: "button", disabled: busy,
      text: endingId === id ? "Updating…" : "Mark ended",
      title: "Mark this saved record as ended. Running processes continue.",
      attrs: { "data-session-action": "end", "data-session-id": id },
      on: { click: () => onEndSession(id, folder) } }));
  panel.append(actions);
  if (actionError) panel.append(notice("danger", actionError));
  else if (actionNotice && !command) panel.append(el("p", { class: "session-notice", attrs: { role: "status", tabindex: "-1" }, text: actionNotice }));
  if (command) {
    panel.append(el("div", { class: "session-resume-box", attrs: { "data-session-resume-box": id, tabindex: "-1" } },
      el("p", { text: "After the original session stops, run this command in the session folder." }),
      el("code", { text: folder }), commandBox(command)));
  }
  const turns = Array.isArray(record.turns) ? record.turns.filter(Boolean) : [];
  const total = record.total_turns || turns.length;
  panel.append(el("h3", { class: "session-turns-heading",
    text: total > turns.length ? "Latest " + turns.length + " of " + turnsCount(total) : turnsCount(turns.length) }));
  if (!turns.length) {
    panel.append(empty("No turns recorded for this session yet."));
    return panel;
  }
  const list = el("ol", { class: "session-turns-list", attrs: { "data-session-turns": id } });
  for (const turn of turns) {
    const speaker = speakerLabel(turn.speaker);
    const stamp = turn.timestamp ? formatClockTime(turn.timestamp) || turn.timestamp : "";
    list.append(el("li", { class: "session-turn" + (speaker === "You" ? " is-user" : "") },
      el("div", { class: "session-turn-head" },
        el("strong", { text: speaker }), stamp && el("span", { text: stamp })),
      el("p", { class: "session-turn-text", text: turn.text || "" })));
  }
  panel.append(list);
  return panel;
}

// Keyboard navigation never loads a transcript. Enter or Space selects it.
function stepThrough(event, list) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const rows = Array.from(list.querySelectorAll("li:not([hidden]) .session-row"));
  const at = rows.indexOf(event.target);
  if (at < 0) return;
  const target = { ArrowUp: at - 1, ArrowDown: at + 1, Home: 0, End: rows.length - 1 }[event.key];
  if (!Number.isInteger(target)) return;
  event.preventDefault();
  rows[Math.max(0, Math.min(target, rows.length - 1))].focus();
}

export function renderSessions(root, props) {
  const { data, loading, error, folderQuery = "", selectedId, onFolderChange, onFolderSubmit,
    onRefresh, onSelectSession, onRetry } = props;
  const sessions = (Array.isArray(data?.sessions) ? data.sessions : []).filter(s => s?.id);
  const folder = data?.folder || folderQuery;
  const previous = root.querySelector(".sessions-view");
  const prior = views.get(previous);
  const ui = prior?.folder === folder ? prior : { folder, query: "", inspecting: Boolean(selectedId) };
  const oldFocus = previous?.contains(document.activeElement) ? document.activeElement : null;
  const scroll = previous?.querySelector(".sessions-list")?.scrollTop || 0;
  const page = el("div", { class: "view sessions-view" });
  views.set(page, ui);
  const heading = el("div", { class: "sessions-heading" },
    el("h1", { class: "title", text: "Session history", attrs: { tabindex: "-1" } }),
    el("a", { href: "#/watch-factory" }, icon("watch"), "Watch live"));
  const field = el("input", { id: "sessions-folder-input", class: "sessions-folder-input", type: "text",
    value: folderQuery, placeholder: "Folder on this computer", spellcheck: false, autocomplete: "off",
    attrs: { "aria-label": "Folder path", autocapitalize: "none", spellcheck: "false" },
    on: { input: () => { onFolderChange(field.value); updateButton(); } } });
  const submit = el("button", { class: "btn sm", type: "submit",
    disabled: Boolean(loading || props.endingId || props.resumingId), id: "sessions-folder-submit" });
  const changed = () => field.value.trim() !== folder;
  function updateButton() {
    submit.replaceChildren(icon(changed() ? "forward" : "refresh"),
      loading ? "Loading…" : changed() ? "Load" : "Refresh");
  }
  updateButton();
  const form = el("form", { class: "sessions-folder-form", on: { submit: e => {
    e.preventDefault();
    if (submit.disabled) return;
    if (changed()) onFolderSubmit(field.value);
    else onRefresh();
  } } }, el("label", {}, icon("folder"), field), submit);
  page.append(heading, form);

  const list = el("ul", { class: "sessions-list" });
  const search = el("input", { id: "sessions-search", type: "search", placeholder: "Find a session",
    autocomplete: "off", value: ui.query, attrs: { "aria-label": "Find by title, agent or session ID" },
    on: { input: () => { ui.query = search.value; applyFilter(); } } });
  const count = el("span", { class: "sessions-count", attrs: { role: "status" } });
  const emptyList = el("p", { class: "muted", hidden: true, text: "No matches in this folder." });
  const listPane = el("section", { id: "sessions-list-panel", attrs: { "aria-label": "Session history" } },
    el("div", { class: "sessions-search" }, el("label", {}, icon("search"), search), count), list, emptyList);
  const layout = el("div", { class: "sessions-layout" }, listPane);
  const selected = sessions.find(s => s.id === selectedId);
  const selectedRow = () => Array.from(list.children).find(li => li.firstChild.dataset.sessionId === selectedId);
  function back() {
    ui.inspecting = false;
    layout.classList.remove("is-inspecting");
    const row = selectedRow();
    const target = row && !row.hidden ? row.firstChild : search;
    target.focus({ preventScroll: true });
    target.scrollIntoView({ block: "nearest" });
  }
  function applyFilter() {
    const query = ui.query.trim().toLowerCase();
    let shown = 0;
    for (const [i, li] of Array.from(list.children).entries()) {
      const row = sessions[i];
      li.hidden = Boolean(query) && ![row.title, row.id, row.tool, row.harness, worker(row)]
        .some(value => String(value || "").toLowerCase().includes(query));
      if (!li.hidden) shown++;
    }
    count.textContent = query ? shown + " of " + sessions.length : shown + (shown === 1 ? " session" : " sessions");
    emptyList.hidden = shown > 0;
    layout.classList.toggle("is-inspecting", Boolean(ui.inspecting && selected && !selectedRow()?.hidden));
  }
  if (loading && !data) page.append(skeleton(5, "coding sessions"));
  else if (error) {
    page.append(notice("danger", error, { title: "Could not load coding sessions", actions: [
      el("button", { class: "btn sm", type: "button", text: "Try again", on: { click: onRetry } }),
    ] }));
  } else if (!sessions.length) {
    page.append(empty("No saved sessions here.", {
      detail: folder ? "Checked " + folder + ". Try another folder or refresh after a coding session." : "Choose another folder to see its history.",
    }));
  } else {
    const titles = new Set(), repeated = new Set();
    for (const row of sessions) {
      if (titles.has(row.title)) repeated.add(row.title);
      titles.add(row.title);
    }
    for (const row of sessions) {
      const active = row.id === selectedId;
      const path = row.folder || folder;
      const stamp = formatDateTime(when(row)) || when(row);
      list.append(el("li", {}, el("button", {
        type: "button", class: "session-row" + (active ? " is-selected" : ""),
        disabled: Boolean(loading || props.endingId || props.resumingId),
        attrs: { "data-session-id": row.id, "aria-pressed": String(active), title: row.title || row.id },
        on: { click: () => { ui.inspecting = ui.showDetail = true; onSelectSession(row.id); } },
      }, el("span", { class: "session-row-title", text: row.title || row.id }),
      el("span", { class: "session-row-meta" }, summary(worker(row), turnsCount(row.turns), stamp,
        repeated.has(row.title) && row.title && row.id.slice(0, 10)),
        row.ended ? el("span", { text: "Ended" }) : el("span", { class: "sr-only", text: "Active in history only" })),
      el("span", { class: path === folder ? "sr-only" : "session-row-path", text: path }),
      icon("forward"))));
    }
    list.addEventListener("keydown", event => stepThrough(event, list));
    if (selected) {
      const detail = detailPanel(selected, selected.folder || folder, props, back);
      if (previous?.querySelector(".session-identity[open]") && !ui.showDetail) {
        detail.querySelector(".session-identity").open = true;
      }
      detail.addEventListener("keydown", event => {
        if (event.key === "Escape" && !event.defaultPrevented) { event.preventDefault(); back(); }
      });
      layout.append(detail);
    }
    page.append(layout);
    applyFilter();
  }
  root.replaceChildren(page);
  list.scrollTop = scroll;
  const showDetail = ui.showDetail;
  ui.showDetail = false;
  const completed = selectedId && ui.pending === selectedId && !props.endingId && !props.resumingId &&
    document.activeElement === document.body && !oldFocus;
  if (oldFocus?.dataset.sessionAction) ui.pending = props.endingId || props.resumingId;
  if (!props.endingId && !props.resumingId) ui.pending = null;
  const focus = showDetail ? page.querySelector(".session-detail-title") :
    completed ? page.querySelector(".session-notice, .session-resume-box") || page.querySelector(".session-detail-title") :
    oldFocus?.id ? document.getElementById(oldFocus.id) :
    oldFocus?.dataset.sessionAction ? page.querySelector('[data-session-action="' + oldFocus.dataset.sessionAction + '"]') :
    oldFocus?.classList.contains("session-list-return") ? page.querySelector(".session-list-return") : null;
  if (focus && page.contains(focus)) {
    focus.focus({ preventScroll: true });
    if (showDetail) requestAnimationFrame(() => {
      if (focus.isConnected && document.activeElement === focus) focus.closest("section").scrollIntoView({ block: "nearest" });
    });
    if (focus === field || focus === search) focus.setSelectionRange(oldFocus.selectionStart, oldFocus.selectionEnd);
  }
}
