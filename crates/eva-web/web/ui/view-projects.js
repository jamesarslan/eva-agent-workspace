// Projects in Chat: chat history grouped by project, the project line above a conversation,
// the Add project dialog with its folder picker, and project and chat actions.

import { addProject, fetchFolders, patchProject, patchThread, removeProject } from "./api.js";
import { announce, clear, el } from "./dom.js";
import { chip, icon, notice } from "./components.js";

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

/** Hide chats whose title does not contain `query`, across every group. */
export function applyHistoryFilter(root, rawQuery) {
  if (!root) return;
  const query = String(rawQuery || "").trim().toLowerCase();
  let visible = 0;
  for (const item of root.querySelectorAll(".chat-thread-item")) {
    const title = String(item.dataset.title || item.textContent || "").toLowerCase();
    const match = !query || title.includes(query);
    item.hidden = !match;
    if (match) visible += 1;
  }
  for (const group of root.querySelectorAll(".proj-group")) {
    const list = group.querySelector(".chat-threads-list");
    const toggle = group.querySelector(".proj-toggle");
    const hasMatch = Boolean(group.querySelector(".chat-thread-item:not([hidden])"));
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
      const hasMatch = Boolean(off.querySelector(".chat-thread-item:not([hidden])"));
      off.hidden = !hasMatch;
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
    placeholder: "Find a chat",
    attrs: { "aria-label": "Find a chat by its title", autocomplete: "off", spellcheck: "false" },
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

function groupHead({ key, idPrefix, title, meta, folder, metaTitle, folded, controlsId, actions = [], onToggle }) {
  const toggle = el(
    "button",
    {
      class: "proj-toggle",
      type: "button",
      attrs: { "aria-expanded": String(!folded), "aria-controls": controlsId, "data-group-key": key },
      on: { click: onToggle },
    },
    el("span", { class: "proj-chevron", attrs: { "aria-hidden": "true" }, text: "▸" }),
    el(
      "span",
      { class: "proj-head-text" },
      el("span", { class: "proj-name", text: title }),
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
    attrs: { "data-group": key, "data-folded": String(folded), "aria-labelledby": idPrefix + "-head-" + safeId(key) },
  });
  const list = el("div", {
    class: "chat-threads-list",
    id: listId,
    hidden: folded,
    attrs: { role: "list", "aria-label": "Chats in " + title },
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
    return buildGroup({
      key: p.id,
      idPrefix,
      title: p.name,
      meta: metaBits.join(" · "),
      folder: shortFolder(p.folder, 30),
      metaTitle: p.folder,
      items,
      foldedByDefault: switchedOff,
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

  root.append(el("p", { class: "chat-threads-empty chat-history-nomatch", hidden: true, text: "No chat has that in its title." }));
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
    row.append(el("span", { class: "chat-proj-none", text: "No project" }));
  }
  if (onChatActions && thread.id !== "__default__") {
    row.append(
      el("button", {
        class: "btn sm quiet chat-proj-actions",
        type: "button",
        id: "chat-actions-btn",
        text: "Rename or move",
        attrs: { "aria-haspopup": "dialog" },
        on: { click: () => onChatActions(thread, "chat-actions-btn") },
      }),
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
  const body = document.getElementById(DIALOG_ID + "-body");
  if (!dlg.open) dlg.showModal();
  return body;
}

function closeProjectDialog() {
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

const addState = {
  suggestions: [],
  listing: null,
  homePath: "",
  loading: false,
  error: "",
  busy: "",
  paste: "",
  projectFolders: new Set(),
  onAdded: null,
};

/**
 * Open the Add project dialog: folders Eva already knows first (one tap each), then a folder
 * picker, then a field for pasting a path.
 */
export function openAddProjectDialog({ suggestions = [], projects = [], openerId = "", fallbackId = "", onAdded }) {
  addState.suggestions = Array.isArray(suggestions) ? suggestions : [];
  addState.projectFolders = new Set((Array.isArray(projects) ? projects : []).map((p) => p.folder));
  addState.error = "";
  addState.busy = "";
  addState.paste = "";
  addState.onAdded = onAdded;
  openProjectDialog("Add a project", openerId, fallbackId);
  renderAdd();
  focusFirst(document.getElementById(DIALOG_ID + "-body"), ".proj-suggest button, .proj-folder-item, button");
  loadFolders(addState.listing && addState.listing.path ? addState.listing.path : "");
}

async function loadFolders(path, { focusList = false } = {}) {
  addState.loading = true;
  addState.error = "";
  renderAdd();
  try {
    const listing = await fetchFolders(path);
    addState.listing = listing;
    if (listing && listing.parent === null) addState.homePath = listing.path;
  } catch (err) {
    if (err && err.unauthorized) {
      closeProjectDialog();
      return;
    }
    if (path) {
      // The folder may be gone: go back to the home folder.
      addState.error = errorText(err, "Could not open that folder.");
      addState.listing = null;
      addState.loading = false;
      try {
        const home = await fetchFolders("");
        addState.listing = home;
        addState.homePath = home.path;
      } catch (_err) {
        // Keep the error above.
      }
    } else {
      addState.error = errorText(err, "Could not list your folders.");
    }
  } finally {
    addState.loading = false;
    renderAdd();
    if (focusList) {
      const body = document.getElementById(DIALOG_ID + "-body");
      focusFirst(body, ".proj-folder-item, .proj-crumb[aria-current]");
    }
  }
}

async function addFolder(folder, label) {
  if (!folder || addState.busy) return;
  addState.busy = folder;
  addState.error = "";
  renderAdd();
  try {
    const res = await addProject(folder);
    const project = res && res.project;
    addState.busy = "";
    closeProjectDialog();
    announce("Added the project " + (project ? project.name : label || folder) + ".");
    if (addState.onAdded) addState.onAdded(project || null);
  } catch (err) {
    addState.busy = "";
    if (err && err.unauthorized) {
      closeProjectDialog();
      return;
    }
    addState.error = errorText(err, "Could not add that folder.");
    renderAdd();
    const alert = document.querySelector("#" + DIALOG_ID + " .proj-add-error");
    if (alert) alert.scrollIntoView({ block: "nearest" });
  }
}

function crumbsFor(path, homePath) {
  if (!homePath || !path.startsWith(homePath)) return [{ label: "Home", path: homePath || path }];
  const rest = path.slice(homePath.length).split(/[\\/]+/).filter(Boolean);
  const crumbs = [{ label: "Home", path: homePath }];
  let acc = homePath;
  const sep = homePath.includes("\\") && !homePath.includes("/") ? "\\" : "/";
  for (const part of rest) {
    acc = acc.endsWith(sep) ? acc + part : acc + sep + part;
    crumbs.push({ label: part, path: acc });
  }
  return crumbs;
}

function folderListKeys(ev) {
  const items = Array.from(ev.currentTarget.querySelectorAll(".proj-folder-item"));
  const idx = items.indexOf(document.activeElement);
  let next = -1;
  if (ev.key === "ArrowDown") next = Math.min(items.length - 1, idx + 1);
  else if (ev.key === "ArrowUp") next = Math.max(0, idx - 1);
  else if (ev.key === "Home") next = 0;
  else if (ev.key === "End") next = items.length - 1;
  else if ((ev.key === "ArrowLeft" || ev.key === "Backspace") && addState.listing && addState.listing.parent) {
    ev.preventDefault();
    loadFolders(addState.listing.parent, { focusList: true });
    return;
  }
  if (next >= 0 && items[next]) {
    ev.preventDefault();
    items[next].focus();
  }
}

function renderAdd() {
  const body = document.getElementById(DIALOG_ID + "-body");
  if (!body) return;
  const focusWasInside = Boolean(document.activeElement && body.contains(document.activeElement));
  const hadFocusId = focusWasInside ? document.activeElement.id : "";
  clear(body);
  body.append(
    el("p", {
      class: "muted proj-intro",
      text: "A project is a folder on the computer Eva runs on. A chat in a project works in that folder.",
    }),
  );

  if (addState.error) {
    const n = notice("danger", addState.error);
    n.classList.add("proj-add-error");
    body.append(n);
  }

  if (addState.suggestions.length) {
    const list = el("div", { class: "proj-suggest-list", attrs: { role: "list" } });
    addState.suggestions.forEach((s, index) => {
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
            disabled: Boolean(addState.busy),
            text: busy ? "Adding…" : "Add",
            attrs: { "aria-label": "Add " + s.name + " as a project" },
            on: { click: () => addFolder(s.folder, s.name) },
          }),
        ),
      );
    });
    body.append(el("h3", { class: "proj-section-title", text: "Folders Eva already knows" }), list);
  }

  body.append(el("h3", { class: "proj-section-title", text: "Choose a folder" }));
  const listing = addState.listing;
  if (!listing) {
    body.append(el("p", { class: "muted", text: addState.loading ? "Opening your home folder…" : "" }));
  } else {
    const crumbs = crumbsFor(listing.path, addState.homePath);
    const nav = el("nav", { class: "proj-crumbs", attrs: { "aria-label": "Folder path" } });
    crumbs.forEach((c, i) => {
      const last = i === crumbs.length - 1;
      if (i > 0) nav.append(el("span", { class: "proj-crumb-sep", attrs: { "aria-hidden": "true" }, text: "/" }));
      nav.append(
        el("button", {
          class: "proj-crumb",
          type: "button",
          id: "proj-crumb-" + i,
          text: c.label,
          attrs: last ? { "aria-current": "location" } : {},
          disabled: addState.loading,
          on: { click: () => !last && loadFolders(c.path, { focusList: true }) },
        }),
      );
    });
    body.append(nav);

    const folders = Array.isArray(listing.folders) ? listing.folders : [];
    const list = el("div", {
      class: "proj-folder-list",
      attrs: { role: "list", "aria-label": "Folders in " + (crumbs[crumbs.length - 1] || {}).label, "aria-busy": String(addState.loading) },
      on: { keydown: folderListKeys },
    });
    if (!folders.length) {
      list.append(el("p", { class: "muted proj-folder-empty", text: addState.loading ? "Opening…" : "No folders here." }));
    }
    folders.forEach((f, i) => {
      list.append(
        el(
          "div",
          { attrs: { role: "listitem" } },
          el(
            "button",
            {
              class: "proj-folder-item",
              type: "button",
              id: "proj-folder-" + i,
              disabled: addState.loading,
              attrs: { "aria-label": f.name + (f.is_repo ? ", code" : "") + (f.is_project ? ", already a project" : "") + ". Open" },
              on: { click: () => loadFolders(f.path, { focusList: true }) },
            },
            el("span", { class: "proj-folder-name", text: f.name }),
            f.is_repo ? chip("code") : null,
            f.is_project ? chip("project", "accent") : null,
            el("span", { class: "proj-chevron", attrs: { "aria-hidden": "true" }, text: "▸" }),
          ),
        ),
      );
    });
    body.append(list);
    if (listing.truncated) {
      body.append(el("p", { class: "hint", text: "Only the first 500 folders are listed. Paste a path below to reach others." }));
    }

    const atHome = !listing.parent;
    const here = (crumbs[crumbs.length - 1] || {}).label || "";
    const alreadyProject = addState.projectFolders.has(listing.path);
    const addHere = el("button", {
      class: "btn primary proj-add-here",
      type: "button",
      id: "proj-add-here",
      disabled: atHome || addState.loading || Boolean(addState.busy) || alreadyProject,
      text:
        addState.busy === listing.path
          ? "Adding…"
          : atHome
            ? "Open a folder to add it"
            : alreadyProject
              ? "“" + here + "” is already a project"
              : "Add “" + here + "” as a project",
      on: { click: () => addFolder(listing.path, here) },
    });
    body.append(el("div", { class: "proj-add-row" }, addHere));
  }

  const pasteInput = el("input", {
    type: "text",
    id: "proj-paste",
    value: addState.paste,
    placeholder: "/home/dev/web-app",
    attrs: { autocomplete: "off", spellcheck: "false" },
    on: { input: (ev) => (addState.paste = ev.target.value) },
  });
  body.append(
    el("h3", { class: "proj-section-title", text: "Or paste a folder path" }),
    el(
      "form",
      {
        class: "proj-paste",
        on: {
          submit: (ev) => {
            ev.preventDefault();
            const value = String(addState.paste || "").trim();
            if (value) addFolder(value, value);
          },
        },
      },
      el("label", { class: "sr-only", attrs: { for: "proj-paste" }, text: "Folder path" }),
      pasteInput,
      el("button", { class: "btn", type: "submit", disabled: Boolean(addState.busy), text: "Add" }),
    ),
  );

  // Re-rendering replaces the nodes; keep keyboard focus inside the dialog.
  const again = hadFocusId ? document.getElementById(hadFocusId) : null;
  if (again && !again.disabled) {
    again.focus();
  } else if (focusWasInside) {
    focusFirst(body, ".proj-suggest button:not([disabled]), .proj-folder-item, .proj-crumb, input");
  }
}

// ------------------------------------------------------------------------------------------------
// Project options: rename, switch off or on, remove
// ------------------------------------------------------------------------------------------------

/** Open the options for one project. `onChanged` runs after a change was saved. */
export function openProjectOptionsDialog({ project, chatCount = 0, openerId = "", fallbackId = "", onChanged }) {
  if (!project) return;
  const view = { confirmRemove: false, busy: false, error: "", name: project.name };
  openProjectDialog("Project: " + project.name, openerId, fallbackId);

  const run = async (work, doneText) => {
    view.busy = true;
    view.error = "";
    render();
    try {
      await work();
      closeProjectDialog();
      if (doneText) announce(doneText);
      if (onChanged) onChanged();
    } catch (err) {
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
    const body = document.getElementById(DIALOG_ID + "-body");
    if (!body) return;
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
            " kept; " +
            (n === 1 ? "it shows" : "they show") +
            " under No project.",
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
                focusFirst(document.getElementById(DIALOG_ID + "-body"), "#proj-remove");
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
        el("div", { class: "proj-inline" }, nameInput, el("button", { class: "btn", type: "submit", disabled: view.busy, text: "Save name" })),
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
          disabled: view.busy,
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
          disabled: view.busy,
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
  };

  render();
  focusFirst(document.getElementById(DIALOG_ID + "-body"), "#proj-rename");
}

// ------------------------------------------------------------------------------------------------
// Chat options: rename, move to another project or to none
// ------------------------------------------------------------------------------------------------

/** Open the options for one chat. `onChanged(thread)` runs with the saved chat. */
export function openChatOptionsDialog({ dotId, thread, projects, openerId = "", fallbackId = "", onChanged }) {
  if (!thread || !thread.id) return;
  const all = Array.isArray(projects) ? projects : [];
  const view = { busy: false, error: "", title: thread.title || "", target: thread.project_id || "" };
  openProjectDialog("Chat: " + (thread.title || "Conversation"), openerId, fallbackId);

  const run = async (changes, doneText) => {
    view.busy = true;
    view.error = "";
    render();
    try {
      const res = await patchThread(dotId, thread.id, changes);
      closeProjectDialog();
      if (doneText) announce(doneText);
      if (onChanged) onChanged((res && (res.thread || res)) || null);
    } catch (err) {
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
    const body = document.getElementById(DIALOG_ID + "-body");
    if (!body) return;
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
        el("p", { class: "hint", text: "The chat's next answers work in the folder of the project you choose." }),
      ),
    );
  };

  render();
  focusFirst(document.getElementById(DIALOG_ID + "-body"), "#chat-rename");
}
