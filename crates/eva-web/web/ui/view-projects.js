// Projects in Chat: chat history grouped by project, the project line above a conversation,
// the Add project dialog with its folder picker, and project and chat actions.

import { addProject, fetchLocalPresets, patchProject, patchThread, removeProject } from "./api.js";
import { announce, clear, el } from "./dom.js";
import { chip, icon, notice } from "./components.js";
import { createFolderBrowser } from "./folder-picker.js";

const FOLD_STORAGE_KEY = "eva.chat.folded";
const NO_PROJECT_KEY = "__none__";
const SWITCHED_OFF_KEY = "__off__";
const DIALOG_ID = "project-dialog";

/** Show the history filter when an agent has more chats than this. */
export const FILTER_MIN_CHATS = 8;

function readFolds() {
  try {
    const parsed = JSON.parse(localStorage.getItem(FOLD_STORAGE_KEY) || "{}");
    return parsed && typeof parsed === "object" ? parsed : {};
  } catch (_err) {
    return {};
  }
}

function writeFold(key, folded) {
  const folds = readFolds();
  folds[key] = Boolean(folded);
  try {
    localStorage.setItem(FOLD_STORAGE_KEY, JSON.stringify(folds));
  } catch (_err) {
    // Ignore storage errors in restricted environments.
  }
}

function isFolded(key, foldedByDefault) {
  const folds = readFolds();
  return Object.prototype.hasOwnProperty.call(folds, key) ? Boolean(folds[key]) : foldedByDefault;
}

/** Shorten a folder in the middle so both its start and its last part stay readable. */
export function shortFolder(folder, max = 34) {
  const text = String(folder || "");
  if (text.length <= max) return text;
  const keep = max - 1;
  const head = Math.ceil(keep * 0.4);
  const tail = keep - head;
  return text.slice(0, head) + "…" + text.slice(text.length - tail);
}

function chatsText(n) {
  if (!n) return "no chats";
  return n === 1 ? "1 chat" : n + " chats";
}

function latestOf(list) {
  let best = "";
  for (const t of list) {
    const when = String((t && (t.updated_at || t.created_at)) || "");
    if (when > best) best = when;
  }
  return best;
}

function safeId(raw) {
  return String(raw || "").replace(/[^A-Za-z0-9_-]/g, "_");
}

/** Search titles and folder names, including the path of a project with no chats yet. */
export function applyHistoryFilter(root, rawQuery) {
  if (!root) return;
  const query = String(rawQuery || "").trim().toLowerCase();
  let visible = 0;
  const projectMatches = new Set();
  for (const group of root.querySelectorAll(".proj-group")) {
    if (query && (group.dataset.projectSearch || "").toLowerCase().includes(query)) {
      projectMatches.add(group);
      visible++;
    }
  }
  for (const item of root.querySelectorAll(".chat-thread-item")) {
    const title = String(item.dataset.title || item.textContent || "").toLowerCase();
    const match = !query || title.includes(query) ||
      (item.dataset.projectSearch || "").toLowerCase().includes(query) ||
      projectMatches.has(item.closest(".proj-group"));
    item.hidden = !match;
    const row = item.closest(".chat-thread-row");
    if (row) row.hidden = !match;
    if (match) visible += 1;
  }
  const pinned = root.querySelector(".chat-pinned-box");
  if (pinned) pinned.hidden = Boolean(query) && !pinned.querySelector(".chat-thread-item:not([hidden])");
  const folders = root.querySelector(".chat-project-chats-group");
  if (folders) {
    if (query) {
      if (!folders.hasAttribute("data-before-filter")) folders.dataset.beforeFilter = String(folders.open);
      folders.open = true;
      folders.hidden = !projectMatches.size && !folders.querySelector(".chat-thread-item:not([hidden])");
    } else {
      folders.hidden = false;
      if (folders.hasAttribute("data-before-filter")) {
        folders.open = folders.dataset.beforeFilter === "true";
        delete folders.dataset.beforeFilter;
      }
    }
  }
  for (const group of root.querySelectorAll(".proj-group")) {
    const list = group.querySelector(".chat-threads-list");
    const toggle = group.querySelector(".proj-toggle");
    const hasMatch = projectMatches.has(group) || Boolean(group.querySelector(".chat-thread-item:not([hidden])"));
    const folded = group.dataset.folded === "true";
    if (query) {
      group.hidden = !hasMatch;
      if (list) list.hidden = false;
      if (toggle) toggle.setAttribute("aria-expanded", "true");
    } else {
      group.hidden = false;
      if (list) list.hidden = folded;
      if (toggle) toggle.setAttribute("aria-expanded", String(!folded));
    }
  }
  const off = root.querySelector(".proj-off");
  if (off) {
    const offList = off.querySelector(".proj-off-list");
    const offToggle = off.querySelector(".proj-off-toggle");
    const offFolded = off.dataset.folded === "true";
    if (query) {
      off.hidden = !off.querySelector(".proj-group:not([hidden])");
      if (offToggle) offToggle.setAttribute("aria-expanded", "true");
      if (offList) offList.hidden = false;
    } else {
      off.hidden = false;
      if (offList) offList.hidden = offFolded;
      if (offToggle) offToggle.setAttribute("aria-expanded", String(!offFolded));
    }
  }
  const none = root.querySelector(".chat-history-nomatch");
  if (none) none.hidden = !query || visible > 0;
}

/** The filter field shown over the history when there are many chats. */
export function buildHistoryFilter({ value = "", onChange, getRoot }) {
  const input = el("input", {
    type: "search",
    class: "chat-history-filter",
    value: value || "",
    placeholder: "Find chats or projects",
    attrs: { "aria-label": "Find chats or projects", autocomplete: "off", spellcheck: "false" },
    on: {
      input: (ev) => {
        const next = ev.target.value;
        if (onChange) onChange(next);
        applyHistoryFilter(getRoot(), next);
      },
    },
  });
  return input;
}

function groupHead({ key, idPrefix, title, badge, meta, folder, metaTitle, folded, controlsId, actions = [], onToggle }) {
  const toggle = el(
    "button",
    {
      class: "proj-toggle",
      type: "button",
      attrs: { "aria-expanded": String(!folded), "aria-controls": controlsId, "data-group-key": key,
        title: [title, metaTitle, meta, badge?.textContent].filter(Boolean).join(" · ") },
      on: { click: onToggle },
    },
    icon("folder"),
    el("span", { class: "proj-chevron", attrs: { "aria-hidden": "true" }, text: "▸" }),
    el(
      "span",
      { class: "proj-head-text" },
      el("span", { class: "proj-name-row" }, el("span", { class: "proj-name", text: title }), badge || null),
      meta ? el("span", { class: "proj-meta", text: meta }) : null,
      folder ? el("span", { class: "proj-meta proj-meta-folder", text: folder, attrs: metaTitle ? { title: metaTitle } : {} }) : null,
    ),
  );
  return el("div", { class: "proj-head", attrs: { id: idPrefix + "-head-" + safeId(key) } }, toggle, actions);
}

function wireFold(group, key, onUnfold) {
  return () => {
    const list = group.querySelector(".chat-threads-list");
    const toggle = group.querySelector(".proj-toggle");
    const nextFolded = group.dataset.folded !== "true";
    group.dataset.folded = String(nextFolded);
    if (list) list.hidden = nextFolded;
    if (toggle) toggle.setAttribute("aria-expanded", String(!nextFolded));
    writeFold(key, nextFolded);
    if (!nextFolded && onUnfold) onUnfold();
  };
}

function buildGroup({
  key,
  idPrefix,
  title,
  badge,
  meta,
  folder,
  metaTitle,
  items,
  foldedByDefault,
  renderItem,
  emptyText,
  actions,
  onUnfold,
  extraClass = "",
}) {
  const folded = isFolded(key, foldedByDefault);
  const listId = idPrefix + "-grp-" + safeId(key);
  const group = el("section", {
    class: "proj-group" + (extraClass ? " " + extraClass : ""),
    attrs: { "data-group": key, "data-folded": String(folded), "aria-labelledby": idPrefix + "-head-" + safeId(key),
      "data-project-search": [title, metaTitle].filter(Boolean).join(" ") },
  });
  const list = el("div", {
    class: "chat-threads-list",
    id: listId,
    hidden: folded,
    attrs: { role: "group", "aria-label": "Chats in " + title },
  });
  if (items.length) {
    for (const item of items) list.append(renderItem(item));
  } else {
    list.append(el("p", { class: "chat-threads-empty", text: emptyText || "No chats yet" }));
  }
  group.append(
    groupHead({
      key,
      idPrefix,
      title,
      badge,
      meta,
      folder,
      metaTitle,
      folded,
      controlsId: listId,
      actions,
      onToggle: wireFold(group, key, onUnfold),
    }),
    list,
  );
  return group;
}

/**
 * Chat history grouped under projects: a header per shown project (folds and unfolds, remembered
 * per browser), chats without a project under "No project", switched-off projects folded away under
 * one "Switched off (n)" line at the bottom. Groups are ordered by their newest chat; projects never
 * used come after, in the order the daemon gives.
 */
export function buildProjectHistory({
  idPrefix = "side",
  threads,
  projects,
  renderItem,
  onNewChatIn,
  onProjectActions,
  onFocusProject,
}) {
  const list = Array.isArray(threads) ? threads : [];
  const all = Array.isArray(projects) ? projects : [];
  const known = new Set(all.map((p) => p.id));
  const byProject = new Map();
  const noProject = [];
  for (const t of list) {
    const pid = t && t.project_id;
    if (pid && known.has(pid)) {
      if (!byProject.has(pid)) byProject.set(pid, []);
      byProject.get(pid).push(t);
    } else {
      noProject.push(t);
    }
  }

  const root = el("div", { class: "chat-history" });

  const projectGroup = (p, { switchedOff = false } = {}) => {
    const items = byProject.get(p.id) || [];
    const metaBits = [chatsText(items.length)];
    if (p.folder_exists === false) metaBits.push("folder missing");
    const actions = [];
    if (!switchedOff && onNewChatIn) {
      actions.push(
        el(
          "button",
          {
            class: "btn icon sm quiet proj-new",
            type: "button",
            id: idPrefix + "-new-" + safeId(p.id),
            title: "New chat in " + p.name,
            attrs: { "aria-label": "New chat in " + p.name },
            on: { click: () => onNewChatIn(p.id) },
          },
          el("span", { attrs: { "aria-hidden": "true" }, text: "+" }),
        ),
      );
    }
    if (onProjectActions) {
      const actionsId = idPrefix + "-acts-" + safeId(p.id);
      actions.push(
        el(
          "button",
          {
            class: "btn icon sm quiet proj-more",
            type: "button",
            id: actionsId,
            title: "Project options",
            attrs: { "aria-label": "Options for the project " + p.name, "aria-haspopup": "dialog" },
            on: { click: () => onProjectActions(p, actionsId) },
          },
          icon("more"),
        ),
      );
    }
    const sandboxOn = Boolean(p.sandbox_enabled);
    const sandboxBadge = el("span", {
      class: "proj-sandbox-badge " + (sandboxOn ? "is-on" : "is-off"),
      attrs: { "data-sandbox": sandboxOn ? "on" : "off", "data-project-sandbox": p.id },
      text: sandboxOn ? "Sandboxed" : "Host",
    });
    return buildGroup({
      key: p.id,
      idPrefix,
      title: p.name,
      badge: sandboxBadge,
      meta: metaBits.join(" · "),
      folder: shortFolder(p.folder, 30),
      metaTitle: p.folder,
      items,
      foldedByDefault: switchedOff || items.length === 0,
      renderItem,
      emptyText: "No chats in this project yet",
      actions,
      onUnfold: () => {
        if (!switchedOff && onFocusProject) onFocusProject(p.id);
      },
      extraClass: p.folder_exists === false ? "is-missing" : "",
    });
  };

  // Shown projects and "No project", newest chat first; never-used projects last.
  const shown = all.filter((p) => p.shown !== false);
  const entries = shown.map((p, index) => ({
    when: latestOf(byProject.get(p.id) || []),
    index,
    build: () => projectGroup(p),
  }));
  if (noProject.length) {
    entries.push({
      when: latestOf(noProject),
      index: -1,
      build: () =>
        buildGroup({
          key: NO_PROJECT_KEY,
          idPrefix,
          title: "No project",
          meta: chatsText(noProject.length),
          items: noProject,
          foldedByDefault: false,
          renderItem,
          extraClass: "is-none",
          onUnfold: () => {
            if (onFocusProject) onFocusProject("");
          },
        }),
    });
  }
  entries.sort((a, b) => {
    if (a.when && b.when) return a.when < b.when ? 1 : a.when > b.when ? -1 : a.index - b.index;
    if (a.when) return -1;
    if (b.when) return 1;
    return a.index - b.index;
  });
  for (const entry of entries) root.append(entry.build());

  const off = all.filter((p) => p.shown === false);
  if (off.length) {
    const offFolded = isFolded(SWITCHED_OFF_KEY, true);
    const offListId = idPrefix + "-off-list";
    const wrap = el("div", { class: "proj-off", attrs: { "data-folded": String(offFolded) } });
    const offList = el("div", { class: "proj-off-list", id: offListId, hidden: offFolded });
    for (const p of off) offList.append(projectGroup(p, { switchedOff: true }));
    const toggle = el(
      "button",
      {
        class: "proj-off-toggle",
        type: "button",
        attrs: { "aria-expanded": String(!offFolded), "aria-controls": offListId },
        on: {
          click: () => {
            const next = wrap.dataset.folded !== "true";
            wrap.dataset.folded = String(next);
            offList.hidden = next;
            toggle.setAttribute("aria-expanded", String(!next));
            writeFold(SWITCHED_OFF_KEY, next);
          },
        },
      },
      el("span", { class: "proj-chevron", attrs: { "aria-hidden": "true" }, text: "▸" }),
      el("span", { text: "Switched off (" + off.length + ")" }),
    );
    wrap.append(toggle, offList);
    root.append(wrap);
  }

  return root;
}

// ------------------------------------------------------------------------------------------------
// Project line above the conversation
// ------------------------------------------------------------------------------------------------

let folderOpen = false;

/**
 * The line above a conversation: the chat's project (tap to see its folder) and the chat's
 * options; for a new chat, which project it will start in.
 */
export function buildChatProjectBar({
  newDraft,
  thread,
  projects,
  newChatProjectId = "",
  onPickNewChatProject,
  onChatActions,
}) {
  const all = Array.isArray(projects) ? projects : [];
  if (newDraft) {
    const shown = all.filter((p) => p.shown !== false);
    if (!shown.length) return null;
    const select = el(
      "select",
      {
        class: "chat-proj-select",
        id: "chat-new-project",
        on: { change: (ev) => onPickNewChatProject && onPickNewChatProject(ev.target.value) },
      },
      el("option", { value: "", text: "No project", selected: !newChatProjectId }),
      shown.map((p) => el("option", { value: p.id, text: p.name, selected: p.id === newChatProjectId })),
    );
    const chosen = shown.find((p) => p.id === newChatProjectId);
    return el(
      "div",
      { class: "chat-proj-bar" },
      el(
        "div",
        { class: "chat-proj-row" },
        el("label", { class: "chat-proj-label", attrs: { for: "chat-new-project" }, text: "New chat in" }),
        select,
      ),
      chosen
        ? el("p", { class: "chat-proj-folder", text: "Eva will work in " + chosen.folder })
        : el("p", { class: "chat-proj-folder", text: "Eva will work in its own folder." }),
    );
  }
  if (!thread || !thread.id) return null;
  const project = thread.project_id ? all.find((p) => p.id === thread.project_id) : null;
  const row = el("div", { class: "chat-proj-row" });
  let folderLine = null;
  if (project) {
    const folderId = "chat-proj-folder";
    const nameBtn = el(
      "button",
      {
        class: "chat-proj-name",
        type: "button",
        attrs: { "aria-expanded": String(folderOpen), "aria-controls": folderId, title: "Show the project's folder" },
        on: {
          click: () => {
            folderOpen = !folderOpen;
            nameBtn.setAttribute("aria-expanded", String(folderOpen));
            if (folderLine) folderLine.hidden = !folderOpen;
          },
        },
      },
      el("span", { class: "chat-proj-kicker", text: "Project" }),
      el("span", { class: "chat-proj-title", text: project.name }),
      el("span", { class: "proj-chevron", attrs: { "aria-hidden": "true" }, text: "▸" }),
    );
    row.append(nameBtn);
    folderLine = el(
      "p",
      { class: "chat-proj-folder", id: folderId, hidden: !folderOpen },
      "Works in ",
      el("code", { text: project.folder }),
      project.folder_exists === false ? el("span", { class: "chat-proj-warn", text: " This folder is missing." }) : null,
    );
    if (project.folder_exists === false) folderLine.hidden = false;
  } else {
    row.append(el("span", { class: "chat-proj-none", text: thread.title || "Chat" }));
  }
  if (onChatActions && thread.id !== "__default__") {
    row.append(
      el("button", {
        class: "btn sm quiet chat-proj-actions",
        type: "button",
        id: "chat-actions-btn",
        attrs: { "aria-haspopup": "dialog", "aria-label": "Rename or move", title: "Rename or move" },
        on: { click: () => onChatActions(thread, "chat-actions-btn") },
      }, icon("more")),
    );
  }
  return el("div", { class: "chat-proj-bar" }, row, folderLine);
}

// ------------------------------------------------------------------------------------------------
// Dialog shared by Add project, project options and chat options
// ------------------------------------------------------------------------------------------------

let returnFocusId = "";
let returnFocusFallback = "";

function projectDialog() {
  let dlg = document.getElementById(DIALOG_ID);
  if (dlg) return dlg;
  const closeBtn = el(
    "button",
    {
      class: "btn icon sm quiet",
      type: "button",
      attrs: { "aria-label": "Close" },
      on: { click: () => dlg.close() },
    },
    icon("close"),
  );
  dlg = el(
    "dialog",
    { class: "dialog sheet project-dialog", id: DIALOG_ID, attrs: { "aria-labelledby": DIALOG_ID + "-title" } },
    el("div", { class: "dialog-head" }, el("h2", { class: "dialog-title", id: DIALOG_ID + "-title", text: "" }), closeBtn),
    el("div", { class: "dialog-body", id: DIALOG_ID + "-body" }),
  );
  dlg.addEventListener("click", (event) => {
    if (event.target === dlg && dlg.open) dlg.close();
  });
  dlg.addEventListener("close", () => {
    if (dlg.open) return; // A different sheet opened before the queued close event.
    const target =
      (returnFocusId && document.getElementById(returnFocusId)) ||
      (returnFocusFallback && document.getElementById(returnFocusFallback)) ||
      null;
    if (target && typeof target.focus === "function") target.focus();
  });
  document.body.append(dlg);
  return dlg;
}

function openProjectDialog(title, openerId, fallbackId) {
  const dlg = projectDialog();
  returnFocusId = openerId || "";
  returnFocusFallback = fallbackId || "";
  document.getElementById(DIALOG_ID + "-title").textContent = title;
  // Each visit owns its own body. A late save or preset response can
  // refresh the list, but must never edit or close the next dialog.
  const body = el("div", { class: "dialog-body", id: DIALOG_ID + "-body" });
  document.getElementById(body.id).replaceWith(body);
  if (!dlg.open) dlg.showModal();
  return body;
}

export function closeProjectDialog() {
  const dlg = document.getElementById(DIALOG_ID);
  if (dlg && dlg.open) dlg.close();
}

function focusFirst(container, selector = "button, input, select") {
  const node = container && container.querySelector(selector);
  if (node && typeof node.focus === "function") node.focus();
}

function errorText(err, fallback) {
  return err && err.message ? err.message : fallback;
}

// ------------------------------------------------------------------------------------------------
// Add project
// ------------------------------------------------------------------------------------------------

const WHY_TEXT = {
  factory: "Used by a code factory",
  sessions: "Has coding sessions",
  agent: "An agent's folder",
};

// Review a task in a separate folder without moving the conversation itself.
// Deliberately keep both the text and the selected project out of the URL.
export function chooseTaskProject({ projects, suggestions, onPick }) {
  const available = (projects || []).filter(p => p.id && p.shown !== false && p.folder_exists !== false);
  const openerId = "chat-open-work";
  const addFolder = () => openAddProjectDialog({
    projects, suggestions, openerId, allowExisting: true, onAdded: onPick,
  });
  if (!available.length) return addFolder();
  const body = openProjectDialog("Where should this task run?", openerId, "chat-input");
  const list = el("div", { class: "task-folders" });
  const empty = el("p", { class: "hint", text: "No projects match.", hidden: true });
  const rows = available.map(p => el("button", {
    class: "task-folder", type: "button", attrs: { "data-project": p.id },
    on: { click: () => { closeProjectDialog(); onPick(p); } },
  }, icon("folder"), el("span", {},
    el("strong", { text: p.name || p.id }),
    el("span", { class: "hint", text: p.folder || "" })), icon("chevron")));
  const search = available.length > 5 ? el("input", {
    class: "input", type: "search", placeholder: "Find a project", attrs: { "aria-label": "Find a project" },
    on: { input: ev => {
      const term = ev.target.value.trim().toLowerCase();
      rows.forEach(row => { row.hidden = !row.textContent.toLowerCase().includes(term); });
      empty.hidden = rows.some(row => !row.hidden);
    } },
  }) : null;
  list.append(...rows, empty);
  const intro = el("p", { class: "hint", text: "Only the draft goes to Work. This chat stays here." });
  const add = el("button", { class: "btn quiet", type: "button", id: "task-add-project",
    on: { click: addFolder } }, icon("plus"), "Add a project");
  body.replaceChildren(...[intro, search, list, add].filter(Boolean));
  focusFirst(body);
}

export function openAddProjectDialog({ suggestions = [], projects = [], openerId = "", fallbackId = "", allowExisting = false, onAdded }) {
  const body = el("div", { class: "proj-add-content" });
  openProjectDialog("Add a project", openerId, fallbackId).replaceChildren(body);
  const addState = {
    body, onAdded,
    existing: new Map((allowExisting && Array.isArray(projects) ? projects : [])
      .filter(p => p.id && p.shown !== false && p.folder_exists !== false)
      .map(p => [p.folder, p])),
    suggestions: Array.isArray(suggestions) ? suggestions : [],
    projectFolders: new Set((Array.isArray(projects) ? projects : []).map((p) => p.folder)),
    error: "", busy: "", paste: "", child: "", creating: false,
    browser: createFolderBrowser({
      onChange: () => {
        if (addState.browser.state.loading) addState.error = "";
        renderAdd(addState);
      },
      onUnauthorized: () => { if (body.closest("dialog[open]")) closeProjectDialog(); },
      getContainer: () => body,
    }),
  };
  addState.browser.load();
}

async function addFolder(addState, folder, label, createChild = "") {
  if (!folder || addState.busy || !addState.body.closest("dialog[open]")) return;
  if (!createChild && addState.existing.has(folder)) {
    closeProjectDialog();
    addState.onAdded?.(addState.existing.get(folder));
    return;
  }
  addState.busy = folder;
  addState.error = "";
  renderAdd(addState);
  try {
    const res = await addProject(folder, "", createChild);
    if (!addState.body.closest("dialog[open]")) return;
    const project = res && res.project;
    addState.busy = "";
    closeProjectDialog();
    announce("Added the project " + (project ? project.name : label || folder) + ".");
    if (addState.onAdded) addState.onAdded(project || null);
  } catch (err) {
    if (!addState.body.closest("dialog[open]")) return;
    addState.busy = "";
    if (err && err.unauthorized) {
      closeProjectDialog();
      return;
    }
    addState.error = err?.code === "outside_home"
      ? addState.browser.state.listing?.windows_project_add
        ? "For folders outside your home, right-click Eva in the Windows tray and choose Add project folder…"
        : "Choose a folder inside the home shown here. A shortcut may point outside it."
      : errorText(err, "Could not add that folder.");
    renderAdd(addState);
    const alert = addState.body.querySelector(".proj-add-error");
    if (alert) {
      alert.tabIndex = -1;
      alert.focus();
    }
  }
}

function renderAdd(addState) {
  const { body, browser: addBrowser } = addState;
  if (!body.closest("dialog[open]")) return;
  const { listing, loading } = addBrowser.state;
  const home = listing ? addBrowser.state.homePath : "";
  const windows = /^[A-Za-z]:[\\/]/.test(home) || home.startsWith("\\\\");
  const off = loading || Boolean(addState.busy);
  const atHome = listing && listing.parent === null;
  // Only surface locations returned by the host. Don't suggest a Windows
  // profile's application data or guess paths for redirected folders.
  const visible = (entry) => {
    const path = entry.path || entry.folder || "";
    if (!home || !path.startsWith(home)) return false;
    const relative = path.slice(home.length);
    if (!relative || (!/[\\/]$/.test(home) && !/^[\\/]/.test(relative))) return false;
    if (atHome && windows && entry.name?.toLowerCase() === "appdata") return false;
    return !windows || !/^[\\/]*appdata(?:[\\/]|$)/i.test(relative);
  };
  const focusWasInside = Boolean(document.activeElement && body.contains(document.activeElement));
  const hadFocusId = focusWasInside ? document.activeElement.id : "";
  clear(body);
  body.append(
    el("p", {
      class: "muted proj-intro",
      text: "Choose a folder on the computer running Eva.",
    }),
  );

  const errText = addState.error || addBrowser.state.error;
  if (errText) {
    const n = notice("danger", errText);
    n.classList.add("proj-add-error");
    body.append(n);
  }

  const suggestions = listing ? addState.suggestions.filter(visible) : [];
  if (suggestions.length) {
    const list = el("div", { class: "proj-suggest-list", attrs: { role: "list" } });
    suggestions.forEach((s, index) => {
      const busy = addState.busy === s.folder;
      list.append(
        el(
          "div",
          { class: "proj-suggest", attrs: { role: "listitem" } },
          el(
            "div",
            { class: "proj-suggest-text" },
            el("span", { class: "proj-name", text: s.name }),
            el("span", { class: "proj-meta", text: shortFolder(s.folder, 44), attrs: { title: s.folder } }),
            el("span", { class: "proj-why", text: WHY_TEXT[s.why] || "Known to Eva" }),
          ),
          el("button", {
            class: "btn sm",
            type: "button",
            id: "proj-suggest-" + index,
            disabled: off,
            text: busy ? "Adding…" : "Add",
            attrs: { "aria-label": "Add " + s.name + " as a project" },
            on: { click: () => addFolder(addState, s.folder, s.name) },
          }),
        ),
      );
    });
    body.append(el("h3", { class: "proj-section-title", text: "Folders Eva already knows" }), list);
  }

  const refresh = el("button", {
    class: "btn sm quiet", type: "button", id: "proj-refresh", disabled: off,
    attrs: { "aria-label": loading ? "Opening folders" : "Refresh folders" },
    on: { click: () => addBrowser.load(atHome ? "" : listing?.path, { focusList: true }) },
  }, icon("refresh"), loading ? "Opening…" : "Refresh");
  body.append(el("div", { class: "proj-browse-head" },
    el("h3", { class: "proj-section-title", text: "Choose a folder" }), refresh,
  ));
  if (!listing) return;
  body.append(el("p", { class: "proj-folder-line" },
    "Browsing ", el("code", { text: home }),
  ), ...addBrowser.render({ disabled: off, visible }));
  if (windows && listing.windows_project_add) {
    body.append(el("details", { class: "proj-folder-line proj-other-drive" },
      el("summary", { text: "On another drive?" }),
      el("p", {}, "On the Windows host, right-click Eva in the tray and choose ",
        el("strong", { text: "Add project folder…" }), " or run ",
        el("code", { text: "eva project add <folder>" }), " in a terminal."),
    ));
  }
  if (atHome && windows && !listing.truncated && Array.isArray(listing.folders) &&
      !listing.folders.some(f => f.name.toLowerCase() === "documents")) {
    body.append(el("p", { class: "proj-folder-line proj-documents-hint" },
      el("strong", { text: "Missing Documents? " }),
      "Look in OneDrive in File Explorer. If this home folder looks unfamiliar, check which Windows account runs Eva.",
    ));
  }
  if (!atHome) {
    const here = addBrowser.currentLabel();
    const existing = addState.existing.get(listing.path);
    const alreadyProject = addState.projectFolders.has(listing.path);
    const addHere = el("button", {
      class: "btn primary proj-add-here",
      type: "button",
      id: "proj-add-here",
      disabled: off || (alreadyProject && !existing),
      text:
        addState.busy === listing.path
          ? "Adding…"
          : existing ? "Open " + existing.name
          : alreadyProject
            ? "“" + here + "” is already a project"
            : "Add “" + here + "” as a project",
      on: { click: () => addFolder(addState, listing.path, here) },
    });
    body.append(el("div", { class: "proj-add-row" }, addHere));
  }

  const create = el("button", {
    class: "btn", type: "button", id: "proj-create", disabled: off,
    text: addState.creating ? "Cancel new folder" : "New folder",
    attrs: { "aria-expanded": String(addState.creating) },
    on: { click: () => {
      addState.creating = !addState.creating;
      addState.error = "";
      renderAdd(addState);
      if (addState.creating) document.getElementById("proj-child-name")?.focus();
    } },
  });
  const row = body.querySelector(".proj-add-row");
  if (row) row.append(create);
  else body.append(el("div", { class: "proj-add-row" }, create));
  if (addState.creating) {
    body.append(el("form", { class: "proj-create-form", on: { submit: (event) => {
      event.preventDefault();
      const child = addState.child.trim();
      if (!off && child) addFolder(addState, listing.path, child, child);
    } } },
      el("label", { attrs: { for: "proj-child-name" }, text: "Create a folder in " + listing.path }),
      el("div", { class: "proj-inline" },
        el("input", { id: "proj-child-name", placeholder: "Folder name", value: addState.child,
          disabled: off, required: true, maxLength: 100, attrs: { autocomplete: "off" },
          on: { input: (event) => { addState.child = event.target.value; } } }),
        el("button", { class: "btn primary", type: "submit", disabled: off,
          text: addState.busy ? "Creating…" : "Create project" }))));
  }

  const pasteInput = el("input", {
    type: "text",
    id: "proj-paste",
    value: addState.paste,
    disabled: off,
    placeholder: home ? home.replace(/[\\/]$/, "") + (windows ? "\\dev\\web-app" : "/dev/web-app") : "Folder path",
    attrs: { autocomplete: "off", spellcheck: "false", "aria-describedby": windows ? "proj-paste-tip" : null },
    on: { input: (ev) => (addState.paste = ev.target.value) },
  });
  body.append(el("h3", { class: "proj-section-title", text: "Or paste a folder path" }));
  if (windows) {
    body.append(
      el("p", {
        id: "proj-paste-tip",
        class: "proj-folder-line",
        text: "In File Explorer, right-click the folder and choose Copy as path. Quotes are optional.",
      }),
    );
  }
  body.append(
    el(
      "form",
      {
        class: "proj-paste",
        on: {
          submit: (ev) => {
            ev.preventDefault();
            if (off) return;
            const pasted = addState.paste.trim();
            const value = windows ? pasted.replace(/^"((?:[A-Za-z]:[\\/]|\\\\)[^"]*)"$/, "$1") : pasted;
            if (value) addFolder(addState, value, value);
          },
        },
      },
      el("label", { class: "sr-only", attrs: { for: "proj-paste" }, text: "Folder path" }),
      pasteInput,
      el("button", { class: "btn", type: "submit", disabled: off, text: "Add" }),
    ),
  );

  // Re-rendering replaces the nodes; keep keyboard focus inside the dialog.
  const again = hadFocusId ? document.getElementById(hadFocusId) : null;
  if (again && !again.disabled) {
    again.focus();
  } else if (focusWasInside) {
    focusFirst(body, "button:not([disabled]), input:not([disabled])");
  }
}

// ------------------------------------------------------------------------------------------------
// Project options: rename, sandbox, switch off or on, remove
// ------------------------------------------------------------------------------------------------

const SANDBOX_EXPLANATION =
  "Agents can then change files only in this project folder and cannot see your SSH keys or other projects. Off by default.";

function sandboxBackendLabel(backend) {
  const clean = String(backend || "").trim().toLowerCase();
  if (clean === "bubblewrap") return "bubblewrap";
  if (clean === "seatbelt") return "Seatbelt";
  return "Unavailable";
}

/** Open the options for one project. `onChanged` runs after a change was saved. */
export function openProjectOptionsDialog({ project, chatCount = 0, sandboxInfo = null, openerId = "", fallbackId = "", onChanged }) {
  if (!project) return;
  const view = {
    confirmRemove: false,
    busy: false,
    sandboxBusy: false,
    error: "",
    name: project.name,
    sandboxEnabled: Boolean(project.sandbox_enabled),
    sandboxInfo: sandboxInfo && typeof sandboxInfo === "object" ? sandboxInfo : null,
    sandboxLoading: !sandboxInfo,
    sandboxUnavailable: false,
  };
  const body = openProjectDialog("Project: " + project.name, openerId, fallbackId);
  const current = () => body.closest("dialog[open]");

  const run = async (work, doneText) => {
    if (!current() || view.busy || view.sandboxBusy) return;
    view.busy = true;
    view.error = "";
    render();
    try {
      await work();
      if (current()) {
        closeProjectDialog();
        if (doneText) announce(doneText);
      }
      if (onChanged) onChanged();
    } catch (err) {
      if (!current()) return;
      view.busy = false;
      if (err && err.unauthorized) {
        closeProjectDialog();
        return;
      }
      view.error = errorText(err, "Could not save that.");
      render();
    }
  };

  const setSandbox = async (next) => {
    if (view.busy || view.sandboxBusy || view.sandboxEnabled === next) return;
    view.sandboxBusy = true;
    view.error = "";
    render();
    try {
      const res = await patchProject(project.id, { sandbox_enabled: next });
      const saved = res && res.project ? Boolean(res.project.sandbox_enabled) : next;
      project.sandbox_enabled = saved;
      if (!current()) return onChanged?.();
      view.sandboxEnabled = saved;
      view.sandboxBusy = false;
      render();
      const btn = document.getElementById(saved ? "proj-sandbox-on" : "proj-sandbox-off");
      if (btn && typeof btn.focus === "function") btn.focus();
      announce(saved ? "Turned sandbox on for " + project.name + "." : "Turned sandbox off for " + project.name + ".");
      if (onChanged) onChanged();
    } catch (err) {
      if (!current()) return;
      view.sandboxBusy = false;
      if (err && err.unauthorized) {
        closeProjectDialog();
        return;
      }
      view.error = errorText(err, "Could not update the sandbox setting.");
      render();
    }
  };

  if (!view.sandboxInfo) {
    fetchLocalPresets()
      .then((res) => {
        if (!current()) return;
        view.sandboxInfo = res && res.sandbox && typeof res.sandbox === "object" ? res.sandbox : null;
        view.sandboxLoading = false;
        if (!view.sandboxInfo) view.sandboxUnavailable = true;
        render();
      })
      .catch((err) => {
        if (!current()) return;
        view.sandboxLoading = false;
        view.sandboxUnavailable = Boolean(!err || err.status === 404);
        render();
      });
  }

  const render = () => {
    if (!current()) return;
    const focusWasInside = Boolean(document.activeElement && body.contains(document.activeElement));
    const hadFocusId = focusWasInside ? document.activeElement.id : "";
    clear(body);
    body.append(
      el(
        "p",
        { class: "proj-folder-line" },
        "Folder: ",
        el("code", { text: project.folder }),
        project.folder_exists === false ? el("span", { class: "chat-proj-warn", text: " This folder is missing." }) : null,
      ),
    );
    if (view.error) body.append(notice("danger", view.error));

    if (view.confirmRemove) {
      const n = Number(project.chats || chatCount || 0);
      body.append(
        el("p", {
          class: "proj-confirm",
          text:
            "Remove the project “" +
            project.name +
            "”? The folder is not touched and its " +
            chatsText(n).replace("no chats", "chats") +
            (n === 1 ? " is" : " are") +
            " kept under No project." + (n ? " Eva clears tool approvals for these chats." : ""),
        }),
        el("p", {
          class: "hint",
          text: "Folder notes and their settings stay with this path. If another project uses it, enabled notes can be recalled there. Manage them in Settings → Memory & Best Practices.",
        }),
        el(
          "div",
          { class: "proj-actions" },
          el("button", {
            class: "btn danger",
            type: "button",
            id: "proj-remove-confirm",
            disabled: view.busy,
            text: view.busy ? "Removing…" : "Remove project",
            on: { click: () => run(() => removeProject(project.id), "Removed the project " + project.name + ". Its folder and chats are kept.") },
          }),
          el("button", {
            class: "btn quiet",
            type: "button",
            text: "Cancel",
            on: {
              click: () => {
                view.confirmRemove = false;
                render();
                focusFirst(body, "#proj-remove");
              },
            },
          }),
        ),
      );
      focusFirst(body, "#proj-remove-confirm");
      return;
    }

    const nameInput = el("input", {
      type: "text",
      id: "proj-rename",
      value: view.name,
      attrs: { autocomplete: "off", maxlength: "80" },
      on: { input: (ev) => (view.name = ev.target.value) },
    });
    body.append(
      el(
        "form",
        {
          class: "proj-rename",
          on: {
            submit: (ev) => {
              ev.preventDefault();
              const next = String(view.name || "").trim();
              if (!next || next === project.name) return;
              run(() => patchProject(project.id, { name: next }), "Renamed the project to " + next + ".");
            },
          },
        },
        el("label", { class: "field-label", attrs: { for: "proj-rename" }, text: "Name" }),
        el("div", { class: "proj-inline" }, nameInput, el("button", { class: "btn", type: "submit", disabled: view.busy || view.sandboxBusy, text: "Save name" })),
      ),
    );

    const sandboxBackendNode = (() => {
      if (view.sandboxInfo) {
        const label = sandboxBackendLabel(view.sandboxInfo.backend);
        if (view.sandboxInfo.available) {
          return el(
            "div",
            { class: "proj-sandbox-backend", id: "proj-sandbox-backend" },
            chip("Available", "ok"),
            el("span", { text: "Backend: " + label }),
          );
        }
        const reason = String(view.sandboxInfo.reason || "").trim();
        return el(
          "div",
          { class: "proj-sandbox-backend", id: "proj-sandbox-backend" },
          chip("Unavailable", "warn"),
          el("span", { text: reason || "Sandbox is unavailable on this computer." }),
        );
      }
      if (view.sandboxLoading) {
        return el("p", { class: "hint proj-sandbox-backend", id: "proj-sandbox-backend", text: "Checking sandbox backend on this computer…" });
      }
      if (view.sandboxUnavailable) {
        return el("p", { class: "hint proj-sandbox-backend", id: "proj-sandbox-backend", text: "This Eva server does not report sandbox backend details yet." });
      }
      return null;
    })();

    body.append(
      el(
        "div",
        { class: "proj-option proj-sandbox-option", id: "proj-sandbox-section" },
        el(
          "div",
          { class: "proj-sandbox-head" },
          el("span", { class: "field-label", id: "proj-sandbox-label", text: "Run Work sessions for this project in a sandbox" }),
          el(
            "div",
            { class: "segmented", attrs: { role: "group", "aria-labelledby": "proj-sandbox-label" } },
            el("button", {
              class: "seg-btn",
              type: "button",
              id: "proj-sandbox-off",
              disabled: view.busy || view.sandboxBusy,
              text: "Off",
              attrs: { "aria-pressed": String(!view.sandboxEnabled), "data-sandbox-choice": "off" },
              on: { click: () => setSandbox(false) },
            }),
            el("button", {
              class: "seg-btn",
              type: "button",
              id: "proj-sandbox-on",
              disabled: view.busy || view.sandboxBusy,
              text: "On",
              attrs: { "aria-pressed": String(view.sandboxEnabled), "data-sandbox-choice": "on" },
              on: { click: () => setSandbox(true) },
            }),
          ),
        ),
        el("p", { class: "hint", text: SANDBOX_EXPLANATION }),
        sandboxBackendNode,
      ),
    );

    const on = project.shown !== false;
    body.append(
      el(
        "div",
        { class: "proj-option" },
        el("button", {
          class: "btn",
          type: "button",
          id: "proj-switch",
          disabled: view.busy || view.sandboxBusy,
          text: on ? "Switch off" : "Switch on",
          on: {
            click: () =>
              run(
                () => patchProject(project.id, { shown: !on }),
                on ? "Switched off " + project.name + "." : "Switched on " + project.name + ".",
              ),
          },
        }),
        el("p", {
          class: "hint",
          text: on
            ? "A switched-off project keeps its chats, folded away at the bottom of the list."
            : "Shows the project and its chats in the list again.",
        }),
      ),
      el(
        "div",
        { class: "proj-option" },
        el("button", {
          class: "btn quiet danger-text",
          type: "button",
          id: "proj-remove",
          disabled: view.busy || view.sandboxBusy,
          text: "Remove project…",
          on: {
            click: () => {
              view.confirmRemove = true;
              render();
            },
          },
        }),
        el("p", { class: "hint", text: "Removing never touches the folder, and the chats are kept." }),
      ),
    );

    const again = hadFocusId ? document.getElementById(hadFocusId) : null;
    if (again && !again.disabled) again.focus();
  };

  render();
  focusFirst(body, "#proj-rename");
}

// ------------------------------------------------------------------------------------------------
// Chat options: rename, move to another project or to none
// ------------------------------------------------------------------------------------------------

/** Open the options for one chat. `onChanged(thread)` runs with the saved chat. */
export function openChatOptionsDialog({ dotId, thread, projects, openerId = "", fallbackId = "", onChanged, save = patchThread }) {
  if (!thread || !thread.id) return;
  const all = Array.isArray(projects) ? projects : [];
  const view = { busy: false, error: "", title: thread.title || "", target: thread.project_id || "" };
  const body = openProjectDialog("Chat: " + (thread.title || "Conversation"), openerId, fallbackId);
  const current = () => body.closest("dialog[open]");

  const run = async (changes, doneText) => {
    if (!current() || view.busy) return;
    view.busy = true;
    view.error = "";
    render();
    try {
      const res = await save(dotId, thread.id, changes);
      if (current()) {
        closeProjectDialog();
        if (doneText) announce(doneText);
      }
      if (onChanged) onChanged((res && (res.thread || res)) || null);
    } catch (err) {
      if (!current()) return;
      view.busy = false;
      if (err && err.unauthorized) {
        closeProjectDialog();
        return;
      }
      view.error = errorText(err, "Could not save that.");
      render();
    }
  };

  const render = () => {
    if (!current()) return;
    clear(body);
    if (view.error) body.append(notice("danger", view.error));
    const titleInput = el("input", {
      type: "text",
      id: "chat-rename",
      value: view.title,
      attrs: { autocomplete: "off", maxlength: "80" },
      on: { input: (ev) => (view.title = ev.target.value) },
    });
    body.append(
      el(
        "form",
        {
          class: "proj-rename",
          on: {
            submit: (ev) => {
              ev.preventDefault();
              const next = String(view.title || "").trim();
              if (!next || next === thread.title) return;
              run({ title: next }, "Renamed the chat.");
            },
          },
        },
        el("label", { class: "field-label", attrs: { for: "chat-rename" }, text: "Name" }),
        el("div", { class: "proj-inline" }, titleInput, el("button", { class: "btn", type: "submit", disabled: view.busy, text: "Save name" })),
      ),
    );
    const select = el(
      "select",
      { id: "chat-move", on: { change: (ev) => (view.target = ev.target.value) } },
      el("option", { value: "", text: "No project", selected: !view.target }),
      all.map((p) =>
        el("option", {
          value: p.id,
          text: p.name + (p.shown === false ? " (switched off)" : ""),
          selected: p.id === view.target,
        }),
      ),
    );
    body.append(
      el(
        "form",
        {
          class: "proj-rename",
          on: {
            submit: (ev) => {
              ev.preventDefault();
              const next = view.target || null;
              if ((next || "") === (thread.project_id || "")) return;
              const name = next ? (all.find((p) => p.id === next) || {}).name : "";
              run({ project_id: next }, next ? "Moved the chat to " + name + "." : "Moved the chat out of its project.");
            },
          },
        },
        el("label", { class: "field-label", attrs: { for: "chat-move" }, text: "Project" }),
        el("div", { class: "proj-inline" }, select, el("button", { class: "btn", type: "submit", disabled: view.busy, text: "Move" })),
        el("p", { class: "hint", text: "Moving this chat changes its working folder and resets its tool approvals." }),
      ),
    );
  };

  render();
  focusFirst(body, "#chat-rename");
}
