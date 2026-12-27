// Local coding history. Opening a record only reads its saved turns.
import { el, formatClockTime, formatDateTime, friendlyWorkerName } from "./dom.js";
import { commandBox, empty, icon, notice, skeleton } from "./components.js";
import { carryLocalSession, createWorkSession, fetchEarlierTurns, fetchProjects, fetchWorkSessions, request, resumeLocalSession } from "./api.js";
import { sessionList, stepThrough, tellList } from "./session-list.js";

const views = new WeakMap();
// Of every folder, or of the one that is typed.
let everywhere = true;
// What the owner started here with one session, and the turns before the newest ones.
let going = {}, older = {};
// Whether the open session on the page is open in Eva's own Work.
let inWork = {};
let latest = null;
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

const programs = { "OMP": "omp", "Claude Code": "claude", "Codex": "codex" };

async function ownWork(about) {
  const { sessions } = await fetchWorkSessions();
  return sessions?.find(s => about.session_id && s.harness_session_id === about.session_id && s.status !== "ended");
}

async function lookInWork(about, again) {
  inWork = { id: about.id };
  const own = await ownWork(about).catch(() => null);
  if (!own?.live || inWork.id !== about.id) return;
  inWork.live = true;
  again();
}

// Two programs must not write to one session, so the daemon is asked again before Eva goes on.
async function goOn(about, folder) {
  const own = await ownWork(about);
  if (!own?.live) await resumeLocalSession(about.id, { folder });
  if (own) return "#/work/s/" + encodeURIComponent(own.id);
  const { projects } = await fetchProjects();
  const project = projects?.find(p => p.folder === folder);
  // The settings of a project are for new sessions. This one keeps its own.
  const made = await createWorkSession({ harness: programs[worker(about)], resume_session_id: about.session_id, title: about.title,
    preset: "", model_connection: "", advisor: false, worktree: false, ...(project ? { project_id: project.id } : { cwd: folder }) });
  return "#/work/s/" + encodeURIComponent(made.session.id);
}

async function bring(about, folder) {
  const { thread } = await carryLocalSession(folder, about.id, "eva");
  return "#/chat/eva/" + encodeURIComponent(thread.id);
}

async function start(what, about, folder, again) {
  going = { id: about.id, what };
  again();
  try {
    const place = await (what === "go-on" ? goOn : bring)(about, folder);
    if (going.id !== about.id) return;
    going = {};
    again();
    if (location.hash.startsWith("#/sessions")) location.hash = place;
  } catch (error) {
    if (error?.unauthorized || going.id !== about.id) return;
    going = { id: about.id, error: error?.message || "Eva could not do that." };
    again();
    if (document.activeElement === document.body) document.querySelector('[data-session-action="' + what + '"]')?.focus();
  }
}

async function readOlder(id, folder, first, again) {
  older = { id, first, turns: older.id === id ? older.turns : [], loading: true };
  again();
  try {
    const part = await fetchEarlierTurns(id, first, folder);
    if (older.id !== id) return;
    older = { id, first: part.first, turns: [...part.turns, ...older.turns] };
  } catch (error) {
    if (older.id !== id) return;
    older = { ...older, loading: false, error: error?.message || "The earlier turns could not be loaded." };
  }
  again();
}

function detailPanel(item, folder, props, back, again) {
  const { detailData, detailLoading, detailError, endingId, resumingId, actionError, actionNotice,
    resumeResultById, onEndSession, onResumeSession } = props;
  const { id } = item;
  const response = detailData?.id === id ? detailData : null;
  const mismatch = response?.folder != null && response.folder !== folder;
  const record = mismatch ? null : response;
  const about = { ...item, ...record };
  const ended = Boolean(about.ended);
  const identity = el("details", { class: "session-identity" },
    el("summary", {}, summary(worker(about), formatClockTime(when(about)) || when(about), about.running ? "Running" : ended && "Ended")),
    folder && el("div", {}, el("span", { text: "Folder" }), el("code", { text: folder })),
    el("div", {}, el("span", { text: "ID" }), el("code", { text: id })));
  const panel = el("section", { class: "session-detail", id: "session-detail-panel",
    attrs: { "aria-labelledby": "session-detail-title" } },
    el("button", { class: "session-list-return", type: "button", on: { click: back } },
      icon("forward"), "All sessions"),
    el("h2", { id: "session-detail-title", class: "session-detail-title", attrs: { tabindex: "-1" }, text: about.title || id }), identity);
  if (detailLoading) {
    panel.append(skeleton(4, "session turns"));
    return panel;
  }
  if (detailError || mismatch || !record) {
    panel.append(notice("danger", detailError || "The folder changed. Select this session again."));
    return panel;
  }

  const mine = going.id === id ? going : {};
  const busy = Boolean(endingId || resumingId || mine.what || (!everywhere && props.loading));
  const resume = resumeResultById?.[id];
  const command = !busy && !actionError && !ended && !about.running && resume?.id === id && resume.folder === folder && resume.command;
  const button = (action, text, click, kind, title) => el("button", { class: "btn sm " + kind, type: "button", disabled: busy, text, title,
    attrs: { "data-session-action": action, "data-session-id": id }, on: { click } });
  const readOnly = about.folder_missing || !folder;
  if (about.running && inWork.id !== id) lookInWork(about, again);
  const here = about.running && inWork.id === id && inWork.live;
  const goes = here || (about.can_continue && !about.running && !readOnly);
  const more = el("details", { class: "session-more" }, el("summary", { text: "More" }), el("div", { class: "session-detail-actions" },
    about.running ? null : button("resume", resumingId === id ? "Preparing…" : ended ? "Reopen & get command" : "Get resume command",
      () => onResumeSession(id, folder), "quiet", ended ? "Reopen the history entry and prepare a command" : "Prepare a command to run yourself"),
    ended ? null : button("end", endingId === id ? "Updating…" : "Mark ended", () => onEndSession(id, folder), "quiet",
      "Mark this saved record as ended. Running processes continue.")));
  panel.append(...[
    about.running && !here && el("p", { class: "session-still-open",
      text: "This session is still open in " + worker(about) + ". Go on there, or start a new chat with its history." }),
    readOnly && el("p", { class: "session-still-open", text: (folder ? "Its folder is gone" : "It has no folder") + ", so it can only be read." }),
    el("div", { class: "session-detail-actions" },
      goes && button("go-on", mine.what === "go-on" ? "Opening…" : "Continue", () => start("go-on", about, folder, again), "primary"),
      !readOnly && button("bring", mine.what === "bring" ? "Opening…" : "Start a new chat with its history",
        () => start("bring", about, folder, again), goes ? "" : "primary"),
      !readOnly && more),
  ].filter(Boolean));
  if (mine.error || actionError) panel.append(notice("danger", mine.error || actionError));
  else if (actionNotice && !command) panel.append(el("p", { class: "session-notice", attrs: { role: "status", tabindex: "-1" }, text: actionNotice }));
  if (command) {
    panel.append(el("div", { class: "session-resume-box", attrs: { "data-session-resume-box": id, tabindex: "-1" } },
      el("p", { text: "After the original session stops, run this command in the session folder." }),
      el("code", { text: folder }), commandBox(command)));
  }
  const before = older.id === id ? older : { turns: [] };
  const turns = [...before.turns, ...(Array.isArray(record.turns) ? record.turns : [])].filter(Boolean);
  const total = record.total_turns || turns.length;
  const first = before.first ?? record.first ?? 0;
  panel.append(el("h3", { class: "session-turns-heading",
    text: total > turns.length ? "Latest " + turns.length + " of " + turnsCount(total) : turnsCount(turns.length) }));
  if (!turns.length) {
    panel.append(empty("No turns recorded for this session yet."));
    return panel;
  }
  if (first > 0) {
    panel.append(el("button", { class: "btn sm quiet session-older", type: "button", disabled: Boolean(before.loading),
      text: before.loading ? "Loading…" : "Show earlier ones", on: { click: () => readOlder(id, folder, first, again) } }));
  }
  if (before.error) panel.append(notice("danger", before.error));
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

const heading = () => el("div", { class: "sessions-heading" },
  el("h1", { class: "title", text: "Session history", attrs: { tabindex: "-1" } }),
  el("a", { href: "#/watch-factory" }, icon("watch"), "Watch live"));

function reach(root) {
  const choose = value => () => {
    if (everywhere === value) return;
    everywhere = value;
    root.replaceChildren();
    renderSessions(root, latest);
    root.querySelector('.session-reach [aria-pressed="true"]').focus();
  };
  const button = (text, value) => el("button", { class: "seg-btn", type: "button", text,
    attrs: { "aria-pressed": String(everywhere === value) }, on: { click: choose(value) } });
  return el("div", { class: "segmented session-reach", role: "group", attrs: { "aria-label": "Which sessions" } },
    button("This folder", false), button("All folders", true));
}

// The list draws itself. Only the session beside it is drawn again when something changes.
function renderEverywhere(root, props) {
  let page = root.querySelector(".sessions-view");
  let ui = views.get(page);
  if (!ui?.list) {
    ui = { opened: null };
    const load = asked => request("/api/local/sessions?" + new URLSearchParams({ all: "1", limit: "50", ...asked }));
    const open = session => {
      ui.opened = session;
      ui.showDetail = true;
      going = older = inWork = {};
      // An empty folder would stand for the usual one. A space means that the session has none.
      latest.onSelectSession(session.id, session.folder || " ");
    };
    ui.list = sessionList({ load, open });
    ui.layout = el("div", { class: "sessions-layout" }, el("div", { id: "sessions-list-panel" }, ui.list));
    page = el("div", { class: "view sessions-view" }, heading(), reach(root), ui.layout);
    views.set(page, ui);
    root.replaceChildren(page);
  }
  const { selectedId, detailData } = props;
  const known = detailData?.id === selectedId ? detailData : null;
  const item = ui.opened?.id === selectedId ? ui.opened : known;
  const old = ui.layout.querySelector(".session-detail");
  const oldFocus = old?.contains(document.activeElement) ? document.activeElement : null;
  const shut = () => {
    ui.closed = selectedId;
    ui.layout.classList.remove("is-inspecting");
    const row = ui.list.querySelector(".session-row.is-selected") || ui.list.querySelector("input");
    row.focus({ preventScroll: true });
    row.scrollIntoView({ block: "nearest" });
  };
  if (ui.showDetail) ui.closed = "";
  const shown = Boolean(item) && ui.closed !== selectedId;
  tellList(ui.list, { selected: shown ? selectedId : "",
    changed: known && { id: known.id, ended: Boolean(known.ended), running: Boolean(known.running ?? item.running) } });
  ui.layout.classList.toggle("is-inspecting", shown);
  if (!item) return old?.remove();
  const again = () => { if (root.contains(page)) renderSessions(root, latest); };
  const detail = detailPanel(item, item.folder || "", props, shut, again);
  keep(old, detail, ui.showDetail);
  detail.addEventListener("keydown", event => {
    if (event.key === "Escape" && !event.defaultPrevented) { event.preventDefault(); shut(); }
  });
  if (old) old.replaceWith(detail);
  else ui.layout.append(detail);
  settle(page, ui, props, oldFocus);
}

// What was opened by hand stays open when the same session is drawn again.
function keep(old, detail, fresh) {
  if (!old || fresh) return;
  for (const name of [".session-identity", ".session-more"]) {
    if (old.querySelector(name + "[open]") && detail.querySelector(name)) detail.querySelector(name).open = true;
  }
}

// The keyboard goes to what was opened or done, or stays where it was.
function settle(page, ui, props, oldFocus) {
  const { selectedId } = props;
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
    oldFocus?.classList.contains("session-list-return") ? page.querySelector(".session-list-return") :
    oldFocus?.classList.contains("session-older") ? page.querySelector(".session-older") || page.querySelector(".session-detail-title") : null;
  if (!focus || !page.contains(focus)) return;
  focus.focus({ preventScroll: true });
  if (showDetail) requestAnimationFrame(() => {
    if (focus.isConnected && document.activeElement === focus) focus.closest("section").scrollIntoView({ block: "nearest" });
  });
  if (focus.matches("input")) focus.setSelectionRange(oldFocus.selectionStart, oldFocus.selectionEnd);
}

export function renderSessions(root, props) {
  latest = props;
  if (everywhere) return renderEverywhere(root, props);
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
  page.append(heading(), reach(root), form);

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
    page.append(empty(data?.folder_missing ? "There is no such folder on this computer." : "No saved sessions here.", {
      detail: "What coding agents saved while they worked in a folder appears here. Type the folder of a project you worked in.",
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
        on: { click: () => { ui.inspecting = ui.showDetail = true; going = older = inWork = {}; onSelectSession(row.id, row.folder || folder); } },
      }, el("span", { class: "session-row-title", text: row.title || row.id }),
      el("span", { class: "session-row-meta" }, summary(worker(row), turnsCount(row.turns), stamp,
        repeated.has(row.title) && row.title && row.id.slice(0, 10)),
        row.running ? el("span", { class: "session-running", text: "Running" })
          : row.ended ? el("span", { text: "Ended" }) : el("span", { class: "sr-only", text: "Active in history only" })),
      el("span", { class: path === folder ? "sr-only" : "session-row-path", text: path }),
      icon("forward"))));
    }
    list.addEventListener("keydown", event => stepThrough(event, list));
    if (selected) {
      const again = () => { if (root.contains(page)) renderSessions(root, latest); };
      const detail = detailPanel(selected, selected.folder || folder, props, back, again);
      keep(previous?.querySelector(".session-detail"), detail, ui.showDetail);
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
  settle(page, ui, props, oldFocus);
}
