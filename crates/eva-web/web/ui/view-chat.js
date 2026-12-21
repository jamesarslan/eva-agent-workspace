// Chat start page: attention strip, top approvals, streaming conversation, folded activity steps, and earlier chats panel.
import { reviewSuggestions } from "./agent-suggestions.js";

import {
  announce,
  clear,
  el,
  formatClockTime,
  formatDateTime,
  formatDuration,
  friendlyWorkerName,
  isHeldBack,
  needsAttention,
  runGuardReview,
  runPaused,
  runWantsReply,
} from "./dom.js";
import {
  chatSignIn, checkedSignIn, connectionSummary, directChatAccounts, formatOmpProviderLabel, hasSignIns,
  modelConnectionPicker, ompModelOptions, shortModelDisplay, signIns, usesSignIns,
} from "./model-connections.js";
import { isSettingsCommand } from "./settings-guide.js";
import { templateQuery, withTemplates } from "./template-picker.js";
import { desktopChatPanel, isDesktopCommand } from "./plugin-desktop.js";
import { attachPastedSecretGuard, guardSavedText } from "./secrets.js";
import {
  buildQuestionBatchCard,
  chip,
  commandBox,
  customSelect,
  empty,
  formatQuestionBatchAnswers,
  icon,
  initQuestionDraft,
  mark,
  notice,
  skeleton,
} from "./components.js";

const PINNED_CHATS_KEY = "eva.chat.pinned";

function readPinnedChats() {
  try {
    const raw = globalThis.localStorage ? globalThis.localStorage.getItem(PINNED_CHATS_KEY) : "";
    const parsed = raw ? JSON.parse(raw) : [];
    return new Set(Array.isArray(parsed) ? parsed.map(String) : []);
  } catch (_err) {
    return new Set();
  }
}

function togglePinnedChat(pins, threadId) {
  const id = String(threadId || "");
  if (!id) return;
  if (pins.has(id)) pins.delete(id);
  else pins.add(id);
  try {
    globalThis.localStorage.setItem(PINNED_CHATS_KEY, JSON.stringify([...pins]));
  } catch {
    announce("Pins will only last until you leave this page.");
  }
}

export { buildQuestionBatchCard, formatQuestionBatchAnswers, initQuestionDraft };
import {
  fetchArtifactDataUrl,
  getCachedArtifactDataUrl,
  triggerArtifactDownload,
} from "./api.js";
import { artifactFilenameFromUrl, renderMarkdown } from "./markdown.js";
import {
  FILTER_MIN_CHATS,
  applyHistoryFilter,
  buildChatProjectBar,
  buildHistoryFilter,
  buildProjectHistory,
} from "./view-projects.js";
import { runAgentChoices, runFolderChoices } from "./view-runs.js";

export const DEFAULT_THREAD_ID = "__default__";

export const STARTER_FLOWS = [
  {
    id: "render-3d-scene",
    title: "Render a 3D scene",
    description: "Build and render a 3D scene in Blender and preview the image right in chat.",
    mode: "freeform",
    modeLabel: "Freeform",
    prompt:
      "Build and render a 3D scene of a sunlit desk with a coffee mug and lamp in Blender, then show me the rendered image.",
  },
  {
    id: "plan-with-choices",
    title: "Plan with choices",
    description: "Explore the workspace and ask clear multiple-choice questions before making edits.",
    mode: "plan",
    modeLabel: "Plan",
    prompt:
      "Help me plan the next improvement for this workspace. Ask me a few quick multiple-choice questions to align on scope and priorities first.",
  },
  {
    id: "run-freeform-task",
    title: "Run a Freeform task",
    description: "Work autonomously with all connected tools to investigate and finish a goal.",
    mode: "freeform",
    modeLabel: "Freeform",
    prompt:
      "Check the workspace health, recent runs, and anything waiting for my attention, then give me a clear summary with recommended next steps.",
  },
  {
    id: "inspect-plugins",
    title: "Inspect connected plugins",
    description: "See which connected tools and accounts are ready to use right now.",
    mode: "chat",
    modeLabel: "Chat",
    prompt:
      "Which connected plugins and accounts are ready right now, and what tasks can we run with them?",
  },
];

const QUICK_LINKS = [
  ["today", "Inbox", "#/today"],
  ["work", "Sessions", "#/work"],
  ["templates", "Templates", "#/templates"],
  ["watch", "Watch demo", "#/watch-factory?demo=1"],
];

export function buildReadinessStrip({
  id = "chat-readiness-strip",
  lanesData = null,
  lanesUnavailable = false,
  harnessSettings = null,
  pluginsData = null,
} = {}) {
  const items = [];

  // Models readiness
  const lanes = !lanesUnavailable && Array.isArray(lanesData && lanesData.lanes) ? lanesData.lanes : null;
  if (lanes) {
    const readyModels = lanes.filter((l) => l && l.enabled !== false && l.reachable === true).length;
    items.push({
      id: "models",
      href: "#/models",
      label: readyModels > 0 ? readyModels + (readyModels === 1 ? " model ready" : " models ready") : "No model ready",
      state: readyModels > 0 ? "ok" : "warn",
    });
  } else {
    items.push({ id: "models", href: "#/models", label: "Models", state: "idle" });
  }

  // Connected agents readiness
  const availAgents =
    harnessSettings && Array.isArray(harnessSettings.available_agents)
      ? harnessSettings.available_agents
      : null;
  if (availAgents) {
    const connected = availAgents.filter((a) => a && a.available === true).length;
    items.push({
      id: "agents",
      href: "#/settings",
      label: connected + (connected === 1 ? " agent installed" : " agents installed"),
      state: connected > 0 ? "ok" : "idle",
    });
  } else {
    items.push({ id: "agents", href: "#/settings", label: "Connected agents", state: "idle" });
  }

  // Plugins readiness
  const pluginsList =
    pluginsData && Array.isArray(pluginsData.plugins) ? pluginsData.plugins : null;
  if (pluginsList) {
    const connectedPlugins = pluginsList.filter(
      (p) =>
        p &&
        (p.status === "connected" ||
          p.ready === true ||
          (Array.isArray(p.accounts) && p.accounts.length > 0)),
    ).length;
    items.push({
      id: "plugins",
      href: "#/plugins",
      label: connectedPlugins + (connectedPlugins === 1 ? " plugin connected" : " plugins connected"),
      state: connectedPlugins > 0 ? "ok" : "idle",
    });
  } else {
    items.push({ id: "plugins", href: "#/plugins", label: "Plugins", state: "idle" });
  }

  // Web Terminal
  items.push({ id: "terminal", href: "#/terminal", label: "Web Terminal", state: "accent" });

  return el(
    "div",
    {
      class: "readiness-strip",
      id,
      attrs: { role: "region", "aria-label": "Workspace readiness" },
    },
    items.map((item) =>
      el(
        "a",
        {
          class: "readiness-chip is-" + item.state,
          href: item.href,
          attrs: { "data-readiness-item": item.id },
        },
        el("span", {
          class: "readiness-chip-dot is-" + item.state,
          attrs: { "aria-hidden": "true" },
        }),
        el("span", { text: item.label }),
      ),
    ),
  );
}

export function buildStarterCards({ id = "chat-starter-cards", onPickStarterFlow = null } = {}) {
  return el(
    "div",
    {
      class: "starter-grid",
      id,
      attrs: { role: "group", "aria-label": "Starter flows" },
    },
    STARTER_FLOWS.map((flow) =>
      el(
        "button",
        {
          class: "starter-card",
          type: "button",
          attrs: {
            "data-starter-id": flow.id,
            "data-starter-mode": flow.mode,
          },
          on: {
            click: () => {
              if (onPickStarterFlow) onPickStarterFlow(flow);
            },
          },
        },
        el(
          "div",
          { class: "starter-card-head" },
          el("span", { class: "starter-card-title", text: flow.title }),
          chip(flow.modeLabel, flow.mode === "freeform" ? "accent" : ""),
        ),
        el("span", { class: "starter-card-desc", text: flow.description }),
      ),
    ),
  );
}

// --- CSP-safe inline artifact hydration, lightbox dialog & authenticated downloads ---

function setFigureState(img, nextState, statusText = "") {
  const figure =
    typeof img.closest === "function" ? img.closest(".chat-artifact-figure") : null;
  if (!figure) return;
  figure.setAttribute("data-artifact-state", nextState);
  const statusEl =
    typeof figure.querySelector === "function"
      ? figure.querySelector(".chat-artifact-status")
      : null;
  if (statusEl && statusText) {
    statusEl.textContent = statusText;
  }
}

export function hydrateArtifactImages(container) {
  if (!container || typeof container.querySelectorAll !== "function") return;
  const imgs = container.querySelectorAll("img[data-artifact-src]");
  for (const img of imgs) {
    const src = img.getAttribute("data-artifact-src") || "";
    if (!src.startsWith("/api/files/artifact?")) continue;
    if (img.getAttribute("data-artifact-hydrated") === src) {
      setFigureState(img, "ready");
      continue;
    }
    const cached = getCachedArtifactDataUrl(src);
    if (cached) {
      img.src = cached;
      img.setAttribute("data-artifact-hydrated", src);
      if (typeof img.removeAttribute === "function") img.removeAttribute("data-artifact-loading");
      setFigureState(img, "ready");
      continue;
    }
    if (img.getAttribute("data-artifact-loading") === src) continue;
    img.setAttribute("data-artifact-loading", src);
    setFigureState(img, "loading", "Loading image…");

    fetchArtifactDataUrl(src)
      .then(({ dataUrl }) => {
        if (img.getAttribute("data-artifact-src") !== src) return;
        img.src = dataUrl;
        img.setAttribute("data-artifact-hydrated", src);
        if (typeof img.removeAttribute === "function") img.removeAttribute("data-artifact-loading");
        setFigureState(img, "ready");
      })
      .catch(() => {
        if (img.getAttribute("data-artifact-src") !== src) return;
        if (typeof img.removeAttribute === "function") img.removeAttribute("data-artifact-loading");
        setFigureState(img, "error", "Could not load image.");
      });
  }
}

function ensureChatLightboxDialog() {
  let dialog =
    typeof document.getElementById === "function" ? document.getElementById("chat-lightbox") : null;
  if (dialog) return dialog;

  const closeBtn = el(
    "button",
    {
      class: "btn icon sm quiet",
      type: "button",
      id: "chat-lightbox-close",
      attrs: { "aria-label": "Close image preview" },
      on: {
        click: () => {
          if (typeof dialog.close === "function" && dialog.open) dialog.close();
          else if (typeof dialog.removeAttribute === "function") dialog.removeAttribute("open");
        },
      },
    },
    icon("close"),
  );

  const dlBtn = el("button", {
    class: "btn sm",
    type: "button",
    id: "chat-lightbox-download",
    text: "Download",
    on: {
      click: () => {
        const url = dlBtn.getAttribute("data-artifact-download") || "";
        const name = dlBtn.getAttribute("data-artifact-filename") || "download";
        if (!url) return;
        dlBtn.disabled = true;
        dlBtn.textContent = "Downloading…";
        triggerArtifactDownload(url, name)
          .catch(() => {
            const st = document.getElementById("chat-lightbox-status");
            if (st) {
              st.hidden = false;
              st.textContent = "Could not download file.";
            }
          })
          .finally(() => {
            dlBtn.disabled = false;
            dlBtn.textContent = "Download";
          });
      },
    },
  });

  dialog = el(
    "dialog",
    {
      class: "dialog chat-lightbox",
      id: "chat-lightbox",
      attrs: { "aria-labelledby": "chat-lightbox-caption" },
      on: {
        click: (ev) => {
          if (ev.target === dialog) {
            if (typeof dialog.close === "function" && dialog.open) dialog.close();
            else if (typeof dialog.removeAttribute === "function") dialog.removeAttribute("open");
          }
        },
      },
    },
    el(
      "div",
      { class: "dialog-head chat-lightbox-head" },
      el("h2", { class: "dialog-title chat-lightbox-caption", id: "chat-lightbox-caption", text: "Image preview" }),
      el("div", { class: "chat-lightbox-actions" }, dlBtn, closeBtn),
    ),
    el(
      "div",
      { class: "dialog-body chat-lightbox-body" },
      el("p", {
        class: "chat-lightbox-status",
        id: "chat-lightbox-status",
        hidden: true,
        text: "Loading image…",
      }),
      el("img", {
        class: "chat-lightbox-img",
        id: "chat-lightbox-img",
        attrs: { alt: "Full-resolution image preview" },
      }),
    ),
  );

  if (document.body && typeof document.body.append === "function") {
    document.body.append(dialog);
  }
  return dialog;
}

export function openChatLightbox({ artifactUrl = "", dataUrl = "", caption = "", filename = "" } = {}) {
  const dialog = ensureChatLightboxDialog();
  if (!dialog) return;

  const cleanCaption = String(caption || "").trim() || filename || artifactFilenameFromUrl(artifactUrl) || "Image preview";
  const cleanFilename = String(filename || "").trim() || artifactFilenameFromUrl(artifactUrl) || "image.png";

  const capEl = document.getElementById("chat-lightbox-caption");
  const dlBtn = document.getElementById("chat-lightbox-download");
  const imgEl = document.getElementById("chat-lightbox-img");
  const statusEl = document.getElementById("chat-lightbox-status");

  if (capEl) capEl.textContent = cleanCaption;
  if (dlBtn) {
    dlBtn.setAttribute("data-artifact-download", artifactUrl);
    dlBtn.setAttribute("data-artifact-filename", cleanFilename);
  }

  const readyDataUrl =
    (typeof dataUrl === "string" && dataUrl.startsWith("data:") ? dataUrl : "") ||
    getCachedArtifactDataUrl(artifactUrl);

  if (imgEl) {
    imgEl.setAttribute("alt", cleanCaption);
    if (readyDataUrl) {
      imgEl.src = readyDataUrl;
      imgEl.hidden = false;
      if (statusEl) statusEl.hidden = true;
    } else {
      imgEl.hidden = true;
      if (statusEl) {
        statusEl.hidden = false;
        statusEl.textContent = "Loading image…";
      }
      if (artifactUrl) {
        fetchArtifactDataUrl(artifactUrl)
          .then(({ dataUrl: fetched }) => {
            imgEl.src = fetched;
            imgEl.hidden = false;
            if (statusEl) statusEl.hidden = true;
          })
          .catch(() => {
            if (statusEl) {
              statusEl.hidden = false;
              statusEl.textContent = "Could not load full-resolution image.";
            }
          });
      }
    }
  }

  if (typeof dialog.showModal === "function") {
    if (!dialog.open) dialog.showModal();
  } else {
    dialog.setAttribute("open", "");
  }
}

export function handleArtifactClick(ev) {
  const target = ev && ev.target;
  if (!target || typeof target.closest !== "function") return;

  const dlEl = target.closest("[data-artifact-download]");
  if (dlEl) {
    ev.preventDefault();
    const url = dlEl.getAttribute("data-artifact-download") || "";
    const filename = dlEl.getAttribute("data-artifact-filename") || artifactFilenameFromUrl(url);
    if (!url) return;
    if (dlEl.getAttribute("data-downloading") === "1") return;
    dlEl.setAttribute("data-downloading", "1");
    triggerArtifactDownload(url, filename)
      .catch(() => {
        // Error state already surfaced via connection handler when applicable.
      })
      .finally(() => {
        if (typeof dlEl.removeAttribute === "function") dlEl.removeAttribute("data-downloading");
      });
    return;
  }

  const zoomBtn = target.closest(".chat-artifact-img-btn");
  if (zoomBtn) {
    ev.preventDefault();
    const img =
      typeof zoomBtn.querySelector === "function" ? zoomBtn.querySelector("img.chat-artifact-img") : null;
    const artifactUrl =
      zoomBtn.getAttribute("data-artifact-zoom") ||
      (img && img.getAttribute("data-artifact-src")) ||
      "";
    const dataUrl = img && typeof img.src === "string" && img.src.startsWith("data:") ? img.src : "";
    const caption =
      zoomBtn.getAttribute("data-artifact-caption") || (img && img.getAttribute("alt")) || "";
    const filename =
      zoomBtn.getAttribute("data-artifact-filename") || artifactFilenameFromUrl(artifactUrl);
    if (artifactUrl || dataUrl) {
      openChatLightbox({ artifactUrl, dataUrl, caption, filename });
    }
  }
}

// The thread list belongs to this window. Persist a user's preferred width
// but clamp it again whenever the available space changes.
function chatDivider(layout) {
  const key = "eva.chat.sidebarWidth";
  const min = 224;
  const max = 480;
  const fluid = globalThis.CSS?.supports?.("width", "attr(data-pane px, 280px)");
  let dragging = false;
  const separator = el("div", {
    class: "chat-divider",
    attrs: { role: "separator", tabindex: "0", "aria-label": "Chat sidebar width",
      "aria-orientation": "vertical", "aria-valuemin": String(min), "aria-valuemax": String(max),
      title: "Drag to resize. Double-click to reset. Arrow keys adjust width." },
  });
  const sidebar = () => layout.querySelector(".chat-sidebar");
  const width = () => Math.round(sidebar()?.getBoundingClientRect().width || 280);
  const clamp = value => Math.max(min, Math.min(max, Math.round(value)));
  const set = (value, save) => {
    const next = clamp(fluid ? value : Math.round(value / 32) * 32);
    if (value) layout.setAttribute("data-pane", String(next));
    else layout.removeAttribute("data-pane");
    const limit = Math.min(max, Math.round((layout.clientWidth || 1500) * .32));
    separator.setAttribute("aria-valuemax", String(limit));
    separator.setAttribute("aria-valuenow", String(value ? Math.min(next, limit) : width()));
    if (save) {
      try {
        if (value) localStorage.setItem(key, String(next));
        else localStorage.removeItem(key);
      } catch { /* storage disabled */ }
    }
  };
  let saved = 0;
  try { saved = Number(globalThis.localStorage?.getItem(key)); } catch { /* storage disabled */ }
  if (Number.isFinite(saved) && saved > 0) set(saved, false);
  else separator.setAttribute("aria-valuenow", String(clamp((globalThis.innerWidth || 1440) * .17)));
  separator.addEventListener("pointerdown", event => {
    if (event.button !== 0 || !event.isPrimary) return;
    dragging = true;
    separator.setPointerCapture(event.pointerId);
    separator.classList.add("is-dragging");
    event.preventDefault();
  });
  separator.addEventListener("pointermove", event => {
    if (dragging && separator.hasPointerCapture(event.pointerId)) {
      set(event.clientX - layout.getBoundingClientRect().left, false);
    }
  });
  separator.addEventListener("lostpointercapture", () => {
    if (dragging) set(width(), true);
    dragging = false;
    separator.classList.remove("is-dragging");
  });
  separator.addEventListener("dblclick", () => set(0, true));
  separator.addEventListener("keydown", event => {
    const change = event.shiftKey ? 64 : fluid ? 12 : 32;
    const target = { ArrowLeft: width() - change, ArrowRight: width() + change, Home: min, End: max, Enter: 0 }[event.key];
    if (target === undefined) return;
    event.preventDefault();
    set(target, true);
  });
  return separator;
}

function isOrchestratorDot(dot) {
  if (!dot) return true;
  return String(dot.capability || "").toLowerCase() === "orchestrator" || dot.id === "eva";
}

function dotDescription(dot) {
  if (!dot) return "";
  if (dot.role && dot.role.trim()) return dot.role.trim();
  switch (String(dot.capability || "").toLowerCase()) {
    case "orchestrator":
      return "Coordinates your runs, approvals, and everyday questions.";
    case "worktree_write":
      return "Plans and writes code changes in an isolated worktree.";
    case "draft_only":
      return "Drafts replies and notes without sending or editing code.";
    case "read_only":
      return "Reads files and status without making changes.";
    default:
      return "";
  }
}

export function buildThreadsPanelContent({
  dots,
  activeDotId,
  threads,
  hasDefaultMessages = false,
  activeThreadId,
  newDraft = false,
  creatingThread,
  onSelectDot,
  onSelectThread,
  onNewThread,
  onOpenBringChat,
  // Projects (null when the daemon has no projects): history grouped by project.
  projects = null,
  threadsHasMore = false,
  historyFilter = "",
  idPrefix = "side",
  onHistoryFilter,
  onAddProject,
  onNewChatIn,
  draftHistory = null,
  onProjectActions,
  onFocusProject,
}) {
  const frag = document.createDocumentFragment();
  const enabledDots = Array.isArray(dots) ? dots.filter((d) => d && d.enabled !== false) : [];
  const activeDot =
    enabledDots.find((d) => d.id === activeDotId) ||
    enabledDots[0] || { id: activeDotId || "eva", name: "Eva", role: "" };

  // The assistant owns this history. The agent and account for a message
  // are chosen in the composer, independently of this list.
  const dotsToShow = enabledDots.length ? enabledDots : [activeDot];
  const canSwitch = dotsToShow.length > 1;
  const agentSection = el(canSwitch ? "details" : "div", {
    class: "chat-agent-box",
    attrs: { "data-assistant": activeDot.id },
  }, el(canSwitch ? "summary" : "div", { class: "chat-assistant-current" },
    el("span", { class: "chat-sidebar-label", text: "Assistant" }),
    el("span", { class: "chat-agent-name", text: activeDot.name || activeDot.id }),
    canSwitch ? icon("chevron") : null));
  const agentList = el("div", {
    class: "chat-agent-list",
    attrs: { role: "group", "aria-label": "Choose an assistant" },
  });
  for (const d of dotsToShow) {
    const isSelected = d.id === activeDot.id;
    const roleText = dotDescription(d);
    agentList.append(
      el(
        "button",
        {
          class: "chat-agent-item" + (isSelected ? " is-active" : ""),
          title: isSelected ? "" : roleText,
          type: "button",
          attrs: {
            "aria-pressed": String(isSelected),
          },
          on: { click: () => {
            agentSection.open = false;
            onSelectDot(d.id);
          } },
        },
        el(
          "div",
          { class: "chat-agent-item-head" },
          el("span", { class: "chat-agent-name", text: d.name || d.id }),
          isSelected ? el("span", { class: "chat-agent-check", text: "✓", attrs: { "aria-hidden": "true" } }) : null,
        ),
        roleText ? el("span", { class: "chat-agent-item-role", text: roleText }) : null,
      ),
    );
  }
  if (canSwitch) agentSection.append(agentList);
  frag.append(agentSection);

  // New chat button
  frag.append(
    el("button", {
      class: "btn chat-new-btn",
      type: "button",
      disabled: Boolean(creatingThread),
      on: { click: () => onNewThread() },
    }, icon("plus"), creatingThread ? "Starting…" : "New chat"),
  );

  const threadList = Array.isArray(threads) ? [...threads] : [];
  if (hasDefaultMessages) {
    threadList.push({
      id: DEFAULT_THREAD_ID,
      title: "Earlier messages",
      updated_at: "",
      created_at: "",
    });
  }

  const pinnedSet = readPinnedChats();
  const threadItem = (item) => {
    const isActive = !newDraft && item.id === activeThreadId;
    const when = formatDateTime(item.updated_at || item.created_at);
    const isPinned = pinnedSet.has(String(item.id));
    const projectName = projectsById.get(item.project_id)?.name;
    const status = draftHistory?.threads.has(item.id) ? "Draft" : when;
    const context = isPinned ? [projectName, status].filter(Boolean).join(" · ") : status;
    const mainBtn = el(
      "button",
      {
        class: "chat-thread-item" + (isActive ? " is-active" : ""),
        type: "button",
        attrs: {
          "aria-current": isActive ? "true" : undefined,
          "data-title": item.title || "Conversation",
          "data-project-search": [projectName, projectsById.get(item.project_id)?.folder].filter(Boolean).join(" "),
          title: [item.title || "Conversation", context].filter(Boolean).join(" · "),
        },
        on: { click: () => onSelectThread(item.id) },
      },
      el("span", { class: "chat-thread-title", text: item.title || "Conversation" }),
      context ? el("span", { class: "chat-thread-time", text: context }) : null,
    );
    if (item.id === DEFAULT_THREAD_ID) return mainBtn;
    const pinBtn = el("button", {
      class: "btn icon sm quiet chat-pin-btn" + (isPinned ? " is-pinned" : ""),
      type: "button",
      // Pinned chats remain recognizable even without color.
      attrs: {
        "data-pin-thread": item.id,
        title: isPinned ? "Unpin chat" : "Pin chat",
        "aria-label": (isPinned ? "Unpin " : "Pin ") + (item.title || "chat"),
        "aria-pressed": isPinned ? "true" : "false",
      },
      on: {
        click: (ev) => {
          if (ev && typeof ev.stopPropagation === "function") ev.stopPropagation();
          togglePinnedChat(pinnedSet, item.id);
          renderHistory(item.id);
        },
      },
    }, icon("pin"));
    return el("div", { class: "chat-thread-row" }, mainBtn, pinBtn);
  };

  const projectsOn = Array.isArray(projects);
  const projectsById = new Map((projects || []).map(p => [p.id, p]));
  const grouped = projectsById.size > 0;
  const historyHead = el(
    "div",
    { class: "chat-history-head" },
    el("span", { class: "chat-sidebar-label", text: "Chats" }),
    projectsOn && onAddProject
      ? el("button", {
          class: "btn sm quiet chat-add-project",
          type: "button",
          id: idPrefix + "-add-project",
          attrs: { "aria-haspopup": "dialog" },
          on: { click: () => onAddProject(idPrefix + "-add-project") },
        }, icon("plus"), "Add project")
      : null,
  );

  const historyRoot = el("div", {
    class: "chat-threads-list",
    attrs: { role: "group", "aria-label": "Chats" },
  });
  const filter = (historyFilter || threadList.length + projectsById.size > FILTER_MIN_CHATS) ? buildHistoryFilter({
    value: historyFilter,
    onChange: onHistoryFilter,
    getRoot: () => historyRoot,
  }) : null;

  // Keep the search field and the current conversation intact when a pin
  // moves. Each chat appears exactly once, including project conversations.
  function renderHistory(refocusId) {
    const wasOpen = historyRoot.querySelector(".chat-project-chats-group")?.open;
    const pinned = [], general = [], inFolders = [];
    for (const t of threadList) {
      if (pinnedSet.has(String(t.id))) pinned.push(t);
      else if (t.project_id && projectsById.has(t.project_id)) inFolders.push(t);
      else general.push(t);
    }
    clear(historyRoot);
    if (pinned.length) {
      historyRoot.append(el("div", { class: "chat-pinned-box" },
        el("span", { class: "chat-sidebar-label", text: "Pinned" }),
        el("div", { class: "chat-threads-list" }, pinned.map(threadItem))));
    }
    // Only show the destination, never the contents of an unsent message.
    for (const id of draftHistory?.folders || []) {
      const project = projectsById.get(id);
      const name = id ? project?.name || "Unavailable project" : "No project";
      historyRoot.append(el("button", {
        type: "button", class: "chat-thread-item chat-draft",
        attrs: { "data-resume-draft": id, "data-title": name, title: "Resume draft in " + name },
        on: { click: () => onNewChatIn(id) },
      }, el("span", { class: "chat-thread-title", text: name }),
      el("span", { class: "chat-thread-time", text: "Draft" })));
    }
    if (!threadList.length && !grouped && !draftHistory?.folders.length) historyRoot.append(empty("No earlier chats yet"));
    for (const item of general) historyRoot.append(threadItem(item));
    if (grouped) {
      const projectHistory = buildProjectHistory({
        idPrefix, threads: inFolders, projects, renderItem: threadItem,
        onNewChatIn, onProjectActions, onFocusProject,
      });
      const folderGroup = el("details", {
        class: "chat-project-chats-group",
        open: wasOpen ?? true,
      }, el("summary", {
        class: "chat-project-chats-summary",
        text: "Projects (" + projectsById.size + ")",
      }), projectHistory);
      historyRoot.append(folderGroup);
    }
    historyRoot.append(el("p", { class: "chat-threads-empty chat-history-nomatch",
      hidden: true, text: "No chats or projects found." }));
    if (filter?.value) applyHistoryFilter(historyRoot, filter.value);
    if (refocusId != null) {
      const button = Array.from(historyRoot.querySelectorAll("[data-pin-thread]"))
        .find(node => node.dataset.pinThread === String(refocusId));
      const group = button?.closest("details");
      if (group) group.open = true;
      if (button && button.getClientRects().length) button.focus({ preventScroll: true });
      else (button?.closest(".proj-group")?.querySelector(".proj-toggle") || filter)?.focus();
    }
  }
  frag.append(historyHead);
  if (filter) frag.append(filter);
  renderHistory();
  frag.append(historyRoot);
  if (threadsHasMore) {
    frag.append(
      el("p", {
        class: "chat-threads-empty",
        text: "Showing the newest " + (Array.isArray(threads) ? threads.length : 0) + " chats.",
      }),
    );
  }

  if (onOpenBringChat) {
    frag.append(
      el(
        "div",
        { class: "chat-sidebar-foot" },
        el("button", {
          class: "btn sm quiet chat-bring-btn",
          type: "button",
          text: "Bring a chat along",
          on: { click: () => onOpenBringChat() },
        }),
      ),
    );
  }

  return frag;
}

function attentionSummaryText(runs) {
  const list = Array.isArray(runs) ? runs : [];
  const waiting = list.filter(r => runWantsReply(r) || runGuardReview(r)).length;
  const paused = list.filter(runPaused).length;
  const held = list.filter(isHeldBack).length;
  const failed = list.filter((r) => r.state === "failed" && !isHeldBack(r)).length;
  const parts = [];
  if (waiting) parts.push(waiting === 1 ? "1 waiting for you" : waiting + " waiting for you");
  if (paused) parts.push(paused + " paused");
  if (held) parts.push(held === 1 ? "1 held back" : held + " held back");
  if (failed) parts.push(failed === 1 ? "1 failed" : failed + " failed");
  if (!parts.length) return "";
  return parts.join(" · ");
}

function buildAttentionStrip(runsData, projectId) {
  const runs = Array.isArray(runsData && runsData.runs) ? runsData.runs : [];
  const attentionRuns = runs.filter(run => (!projectId || run.project_id === projectId) && needsAttention(run));
  if (!attentionRuns.length) return null;

  const summary =
    attentionSummaryText(attentionRuns) ||
    (attentionRuns.length === 1
      ? "1 run needs your attention."
      : attentionRuns.length + " runs need your attention.");

  return el(
    "div",
    {
      class: "attention-strip",
      id: "chat-attention-strip",
      attrs: { role: "region", "aria-label": "Runs needing attention" },
    },
    el(
      "div",
      { class: "attention-strip-main" },
      mark("warn"),
      el("span", { class: "attention-strip-text", text: summary }),
      el("span", { class: "attention-strip-count",
        text: attentionRuns.length === 1 ? "1 run needs attention" : attentionRuns.length + " runs need attention",
        attrs: { title: summary } }),
    ),
    el("a", { class: "link", href: "#/runs", text: "View runs", attrs: { "aria-label": "View runs. " + summary } }),
  );
}

function parseApprovalBody(rawBody) {
  const text = String(rawBody || "").trim();
  if (!text) return { draft: "", checkLines: [] };
  const marker = "\n---\nDraft check:";
  const idx = text.indexOf(marker);
  if (idx !== -1) {
    const draft = text.slice(0, idx).trim();
    const checkBlock = text.slice(idx + 5).trim();
    const checkLines = checkBlock
      .split("\n")
      .map((l) => l.trim())
      .filter(Boolean);
    return { draft, checkLines };
  }
  return { draft: text, checkLines: [] };
}

function parseActionPayload(rawJson) {
  if (!rawJson) return null;
  if (typeof rawJson === "object") return rawJson;
  try {
    const parsed = JSON.parse(String(rawJson));
    return parsed && typeof parsed === "object" ? parsed : null;
  } catch (_err) {
    return null;
  }
}

function resolveAgentName(dotId, dots) {
  const id = String(dotId || "").trim();
  if (!id) return "Eva";
  if (Array.isArray(dots)) {
    const found = dots.find((d) => d && d.id === id);
    if (found && found.name && found.name.trim()) return found.name.trim();
  }
  return id.charAt(0).toUpperCase() + id.slice(1);
}

function approvalTargetText(card, payload, dots) {
  const parts = [];
  if (payload) {
    if (payload.to) parts.push("To: " + payload.to);
    else if (payload.recipient) parts.push("To: " + payload.recipient);
    else if (Array.isArray(payload.recipients) && payload.recipients.length) {
      parts.push("To: " + payload.recipients.join(", "));
    }
    if (payload.channel) parts.push("Channel: " + payload.channel);
    if (payload.repo) parts.push("Repository: " + payload.repo);
    if (payload.target) parts.push("Target: " + payload.target);
    if (payload.subject) parts.push("Subject: " + payload.subject);
  }
  if (!parts.length && card && card.source_dot) {
    parts.push("From: " + resolveAgentName(card.source_dot, dots));
  }
  return parts;
}

function approvalWhatWillHappen(card, draft, payload, dots) {
  const kind = String((card && card.kind) || "").toLowerCase();
  if (kind === "email_draft") {
    return "Approving will send this drafted message.";
  }
  if (kind === "wb_approval") {
    return "Approving will let the paused Workbench run continue to the next stage.";
  }
  if (kind === "harness_tool" && payload?.plugin_engine === "claude") {
    const name = [payload.plugin_service, payload.plugin_account].filter(Boolean).join(" · ");
    return name || payload.summary || "Claude Code requests this tool once.";
  }
  if (kind === "harness_tool") {
    const agent = resolveAgentName(
      (card && card.source_dot) || (payload && payload.dot_id),
      dots,
    );
    return "Approving will let " + agent + " run this action:";
  }
  if (draft) {
    const firstLine = draft.split("\n")[0].trim();
    if (firstLine && firstLine.length <= 160) return firstLine;
  }
  if (card && card.title && card.title.trim()) {
    return "Approving will continue: " + card.title.trim() + ".";
  }
  return "Approving will let this waiting action go ahead.";
}

function stripCommandPrefix(raw) {
  return String(raw || "").replace(/^Command:\s*\r?\n?/i, "").trim();
}

function approvalActionDetails(card, draft, payload, inline) {
  const kind = String((card && card.kind) || "").toLowerCase();
  const toolName = String((payload && payload.tool) || "").toLowerCase();
  if (kind === "harness_tool" && payload?.plugin_engine === "claude") {
    const detail = payload.detail || draft;
    return detail === "{}" ? { text: "No arguments", isCommand: false, label: "" }
      : { text: detail, isCommand: false, label: "Arguments" };
  }
  const payloadCmd =
    payload && typeof payload.command === "string" && payload.command.trim()
      ? payload.command
      : payload && typeof payload.cmd === "string" && payload.cmd.trim()
        ? payload.cmd
        : toolName === "run_command" && payload && typeof payload.detail === "string" && payload.detail.trim()
          ? payload.detail
          : "";
  const draftHasCommandPrefix = /^Command:\s*(?:\r?\n|$)/i.test(String(draft || ""));
  const isCommand = Boolean(payloadCmd || toolName === "run_command" || draftHasCommandPrefix);

  if (isCommand) {
    const cleanCmd = stripCommandPrefix(payloadCmd || draft);
    if (cleanCmd) {
      return { text: cleanCmd, isCommand: true, label: "Command" };
    }
  }

  if (kind === "harness_tool") {
    const detail =
      (payload && typeof payload.detail === "string" && payload.detail.trim()) ||
      stripCommandPrefix(draft);
    if (detail) {
      return { text: detail, isCommand: false, label: "" };
    }
  }

  if (inline && draft) {
    return { text: draft, isCommand: false, label: "" };
  }

  return null;
}

// The folder and agent a waiting Workbench run would use, as its card's payload names them
// (`run`: repo, profile, workflow, policy). Null for any other card, or from an older Eva.
export function runCardInfo(card, payload) {
  const kind = String((card && card.kind) || "").toLowerCase();
  if (kind !== "harness_tool" || !payload || payload.tool !== "start_workbench_run") return null;
  const run = payload.run;
  if (!run || typeof run !== "object" || typeof run.repo !== "string" || typeof run.profile !== "string") return null;
  return run;
}

// The choices the run card offers: the run route's folders and agents, with the card's own folder
// and agent always among them (and chosen first) so approving unchanged sends no overrides.
export function runCardChoices(run, route) {
  const onlyAgy = run.policy === "agy-only" || Boolean(route && route.policy === "agy-only");
  // The scratch folder is made the first time a run uses it: until then it is asked for by name.
  const folders = runFolderChoices(route)
    .filter((f) => f.usable)
    .map((f) => ({ value: f.kind === "scratch" && !f.exists ? "scratch" : f.path, path: f.path, label: f.label }));
  if (!folders.some((f) => f.value === run.repo)) {
    const name = run.repo.replace(/[/\\]+$/, "").split(/[/\\]/).pop() || run.repo;
    folders.unshift({ value: run.repo, path: run.repo, label: name + " (the folder Eva chose)" });
  }
  const known = route && Array.isArray(route.profiles) ? route.profiles : [];
  const nameOf = (id) => {
    const info = known.find((p) => p && p.id === id);
    return (info && info.label) || id;
  };
  let agents = runAgentChoices(route).map((a) => ({ value: a.id, label: a.label, name: nameOf(a.id) }));
  if (onlyAgy) agents = agents.filter((a) => a.value === "agy-cli");
  if (!agents.some((a) => a.value === run.profile)) {
    const info = known.find((p) => p && p.id === run.profile);
    agents.unshift({
      value: run.profile,
      label: nameOf(run.profile) + (info && info.installed === false ? " (not found on the server)" : ""),
      name: nameOf(run.profile),
    });
  }
  return { folders, agents, onlyAgy };
}

// What changed on the card: only the fields whose value differs from what the card showed.
export function runCardOverrides(run, folder, agent) {
  const out = {};
  if (folder && folder !== run.repo) out.repo = folder;
  if (agent && agent !== run.profile) out.profile = agent;
  return Object.keys(out).length ? out : null;
}

function buildRunChoices(card, run, { route, choice, inline, disabled, onRunChoice }) {
  const { folders, agents, onlyAgy } = runCardChoices(run, route);
  const suffix = card.id + (inline ? "-inline" : "");
  const folderId = "approval-run-folder-" + suffix;
  const agentId = "approval-run-agent-" + suffix;
  const chosenFolder = folders.some((f) => f.value === (choice && choice.repo)) ? choice.repo : run.repo;
  const chosenAgent = !onlyAgy && agents.some((a) => a.value === (choice && choice.profile)) ? choice.profile : run.profile;
  const nameOf = (value) => {
    const hit = agents.find((a) => a.value === value);
    return hit ? hit.name : value;
  };
  const pathOf = (value) => {
    const hit = folders.find((f) => f.value === value);
    return hit ? hit.path : value;
  };
  const whereNode = el("code", { class: "approval-run-path", text: pathOf(chosenFolder) });
  const agentNode = el("strong", { text: nameOf(chosenAgent) });
  const folderSelect = el(
    "select",
    {
      id: folderId,
      class: "approval-run-folder",
      disabled,
      attrs: { "aria-describedby": "approval-run-where-" + suffix },
      on: {
        change: (ev) => {
          whereNode.textContent = pathOf(ev.target.value);
          if (onRunChoice) onRunChoice(card.id, "repo", ev.target.value);
        },
      },
    },
    folders.map((f) => el("option", { value: f.value, selected: f.value === chosenFolder, text: f.label })),
  );
  const agentSelect = el(
    "select",
    {
      id: agentId,
      class: "approval-run-agent",
      disabled: disabled || onlyAgy,
      attrs: onlyAgy ? { "aria-describedby": "approval-run-agy-" + suffix } : {},
      on: {
        change: (ev) => {
          agentNode.textContent = nameOf(ev.target.value);
          if (onRunChoice) onRunChoice(card.id, "profile", ev.target.value);
        },
      },
    },
    agents.map((a) => el("option", { value: a.value, selected: a.value === chosenAgent, text: a.label })),
  );
  return el(
    "div",
    { class: "approval-run-choices" },
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: folderId }, text: "Folder" }),
      folderSelect,
    ),
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: agentId }, text: "Agent" }),
      agentSelect,
      onlyAgy
        ? el("small", {
            class: "hint",
            id: "approval-run-agy-" + suffix,
            text: "Runs are set to Antigravity only, so this run uses Antigravity.",
          })
        : null,
    ),
    el(
      "p",
      { class: "approval-run-where hint", id: "approval-run-where-" + suffix },
      "Approving starts the run in ",
      whereNode,
      " with ",
      agentNode,
      ".",
    ),
  );
}

export function sessionAllowInfo(card, payload = null) {
  const kind = String((card && card.kind) || "").toLowerCase();
  if (kind !== "harness_tool") return null;
  const parsed =
    payload !== null && payload !== undefined
      ? payload
      : parseActionPayload(card && card.action_payload_json);
  if (!parsed || typeof parsed !== "object") return null;
  const key = typeof parsed.session_allow_key === "string" ? parsed.session_allow_key.trim() : "";
  if (!key) return null;
  const rawLabel =
    typeof parsed.session_allow_label === "string" ? parsed.session_allow_label.trim() : "";
  const label = rawLabel || (typeof parsed.tool === "string" && parsed.tool.trim()) || "this tool";
  return { key, label };
}

function reviewChatAllows(button, list, onReset) {
  const dialog = el("dialog", { class: "dialog", id: "chat-allow-review",
    attrs: { "aria-labelledby": "chat-allow-heading" } },
    el("div", { class: "dialog-head" },
      el("h2", { id: "chat-allow-heading", class: "dialog-title", text: "Allowed in this chat" }),
      el("button", { class: "btn sm quiet", type: "button", text: "Close", on: { click: () => dialog.close() } })),
    el("div", { class: "dialog-body" },
      el("p", { class: "hint", text: "Eva Native remembers these choices until you reset them or change projects. Saved plugin permissions stay the same." }),
      list.map(item => {
        const label = item.label || item.allow_key;
        return el("div", { class: "chat-allow-row" }, el("strong", { text: label }),
          el("button", { class: "btn sm", type: "button", text: "Ask again",
            attrs: { "aria-label": "Ask again for " + label },
            on: { click: () => {
              if (!dialog.open || !button.isConnected) return;
              dialog.close();
              onReset(item.allow_key);
            } } }));
      })));
  dialog.addEventListener("close", () => dialog.remove(), { once: true });
  // The dialog belongs to this render of this chat. Switching chats removes it.
  button.parentElement.append(dialog);
  dialog.showModal();
}

export function buildSessionAllowsBar(allows, { resetting = false, onReset = null } = {}) {
  const list = Array.isArray(allows) ? allows.filter(a => typeof a?.allow_key === "string" && a.allow_key.trim()) : [];
  if (!list.length) return null;
  const count = list.length;
  const summary =
    count === 1 ? "1 tool allowed in this chat" : count + " tools allowed in this chat";
  const labels = list
    .map((a) => String(a.label || a.allow_key || "").trim())
    .filter(Boolean);
  const tooltip = labels.length
    ? "Allowed for this chat: " + labels.join(", ") + ". Click to reset."
    : "Click to reset session tool approvals for this chat.";

  return el(
    "div",
    {
      class: "chat-session-allows",
      id: "chat-session-allows",
      attrs: { role: "region", "aria-label": "Tools allowed for this chat" },
    },
    el(
      "button",
      {
        class: "chat-session-allows-chip",
        id: "chat-session-allows-reset",
        type: "button",
        disabled: Boolean(resetting),
        attrs: {
          title: tooltip,
          "aria-label": summary + ". Reset all",
          "data-session-allow-count": String(count),
        },
        on: {
          click: () => {
            if (onReset && !resetting) onReset("");
          },
        },
      },
      el("span", { class: "chat-session-allows-dot", attrs: { "aria-hidden": "true" } }),
      el("span", { class: "chat-session-allows-text", text: summary }),
      el("span", { class: "chat-session-allows-sep", text: "·", attrs: { "aria-hidden": "true" } }),
      el("span", {
        class: "chat-session-allows-action",
        text: resetting ? "Resetting…" : "Reset all",
      }),
    ),
    onReset && el("button", { class: "link", type: "button", id: "chat-session-allows-review",
      text: "Review", disabled: Boolean(resetting), attrs: { "aria-haspopup": "dialog" },
      on: { click: e => reviewChatAllows(e.currentTarget, list, onReset) } }),
  );
}

function isSessionAllowedCard(card) {
  if (!card || typeof card !== "object") return false;
  if (card._sessionAllowed === true) return true;
  const note =
    typeof card.decision_note === "string" ? card.decision_note.trim().toLowerCase() : "";
  return note === "allowed for this chat";
}

function decidedOutcomeText(card) {
  const status = String((card && card.status) || "").toLowerCase();
  if (status === "approved" || status === "executed") {
    return isSessionAllowedCard(card) ? "Allowed for this chat" : "You approved this";
  }
  if (status === "declined" || status === "denied" || status === "rejected") {
    return "You said no";
  }
  if (status === "expired") {
    return "Nobody answered in time";
  }
  return "Decision recorded";
}

export function buildApprovalCard(
  card,
  {
    dots = [],
    decidingId,
    decidingSession = false,
    confirming,
    errorById,
    onRequestConfirm,
    onCancelConfirm,
    onConfirmDecide,
    runRoute = null,
    runChoices = null,
    onRunChoice = null,
    inline = false,
  },
) {
  const status = String((card && card.status) || "").toLowerCase();
  const isPending = status === "pending";
  const isExpired = status === "expired";
  const isDeclined = status === "declined" || status === "denied" || status === "rejected";
  const isHarness = String((card && card.kind) || "").toLowerCase() === "harness_tool";
  const isBusy = decidingId === card.id;
  const isConfirming = isPending && confirming && confirming.id === card.id;
  const cardErr = errorById && errorById[card.id];

  const { draft, checkLines } = parseApprovalBody(card.body);
  const payload = parseActionPayload(card.action_payload_json);
  const isOutsideFolder = Boolean(
    card?.outside_folder ||
      payload?.outside_folder ||
      payload?.reason === "read_outside" ||
      payload?.session_allow_key === "read_outside",
  );
  const targets = approvalTargetText(card, payload, dots);
  const action = approvalActionDetails(card, draft, payload, inline);

  const statusChip = isPending
    ? chip(isOutsideFolder ? "Outside project folder" : "Waiting for your decision", "warn")
    : isExpired
      ? chip("Expired", "")
      : chip(isDeclined ? "Denied" : "Approved", isDeclined ? "" : "ok");

  const root = el(
    "section",
    {
      class:
        "approval-card" +
        (inline ? " is-inline" : "") +
        (isPending ? "" : " is-decided") +
        (isExpired ? " is-expired" : ""),
      attrs: {
        "aria-label": "Approval request: " + (card.title || "Action"),
        "data-approval-id": card.id || "",
        "data-approval-kind": card.kind || "",
        "data-approval-status": status,
      },
    },
    el(
      "div",
      { class: "approval-card-head" },
      el("span", { class: "approval-card-title", text: card.title || "Approval needed" }),
      statusChip,
    ),
    // Keep the tool's identity for past decisions. Their outcome already
    // appears below, and approval alone doesn't prove execution.
    (isPending || (isHarness && payload?.plugin_engine === "claude")) &&
      el("p", { class: "approval-card-body", text: isPending ? approvalWhatWillHappen(card, draft, payload, dots) :
        [payload.plugin_service, payload.plugin_account].filter(Boolean).join(" · ") || "Claude Code" }),
  );

  if (action && action.text) {
    if (action.label) {
      root.append(el("div", { class: "approval-action-label", text: action.label }));
    }
    root.append(
      el("div", {
        class: "approval-action-box" + (action.isCommand ? " is-command" : ""),
        text: action.text,
      }),
    );
  }

  if (targets.length) {
    root.append(
      el(
        "div",
        { class: "approval-card-meta" },
        targets.map((t) => el("span", { text: t })),
      ),
    );
  }

  if (draft && !isHarness && !inline) {
    root.append(
      el(
        "details",
        { class: "approval-draft" },
        el("summary", { text: "Show draft" }),
        el("div", { class: "approval-draft-body", text: draft }),
      ),
    );
  }

  if (checkLines.length) {
    const checkBox = el("div", { class: "approval-check" });
    checkLines.forEach((line, idx) => {
      if (idx === 0) {
        const cleaned = line.replace(/^Draft check:\s*/i, "");
        checkBox.append(el("div", { class: "approval-check-label", text: "Check result: " + cleaned }));
      } else {
        checkBox.append(el("div", { text: line }));
      }
    });
    root.append(checkBox);
  } else if (card.execution && card.execution.reason) {
    root.append(
      el(
        "div",
        { class: "approval-check" },
        el("div", { class: "approval-check-label", text: "Check result" }),
        el("div", { text: card.execution.reason }),
      ),
    );
  }

  // A waiting Workbench run: the person may change its folder and agent before approving.
  const run = isPending ? runCardInfo(card, payload) : null;
  const runChoicesNode =
    run && runRoute && Array.isArray(runRoute.run_folders)
      ? buildRunChoices(card, run, {
          route: runRoute,
          choice: runChoices && runChoices[card.id],
          inline,
          disabled: isBusy,
          onRunChoice,
        })
      : null;
  if (runChoicesNode) root.append(runChoicesNode);
  // The changes as the selects show them now, or null when nothing changed.
  const runOverrides = () => {
    if (!run || !runChoicesNode) return null;
    const folder = runChoicesNode.querySelector("select.approval-run-folder");
    const agent = runChoicesNode.querySelector("select.approval-run-agent");
    return runCardOverrides(run, folder && folder.value, agent && !agent.disabled ? agent.value : "");
  };

  if (cardErr) {
    root.append(notice("danger", cardErr));
  }

  if (isPending) {
    if (isConfirming) {
      const isApprove = confirming.decision === "approve";
      const noteInput = !isApprove
        ? el("input", {
            type: "text",
            class: "approval-note-input",
            placeholder: "Short note (optional)",
            attrs: {
              "aria-label": "Optional note for denying",
              maxlength: "200",
            },
          })
        : null;
      const noteGuard = noteInput && guardSavedText(noteInput);
      const confirmRow = el(
        "div",
        { class: "approval-confirm", attrs: { role: "alert" } },
        el("span", {
          class: "approval-confirm-text",
          text: isApprove ? "Approve this action now?" : "Deny this action now?",
        }),
        noteInput,
        el(
          "div",
          { class: "approval-confirm-btns" },
          el("button", {
            class: "btn sm " + (isApprove ? "primary" : "danger"),
            type: "button",
            disabled: isBusy,
            text: isBusy ? "Saving…" : isApprove ? "Confirm approve" : "Say no",
            on: {
              click: () => {
                if (noteGuard && !noteGuard.valid()) return;
                onConfirmDecide(
                  card.id,
                  confirming.decision,
                  noteInput ? noteInput.value : "",
                );
              },
            },
          }),
          el("button", {
            class: "btn sm",
            type: "button",
            disabled: isBusy,
            text: "Cancel",
            on: { click: () => onCancelConfirm() },
          }),
        ),
      );
      root.append(confirmRow);
      if (noteGuard) root.append(noteGuard.warning);
    } else {
      const sessionAllow = isHarness ? sessionAllowInfo(card, payload) : null;
      if (sessionAllow && !isOutsideFolder) {
        root.append(el("p", { class: "hint chat-allow-note" },
          "“Allow for this chat” covers ", el("strong", { text: sessionAllow.label }),
          " on later visits until you reset it or change projects."));
      }
      root.append(
        el(
          "div",
          { class: "approval-card-actions" },
          el("button", {
            class: "btn sm primary",
            type: "button",
            disabled: isBusy,
            text: isBusy && !decidingSession ? "Saving…" : isOutsideFolder ? "Approve once" : "Approve",
            on: {
              click: () =>
                isHarness
                  ? onConfirmDecide(card.id, "approve", "", runOverrides())
                  : onRequestConfirm(card.id, "approve"),
            },
          }),
          sessionAllow
            ? el("button", {
                class: "btn sm quiet approval-session-btn",
                type: "button",
                disabled: isBusy,
                text: isBusy && decidingSession
                  ? "Saving…"
                  : isOutsideFolder
                    ? "Allow for this session"
                    : "Allow for this chat",
                attrs: {
                  "data-action": "approve-session",
                  title:
                    "Allow " +
                    sessionAllow.label +
                    " for the rest of this chat without asking again",
                  "aria-label": "Allow " + sessionAllow.label + " for this chat",
                },
                on: {
                  click: () =>
                    onConfirmDecide(card.id, "approve", "", null, { allowSession: true }),
                },
              })
            : null,
          el("button", {
            class: "btn sm",
            type: "button",
            disabled: isBusy,
            text: isOutsideFolder ? "Skip" : "Deny",
            on: { click: () => onRequestConfirm(card.id, "decline") },
          }),
        ),
      );
    }
  } else {
    const outcomeText = decidedOutcomeText(card);
    const outcome = el("p", { class: "approval-card-outcome", text: outcomeText });
    root.append(outcome);
    const noteText = card.decision_note ? String(card.decision_note).trim() : "";
    if (noteText && noteText.toLowerCase() !== outcomeText.toLowerCase()) {
      root.append(
        el("p", {
          class: "approval-card-note",
          text: "Note: " + noteText,
        }),
      );
    }
  }

  return root;
}

function isDeclinedOrRefusedEntry(entry) {
  if (!entry || typeof entry !== "object") return false;
  const summary = String(entry.summary || entry.label || "")
    .trim()
    .toLowerCase();
  if (!summary) return false;
  if (
    summary.startsWith("you said no to:") ||
    summary.startsWith("nobody answered in time:") ||
    summary.includes("already declined") ||
    summary.includes("you already said no to this") ||
    summary.includes("not asked, because you said no") ||
    summary.endsWith(": nobody answered") ||
    summary.startsWith("refused") ||
    summary.includes("was refused")
  ) {
    return true;
  }
  if (
    entry.failed &&
    (summary.includes("declined") ||
      summary.includes("refused") ||
      summary.startsWith("cannot use "))
  ) {
    return true;
  }
  return false;
}

function classifyToolEntry(entry) {
  if (isDeclinedOrRefusedEntry(entry)) {
    return { key: "not_run", verb: "", singular: "step not run", plural: "steps not run", isNotRun: true };
  }
  const name = String((entry && entry.name) || "").toLowerCase();
  const summary = String((entry && (entry.summary || entry.label)) || "").toLowerCase();

  if (
    name === "list_dir" ||
    name === "list_files" ||
    name === "ls" ||
    name.includes("list_dir") ||
    name.includes("list_files") ||
    /^list(ed)?\b/.test(summary)
  ) {
    return { key: "list_dir", verb: "listed", singular: "folder", plural: "folders" };
  }
  if (
    name.includes("page") ||
    name.includes("wiki") ||
    (name.includes("read") && summary.includes("page")) ||
    /^read\b.*\bpage/.test(summary)
  ) {
    return { key: "read_page", verb: "read", singular: "page", plural: "pages" };
  }
  if (name.includes("skill") || /^open(ed)?\b.*\bskill/.test(summary)) {
    return { key: "open_skill", verb: "opened", singular: "skill", plural: "skills" };
  }
  if (
    name.includes("read_file") ||
    name === "read" ||
    (name.includes("read") && !name.includes("thread")) ||
    /^read\s/.test(summary)
  ) {
    return { key: "read_file", verb: "read", singular: "file", plural: "files" };
  }
  if (name.includes("search") || name.includes("grep") || name.includes("find") || /^search/.test(summary)) {
    return { key: "search", verb: "searched", singular: "time", plural: "times" };
  }
  if (
    name.includes("command") ||
    name.includes("shell") ||
    name.includes("bash") ||
    name.includes("exec") ||
    /^ran\s/.test(summary)
  ) {
    return { key: "run_cmd", verb: "ran", singular: "command", plural: "commands" };
  }
  if (
    name.includes("write") ||
    name.includes("edit") ||
    name.includes("save") ||
    /^(wrote|edited|updated|saved)\s/.test(summary)
  ) {
    return { key: "edit", verb: "updated", singular: "item", plural: "items" };
  }
  if (name.includes("check") || /^checked\s/.test(summary)) {
    return { key: "check", verb: "checked", singular: "source", plural: "sources" };
  }
  if (name.includes("fetch") || name.includes("http") || name.includes("web") || /^(fetched|loaded)\s/.test(summary)) {
    return { key: "fetch", verb: "checked", singular: "link", plural: "links" };
  }
  if (name.includes("memory") || name.includes("note") || name.includes("remember")) {
    return { key: "memory", verb: "checked", singular: "note", plural: "notes" };
  }
  if (name.includes(":") || name.includes(".")) {
    return { key: "plugin", verb: "checked", singular: "plugin", plural: "plugins" };
  }
  return { key: "other", verb: "finished", singular: "step", plural: "steps" };
}

export function summarizeToolsUsed(entries) {
  if (!Array.isArray(entries) || !entries.length) return "";
  const groups = new Map();
  for (const entry of entries) {
    if (!entry) continue;
    const cat = classifyToolEntry(entry);
    const prev = groups.get(cat.key);
    if (prev) {
      prev.count += 1;
    } else {
      groups.set(cat.key, { ...cat, count: 1 });
    }
  }
  const normalPhrases = [];
  const notRunPhrases = [];
  for (const g of groups.values()) {
    const noun = g.count === 1 ? g.singular : g.plural;
    const phrase = g.verb ? g.verb + " " + g.count + " " + noun : g.count + " " + noun;
    if (g.isNotRun) notRunPhrases.push(phrase);
    else normalPhrases.push(phrase);
  }
  const phrases = [...normalPhrases, ...notRunPhrases];
  if (!phrases.length) return "";
  const joined = phrases.join(", ");
  return joined.charAt(0).toUpperCase() + joined.slice(1);
}

function formatToolDuration(entry) {
  if (!entry || typeof entry !== "object") return "";
  if (typeof entry.duration_ms === "number" && Number.isFinite(entry.duration_ms) && entry.duration_ms > 0) {
    if (entry.duration_ms < 1000) return Math.round(entry.duration_ms) + "ms";
    return formatDuration(entry.duration_ms / 1000);
  }
  if (typeof entry.secs === "number" && Number.isFinite(entry.secs) && entry.secs >= 0) {
    return formatDuration(entry.secs);
  }
  return "";
}

export function buildWhatEvaDid(toolsUsed, omitted = 0, fallbackSteps = null, notices = null) {
  const entries =
    Array.isArray(toolsUsed) && toolsUsed.length
      ? toolsUsed
      : Array.isArray(fallbackSteps) && fallbackSteps.length
        ? fallbackSteps.map((s) =>
            typeof s === "string"
              ? { name: "", summary: s, failed: false, duration_ms: null }
              : {
                  name: s.name || "",
                  summary: s.summary || s.label || "",
                  failed: Boolean(s.failed || s.kind === "tool_failed" || s.kind === "source_failed"),
                  duration_ms: typeof s.duration_ms === "number" ? s.duration_ms : null,
                  secs: typeof s.secs === "number" ? s.secs : null,
                },
          )
        : [];

  if (!entries.length) return null;

  const summaryLabel = summarizeToolsUsed(entries);
  if (!summaryLabel) return null;

  const noticeTexts = new Set();
  let hasDeclinedNotice = false;
  if (Array.isArray(notices)) {
    for (const n of notices) {
      if (!n || typeof n !== "object") continue;
      const t = typeof n.text === "string" ? n.text.trim().toLowerCase() : "";
      if (t) {
        noticeTexts.add(t);
        if (t.startsWith("you said no to:")) hasDeclinedNotice = true;
      }
      if (String(n.kind || "").toLowerCase() === "approval_declined") {
        hasDeclinedNotice = true;
      }
    }
  }

  const list = el("ul", { class: "chat-steps-list" });
  for (const item of entries) {
    const text = String((item && (item.summary || item.name)) || "").trim();
    if (!text) continue;
    const lower = text.toLowerCase();
    if (noticeTexts.has(lower) || (hasDeclinedNotice && lower.startsWith("you said no to:"))) {
      continue;
    }
    const dur = formatToolDuration(item);
    const failed = Boolean(item && item.failed);
    const isNotRun = isDeclinedOrRefusedEntry(item);
    list.append(
      el(
        "li",
        { class: failed ? "is-failed" : "" },
        el(
          "span",
          { class: "chat-step-main" },
          failed ? mark("warn") : null,
          el("span", { text }),
          failed
            ? el("span", {
                class: "chat-step-failed-label",
                text: isNotRun ? "Not run" : "Failed",
              })
            : null,
        ),
        dur ? el("span", { class: "chat-step-dur", text: dur }) : null,
      ),
    );
  }

  if (typeof omitted === "number" && omitted > 0) {
    list.append(
      el(
        "li",
        { class: "chat-steps-omitted" },
        el("span", { text: "and " + omitted + " more" }),
      ),
    );
  }

  if (!list.childElementCount) return null;

  return el(
    "details",
    { class: "chat-steps" },
    el("summary", { text: summaryLabel }),
    list,
  );
}

export function noticeIconName(kind) {
  switch (String(kind || "").toLowerCase()) {
    case "backup_model":
      return "notice-backup";
    case "draft_saved":
      return "notice-draft";
    case "memory_saved":
      return "notice-memory";
    case "page_saved":
      return "notice-page";
    case "task_not_started":
      return "notice-task";
    case "needs_approval":
    case "approval_declined":
      return "notice-approval";
    default:
      return "notice-info";
  }
}

function buildMessageNotices(notices, { hasPendingApprovals = false, onOpenApprovals = null, onSuggestions = null } = {}) {
  if (!Array.isArray(notices) || !notices.length) return null;
  const list = el("ul", {
    class: "chat-msg-notices",
    attrs: { "aria-label": "Notes" },
  });
  for (const item of notices) {
    if (!item || typeof item !== "object") continue;
    const text = typeof item.text === "string" ? item.text.trim() : "";
    if (!text) continue;
    const kind = typeof item.kind === "string" ? item.kind.trim() : "";
    const showOpenApprovals =
      kind.toLowerCase() === "needs_approval" && Boolean(hasPendingApprovals);
    const textWrap = el(
      "span",
      { class: "chat-msg-notice-text" },
      text,
      kind === "agent_suggestions" && onSuggestions ? el("button", {
        class:"btn link sm chat-notice-link", type:"button", text:"Review suggestions", on:{click:onSuggestions},
      }) : null,
      showOpenApprovals
        ? el("button", {
            class: "btn link sm chat-notice-link",
            type: "button",
            text: "Open approvals",
            on: {
              click: () => {
                if (onOpenApprovals) onOpenApprovals();
              },
            },
          })
        : null,
    );
    list.append(
      el(
        "li",
        {
          class: "chat-msg-notice",
          attrs: kind ? { "data-notice-kind": kind } : undefined,
        },
        icon(noticeIconName(kind)),
        textWrap,
      ),
    );
  }
  return list.childElementCount ? list : null;
}

export const CHAT_MODES = [
  { id: "chat", label: "Chat", title: "Conversational Q&A and quick help" },
  {
    id: "freeform",
    label: "Freeform",
    title: "All-batteries-included autonomous execution with interactive choices",
  },
  { id: "plan", label: "Plan", title: "Read-only planning and clarifying questions before changing files" },
  { id: "build", label: "Build", title: "Full editing, tools, and workbench handoff" },
];

export const DEFAULT_CHAT_AGENTS = [
  {
    id: "harness",
    label: "Eva Native",
    kind: "native",
    available: true,
    ready: true,
    detail: "Built-in REST tool harness",
    supports_chat: true,
    supports_runs: false,
    supports_plan: true,
    login_preset: null,
    wb_profile: null,
  },
  {
    id: "freehand",
    label: "FreeHand",
    kind: "cli",
    available: true,
    ready: false,
    detail: "Interactive FreeHand CLI agent",
    supports_chat: true,
    supports_runs: true,
    supports_plan: true,
    login_preset: "freehand-login-chatgpt",
    wb_profile: "freehand",
  },
];

const FALLBACK_QUICK_RUN_WORKFLOWS = [
  {
    id: "explain-loop",
    label: "Plan & review first",
    description: "Plans read-only, waits for your approval or feedback, then builds.",
    recommended: true,
  },
  {
    id: "sdlc",
    label: "Full build & verify",
    description: "Plan, build, test, and security-scan in an isolated worktree.",
    recommended: false,
  },
  {
    id: "direct",
    label: "Fast direct run",
    description: "Single-pass execution in a worktree.",
    recommended: false,
  },
];

const ENGINE_FALLBACK_LABELS = {
  harness: "Eva Native",
  freehand: "FreeHand",
  omp: "Oh-My-Pi (OMP)",
  pi: "Pi CLI",
  claude: "Claude Code",
  codex: "Codex CLI",
  agy: "Antigravity",
  classic: "Classic",
};

// A saved chat can refer to an agent that is no longer installed. Keep the
// destination visible, but never override an explicit availability check.
export function canUseChatEngine(settings, id) {
  const rows = Array.isArray(settings?.available_agents) ? settings.available_agents : [];
  const row = rows.find(a => a && String(a.id || "").toLowerCase() === id);
  if (row) return row.available === true && row.supports_chat === true;
  // Older daemons predate agent discovery. Pi always needs explicit support.
  return id === "harness" || id === "classic" ||
    (!rows.length && id !== "pi" && Object.prototype.hasOwnProperty.call(ENGINE_FALLBACK_LABELS, id));
}

export function chatCapableAgents(harnessSettings, activeEngine = "") {
  const raw =
    harnessSettings && Array.isArray(harnessSettings.available_agents)
      ? harnessSettings.available_agents
      : null;
  let agents;
  if (raw && raw.length) {
    agents = raw
      .filter((a) => a && a.id && a.supports_chat === true && a.available === true)
      .map((a) => ({
        id: String(a.id),
        label: String(a.label || ENGINE_FALLBACK_LABELS[a.id] || a.id),
        kind: String(a.kind || "cli"),
        available: true,
        ready: Boolean(a.ready),
        detail: typeof a.detail === "string" ? a.detail : "",
        supports_chat: true,
        supports_runs: Boolean(a.supports_runs),
        supports_plan: a.supports_plan !== false,
        login_preset:
          typeof a.login_preset === "string" && a.login_preset.trim() ? a.login_preset.trim() : null,
        wb_profile:
          typeof a.wb_profile === "string" && a.wb_profile.trim() ? a.wb_profile.trim() : null,
      }));
  } else {
    agents = DEFAULT_CHAT_AGENTS.map((a) => ({ ...a }));
    const fh = harnessSettings && harnessSettings.freehand;
    if (fh && typeof fh === "object") {
      const fhAgent = agents.find((a) => a.id === "freehand");
      if (fhAgent) {
        fhAgent.ready = Boolean(
          fh.available !== false &&
            (fh.logged_in || fh.vertex_configured || fh.provider === "openai-chat"),
        );
        if (fh.vertex_configured) {
          fhAgent.detail = "Google Vertex AI (gcloud ADC)";
        }
        if (fh.provider === "vertex") {
          fhAgent.login_preset = "freehand-login-vertex";
        }
      }
    }
  }
  if (!agents.length) {
    agents = DEFAULT_CHAT_AGENTS.map((a) => ({ ...a, available: canUseChatEngine(harnessSettings, a.id) }));
  }
  const active = String(activeEngine || "").trim().toLowerCase();
  if (active && !agents.some((a) => a.id === active)) {
    const fromRaw = raw ? raw.find((a) => a && String(a.id || "").toLowerCase() === active) : null;
    const available = canUseChatEngine(harnessSettings, active);
    agents.push({
      id: active,
      label: (fromRaw && fromRaw.label) || ENGINE_FALLBACK_LABELS[active] || active,
      kind: (fromRaw && fromRaw.kind) || (active === "classic" || active === "harness" ? "native" : "cli"),
      available,
      ready: available && (fromRaw ? Boolean(fromRaw.ready) : active === "classic" || active === "harness"),
      detail: (fromRaw && fromRaw.detail) || "",
      supports_chat: available,
      supports_runs: Boolean(fromRaw && fromRaw.supports_runs),
      supports_plan: true,
      login_preset:
        fromRaw && typeof fromRaw.login_preset === "string" && fromRaw.login_preset.trim()
          ? fromRaw.login_preset.trim()
          : null,
      wb_profile:
        fromRaw && typeof fromRaw.wb_profile === "string" && fromRaw.wb_profile.trim()
          ? fromRaw.wb_profile.trim()
          : null,
    });
  }
  return agents;
}

export function quickRunWorkflowChoices(harnessSettings) {
  const raw =
    harnessSettings &&
    harnessSettings.wb_options &&
    Array.isArray(harnessSettings.wb_options.workflows)
      ? harnessSettings.wb_options.workflows
      : null;
  if (raw && raw.length) {
    return raw
      .filter((w) => w && w.id)
      .map((w) => ({
        id: String(w.id),
        label: String(w.label || w.id),
        description: typeof w.description === "string" ? w.description : "",
        recommended: Boolean(w.recommended),
      }));
  }
  return FALLBACK_QUICK_RUN_WORKFLOWS.map((w) => ({ ...w }));
}

export function quickRunProfileChoices(harnessSettings, runRoute) {
  const onlyAgy = Boolean(runRoute && runRoute.policy === "agy-only");
  const out = [
    {
      id: "auto",
      label: onlyAgy ? "Antigravity (policy locked)" : "Auto (recommended)",
      available: true,
    },
  ];
  const seen = new Set(["auto"]);
  const pushProfile = (id, label) => {
    const clean = String(id || "").trim();
    if (!clean || seen.has(clean)) return;
    if (onlyAgy && clean !== "agy-cli") return;
    seen.add(clean);
    out.push({ id: clean, label: String(label || clean), available: true });
  };

  const wbProfiles =
    harnessSettings &&
    harnessSettings.wb_options &&
    Array.isArray(harnessSettings.wb_options.profiles)
      ? harnessSettings.wb_options.profiles
      : [];
  for (const p of wbProfiles) {
    if (p && p.id && p.available !== false) {
      pushProfile(p.id, p.label || p.id);
    }
  }

  const availAgents =
    harnessSettings && Array.isArray(harnessSettings.available_agents)
      ? harnessSettings.available_agents
      : [];
  for (const a of availAgents) {
    if (a && a.available === true && a.supports_runs === true && a.wb_profile) {
      pushProfile(a.wb_profile, a.label || a.wb_profile);
    }
  }

  for (const a of runAgentChoices(runRoute)) {
    pushProfile(a.id, a.label);
  }

  return { profiles: out, onlyAgy };
}

export function quickRunFolderChoices(runRoute, projects = null, activeProjectId = "") {
  const folders = runFolderChoices(runRoute)
    .filter((f) => f.usable)
    .map((f) => ({
      value: f.kind === "scratch" && !f.exists ? "scratch" : f.path,
      path: f.path,
      name: f.name,
      label: f.label,
      kind: f.kind,
    }));

  let defaultValue = folders[0] ? folders[0].value : "";
  if (activeProjectId && Array.isArray(projects)) {
    const proj = projects.find((p) => p && p.id === activeProjectId && p.folder);
    if (proj) {
      const norm = String(proj.folder).replace(/[/\\]+$/, "");
      const match = folders.find(
        (f) => String(f.path || "").replace(/[/\\]+$/, "") === norm,
      );
      if (match) defaultValue = match.value;
    }
  }
  return { folders, defaultValue };
}

function todoGlyph(status) {
  switch (String(status || "pending").toLowerCase()) {
    case "done":
    case "completed":
      return "✓";
    case "in_progress":
    case "in-progress":
    case "running":
      return "◐";
    case "skipped":
    case "cancelled":
      return "–";
    default:
      return "○";
  }
}

function todoCssState(status) {
  switch (String(status || "pending").toLowerCase()) {
    case "done":
    case "completed":
      return "is-done";
    case "in_progress":
    case "in-progress":
    case "running":
      return "is-in-progress";
    case "skipped":
    case "cancelled":
      return "is-skipped";
    default:
      return "is-pending";
  }
}

export function buildTodoStrip(todos, { collapsed = false, onToggle = null } = {}) {
  const list = Array.isArray(todos) ? todos.filter((t) => t && t.title) : [];
  if (!list.length) return null;
  const doneCount = list.filter((t) => todoCssState(t.status) === "is-done").length;
  const activeItem = list.find((t) => todoCssState(t.status) === "is-in-progress") || null;

  const ul = el("ul", { class: "chat-todo-list", hidden: Boolean(collapsed) });
  for (const item of list) {
    const css = todoCssState(item.status);
    ul.append(
      el(
        "li",
        { class: "chat-todo-item " + css, attrs: { "data-todo-status": String(item.status || "pending") } },
        el("span", { class: "chat-todo-glyph", text: todoGlyph(item.status), attrs: { "aria-hidden": "true" } }),
        el("span", { class: "chat-todo-title", text: item.title }),
      ),
    );
  }

  let isCollapsed = Boolean(collapsed);
  const caret = el("span", {
    class: "chat-todo-caret",
    text: isCollapsed ? "▸" : "▾",
    attrs: { "aria-hidden": "true" },
  });

  const toggleBtn = el(
    "button",
    {
      class: "chat-todo-toggle",
      type: "button",
      attrs: { "aria-expanded": String(!isCollapsed) },
      on: {
        click: () => {
          isCollapsed = !isCollapsed;
          ul.hidden = isCollapsed;
          caret.textContent = isCollapsed ? "▸" : "▾";
          toggleBtn.setAttribute("aria-expanded", String(!isCollapsed));
          if (onToggle) onToggle(isCollapsed);
        },
      },
    },
    el(
      "span",
      { class: "chat-todo-summary" },
      caret,
      el("span", { text: "Tasks" }),
      chip(doneCount + "/" + list.length, doneCount === list.length ? "ok" : "accent"),
      activeItem ? el("span", { class: "chat-todo-current", text: activeItem.title }) : null,
    ),
  );

  return el(
    "section",
    {
      class: "chat-todo-strip",
      id: "chat-todo-strip",
      attrs: {
        "aria-label": "Current task checklist",
        "data-todo-count": String(list.length),
        "data-todo-done": String(doneCount),
      },
    },
    toggleBtn,
    ul,
  );
}

function buildChatControlsBar({
  chatMode = "chat",
  chatEngine = "",
  harnessSettings = null,
  streaming = false,
  quickRunOpen = false,
  showQuickRunBtn = false,
  onChangeChatMode = null,
  onChangeChatEngine = null,
  onToggleQuickRun = null,
}) {
  const modeVal = CHAT_MODES.some((m) => m.id === chatMode) ? chatMode : "chat";
  const rawEngine = String(
    chatEngine ||
      (harnessSettings && typeof harnessSettings.chat_engine === "string"
        ? harnessSettings.chat_engine
        : "harness"),
  )
    .trim()
    .toLowerCase();
  const agents = chatCapableAgents(harnessSettings, rawEngine);
  const activeEngine = agents.some((a) => a.id === rawEngine) ? rawEngine : agents[0].id;
  const selectedAgent = agents.find((a) => a.id === activeEngine) || agents[0];

  const modeGroup = el(
    "div",
    { class: "chat-controls-group chat-controls-mode-group" },
    el("span", { class: "chat-controls-label", text: "Mode" }),
    el(
      "div",
      {
        class: "chat-mode-pills",
        id: "chat-mode-pills",
        attrs: { role: "group", "aria-label": "Chat mode" },
      },
      CHAT_MODES.map((m) =>
        el("button", {
          class: "chat-pill-btn",
          type: "button",
          disabled: Boolean(streaming),
          text: m.label,
          attrs: {
            "data-chat-mode": m.id,
            "aria-pressed": String(modeVal === m.id),
            title: m.title || m.label,
          },
          on: {
            click: () => {
              if (onChangeChatMode) onChangeChatMode(m.id);
            },
          },
        }),
      ),
    ),
  );

  const engineGroup = el(
    "div",
    { class: "chat-controls-group chat-controls-agent-group" },
    el("span", { class: "chat-controls-label", text: "Agent" }),
    el(
      "div",
      {
        class: "chat-engine-pills",
        id: "chat-engine-pills",
        attrs: { role: "group", "aria-label": "Connected chat agent" },
      },
      agents.map((eng) => {
        const isSelected = activeEngine === eng.id;
        const statusHint = eng.detail
          ? eng.detail + (eng.ready ? " · Ready" : " · Sign-in may be needed")
          : eng.ready
            ? "Ready"
            : "Sign-in may be needed";
        return el(
          "button",
          {
            class: "chat-pill-btn chat-agent-pill",
            type: "button",
            disabled: Boolean(streaming),
            attrs: {
              "data-chat-engine": eng.id,
              "data-agent-ready": String(Boolean(eng.ready)),
              "aria-pressed": String(isSelected),
              title: statusHint,
            },
            on: {
              click: () => {
                if (onChangeChatEngine) onChangeChatEngine(eng.id);
              },
            },
          },
          el("span", {
            class: "chat-agent-dot " + (eng.ready ? "is-ready" : "is-idle"),
            attrs: { "aria-hidden": "true" },
          }),
          el("span", { class: "chat-agent-pill-label", text: eng.label }),
        );
      }),
    ),
  );

  const actionsWrap = el(
    "div",
    { class: "chat-controls-actions" },
    showQuickRunBtn && onToggleQuickRun
      ? el("button", {
          class: "btn sm quiet chat-quick-run-btn" + (quickRunOpen ? " is-open" : ""),
          id: "chat-quick-run-btn",
          type: "button",
          text: quickRunOpen ? "Close run" : "Start run…",
          attrs: {
            "aria-expanded": String(Boolean(quickRunOpen)),
            "aria-controls": "chat-quick-run-panel",
          },
          on: { click: () => onToggleQuickRun() },
        })
      : null,
    el(
      "div",
      { class: "chat-controls-links" },
      el("a", { class: "link", id: "chat-open-plugins", href: "#/plugins", text: "Plugins" }),
      el("a", { class: "link", id: "chat-open-settings", href: "#/settings", text: "Settings" }),
    ),
  );

  const fh = harnessSettings && harnessSettings.freehand ? harnessSettings.freehand : null;
  const freehandMissing = Boolean(activeEngine === "freehand" && fh && fh.available === false);
  const selectedCliNeedsSignIn = Boolean(
    selectedAgent &&
      selectedAgent.kind === "cli" &&
      !selectedAgent.ready &&
      !directAccount &&
      !freehandMissing &&
      (harnessSettings !== null || activeEngine === "freehand"),
  );

  let noteNode = null;
  if (modeVal === "plan" || modeVal === "freeform" || freehandMissing || selectedCliNeedsSignIn) {
    const parts = [];
    if (modeVal === "plan") {
      parts.push(
        el("span", {
          text: "Plan mode: read-only planning and clarifying questions before changing files.",
        }),
      );
    } else if (modeVal === "freeform") {
      parts.push(
        el("span", {
          text: "Freeform mode: autonomous execution using connected tools and plugins, asking at key choices.",
        }),
      );
    }
    if (freehandMissing) {
      parts.push(
        el("a", {
          class: "link",
          href: "#/settings",
          text: "FreeHand is not installed yet — see setup in Settings ›",
        }),
      );
    } else if (selectedCliNeedsSignIn) {
      const fallbackPreset =
        activeEngine === "freehand" && fh && fh.provider === "vertex"
          ? "freehand-login-vertex"
          : selectedAgent.login_preset;
      const loginHref = fallbackPreset
        ? "#/terminal?preset=" + encodeURIComponent(fallbackPreset)
        : "#/terminal";
      parts.push(
        el("a", {
          class: "link",
          id: "chat-agent-signin-link",
          href: loginHref,
          text: selectedAgent.label + " needs sign-in — open Web Terminal ›",
        }),
      );
    }
    noteNode = el("p", { class: "chat-controls-note", id: "chat-controls-note" }, parts);
  }

  return el(
    "div",
    { class: "chat-controls-bar", id: "chat-controls-bar" },
    el("div", { class: "chat-controls-row" }, modeGroup, actionsWrap),
    engineGroup,
    noteNode,
  );
}

function buildQuickRunNotice(quickRun, onDismissQuickRunNotice) {
  if (!quickRun || quickRun.open || !quickRun.launched) return null;
  const launched = quickRun.launched;
  const href = launched.runId
    ? "#/runs/" + encodeURIComponent(launched.runId)
    : "#/runs";
  const linkLabel = launched.runId ? "Open live run ›" : "Open Runs ›";
  return el(
    "div",
    {
      class: "chat-quick-run-notice",
      id: "chat-quick-run-notice",
      attrs: { role: "status", "aria-live": "polite" },
    },
    el(
      "div",
      { class: "chat-quick-run-notice-main" },
      mark("ok"),
      el("span", {
        class: "chat-quick-run-notice-text",
        text: launched.message || "Run started.",
      }),
      el("a", { class: "link", id: "chat-quick-run-link", href, text: linkLabel }),
    ),
    onDismissQuickRunNotice
      ? el(
          "button",
          {
            class: "btn icon sm quiet",
            type: "button",
            attrs: { "aria-label": "Dismiss run notice" },
            on: { click: () => onDismissQuickRunNotice() },
          },
          icon("close"),
        )
      : null,
  );
}

function buildQuickRunPanel({
  quickRun,
  harnessSettings = null,
  runRoute = null,
  projects = null,
  activeProjectId = "",
  onChangeQuickRun = null,
  onSubmitQuickRun = null,
  onCloseQuickRun = null,
  onRetryQuickRun = null,
}) {
  if (!quickRun || !quickRun.open) return null;

  const busy = Boolean(quickRun.busy);
  const head = el(
    "div",
    { class: "chat-quick-run-head" },
    el(
      "div",
      { class: "chat-quick-run-head-copy" },
      el("h2", { class: "chat-quick-run-title", id: "chat-quick-run-title", text: "Start a run" }),
      el("p", {
        class: "chat-quick-run-sub",
        text: "Runs in an isolated worktree while you keep chatting.",
      }),
    ),
    el(
      "button",
      {
        class: "btn icon sm quiet",
        type: "button",
        id: "chat-quick-run-close",
        disabled: busy,
        attrs: { "aria-label": "Close Start a run" },
        on: { click: () => onCloseQuickRun && onCloseQuickRun() },
      },
      icon("close"),
    ),
  );

  const card = el(
    "section",
    {
      class: "chat-quick-run-card",
      id: "chat-quick-run-panel",
      tabindex: -1,
      attrs: { "aria-labelledby": "chat-quick-run-title" },
    },
    head,
  );

  if (quickRun.loading && !runRoute) {
    card.append(skeleton(3, "run choices"));
    return card;
  }

  if (quickRun.loadError && !runRoute) {
    card.append(
      notice("danger", quickRun.loadError, {
        title: "Could not load folders",
        actions: [
          onRetryQuickRun
            ? el("button", {
                class: "btn sm primary",
                type: "button",
                text: "Try again",
                on: { click: () => onRetryQuickRun() },
              })
            : null,
          el("button", {
            class: "btn sm",
            type: "button",
            text: "Cancel",
            on: { click: () => onCloseQuickRun && onCloseQuickRun() },
          }),
        ].filter(Boolean),
      }),
    );
    return card;
  }

  const { folders, defaultValue: defaultFolder } = quickRunFolderChoices(
    runRoute,
    projects,
    activeProjectId,
  );
  const chosenFolder = folders.some((f) => f.value === quickRun.folder)
    ? quickRun.folder
    : defaultFolder;

  const { profiles, onlyAgy } = quickRunProfileChoices(harnessSettings, runRoute);
  const chosenProfile =
    !onlyAgy && profiles.some((p) => p.id === quickRun.profile)
      ? quickRun.profile
      : profiles[0]
        ? profiles[0].id
        : "auto";

  const workflows = quickRunWorkflowChoices(harnessSettings);
  const defaultWorkflow =
    (workflows.find((w) => w.recommended) || workflows[0] || { id: "explain-loop" }).id;
  const chosenWorkflow = workflows.some((w) => w.id === quickRun.workflow)
    ? quickRun.workflow
    : defaultWorkflow;

  if (!folders.length && runRoute) {
    card.append(
      notice(
        "warn",
        "No allowed project folder is available on the server yet. Add a project or configure run folders in eva.toml.",
        { title: "Cannot start a run yet" },
      ),
    );
    return card;
  }

  const taskInput = el("textarea", {
    id: "chat-quick-run-task",
    class: "chat-quick-run-task",
    rows: 2,
    value: quickRun.task || "",
    placeholder: "Describe what you want built, fixed, or investigated…",
    disabled: busy,
    attrs: {
      required: "",
      ...(quickRun.errorField === "task" ? { "aria-invalid": "true" } : {}),
    },
    on: {
      input: (ev) => {
        if (onChangeQuickRun) onChangeQuickRun("task", ev.target.value);
      },
    },
  });

  const profileSelect = el(
    "select",
    {
      id: "chat-quick-run-profile",
      disabled: busy || onlyAgy,
      on: {
        change: (ev) => {
          if (onChangeQuickRun) onChangeQuickRun("profile", ev.target.value);
        },
      },
    },
    profiles.map((p) =>
      el("option", {
        value: p.id,
        selected: p.id === chosenProfile,
        text: p.label,
      }),
    ),
  );

  const folderSelect = el(
    "select",
    {
      id: "chat-quick-run-folder",
      disabled: busy || !folders.length,
      on: {
        change: (ev) => {
          if (onChangeQuickRun) onChangeQuickRun("folder", ev.target.value);
        },
      },
    },
    folders.map((f) =>
      el("option", {
        value: f.value,
        selected: f.value === chosenFolder,
        text: f.label,
      }),
    ),
  );

  const workflowField = el(
    "fieldset",
    { class: "chat-quick-run-workflows" },
    el("legend", { class: "field-label", text: "Workflow" }),
    el(
      "div",
      { class: "chat-quick-run-wf-list" },
      workflows.map((wf) => {
        const checked = wf.id === chosenWorkflow;
        return el(
          "label",
          {
            class: "chat-quick-run-wf-option" + (checked ? " is-selected" : ""),
            attrs: { for: "chat-quick-run-wf-" + wf.id },
          },
          el("input", {
            type: "radio",
            name: "chat-quick-run-workflow",
            id: "chat-quick-run-wf-" + wf.id,
            value: wf.id,
            checked,
            disabled: busy,
            on: {
              change: () => {
                if (onChangeQuickRun) onChangeQuickRun("workflow", wf.id);
              },
            },
          }),
          el(
            "span",
            { class: "chat-quick-run-wf-body" },
            el(
              "span",
              { class: "chat-quick-run-wf-top" },
              el("span", { class: "chat-quick-run-wf-label", text: wf.label }),
              wf.recommended ? chip("Recommended", "accent") : null,
            ),
            wf.description
              ? el("span", { class: "chat-quick-run-wf-desc", text: wf.description })
              : null,
          ),
        );
      }),
    ),
  );

  const form = el(
    "form",
    {
      class: "chat-quick-run-form",
      id: "chat-quick-run-form",
      attrs: { novalidate: "" },
      on: {
        submit: (ev) => {
          ev.preventDefault();
          if (onSubmitQuickRun) onSubmitQuickRun();
        },
      },
    },
    quickRun.error
      ? el(
          "div",
          { class: "chat-quick-run-error", id: "chat-quick-run-error" },
          notice("danger", quickRun.error),
        )
      : null,
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", attrs: { for: "chat-quick-run-task" }, text: "Task" }),
      taskInput,
    ),
    el(
      "div",
      { class: "chat-quick-run-grid" },
      el(
        "div",
        { class: "field" },
        el("label", {
          class: "field-label",
          attrs: { for: "chat-quick-run-profile" },
          text: "Agent / Harness",
        }),
        profileSelect,
      ),
      el(
        "div",
        { class: "field" },
        el("label", {
          class: "field-label",
          attrs: { for: "chat-quick-run-folder" },
          text: "Project / Folder",
        }),
        folderSelect,
      ),
    ),
    workflowField,
    el(
      "div",
      { class: "chat-quick-run-actions" },
      el("button", {
        class: "btn sm primary",
        type: "submit",
        id: "chat-quick-run-submit",
        disabled: busy || !folders.length,
        text: busy ? "Launching…" : "Launch run",
      }),
      el("button", {
        class: "btn sm",
        type: "button",
        id: "chat-quick-run-cancel",
        disabled: busy,
        text: "Cancel",
        on: { click: () => onCloseQuickRun && onCloseQuickRun() },
      }),
    ),
  );

  card.append(form);
  return card;
}

function collectUniqueById(primaryList, singleItem) {
  const out = [];
  const seen = new Set();
  if (Array.isArray(primaryList)) {
    for (const item of primaryList) {
      if (!item || typeof item !== "object") continue;
      const key = item.id ? String(item.id) : "";
      if (key && seen.has(key)) continue;
      if (key) seen.add(key);
      out.push(item);
    }
  }
  if (singleItem && typeof singleItem === "object") {
    const key = singleItem.id ? String(singleItem.id) : "";
    if (!key || !seen.has(key)) {
      out.push(singleItem);
    }
  }
  return out;
}

function messageApprovalsList(msg) {
  return collectUniqueById(msg && msg.approvals, msg && msg.approval);
}

function messageQuestionsList(msg) {
  return collectUniqueById(msg && msg.questions, null);
}

function streamingApprovalsList(streaming) {
  return collectUniqueById(streaming && streaming.approvals, streaming && streaming.approval);
}

function streamingQuestionsList(streaming) {
  return collectUniqueById(streaming && streaming.questions, null);
}

// Old transcripts have no turn IDs. Never pair a tagged reply by position
// or by prompt text, even when two consecutive questions are identical.
export function questionOutcome(messages, question) {
  const index = messages.indexOf(question);
  if (index < 0 || question.sender !== "user") return "";
  let answer;
  for (const row of messages.slice(index + 1)) {
    if (row.sender === "user" && (!question.turn_id || row.turn_id === question.turn_id)) break;
    if (row.sender === "assistant" && (row.turn_id || "") === (question.turn_id || "")) {
      answer = row;
      break;
    }
  }
  const outcome = question.turn_outcome;
  if (["checking", "running", "unverified", "unsaved", "stopped", "failed", "empty"].includes(outcome)) return outcome;
  if (answer?.stopped) return "stopped";
  if (answer?.notices?.some((notice) => notice.kind === "empty_answer")) return "empty";
  if (answer?.model_used === "offline-router") return "failed";
  if (answer) return String(answer.content || "").trim() ? "" : "empty";
  return outcome === "interrupted" ? outcome : "legacy";
}

// Show a late completion directly under its own question. Preserve the order
// of unpaired older rows and never change the underlying history.
function pairChatReplies(messages) {
  const rows = [];
  for (const msg of messages) {
    if (msg.turn_id && msg.sender === "assistant") {
      // Some streams reuse IDs. Keep their replies with the most recent
      // matching question so a new approval stays below the old decision.
      const question = rows.findLastIndex(m => m.sender === "user" && m.turn_id === msg.turn_id);
      if (question >= 0) {
        rows.splice(question + 1, 0, msg);
        continue;
      }
    }
    rows.push(msg);
  }
  return rows;
}

// Only saved destinations belong in the transcript. A draft selection may
// be changed or cancelled, and legacy messages have no recorded destination.
function replyLabelFor(agentName, report) {
  const names = new Map();
  for (const item of signIns(report)) names.set(item.agent + "/" + item.id, item.label.trim());
  for (const engine of ["harness", "omp", "pi"]) {
    for (const item of directChatAccounts(report, engine)) names.set(engine + "/" + item.id, item.label.trim());
  }
  return (question, answer) => {
    if (question?.sender !== "user" || (answer?.turn_id && answer.turn_id !== question.turn_id)) return agentName;
    const engine = question.route_engine;
    if (!Object.hasOwn(ENGINE_FALLBACK_LABELS, engine)) return agentName;
    const fallback = answer?.backup || answer?.notices?.some(n=>n.kind==="agent_backup");
    const account = fallback ? "Backup · " + (answer.model_used || "Switching…")
      : names.get(engine + "/" + question.route_profile);
    return [agentName, ENGINE_FALLBACK_LABELS[engine], account].filter(Boolean).join(" · ");
  };
}

function buildMessageItem(
  msg,
  agentName = "Eva",
  {
    hasPendingApprovals = false,
    onOpenApprovals = null,
    onSuggestions = null,
    streaming = false,
    onContinue = null,
    approvalProps = null,
    questionProps = null,
  } = {},
) {
  const isUser = msg.sender === "user";
  const label = isUser ? "You" : agentName;

  const bubble = el("div", { class: "chat-bubble" + (isUser ? "" : " md-body") });
  if (isUser) {
    bubble.textContent = msg.content || "";
  } else {
    bubble.append(renderMarkdown(msg.content || ""));
  }

  const isStopped = Boolean(!isUser && msg.stopped);
  const isCutOff = Boolean(!isUser && !isStopped && msg.cutOff);
  const statusBar =
    isStopped || isCutOff
      ? el(
          "div",
          { class: "chat-msg-status" },
          el("span", {
            class: "chat-msg-status-text",
            text: isStopped ? "Stopped" : "Cut off",
          }),
          onContinue
            ? el("button", {
                class: "btn link sm chat-continue-btn",
                type: "button",
                disabled: Boolean(streaming),
                text: "Continue",
                on: { click: () => onContinue(msg) },
              })
            : null,
        )
      : null;

  const inlineApprovals =
    !isUser && approvalProps
      ? messageApprovalsList(msg).map((card) =>
          buildApprovalCard(card, { ...approvalProps, inline: true }),
        )
      : [];

  const inlineQuestions = !isUser
    ? messageQuestionsList(msg)
        .map((batch) =>
          buildQuestionBatchCard(batch, {
            inline: true,
            draft: questionProps && questionProps.draftsById ? questionProps.draftsById[batch.id] : null,
            submitting: Boolean(
              questionProps && questionProps.submittingId && questionProps.submittingId === batch.id,
            ),
            error:
              questionProps && questionProps.errorsById ? questionProps.errorsById[batch.id] || "" : "",
            onChangeDraft: questionProps ? questionProps.onChangeDraft : null,
            onSubmit: questionProps ? questionProps.onSubmit : null,
          }),
        )
        .filter(Boolean)
    : [];

  const whatEvaDid = !isUser
    ? buildWhatEvaDid(msg.tools_used, msg.tools_used_omitted || 0, msg.steps, msg.notices)
    : null;

  return el(
    "article",
    { class: "chat-msg " + (isUser ? "is-user" : "is-assistant") },
    el("span", { class: "chat-msg-label", text: label }),
    ...inlineApprovals,
    ...inlineQuestions,
    bubble,
    whatEvaDid,
    statusBar,
    !isUser ? buildMessageNotices(msg.notices, { hasPendingApprovals, onOpenApprovals, onSuggestions }) : null,
  );
}

// Keep DOM and collapse state intact when an unrelated stream field changes.
// The server supplies a new array for each task or activity snapshot.
const streamValues = new WeakMap();
function streamFieldChanged(node, next) {
  if (streamValues.get(node) === next) return false;
  streamValues.set(node, next);
  return true;
}

function buildStreamingItem(
  streaming,
  agentName = "Eva",
  approvalProps = null,
  questionProps = null,
  { todosCollapsed = false, onToggleTodos = null } = {},
) {
  const body = el("div", {
    class: "chat-bubble md-body",
    id: "chat-streaming-body",
    hidden: !streaming.text,
  });
  if (streaming.text) {
    body.append(renderMarkdown(streaming.text));
  }

  const liveTodosHost = el("div", { id: "chat-streaming-todos" });
  const todoStrip = buildTodoStrip(streaming.todos, {
    collapsed: todosCollapsed,
    onToggle: onToggleTodos,
  });
  if (todoStrip) liveTodosHost.append(todoStrip);

  const liveStepsHost = el("div", { id: "chat-streaming-steps" });
  const liveSteps = buildWhatEvaDid(null, 0, streaming.finishedSteps);
  if (liveSteps) liveStepsHost.append(liveSteps);
  streamValues.set(liveTodosHost, streaming.todos);
  streamValues.set(liveStepsHost, streaming.finishedSteps);
  streamValues.set(body, streaming.text);

  const approvals = streamingApprovalsList(streaming);
  const inlineApprovals = approvalProps
    ? approvals.map((card) => buildApprovalCard(card, { ...approvalProps, inline: true }))
    : [];

  const questions = streamingQuestionsList(streaming);
  const inlineQuestions = questions
    .map((batch) =>
      buildQuestionBatchCard(batch, {
        inline: true,
        draft: questionProps && questionProps.draftsById ? questionProps.draftsById[batch.id] : null,
        submitting: Boolean(
          questionProps && questionProps.submittingId && questionProps.submittingId === batch.id,
        ),
        error:
          questionProps && questionProps.errorsById ? questionProps.errorsById[batch.id] || "" : "",
        onChangeDraft: questionProps ? questionProps.onChangeDraft : null,
        onSubmit: questionProps ? questionProps.onSubmit : null,
      }),
    )
    .filter(Boolean);

  const hasPendingApproval = approvals.some(
    (a) => String((a && a.status) || "").toLowerCase() === "pending",
  );
  const hasPendingQuestion = questions.some(
    (b) => String((b && b.status) || "pending").toLowerCase() === "pending",
  );

  return el(
    "article",
    { class: "chat-msg is-assistant", id: "chat-streaming-msg" },
    el("span", { class: "chat-msg-label", text: agentName }),
    el(
      "div",
      { class: "chat-activity-live", attrs: { "aria-live": "polite" } },
      mark(hasPendingApproval || hasPendingQuestion ? "warn" : "busy"),
      el("span", { class: "chat-activity-text", text: streaming.activityText || "Thinking…" }),
    ),
    liveTodosHost,
    ...inlineApprovals,
    ...inlineQuestions,
    body,
    liveStepsHost,
  );
}

export function patchChatStreaming(streaming) {
  const node = document.getElementById("chat-streaming-msg");
  if (!node || !streaming) return false;

  // Verify every inline approval by BOTH id and status so a second prompt is never dropped.
  const expectedApprovals = streamingApprovalsList(streaming);
  const approvalEls = Array.from(node.querySelectorAll(".approval-card.is-inline"));
  if (approvalEls.length !== expectedApprovals.length) return false;
  for (let i = 0; i < expectedApprovals.length; i += 1) {
    const elCard = approvalEls[i];
    const want = expectedApprovals[i];
    if (elCard.getAttribute("data-approval-id") !== String(want.id || "")) return false;
    if (
      elCard.getAttribute("data-approval-status") !== String(want.status || "").toLowerCase()
    ) {
      return false;
    }
  }

  // Verify every inline question batch by BOTH id and status so new/answered batches mount cleanly.
  const expectedQuestions = streamingQuestionsList(streaming);
  const questionEls = Array.from(node.querySelectorAll(".question-batch-card.is-inline"));
  if (questionEls.length !== expectedQuestions.length) return false;
  for (let i = 0; i < expectedQuestions.length; i += 1) {
    const elCard = questionEls[i];
    const want = expectedQuestions[i];
    const wantStatus = String(
      want.status || (want.response ? (want.response.cancelled ? "cancelled" : "answered") : "pending"),
    ).toLowerCase();
    if (elCard.getAttribute("data-question-batch-id") !== String(want.id || "")) return false;
    if (elCard.getAttribute("data-question-batch-status") !== wantStatus) return false;
  }

  const textEl = node.querySelector(".chat-activity-text");
  if (textEl) {
    const nextText = streaming.activityText || "Thinking…";
    if (textEl.textContent !== nextText) {
      textEl.textContent = nextText;
    }
  }

  const todosHost = document.getElementById("chat-streaming-todos");
  if (todosHost && streamFieldChanged(todosHost, streaming.todos)) {
    const prevToggle = todosHost.querySelector(".chat-todo-toggle");
    const wasCollapsed = prevToggle ? prevToggle.getAttribute("aria-expanded") === "false" : false;
    clear(todosHost);
    const todoStrip = buildTodoStrip(streaming.todos, { collapsed: wasCollapsed });
    if (todoStrip) todosHost.append(todoStrip);
  }

  const body = document.getElementById("chat-streaming-body");
  if (body && streamFieldChanged(body, streaming.text)) {
    if (streaming.text) {
      body.hidden = false;
      clear(body);
      body.append(renderMarkdown(streaming.text));
      hydrateArtifactImages(body);
    } else {
      body.hidden = true;
    }
  }
  const stepsHost = document.getElementById("chat-streaming-steps");
  if (stepsHost && streamFieldChanged(stepsHost, streaming.finishedSteps)) {
    const wasOpen = Boolean(stepsHost.querySelector("details[open]"));
    clear(stepsHost);
    const liveSteps = buildWhatEvaDid(null, 0, streaming.finishedSteps);
    if (liveSteps) {
      if (wasOpen) liveSteps.setAttribute("open", "");
      stepsHost.append(liveSteps);
    }
  }
  return true;
}

function autoResizeTextarea(textarea) {
  if (!textarea) return;
  const lines = String(textarea.value || "").split("\n").length;
  textarea.rows = Math.max(1, Math.min(8, lines));
}

function findReadyLane(lanesData) {
  const lanes = Array.isArray(lanesData && lanesData.lanes) ? lanesData.lanes : [];
  return lanes.find((l) => l && l.enabled !== false && l.reachable === true) || null;
}

function findReachableLocalLane(lanesData) {
  const lanes = Array.isArray(lanesData && lanesData.lanes) ? lanesData.lanes : [];
  return (
    lanes.find((l) => {
      if (!l || l.enabled === false || l.reachable !== true) return false;
      const kind = String(l.kind || "").toLowerCase();
      const host = String(l.host || "").toLowerCase();
      return (
        kind === "local" ||
        kind.includes("openai-compatible") ||
        host === "127.0.0.1" ||
        host === "localhost" ||
        host === "::1"
      );
    }) || null
  );
}

function activeLocalModelName(lanesData, serversData) {
  const endpoints = Array.isArray(serversData && serversData.endpoints)
    ? serversData.endpoints
    : Array.isArray(serversData && serversData.servers)
      ? serversData.servers
      : [];
  for (const s of endpoints) {
    if (!s || s.reachable === false) continue;
    if (Array.isArray(s.models) && s.models.length) {
      const loaded = s.models.find((m) => m && typeof m === "object" && m.loaded === true);
      const first = loaded || s.models[0];
      if (typeof first === "string" && first.trim()) return first.trim();
      if (first && typeof first.name === "string" && first.name.trim()) return first.name.trim();
      if (first && typeof first.id === "string" && first.id.trim()) return first.id.trim();
    }
  }
  const localLane = findReachableLocalLane(lanesData);
  if (localLane) {
    if (typeof localLane.model === "string" && localLane.model.trim()) return localLane.model.trim();
    if (typeof localLane.label === "string" && localLane.label.trim()) return localLane.label.trim();
  }
  return "";
}

function accountWelcome(choices, selected, choose, dismiss, busy) {
  const extra = choices.length > 3 ? el("details", {
    class: "chat-start-extra", open: choices.slice(3).some(p => p.id === selected),
  }, el("summary", { text: "More accounts (" + (choices.length - 3) + ")" })) : null;
  const list = el("div", {
    class: "chat-start-choices",
    attrs: { role: "group", "aria-label": "Available accounts" },
  });
  for (const [index, p] of choices.entries()) {
    const name = p.agent ? ENGINE_FALLBACK_LABELS[p.agent] : connectionSummary(p) || "API account";
    (index < 3 ? list : extra).append(el("button", {
      id: "chat-use-" + p.id, class: "chat-start-choice", type: "button", disabled: busy,
      attrs: { "aria-pressed": selected === p.id },
      on: { click: () => choose(p.id) },
    },
    el("span", { class: "chat-start-copy" },
      el("strong", { text: p.label }),
      el("span", { text: p.agent === "freehand" ? "FreeHand · Runs commands without asking" : name })),
    el("span", { class: "chat-start-action", text: selected === p.id ? "Selected" : "Choose" })));
  }
  if (extra) list.append(extra);
  return el("section", {
    class: "panel chat-welcome chat-signins", id: "chat-welcome",
    attrs: { "aria-labelledby": "chat-welcome-title" },
  },
  el("div", { class: "chat-welcome-head" },
    el("div", { class: "chat-welcome-intro" },
      el("h2", { class: "chat-welcome-title", id: "chat-welcome-title", text: "Choose an account" }),
      el("p", { class: "chat-welcome-lede", text: "You can switch before each message." })),
    dismiss && el("button", { class: "btn icon sm quiet chat-welcome-close", type: "button",
      attrs: { "aria-label": "Close welcome" }, on: { click: dismiss } }, icon("close"))),
  list,
  el("div", { class: "chat-start-more" },
    el("a", { class: "link", href: "#/models", text: "Manage accounts" })));
}

const OMP_THINKING_LEVELS = new Set(["off", "minimal", "low", "medium", "high", "xhigh", "max"]);
const VERTEX_THINKING_LEVELS = ["low", "medium", "high", "xhigh", "max"];

function ompProviderCategory(provider) {
  const key = String(provider || "").trim().toLowerCase();
  if (key === "google-vertex") {
    return { group: "Google Vertex · Vertex AI", badge: "Vertex AI", badgeKind: "ok" };
  }
  if (key === "openai-codex") {
    return { group: "OpenAI Codex · Subscription", badge: "Subscription", badgeKind: "ok" };
  }
  if (key === "anthropic") {
    return { group: "Anthropic · Subscription", badge: "Subscription", badgeKind: "ok" };
  }
  if (key === "github-copilot") {
    return { group: "GitHub Copilot · Subscription", badge: "Subscription", badgeKind: "ok" };
  }
  if (key === "openrouter") {
    return { group: "OpenRouter", badge: "OpenRouter", badgeKind: "accent" };
  }
  if (["local", "ollama", "lm-studio", "llama.cpp", "llamacpp"].includes(key) || key.startsWith("local")) {
    return { group: "Local", badge: "Local", badgeKind: "" };
  }
  return {
    group: formatOmpProviderLabel(key) + " · Cloud",
    badge: "Cloud",
    badgeKind: "ok",
  };
}

function laneCategory(lane) {
  if (!lane) return { group: "Local", badge: "Local", badgeKind: "" };
  const cat = String(lane.category || "").toLowerCase();
  const kind = String(lane.kind || "").toLowerCase();
  const prov = String(lane.provider || "").toLowerCase();
  const lbl = String(lane.label || "").toLowerCase();
  if (kind === "vertex" || prov.includes("vertex") || lbl.includes("vertex")) {
    return { group: "Vertex AI", badge: "Vertex AI", badgeKind: "ok" };
  }
  if (cat === "federated_api" || prov.includes("openrouter") || lbl.includes("openrouter")) {
    return { group: "OpenRouter", badge: "OpenRouter", badgeKind: "accent" };
  }
  if (cat === "subscription") {
    return { group: "Subscriptions", badge: "Subscription", badgeKind: "ok" };
  }
  if (cat === "local" || kind === "local" || lane.host === "127.0.0.1" || lane.host === "localhost") {
    return { group: "Local", badge: "Local", badgeKind: "" };
  }
  return { group: "Cloud & API", badge: "Cloud", badgeKind: "accent" };
}

function nativeChoices(chatAccounts, lanesData) {
  const catalogLanes = Array.isArray(chatAccounts?.catalog)
    ? chatAccounts.catalog.filter((c) => c && c.kind === "lane" && c.ready)
    : [];
  const rawLanes = (Array.isArray(lanesData?.lanes) ? lanesData.lanes : [])
    .filter((l) => l && l.enabled !== false && l.reachable === true);
  return catalogLanes.length
    ? catalogLanes.map((c) => ({
        id: String(c.selector || c.id || "").replace(/^lane:/, ""),
        label: c.model_label || c.provider_label || c.id,
        model: c.model || "",
        provider: c.provider || "",
        provider_label: c.provider_label || "",
        kind: c.category,
        isDefault: c.is_chat_default,
        category: c.category || "",
        category_label: c.category_label || "",
        thinking_levels: Array.isArray(c.thinking_levels) ? c.thinking_levels : [],
        default_thinking: c.default_thinking || "",
      }))
    : rawLanes.map((l) => ({
        id: l.id,
        label: l.label || l.model || l.id,
        model: l.model || "",
        provider: l.kind || "",
        kind: l.kind || "",
        host: l.host || "",
        category: "",
        category_label: "",
        thinking_levels: String(l.kind || "").toLowerCase() === "vertex" ? VERTEX_THINKING_LEVELS : [],
        default_thinking: "",
      }));
}

function splitNativeChatModel(raw) {
  const value = String(raw || "").trim();
  if (!value) return { laneId: "", thinking: "" };
  if (value.startsWith("thinking:")) {
    const level = value.slice("thinking:".length).trim().toLowerCase();
    return { laneId: "", thinking: OMP_THINKING_LEVELS.has(level) ? level : "" };
  }
  if (value.startsWith("lane:")) {
    const rest = value.slice("lane:".length);
    const idx = rest.lastIndexOf(":");
    if (idx > 0) {
      const lvl = rest.slice(idx + 1).trim().toLowerCase();
      if (OMP_THINKING_LEVELS.has(lvl)) {
        return { laneId: rest.slice(0, idx), thinking: lvl };
      }
    }
    return { laneId: rest, thinking: "" };
  }
  return { laneId: "", thinking: "" };
}

function composeNativeChatModel(laneId, thinking) {
  const id = String(laneId || "").trim();
  const lvl = String(thinking || "").trim().toLowerCase();
  if (id && lvl) return "lane:" + id + ":" + lvl;
  if (id) return "lane:" + id;
  if (lvl) return "thinking:" + lvl;
  return "";
}

function formatEffortLabel(level) {
  const key = String(level || "").trim().toLowerCase();
  if (!key) return "Default";
  if (key === "xhigh") return "XHigh";
  return key.charAt(0).toUpperCase() + key.slice(1);
}

const compactPillModelLabel = shortModelDisplay;

function splitOmpModelSelector(raw, models = []) {
  const value = String(raw || "").trim();
  if (!value || !value.includes("/")) return { base: value, thinking: "" };
  if (models.some((m) => m.selector === value)) return { base: value, thinking: "" };
  const idx = value.lastIndexOf(":");
  if (idx > 0) {
    const base = value.slice(0, idx);
    const level = value.slice(idx + 1).toLowerCase();
    if (base.includes("/") && OMP_THINKING_LEVELS.has(level)) {
      return { base, thinking: level };
    }
  }
  return { base: value, thinking: "" };
}

function buildFirstRunWelcome({
  lanesData,
  lanesUnavailable,
  loadingSetup,
  recommendation,
  machinesData,
  packsData,
  serversData,
  activeReadyLabel = "",
  activeReadyBadge = "",
  activeReadyBadgeKind = "",
  activeProjectName = "",
  onDismiss,
}) {
  const steps = [];

  if (!lanesUnavailable && lanesData) {
    const readyLane = findReadyLane(lanesData);
    if (readyLane) {
      const label = readyLane.label || readyLane.id || "Model";
      steps.push({
        done: true,
        title: "A model is ready: " + label,
        detail: "You can start typing below whenever you are ready.",
        href: "#/settings",
        linkText: "Settings",
      });
    } else {
      steps.push({
        done: false,
        title: "No model answers yet",
        detail: "Start a local model server or sign in to a model tool, then check your models in Settings.",
        href: "#/settings",
        linkText: "Open Settings",
      });
    }
  }

  const packsList = Array.isArray(packsData && packsData.packs) ? packsData.packs : [];
  const readyPacks = packsList.filter((p) => p && p.status && p.status.state === "ready");
  steps.push({
    done: readyPacks.length > 0,
    title: "Choose what to use Eva for",
    detail:
      readyPacks.length > 0
        ? readyPacks.length === 1
          ? (readyPacks[0].name || "1 pack") + " is ready on this computer."
          : readyPacks.length + " packs are ready on this computer."
        : "Pick a pack to set up a matching local model and starter helpers.",
    href: "#/packs",
    linkText: "Packs",
  });

  const pick = recommendation && recommendation.recommendation && recommendation.recommendation.pick;
  if (pick) {
    const modelLabel = pick.label || pick.model || pick.id || "a local model";
    const localLane = !lanesUnavailable && lanesData ? findReachableLocalLane(lanesData) : null;
    const answeringModel = localLane ? activeLocalModelName(lanesData, serversData) : "";
    if (localLane) {
      const sameModel =
        answeringModel &&
        (answeringModel.toLowerCase().includes(modelLabel.toLowerCase()) ||
          modelLabel.toLowerCase().includes(answeringModel.toLowerCase()));
      if (sameModel) {
        steps.push({
          done: true,
          title: answeringModel + " is answering locally",
          detail: "This computer's recommended local model is ready.",
          href: "#/models",
          linkText: "Models",
        });
      } else {
        steps.push({
          done: false,
          badgeText: "Optional",
          title: answeringModel
            ? answeringModel + " is answering now"
            : "A local model is answering now",
          detail:
            "As an optional next step, this computer can also run " +
            modelLabel +
            ".",
          href: "#/models",
          linkText: "Models",
        });
      }
    } else {
      steps.push({
        done: false,
        title: "This computer can run " + modelLabel,
        detail: "See what fits this computer and which local models are on disk.",
        href: "#/models",
        linkText: "Models",
      });
    }
  }

  if (machinesData && Array.isArray(machinesData.machines)) {
    const count = machinesData.machines.length;
    steps.push({
      done: count > 0,
      title: "Attach another computer",
      detail:
        count > 0
          ? count === 1
            ? "1 computer attached."
            : count + " computers attached."
          : "Optional — connect another computer over SSH to run models or tasks there.",
      href: "#/machines",
      linkText: "Machines",
    });
  }

  const stepList = el("ul", { class: "chat-welcome-steps" });
  if (loadingSetup) {
    stepList.append(el("li", { class: "chat-welcome-step-detail", text: "Checking this computer for setup options…" }));
  }
  for (const step of steps) {
    stepList.append(
      el(
        "li",
        { class: "chat-welcome-step" + (step.done ? " is-done" : "") },
        mark(step.done ? "ok" : "idle"),
        el(
          "div",
          { class: "chat-welcome-step-main" },
          el(
            "div",
            { class: "chat-welcome-step-head" },
            el("span", { class: "chat-welcome-step-title", text: step.title }),
            !step.done && step.badgeText
              ? el("span", { class: "chat-welcome-step-opt", text: step.badgeText })
              : null,
          ),
          step.detail ? el("p", { class: "chat-welcome-step-detail", text: step.detail }) : null,
          step.href
            ? el("a", {
                class: "link chat-welcome-step-link",
                href: step.href,
                text: step.linkText + " ›",
              })
            : null,
        ),
      ),
    );
  }

  const readyLane = findReadyLane(lanesData);
  const readyLabel = activeReadyLabel || (readyLane ? readyLane.label || readyLane.model || readyLane.id : "");
  if (readyLabel) {
    const setupDetails = el(
      "details",
      { class: "chat-setup-more", attrs: { "aria-busy": String(loadingSetup) } },
      el("summary", { text: "Setup & accounts" }),
      steps.length ? stepList : null,
      el(
        "div",
        { class: "chat-start-more" },
        el("a", { class: "btn sm quiet", href: "#/models", text: "Manage accounts" }),
        el("a", { class: "btn sm quiet", href: "#/first-steps", text: "Guided setup" }),
      ),
    );
    return el(
      "section",
      {
        class: "chat-welcome is-ready",
        id: "chat-welcome",
        attrs: { "aria-labelledby": "chat-welcome-title" },
      },
      el(
        "div",
        { class: "chat-ready-hero" },
        el("h2", {
          class: "chat-ready-title",
          id: "chat-welcome-title",
          text: activeProjectName ? "What should we work on in " + activeProjectName + "?" : "What can I help you build?",
        }),
        el(
          "div",
          { class: "chat-ready-bar" },
          el(
            "span",
            { class: "chat-ready-pill" },
            mark("ok"),
            el("span", { text: readyLabel }),
            activeReadyBadge ? chip(activeReadyBadge, activeReadyBadgeKind) : null,
          ),
          onDismiss
            ? el(
                "button",
                {
                  class: "btn icon sm quiet chat-welcome-close",
                  type: "button",
                  attrs: { "aria-label": "Close welcome" },
                  on: { click: () => onDismiss() },
                },
                icon("close"),
              )
            : null,
        ),
        setupDetails,
      ),
    );
  }

  const card = el(
    "section",
    {
      class: "panel chat-welcome",
      id: "chat-welcome",
      attrs: { "aria-labelledby": "chat-welcome-title" },
    },
    el(
      "div",
      { class: "chat-welcome-head" },
      el(
        "div",
        { class: "chat-welcome-intro" },
        el("h2", { class: "chat-welcome-title", id: "chat-welcome-title", text: "Welcome to Eva" }),
        el("p", {
          class: "chat-welcome-lede",
          text: "Choose an account for your first conversation. You can add a project or tools when you need them.",
        }),
      ),
      onDismiss
        ? el(
            "button",
            {
              class: "btn icon sm quiet chat-welcome-close",
              type: "button",
              attrs: { "aria-label": "Close welcome" },
              on: { click: () => onDismiss() },
            },
            icon("close"),
          )
        : null,
    ),
    el("div", { class: "chat-start-more" },
      el("a", { class: "btn primary", href: "#/models", text: "Connect a model" }),
      el("a", { class: "btn quiet", href: "#/first-steps", text: "Guided setup" })),
    steps.length ? el("details", { class: "chat-setup-more", attrs: { "aria-busy": String(loadingSetup) } },
      el("summary", { text: "Local models and other setup options" }), stepList) : null,
  );

  return card;
}

function buildNoModelBar(lanesData, lanesUnavailable, missing = false) {
  if (!missing && (lanesUnavailable || !lanesData || findReadyLane(lanesData))) return null;
  return el(
    "div",
    {
      class: "chat-no-model-bar",
      id: "chat-no-model-bar",
      attrs: { role: "status", "aria-live": "polite" },
    },
    mark("idle"),
    el(
      "span",
      { class: "chat-no-model-text" },
      el("a", { class: "link", href: "#/models", text: "Connect a model" }),
      missing ? " to send a message." : " or check ",
      missing ? null : el("a", { class: "link", href: "#/settings", text: "Settings" }),
      missing ? null : ".",
    ),
  );
}

export function renderChat(
  root,
  {
    loading,
    error,
    dots,
    activeDotId,
    threads,
    hasDefaultMessages,
    activeThreadId,
    newDraft,
    creatingThread,
    messages,
    approvals,
    activeTurnApprovalId = "",
    runsData,
    lanesData = null,
    lanesUnavailable = false,
    showFirstRunWelcome = false,
    loadingSetup = false,
    trialPractice = null,
    recommendation = null,
    machinesData = null,
    packsData = null,
    serversData = null,
    onDismissWelcome = null,
    streaming,
    draft,
    templateScope,
    decidingApprovalId,
    decidingApprovalSession = false,
    confirmingApproval,
    approvalErrors,
    sessionAllows = [],
    resettingSessionAllows = false,
    onResetSessionAllows = null,
    onSelectDot,
    onSelectThread,
    onNewThread,
    onOpenBringChat,
    onDraftChange,
    onSend,
    onOpenChatWork = null,
    onStop,
    onContinue,
    retryReview = null,
    onReviewRetry = null,
    onCancelRetry = null,
    onCheckReply = null,
    onOpenApprovals,
    onRequestConfirmApproval,
    onCancelConfirmApproval,
    onConfirmDecideApproval,
    runRoute = null,
    approvalRunChoices = null,
    onRunChoice = null,
    onRetry,
    // Projects (null when the daemon has no projects).
    projects = null,
    threadsHasMore = false,
    historyFilter = "",
    newChatProjectId = "",
    onHistoryFilter,
    onAddProject,
    onNewChatIn,
    draftHistory = null,
    onProjectActions,
    onFocusProject,
    onPickNewChatProject,
    onPickThreadProject = null,
    movingProject = "",
    onChatActions,
    // Chat mode, engine selector, multi-questions, live todo strip & quick run composer
    chatMode = "chat",
    chatEngine = "",
    chatAccounts = null,
    chatConnection = "",
    chatOmpModel = "",
    onChangeChatOmpModel = null,
    chatNativeModel = "",
    onChangeChatNativeModel = null,
    chatProfile = "",
    chatNeedsReview = false,
    chatProfileIssue = "",
    chatProfileChecking = false,
    chatPluginIssue = false,
    chatSendIssue = "",
    chatReviewProject = null,
    onChangeChatConnection = null,
    onAddChatSignIn = null,
    piSignIn = false,
    onChangeReviewProject = null,
    harnessSettings = null,
    onReviewPlugins = null,
    chatPluginLimit = null,
    chatNativeTools = false,
    chatProjectTools = false,
    chatProjectPolicy = "ask",
    chatRoutes = null,
    toggleAgentRoutes = null,
    chatProjectAccess = false,
    chatKeywords = false,
    chatPluginOptIn = false,
    onChoosePlugins = null,
    onChangeChatMode = null,
    onChangeChatEngine = null,
    onPickStarterFlow = null,
    quickRun = null,
    onToggleQuickRun = null,
    onChangeQuickRun = null,
    onSubmitQuickRun = null,
    onCloseQuickRun = null,
    onRetryQuickRun = null,
    onDismissQuickRunNotice = null,
    pendingQuestions = [],
    questionDrafts = {},
    submittingQuestionId = "",
    questionErrors = {},
    onChangeQuestionDraft = null,
    onSubmitQuestionBatch = null,
    todosCollapsed = false,
    onToggleTodos = null,
  },
) {
  const prevInput = document.getElementById("chat-input");
  const hadFocus = prevInput && document.activeElement === prevInput;
  const selStart = hadFocus ? prevInput.selectionStart : null;
  const selEnd = hadFocus ? prevInput.selectionEnd : null;
  const prevFilter =
    document.activeElement &&
    document.activeElement.classList &&
    document.activeElement.classList.contains("chat-history-filter") &&
    root.contains(document.activeElement)
      ? document.activeElement
      : null;
  const filterSel = prevFilter ? [prevFilter.selectionStart, prevFilter.selectionEnd] : null;
  const openReview = root.querySelector?.("#chat-approvals[open]")?.dataset.owner;
  const openAssistant = root.querySelector?.(".chat-sidebar .chat-agent-box[open]")?.dataset.assistant;

  clear(root);

  const enabledDots = Array.isArray(dots) ? dots.filter((d) => d && d.enabled !== false) : [];
  const activeDot =
    enabledDots.find((d) => d.id === activeDotId) ||
    enabledDots[0] || { id: activeDotId || "eva", name: "Eva", role: "" };
  const agentName = activeDot.name || "Eva";

  const layout = el("div", { class: "chat-layout" });

  const sidebar = el(
    "aside",
    { class: "chat-sidebar", attrs: { "aria-label": "Agents and earlier chats" } },
    buildThreadsPanelContent({
      dots,
      activeDotId: activeDot.id,
      threads,
      hasDefaultMessages,
      activeThreadId,
      newDraft,
      creatingThread,
      onSelectDot,
      onSelectThread,
      onNewThread,
      onOpenBringChat,
      projects,
      threadsHasMore,
      historyFilter,
      idPrefix: "side",
      onHistoryFilter,
      onAddProject,
      onNewChatIn,
      draftHistory,
      onProjectActions,
      onFocusProject,
    }),
  );

  const view = el("div", { class: "chat-view" });
  view.append(el("h1", { class: "sr-only", text: "Chat", tabindex: -1 }));

  const activeThreadObj = newDraft
    ? null
    : (Array.isArray(threads) ? threads : []).find((t) => t && t.id === activeThreadId) || null;
  const activeProjectId = newDraft
    ? newChatProjectId || ""
    : (activeThreadObj && activeThreadObj.project_id) || "";

  if (Array.isArray(projects) && !newDraft && activeThreadObj) {
    const bar = buildChatProjectBar({
      newDraft: false,
      thread: activeThreadObj,
      projects,
      newChatProjectId,
      onPickNewChatProject,
      onChatActions,
    });
    if (bar) view.append(bar);
  }

  const strip = buildAttentionStrip(runsData, activeProjectId);
  if (strip) view.append(strip);

  const sessionAllowsBar = buildSessionAllowsBar(sessionAllows, {
    resetting: resettingSessionAllows,
    onReset: onResetSessionAllows,
  });
  if (sessionAllowsBar) view.append(sessionAllowsBar);

  const msgList = pairChatReplies(Array.isArray(messages) ? messages : []);
  const replyLabel = replyLabelFor(agentName, chatAccounts);
  const inlineApprovalIds = new Set();
  for (const m of msgList) {
    for (const a of messageApprovalsList(m)) {
      if (a && a.id) inlineApprovalIds.add(a.id);
    }
  }
  for (const a of streamingApprovalsList(streaming)) {
    if (a && a.id) inlineApprovalIds.add(a.id);
  }

  const questionProps = {
    draftsById: questionDrafts || {},
    submittingId: submittingQuestionId || "",
    errorsById: questionErrors || {},
    onChangeDraft: onChangeQuestionDraft,
    onSubmit: onSubmitQuestionBatch,
  };

  const inlineQuestionIds = new Set();
  for (const m of msgList) {
    for (const q of messageQuestionsList(m)) {
      if (q && q.id) inlineQuestionIds.add(q.id);
    }
  }
  for (const q of streamingQuestionsList(streaming)) {
    if (q && q.id) inlineQuestionIds.add(q.id);
  }
  const standaloneQuestions = (Array.isArray(pendingQuestions) ? pendingQuestions : []).filter(
    (b) => b && b.id && !inlineQuestionIds.has(b.id),
  );

  const approvalProps = {
    dots,
    decidingId: decidingApprovalId,
    decidingSession: Boolean(decidingApprovalSession),
    confirming: confirmingApproval,
    errorById: approvalErrors,
    onRequestConfirm: onRequestConfirmApproval,
    onCancelConfirm: onCancelConfirmApproval,
    onConfirmDecide: onConfirmDecideApproval,
    runRoute,
    runChoices: approvalRunChoices,
    onRunChoice,
  };

  const approvalList = Array.isArray(approvals) ? approvals : [];
  // Harness tool approvals belong inline at the turn that asked; pending harness_tool records
  // whose turn is no longer running are never shown as waiting at the top of Chat.
  const activeWaitingCard =
    !streaming && activeTurnApprovalId && !inlineApprovalIds.has(activeTurnApprovalId)
      ? approvalList.find(
          (a) =>
            a &&
            a.id === activeTurnApprovalId &&
            a.status === "pending" &&
            String(a.kind || "").toLowerCase() === "harness_tool",
        ) || null
      : null;

  const visibleApprovals = approvalList.filter(
    (a) =>
      a &&
      String(a.kind || "").toLowerCase() !== "harness_tool" &&
      !inlineApprovalIds.has(a.id) &&
      (a.status === "pending" || a._shownInChat),
  );
  const hasPendingApprovals = visibleApprovals.some((a) => a.status === "pending");

  if (visibleApprovals.length) {
    // Workspace decisions stay easy to find, without burying the active
    // conversation. Tool prompts for the current turn remain inline.
    const pending = visibleApprovals.filter(a => a.status === "pending");
    const count = pending.length;
    const owner = JSON.stringify([activeDot.id, activeThreadId, Boolean(newDraft)]);
    const approvalsWrap = el(
      "details",
      {
        class: "chat-approvals",
        id: "chat-approvals",
        open: owner === openReview,
        tabindex: -1,
        attrs: { "data-owner": owner, "aria-label": count ? "Waiting for your approval" : "Recent decisions" },
      },
      el("summary", { class: "chat-review-heading" },
        icon("today"),
        el("strong", { text: count === 1 ? "1 approval" : count ? count + " approvals" : "Reviewed" }),
        el("span", { text: (pending[0] || visibleApprovals[0]).title || "Review activity" }),
        icon("chevron")),
      el("div", { class: "chat-review-body" },
        visibleApprovals.map((card) => buildApprovalCard(card, approvalProps))),
    );
    view.append(approvalsWrap);
  }

  const thread = el("div", {
    class: "chat-thread",
    attrs: { role: "log", "aria-label": "Conversation with " + agentName },
    on: { click: handleArtifactClick },
  });

  const rawEngine = String(chatEngine || harnessSettings?.chat_engine || "harness").trim().toLowerCase();
  const agents = chatCapableAgents(harnessSettings, rawEngine);
  const activeEngine = agents.some((a) => a.id === rawEngine) ? rawEngine : agents[0].id;
  const selectedAgent = agents.find((a) => a.id === activeEngine) || agents[0];
  const directAccounts = directChatAccounts(chatAccounts, activeEngine);
  const directAccount = directAccounts.find((row) => row.id === chatProfile);
  const native = selectedAgent.kind === "native" && !chatConnection && !chatProfile;
  const nativeLanes = nativeChoices(chatAccounts, lanesData);
  const parsedNat = splitNativeChatModel(chatNativeModel);
  const chosenNative = native && parsedNat.laneId && nativeLanes.find(l => l.id === parsedNat.laneId);
  const noDefault = chatAccounts?.native_default_configured === false;
  const missing = native && !chosenNative && noDefault;
  const configured = native && (!!chosenNative || chatAccounts?.native_default_configured === true);
  const profiles = signIns(chatAccounts);
  const checked = profiles.filter(p => chatSignIn(p) && canUseChatEngine(harnessSettings, p.agent));
  const choices = [...checked, ...directAccounts.filter(row => row.ready === true)];
  const usableAccounts = choices.length > 0 && (missing || !findReadyLane(lanesData));
  const practice = !loading && !error && !streaming && !msgList.length && !activeThreadId && !creatingThread &&
    !visibleApprovals.length && !chatProfile && !chatConnection && !configured && !usableAccounts && !findReadyLane(lanesData)
    ? trialPractice?.panel() : null;
  if (!practice) trialPractice?.clear();

  if (loading && !msgList.length && !visibleApprovals.length && !streaming) {
    thread.append(skeleton(4, "conversation"));
  } else {
    if (error) {
      const retryBtn = el("button", {
        class: "btn sm primary",
        type: "button",
        text: "Try again",
        on: { click: onRetry },
      });
      thread.append(notice("danger", error, { title: "Could not load chat", actions: [retryBtn] }));
    }

    if (!msgList.length && !streaming) {
      const api = directAccount;
      if (practice) {
        thread.setAttribute("role", "region");
        thread.setAttribute("aria-label", "Try Eva offline");
        thread.append(practice);
      } else if (showFirstRunWelcome && (api?.ready || chosenNative)) {
        const name = projects?.find(p => p.id === activeProjectId)?.name;
        thread.append(el("section", { class: "chat-welcome chat-empty", id: "chat-welcome" },
          el("h2", { class: "chat-empty-title", text: activeProjectId ? "What should we work on?" : "What can I help with?" }),
          el("p", { class: "chat-empty-lede", text: name || "Ask a question, or take your draft into Work." })));
      } else if (showFirstRunWelcome && usableAccounts && onChangeChatConnection) {
        thread.append(accountWelcome(choices, chatProfile,
          (id) => onChangeChatConnection(id, projectSelectControl.getValue()), onDismissWelcome, creatingThread));
      } else if (showFirstRunWelcome) {
        const readyLane = findReadyLane(lanesData);
        const ompPresets = Array.isArray(chatAccounts?.omp_presets) ? chatAccounts.omp_presets : [];
        const ompDef = ompPresets.find((p) => p && String(p.name || "").toLowerCase() === "default");
        const chatSum = chatAccounts?.active_summary?.chat || null;
        const parsedOmp = splitOmpModelSelector(
          chatOmpModel,
          (Array.isArray(chatAccounts?.omp_models) ? chatAccounts.omp_models : []).map((m) => ({
            ...m,
            model: String(m?.model || m?.id || ""),
          })),
        );
        const ompModelId = parsedOmp.base || ompDef?.model || chatAccounts?.omp_default_model || (chatSum?.engine === "omp" ? chatSum.model : "");
        const ompThink = parsedOmp.base ? parsedOmp.thinking : (ompDef?.thinking_level || chatAccounts?.omp_default_thinking || (chatSum?.engine === "omp" ? chatSum.thinking_level : ""));
        const activeOmpLabel = activeEngine === "omp" && !chatProfile && !chatConnection
          ? (ompModelId
            ? "OMP · " + shortModelDisplay(ompModelId) + (ompThink ? " (" + formatEffortLabel(ompThink) + ")" : "")
            : selectedAgent.ready ? "OMP" : "")
          : "";
        const parsedNat = splitNativeChatModel(chatNativeModel);
        const nativeReadyLanes = (Array.isArray(lanesData?.lanes) ? lanesData.lanes : [])
          .filter((l) => l && l.enabled !== false && l.reachable === true);
        const activeNative = (parsedNat.laneId && nativeReadyLanes.find((l) => l.id === parsedNat.laneId)) || readyLane;
        const activeNativeLabel = activeEngine === "harness" && !chatProfile && !chatConnection && activeNative
          ? (activeNative.label || activeNative.model || activeNative.id) +
            (parsedNat.thinking ? " (" + formatEffortLabel(parsedNat.thinking) + ")" : "")
          : "";
        const activeReadyLabel =
          activeOmpLabel ||
          activeNativeLabel ||
          (selectedAgent.kind === "cli" && selectedAgent.ready ? selectedAgent.label : "") ||
          (readyLane ? readyLane.label || readyLane.model || readyLane.id : "");
        let activeReadyBadge = "";
        let activeReadyBadgeKind = "";
        if (activeOmpLabel && ompModelId.includes("/")) {
          const cat = ompProviderCategory(ompModelId.split("/")[0]);
          activeReadyBadge = cat.badge;
          activeReadyBadgeKind = cat.badgeKind;
        } else if (activeNativeLabel && activeNative) {
          const cat = laneCategory(activeNative);
          activeReadyBadge = cat.badge;
          activeReadyBadgeKind = cat.badgeKind;
        } else if (selectedAgent.kind === "cli" && selectedAgent.ready) {
          activeReadyBadge = "Subscription";
          activeReadyBadgeKind = "ok";
        }
        const activeProjName = (projects || []).find((p) => p.id === activeProjectId)?.name || "";
        thread.append(
          buildFirstRunWelcome({
            lanesData,
            lanesUnavailable,
            loadingSetup,
            recommendation,
            machinesData,
            packsData,
            serversData,
            activeReadyLabel,
            activeReadyBadge,
            activeReadyBadgeKind,
            activeProjectName: activeProjName,
            onDismiss: onDismissWelcome,
          }),
        );
      } else {
        const project = (projects || []).find(p => p.id === activeProjectId);
        const title = project ? "What should we work on?" : "What can I help with?";
        const sub = isOrchestratorDot(activeDot)
          ? project ? project.name || "Project chat" : "Ask a question, or take your draft into Work."
          : dotDescription(activeDot) || agentName;
        thread.append(el("div", { class: "chat-empty" },
          el("h2", { class: "chat-empty-title", text: title }),
          el("p", { class: "chat-empty-lede", text: sub })));
      }
    }

    const recovering = msgList.some((m) => ["running", "checking"].includes(m.turn_outcome));
    for (let i = 0; i < msgList.length; i += 1) {
      const msg = msgList[i];
      thread.append(
        buildMessageItem(msg, replyLabel(msgList[i - 1], msg), {
          hasPendingApprovals,
          onOpenApprovals,
          onSuggestions: () => reviewSuggestions(activeDot, {message:msg.id}),
          streaming: Boolean(streaming),
          onContinue: msg.turn_id && msg.stopped ? null : onContinue,
          approvalProps,
          questionProps,
        }),
      );
      if (msg && msg.sender === "user") {
        const status = questionOutcome(msgList, msg);
        const pending = i === msgList.length - 1 && (streaming || activeWaitingCard || standaloneQuestions.length);
        if (status && !pending) {
          const label = {
            legacy: "No answer was written",
            interrupted: "Eva restarted before the answer was saved.",
            failed: msg.notices?.find(n => n.kind === "model_error")?.text || "Eva couldn’t finish this answer.",
            stopped: "Stopped. Any saved text may be incomplete.",
            empty: "The model returned no answer.",
            running: "Eva is still working on this answer.",
            checking: "Checking for a saved answer…",
            unverified: "Connection lost. This question may still be running.",
            unsaved: "This question hasn’t appeared in the saved chat.",
          }[status];
          const refresh = status === "running" || status === "unverified";
          const review = !refresh && status !== "checking" && msg.id && msg.content?.trim() && onReviewRetry;
          thread.append(el("div", { class: "chat-turn-status" },
            el("span", { class: "chat-no-answer", text: label }),
            refresh && onCheckReply ? el("button", {
              class: "btn sm quiet", type: "button", text: "Check for reply",
              on: { click: () => onCheckReply(msg) },
            }) : review ? el("button", {
              class: "btn sm quiet chat-review-retry", type: "button", text: "Review retry",
              disabled: Boolean(streaming || recovering || retryReview || loading),
              on: { click: () => onReviewRetry(msg) },
            }) : null,
          ));
        }
      }
    }

    if (activeWaitingCard) {
      thread.append(
        el(
          "article",
          { class: "chat-msg is-assistant" },
          el("span", { class: "chat-msg-label", text: agentName }),
          buildApprovalCard(activeWaitingCard, { ...approvalProps, inline: true }),
        ),
      );
    }

    if (standaloneQuestions.length) {
      for (const batch of standaloneQuestions) {
        const card = buildQuestionBatchCard(batch, {
          inline: true,
          draft: questionProps.draftsById[batch.id] || null,
          submitting: questionProps.submittingId === batch.id,
          error: questionProps.errorsById[batch.id] || "",
          onChangeDraft: questionProps.onChangeDraft,
          onSubmit: questionProps.onSubmit,
        });
        if (card) {
          thread.append(
            el(
              "article",
              { class: "chat-msg is-assistant" },
              el("span", { class: "chat-msg-label", text: agentName }),
              card,
            ),
          );
        }
      }
    }

    if (streaming) {
      thread.append(
        buildStreamingItem(streaming, replyLabel(msgList.at(-1), streaming), approvalProps, questionProps, {
          todosCollapsed,
          onToggleTodos,
        }),
      );
    }
  }

  view.append(thread);

  // Composer
  const input = el("textarea", {
    class: "chat-input",
    id: "chat-input",
    readOnly: Boolean(creatingThread),
    rows: 1,
    placeholder: missing ? "Draft a message…" : "Message " + agentName + "…",
    value: draft || "",
    attrs: { "aria-label": "Message " + agentName },
    on: {
      input: (ev) => {
        autoResizeTextarea(ev.target);
        onDraftChange(ev.target.value);
        syncLocalCommand();
      },
      keydown: (ev) => {
        if (ev.key === "Enter" && !ev.shiftKey && !ev.isComposing) {
          ev.preventDefault();
          if (!streaming && !actionBtn.disabled && ev.target.value.trim()) {
            onSend(ev.target.value, projectSelectControl.getValue());
          }
        }
      },
    },
  });

  const hasPendingApproval = Boolean(
    streamingApprovalsList(streaming).some(
      (a) => String((a && a.status) || "").toLowerCase() === "pending",
    ),
  );
  const hasPendingQuestions = Boolean(
    streamingQuestionsList(streaming).some(
      (b) => String((b && b.status) || "pending").toLowerCase() === "pending",
    ),
  );
  const waitingOnApproval = hasPendingApproval || hasPendingQuestions;
  const stopLabel = waitingOnApproval ? "Stop waiting" : "Stop";
  const stopDesc = hasPendingApproval
    ? "Stop waiting for approval and cancel this turn"
    : hasPendingQuestions
      ? "Stop waiting for your answers and cancel this turn"
      : "Stop this answer";

  const actionBtn = streaming
    ? el("button", {
        class: "btn sm danger",
        type: "button",
        id: "chat-stop-btn",
        text: stopLabel,
        attrs: { "aria-label": stopDesc, title: stopDesc },
        on: { click: onStop },
      })
    : el("button", {
        class: "btn sm primary",
        type: "submit",
        id: "chat-send-btn",
        text: chatConnection ? "Review in Work" : "Send",
      });

  const selectedProject = chatConnection ? chatReviewProject ?? activeProjectId : activeProjectId;
  const allProjects = Array.isArray(projects) ? projects : [];
  const projectOptions = allProjects.filter(
    (p) => p && p.id && (p.shown !== false || p.id === selectedProject),
  );
  const projectSelectOpts = [
    { value: "", label: chatConnection ? "Choose project" : "No project" },
    ...projectOptions.map((p) => ({ value: p.id, label: p.name || p.folder || p.id })),
  ];
  const projectSelectControl = customSelect({
    id: "chat-composer-project",
    ariaLabel: "Project",
    compact: true,
    dropUp: true,
    disabled: Boolean(streaming || creatingThread || movingProject || (!chatConnection && !newDraft && activeThreadId && !activeThreadObj)),
    value: selectedProject || "",
    options: projectSelectOpts,
    onChange: (nextId) => {
      if (chatConnection) {
        onChangeReviewProject(nextId);
      } else if (newDraft || !activeThreadObj) {
        if (onPickNewChatProject) onPickNewChatProject(nextId);
      } else if (onPickThreadProject) {
        onPickThreadProject(activeThreadObj, nextId);
      }
    },
  });
  projectSelectControl.className += " chat-composer-select";
  const projectSelect = {
    get value() {
      return projectSelectControl.getValue();
    },
  };

  const ompCatalogModels = Array.isArray(chatAccounts?.catalog)
    ? chatAccounts.catalog.filter((c) => c && c.kind === "omp_model" && typeof c.selector === "string" && c.selector.includes("/"))
    : [];
  const ompModels = ompCatalogModels.length
    ? ompCatalogModels.map((c) => ({
        selector: c.selector,
        provider: c.provider || c.selector.split("/")[0],
        model: c.model_label || c.model || c.selector,
        thinking: Array.isArray(c.thinking_levels) ? c.thinking_levels : [],
        category: c.category || "",
        category_label: c.category_label || "",
        group_label: c.group_label || "",
        is_default: Boolean(c.is_default || c.is_chat_default),
      }))
    : Array.isArray(chatAccounts?.omp_models)
      ? chatAccounts.omp_models
          .filter((m) => m && typeof m.selector === "string" && m.selector.includes("/") && typeof m.provider === "string" && (typeof m.model === "string" || typeof m.id === "string"))
          .map((m) => ({ ...m, model: String(m.model || m.id) }))
      : [];
  const ompPresets = Array.isArray(chatAccounts?.omp_presets)
    ? chatAccounts.omp_presets.filter((p) => p && typeof p.name === "string" && p.name.trim())
    : [];
  const ompDefaultPreset = ompPresets.find((p) => p.name.toLowerCase() === "default") || null;
  const chatSummary = chatAccounts?.active_summary?.chat || null;
  const readyNativeLane = noDefault ? null : nativeLanes.find(l=>l.isDefault) || nativeLanes[0] || null;
  const activeLane = parsedNat.laneId ? chosenNative : readyNativeLane;
  const ompDefaultModelId = String(
    ompDefaultPreset?.model || chatAccounts?.omp_default_model || (chatSummary?.engine === "omp" ? chatSummary.model : "") || "",
  ).trim();
  const ompDefaultThink = String(
    ompDefaultPreset?.thinking_level || chatAccounts?.omp_default_thinking || (chatSummary?.engine === "omp" ? chatSummary.thinking_level : "") || "",
  ).trim().toLowerCase();

  const engineMeta = (eng) => {
    if (!eng.available) return { subtitle: "", badge: "", badgeKind: "" };
    if (eng.id === "omp") {
      return {
        subtitle: ompDefaultModelId ? shortModelDisplay(ompDefaultModelId) + (ompDefaultThink ? " · " + formatEffortLabel(ompDefaultThink) : "") : "Subscriptions & providers",
        badge: "",
        badgeKind: "ok",
      };
    }
    if (eng.id === "harness") {
      const laneCat = readyNativeLane ? laneCategory(readyNativeLane) : null;
      return {
        subtitle: readyNativeLane ? (readyNativeLane.label || readyNativeLane.model || readyNativeLane.id) : "Eva’s built-in router",
        badge: laneCat ? laneCat.badge : "",
        badgeKind: laneCat ? laneCat.badgeKind : "",
      };
    }
    if (eng.id === "claude" || eng.id === "codex") {
      return {
        subtitle: eng.ready ? "Signed in on this PC" : "Subscription CLI",
        badge: eng.ready ? "Subscription" : "",
        badgeKind: "ok",
      };
    }
    if (eng.id === "pi") {
      return { subtitle: "Chat only · subscriptions & API", badge: "", badgeKind: "" };
    }
    return { subtitle: "", badge: "", badgeKind: "" };
  };

  const engineSelectOpts = [
    ...agents.map((eng) => {
      const meta = engineMeta(eng);
      return {
        value: eng.id,
        shortLabel: eng.available && eng.id === "omp" ? "OMP" : eng.available && eng.id === "claude" ? "Claude" : "",
        disabled: !eng.available,
        subtitle: meta.subtitle,
        badge: meta.badge,
        badgeKind: meta.badgeKind,
        label: !eng.available ? eng.label + " (unavailable)" :
          eng.kind === "cli" && !eng.ready && !chatConnection &&
            !directChatAccounts(chatAccounts, eng.id).some((item) => item.ready) && !checked.some((p) => p.agent === eng.id)
            ? eng.label + (eng.id === "pi" ? " (choose account)" : " (sign-in)")
            : eng.label,
      };
    }),
    ...["omp", "freehand"]
      .filter(
        (id) =>
          chatAccounts?.connection_support?.[id]?.supported === false &&
          !agents.some((eng) => eng.id === id),
      )
      .map((id) => ({
        value: id,
        disabled: true,
        label:
          ENGINE_FALLBACK_LABELS[id] +
          " · " +
          (chatAccounts.connection_support[id].detail || "Unavailable"),
      })),
  ];
  const engineSelectControl = customSelect({
    id: "chat-composer-engine",
    ariaLabel: "Model or assistant",
    compact: true,
    dropUp: true,
    wideMenu: true,
    disabled: Boolean(streaming || creatingThread),
    value: activeEngine,
    options: engineSelectOpts,
    onChange: (nextVal) => {
      if (onChangeChatEngine) onChangeChatEngine(nextVal);
    },
  });
  engineSelectControl.className += " chat-composer-select";
  const engineSelect = engineSelectControl;

  const picker = modelConnectionPicker({
    report: chatAccounts, harness: activeEngine, value: chatConnection, chat: true,
    locked: Boolean(streaming), onChange: (value) => onChangeChatConnection(value, projectSelect.value),
  });
  // Keep Work-only API keys and actual vendor sign-ins in distinct option groups.
  const vendorCapable = activeEngine === "pi" || usesSignIns(activeEngine);
  // When the native model is offline, offer a checked agent and account in
  // one choice. Never automatically redirect a message to another provider.
  const offerAgent = !vendorCapable && native && !configured && usableAccounts;
  const willShowOmpRail = Boolean(
    activeEngine === "omp" &&
    !chatProfile &&
    !chatConnection &&
    onChangeChatOmpModel &&
    (ompModels.length > 0 || ompPresets.length > 0),
  );
  if (activeEngine === "pi" || chatProfile || directAccounts.length || offerAgent || (vendorCapable && hasSignIns(chatAccounts))) {
    const id = "chat-model-connection";
    const choices = offerAgent ? checked : profiles.filter(p => p.agent === activeEngine);
    const selection = directAccount || choices.find(p => p.id === chatProfile);
    const previous = picker.select;
    let defaultOpt = {
      value: "",
      label: activeEngine === "pi" || offerAgent ? "Choose an account…" : "Agent default",
      disabled: activeEngine === "pi",
    };
    if (!offerAgent && activeEngine !== "pi") {
      if (activeEngine === "omp" && ompDefaultModelId) {
        const shortM = shortModelDisplay(ompDefaultModelId);
        defaultOpt = {
          value: "",
          label: "OMP default · " + shortM + (ompDefaultThink ? " (" + formatEffortLabel(ompDefaultThink) + ")" : ""),
          shortLabel: willShowOmpRail ? "OMP sign-in" : "OMP · " + shortM,
          subtitle: ompDefaultModelId,
          badge: "Default",
          badgeKind: "accent",
          disabled: false,
        };
      } else if (activeEngine === "harness" && activeLane) {
        const cat = laneCategory(activeLane);
        const automatic = !parsedNat.laneId && nativeLanes.length > 1;
        const source = automatic ? "Auto routing" : activeLane.provider_label || cat.badge;
        defaultOpt = {
          value: "",
          label: automatic ? "Use Eva’s fallback order" : source,
          shortLabel: source,
          subtitle: activeLane.model || activeLane.label || activeLane.id,
          badge: automatic ? "Default" : "",
          badgeKind: cat.badgeKind || "accent",
          disabled: false,
        };
      } else if ((activeEngine === "claude" || activeEngine === "codex") && selectedAgent.ready) {
        defaultOpt = {
          value: "",
          label: selectedAgent.label + " subscription",
          shortLabel: "Subscription",
          subtitle: "Signed in on this PC",
          badge: "Subscription",
          badgeKind: "ok",
          disabled: false,
        };
      }
    }
    const connOpts = [defaultOpt];
    if (chatProfile && !selection) {
      connOpts.push({
        value: chatProfile,
        disabled: true,
        label: chatProfileChecking ? "Checking sign-in…" : "Unavailable sign-in",
      });
    }
    for (const p of choices) {
      connOpts.push({
        value: p.id,
        group: "Chat · Subscriptions",
        label:
          (offerAgent ? ENGINE_FALLBACK_LABELS[p.agent] + " · " : "") +
          p.label +
          (p.model ? " · " + p.model : "") +
          (p.state === "busy"
            ? " (busy)"
            : p.state === "claude_update"
              ? " (check version)"
              : !checkedSignIn(p)
                ? " (check sign-in)"
                : !chatSignIn(p)
                  ? " (unavailable in Chat)"
                  : ""),
        shortLabel: p.model ? p.label + " · " + shortModelDisplay(p.model) : p.label,
        subtitle: p.existing ? "Subscription on this PC" : "Signed-in profile",
        badge: "Subscription",
        badgeKind: chatSignIn(p) ? "ok" : "warn",
        disabled: !chatSignIn(p),
      });
    }
    const source = account => account.shared && account.account_id && account.account_label
      ? "via " + account.account_label : "";
    for (const account of directAccounts) {
      const isOr = String(account.provider || "").toLowerCase().includes("openrouter");
      const isLocal = Boolean(account.keyless);
      const eff = account.reasoning_effort && account.reasoning_effort !== "auto"
        ? " · " + formatEffortLabel(account.reasoning_effort) : "";
      connOpts.push({
        value: account.id, group: "Chat · OpenRouter & API",
        shortLabel: account.ready ? account.label : "",
        label: [account.label, source(account), account.model].filter(Boolean).join(" · ") + (account.ready ? "" : " (check account)"),
        subtitle: [account.provider || account.billing || activeEngine, account.model ? shortModelDisplay(account.model) : ""].filter(Boolean).join(" · ") + eff,
        badge: isOr ? "OpenRouter" : isLocal ? "Local" : "API",
        badgeKind: account.ready ? (isLocal ? "" : "accent") : "warn",
        disabled: !account.ready,
      });
    }
    if (!offerAgent && previous?.options?.length > 1) {
      for (const o of Array.from(previous.options).slice(1)) {
        if (directAccounts.some((item) => item.id === o.value)) continue;
        connOpts.push({
          value: o.value,
          group: "Work · API connections",
          label: o.textContent,
          subtitle: "Work connection",
          badge: "Work",
          disabled: o.disabled,
        });
      }
    }
    const canAdd = onAddChatSignIn && vendorCapable && hasSignIns(chatAccounts) &&
      (activeEngine !== "pi" || piSignIn);
    if (canAdd) connOpts.push({
      value: "add-sign-in", label: "Add " + ({
        codex: "Codex", omp: "OMP", pi: "Pi", claude: "Claude Code", freehand: "FreeHand",
      }[activeEngine] || selectedAgent.label) + " sign-in…",
      subtitle: "Open Models and keep this draft",
    });
    connOpts.push({ value: "manage", label: "Add or manage accounts…" });
    const connSelectControl = customSelect({
      id,
      ariaLabel: "Account for this message",
      ariaDescribedby: id + "-hint",
      ariaBusy: Boolean(chatProfileChecking),
      ariaInvalid: Boolean(!chatProfileChecking && (chatProfileIssue || picker.blocked)),
      compact: true,
      dropUp: true,
      searchable: true,
      searchThreshold: 8,
      wideMenu: true,
      disabled: Boolean(streaming || creatingThread),
      value: chatProfile || chatConnection || "",
      options: connOpts,
      onChange: (choice) => {
        if (choice === "manage" || (canAdd && choice === "add-sign-in")) {
          connSelectControl.setValue(chatProfile || chatConnection || "");
          if (choice === "manage") window.location.hash = "#/models";
          else onAddChatSignIn(activeEngine);
          return;
        }
        onChangeChatConnection(choice, projectSelect.value);
      },
    });
    connSelectControl.className += " chat-composer-select";
    picker.select = connSelectControl;
    if (!chatConnection) {
      const billing = directAccount
        ? ["API", source(directAccount), directAccount.billing || directAccount.model, directAccount.reasoning_effort].filter(Boolean).join(" · ")
        : selection?.billing || "";
      const note = chatProfileIssue || (offerAgent ? "Choose an account to send." : "") || [
        billing, selection?.agent === "pi" && !directAccount ? "Chat only · no plugins or files" : "",
        chatProfile && activeEngine === "freehand" ? "Commands run without approval" : "",
        chatNeedsReview ? "Review what this account will receive before sending" : "",
      ].filter(Boolean).join(" · ");
      picker.hint = note ? el("span", { id: id + "-hint",
        class: "hint model-connection-hint" + (chatProfileIssue && !chatProfileChecking ? " is-blocked" : ""),
        attrs: { "aria-live": "polite" } }, note, " ",
        chatPluginIssue && onChoosePlugins ? el("button", { class: "link", type: "button", text: "Review plugins",
          on: { click: onChoosePlugins } }) : chatProfileIssue && !chatProfileChecking
          ? el("a", { class: "link", text: "Manage accounts", href: "#/models" }) : null) : null;
      if (!picker.hint) connSelectControl.querySelector?.(".custom-select-trigger")?.removeAttribute("aria-describedby");
    }
  } else if (picker.select) {
    const rawOpts = Array.from(picker.select.options || []).map((o) => ({
      value: o.value,
      group: o.parentElement && o.parentElement.tagName === "OPTGROUP" ? o.parentElement.label : "",
      label: o.textContent,
      disabled: o.disabled,
    }));
    if (rawOpts.length) {
      const wrapped = customSelect({
        id: picker.select.id || undefined,
        ariaLabel: "Account for this message",
        ariaDescribedby: picker.select.getAttribute("aria-describedby") || "",
        ariaBusy: picker.select.getAttribute("aria-busy") === "true",
        ariaInvalid: picker.select.getAttribute("aria-invalid") === "true",
        compact: true,
        dropUp: true,
        disabled: Boolean(streaming || creatingThread || picker.select.disabled),
        value: chatConnection || "",
        options: rawOpts,
        onChange: (choice) => onChangeChatConnection(choice, projectSelect.value),
      });
      wrapped.className += " chat-composer-select";
      picker.select = wrapped;
    }
  }
  if (chatConnection && !streaming && picker.hint) {
    if (!projectSelect.value) picker.hint.prepend("Choose a project first. ");
  }

  const modeSelectControl = onChangeChatMode
    ? customSelect({
        id: "chat-composer-mode",
        ariaLabel: "Mode for this conversation in this tab",
        compact: true,
        dropUp: true,
        disabled: Boolean(streaming || creatingThread),
        value: chatMode || "chat",
        options: [
          { value: "chat", label: "Chat", subtitle: chatProjectAccess ? "Read files and answer questions" : "Questions and answers" },
          { value: "plan", label: "Plan", subtitle: "Review before making changes" },
          { value: "build", label: "Build", subtitle: chatProjectAccess ? "Edit files and run project checks" : "Edits and tools" },
          { value: "freeform", label: "Autonomous", subtitle: chatProjectAccess ? "Work through the task. Approval rules still apply." : "Work through a task independently" },
        ],
        onChange: (nextMode) => onChangeChatMode(nextMode),
      })
    : null;
  if (modeSelectControl) modeSelectControl.className += " chat-composer-select";

  if (!chatConnection && !picker.hint && (!selectedAgent.available || (chatProfileIssue && !missing))) {
    picker.hint = el("span", {
      class: "hint model-connection-hint" + (chatProfileChecking ? "" : " is-blocked"),
      text: chatProfileIssue, attrs: { "aria-live": "polite" },
    });
  }
  if (!chatProfile && !chatConnection && activeEngine === "omp" && !picker.hint) {
    picker.hint = el("span", { class: "hint model-connection-hint" }, "OMP sign-in and billing · ",
      el("a", { class: "link", text: "Set up OMP", href: "#/models?tab=agents" }));
  }
  const review = (chatNativeTools ? "Choose plugins, MCP servers and skills for " : "Review plugin access for ") +
    agentName + " in " + selectedAgent.label;
  const toolCount = chatPluginLimit?.accounts
    ? chatPluginLimit.accounts.length + chatPluginLimit.servers.length + chatPluginLimit.skills.length
    : chatPluginLimit?.length;
  const toolLabel = chatNativeTools ? "Tools" : "Plugins";
  const pluginsPill = onChoosePlugins && !chatConnection ? el("button", {
    class: "btn sm quiet chat-plugins-pill" + (chatPluginLimit ? " limited" : ""),
    type: "button", disabled: Boolean(streaming || creatingThread),
    text: toolCount ? toolLabel + " · " + toolCount : chatPluginLimit || chatPluginOptIn ? toolLabel + " off" : toolLabel,
    attrs: { title: review, "aria-label": review, "aria-haspopup": "dialog", "aria-busy": String(Boolean(loading)) },
    on: { click: onChoosePlugins },
  }) : el("a", {
    class: "btn sm quiet chat-plugins-pill",
    href: "#/plugins",
    text: "Plugins",
    attrs: { title: review, "aria-label": review },
    on: { click: () => onReviewPlugins?.(activeDot.id, activeEngine) },
  });

  const referenceHint = el("span", { id:"chat-reference-hint", class:"hint", hidden:true,
    attrs:{role:"status"}, text:"Link only · Eva Native can read web sources. Add a task to use other tools." });
  function syncLocalCommand() {
    if (streaming) return;
    const template = templateQuery(input.value) !== null;
    const desktop = isDesktopCommand(input.value);
    const team = /^\/team(?:\s|$)/i.test(input.value.trim());
    const remote = /^\/remote(?:\s|$)/i.test(input.value.trim());
    openWorkLink.hidden = desktop || team || remote;
    const candidate = input.value.trim();
    referenceHint.hidden = !(chatNativeTools && !chatConnection && /^https?:\/\/\S+$/i.test(candidate)
      && URL.canParse(candidate));
    const local = template || desktop || team || remote || isSettingsCommand(input.value);
    const navigation = ["/today", "/watch-factory"].includes(input.value.trim()) && !chatConnection;
    actionBtn.disabled = Boolean(creatingThread || movingProject || (!local && !navigation && (chatProfileIssue || offerAgent || missing))) ||
      (retryReview ? Boolean(retryReview.blocked || retryReview.checking || chatConnection || local)
        : !local && Boolean(chatConnection && (picker.blocked || !projectSelect.value)));
    actionBtn.textContent = retryReview ? (retryReview.checking ? "Checking…" : "Send again")
      : template ? "Templates" : remote ? "Remote sessions" : team ? "Plan Work" : desktop ? "Computer Use" : local ? "Settings guide" : chatConnection ? "Review in Work" : chatNeedsReview ? "Review switch" : "Send";
    if (retryReview) {
      actionBtn.setAttribute("aria-describedby", "chat-retry-note");
      return;
    }
    if (local) actionBtn.removeAttribute("aria-describedby");
    else if (chatConnection) actionBtn.setAttribute("aria-describedby", picker.hint.id);
  }
  const fh = harnessSettings && harnessSettings.freehand ? harnessSettings.freehand : null;
  const freehandMissing = Boolean(activeEngine === "freehand" && fh && fh.available === false);
  const selectedCliNeedsSignIn = Boolean(
    selectedAgent &&
      selectedAgent.kind === "cli" &&
      !selectedAgent.ready &&
      !freehandMissing &&
      (harnessSettings !== null || activeEngine === "freehand"),
  );
  let signInNote = null;
  if (freehandMissing) {
    signInNote = el("a", {
      class: "link chat-composer-signin",
      id: "chat-agent-signin-link",
      href: "#/settings",
      text: "Set up FreeHand",
    });
  } else if (selectedCliNeedsSignIn) {
    const fallbackPreset =
      activeEngine === "freehand" && fh && fh.provider === "vertex"
        ? "freehand-login-vertex"
        : selectedAgent.login_preset;
    const loginHref = fallbackPreset
      ? "#/terminal?preset=" + encodeURIComponent(fallbackPreset)
      : "#/terminal";
    signInNote = el("a", {
      class: "link chat-composer-signin",
      id: "chat-agent-signin-link",
      href: loginHref,
      text: "Sign in to " + selectedAgent.label,
    });
  }

  const openWorkHref = activeProjectId
    ? "#/work/p/" + encodeURIComponent(activeProjectId)
    : "#/work";
  const openWorkLink = el("a", {
    class: "btn sm quiet chat-open-work-link",
    id: "chat-open-work",
    ...(movingProject ? {} : { href: openWorkHref }),
    attrs: { title: "Review this draft as a background task", "aria-label": "Open in Work",
      "aria-disabled": movingProject ? "true" : undefined },
    on: { click: event => {
      if (movingProject) { event.preventDefault(); return; }
      // Preserve standard links for the keyboard modifier / middle-click cases.
      if (!onOpenChatWork || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button > 0) return;
      if (streaming || creatingThread || retryReview || (!input.value.trim() && !activeProjectId)) return;
      event.preventDefault();
      onOpenChatWork(input.value, projectSelectControl.getValue());
    } },
  }, icon("work"), el("span", { text: "Work" }));
  syncLocalCommand();

  let modelPillControl = null;
  let thinkingPillControl = null;
  if (willShowOmpRail) {
    const parsed = splitOmpModelSelector(chatOmpModel, ompModels);
    const defaultShort = ompDefaultModelId ? compactPillModelLabel(ompDefaultModelId) : "OMP default";
    const modelOpts = [
      {
        value: "",
        label: ompDefaultModelId
          ? "Default · " + shortModelDisplay(ompDefaultModelId) + (ompDefaultThink ? " (" + formatEffortLabel(ompDefaultThink) + ")" : "")
          : "OMP default",
        shortLabel: defaultShort,
        subtitle: ompDefaultModelId,
      },
    ];
    const seenModels = new Set([""]);
    for (const p of ompPresets) {
      if (p.name.toLowerCase() === "default" || seenModels.has(p.name)) continue;
      seenModels.add(p.name);
      modelOpts.push({
        value: p.name,
        label: p.name,
        shortLabel: compactPillModelLabel(p.name),
        subtitle: p.ready === false ? p.detail || p.model :
          [p.model, p.thinking_level ? formatEffortLabel(p.thinking_level) : ""].filter(Boolean).join(" · "),
        disabled: p.ready === false,
        badge: p.ready === false ? "Unavailable" : "",
        badgeKind: p.ready === false ? "warn" : "",
        group: "Presets",
      });
    }
    modelOpts.push(...ompModelOptions(ompModels, compactPillModelLabel, seenModels));
    if (parsed.base && !seenModels.has(parsed.base)) {
      modelOpts.push({
        value: parsed.base,
        label: parsed.base,
        shortLabel: compactPillModelLabel(parsed.base),
        group: "Selected model",
      });
    }
    modelPillControl = customSelect({
      id: "chat-omp-model",
      ariaLabel: "OMP model",
      filterGroups: true,
      compact: true,
      dropUp: true,
      align: "right",
      searchable: true,
      searchThreshold: 6,
      wideMenu: true,
      disabled: Boolean(streaming || creatingThread),
      value: parsed.base,
      options: modelOpts,
      onChange: (nextBase) => {
        if (!nextBase) {
          onChangeChatOmpModel("");
          return;
        }
        const live = ompModels.find((m) => m.selector === nextBase);
        const keepThink = parsed.thinking && Array.isArray(live?.thinking) && live.thinking.includes(parsed.thinking)
          ? parsed.thinking
          : "";
        onChangeChatOmpModel(keepThink && nextBase.includes("/") ? nextBase + ":" + keepThink : nextBase);
      },
    });
    modelPillControl.className += " chat-composer-select chat-model-pill";

    const activeSelector = parsed.base || ompDefaultModelId;
    const matchedLive = activeSelector ? ompModels.find((m) => m.selector === activeSelector) : null;
    const levels = Array.isArray(matchedLive?.thinking) ? matchedLive.thinking : [];
    if (levels.length) {
      const effortOpts = [
        {
          value: "",
          label: ompDefaultThink && !parsed.base ? "Default (" + formatEffortLabel(ompDefaultThink) + ")" : "Default effort",
          shortLabel: ompDefaultThink && !parsed.base ? formatEffortLabel(ompDefaultThink) : "Effort",
        },
        ...levels.map((lvl) => ({
          value: lvl,
          label: formatEffortLabel(lvl),
          shortLabel: formatEffortLabel(lvl),
        })),
      ];
      thinkingPillControl = customSelect({
        id: "chat-omp-thinking",
        ariaLabel: "Thinking effort",
        compact: true,
        dropUp: true,
        align: "right",
        disabled: Boolean(streaming || creatingThread),
        value: parsed.base ? parsed.thinking : "",
        options: effortOpts,
        onChange: (nextThink) => {
          const targetBase = parsed.base || ompDefaultModelId;
          if (!targetBase || !targetBase.includes("/")) return;
          onChangeChatOmpModel(nextThink ? targetBase + ":" + nextThink : (parsed.base ? targetBase : ""));
        },
      });
      thinkingPillControl.className += " chat-composer-select chat-effort-pill";
    }
  } else if (activeEngine === "harness" && !chatProfile && !chatConnection && onChangeChatNativeModel) {
    const canPickNativeModel = nativeLanes.length > 1 || Boolean(parsedNat.laneId) || (nativeLanes.length > 0 && noDefault);
    const nativeLevels = Array.isArray(activeLane?.thinking_levels) ? activeLane.thinking_levels : [];
    if (canPickNativeModel || nativeLevels.length > 0) {
      const first = readyNativeLane;
      const natOpts = [
        !first ? { value:"", label:"Choose a model", shortLabel:"Choose model", disabled:true } : {
          value: "",
          label: "Default · " + (first.label || shortModelDisplay(first.model) || first.id),
          shortLabel: compactPillModelLabel(first.model || first.label || first.id),
          subtitle: first.model && first.model !== first.label ? first.model : "Eva default order",
          group: "Default",
          badge: "Default",
          badgeKind: "accent",
        },
      ];
      if (parsedNat.laneId && !chosenNative) {
        natOpts.push({ value:parsedNat.laneId, label:"Model unavailable", shortLabel:"Unavailable", disabled:true });
      }
      const seenLane = new Set([""]);
      for (const l of nativeLanes) {
        if (!l.id || seenLane.has(l.id)) continue;
        seenLane.add(l.id);
        const cat = laneCategory(l);
        natOpts.push({
          value: l.id,
          label: l.label || l.model || l.id,
          shortLabel: compactPillModelLabel(l.model || l.label || l.id),
          subtitle: l.model && l.model !== l.label ? l.model : cat.group,
          group: cat.group,
          badge: l.category_label || cat.badge,
          badgeKind: cat.badgeKind,
        });
      }
      modelPillControl = customSelect({
        id: "chat-native-model",
        ariaLabel: "Eva Native model",
        compact: true,
        dropUp: true,
        align: "right",
        searchable: true,
        searchThreshold: 6,
        wideMenu: true,
        disabled: Boolean(streaming || creatingThread),
        value: parsedNat.laneId || "",
        options: natOpts,
        onChange: (nextLaneId) => {
          const picked = nextLaneId ? nativeLanes.find((l) => l.id === nextLaneId) : readyNativeLane;
          const keepThink = parsedNat.thinking && Array.isArray(picked?.thinking_levels) && picked.thinking_levels.includes(parsedNat.thinking)
            ? parsedNat.thinking
            : "";
          onChangeChatNativeModel(composeNativeChatModel(nextLaneId, keepThink));
        },
      });
      modelPillControl.className += " chat-composer-select chat-model-pill";

      if (nativeLevels.length) {
        const defThink = String(activeLane.default_thinking || "").toLowerCase();
        const effortOpts = [
          {
            value: "",
            label: defThink ? "Default (" + formatEffortLabel(defThink) + ")" : "Default effort",
            shortLabel: defThink ? formatEffortLabel(defThink) : "Effort",
          },
          ...nativeLevels.map((lvl) => ({
            value: lvl,
            label: formatEffortLabel(lvl),
            shortLabel: formatEffortLabel(lvl),
          })),
        ];
        thinkingPillControl = customSelect({
          id: "chat-native-thinking",
          ariaLabel: "Thinking effort",
          compact: true,
          dropUp: true,
          align: "right",
          disabled: Boolean(streaming || creatingThread),
          value: parsedNat.thinking && nativeLevels.includes(parsedNat.thinking) ? parsedNat.thinking : "",
          options: effortOpts,
          onChange: (nextThink) => {
            onChangeChatNativeModel(composeNativeChatModel(parsedNat.laneId, nextThink));
          },
        });
        thinkingPillControl.className += " chat-composer-select chat-effort-pill";
      }
    }
  }
  const activeNativeLane = activeEngine === "harness" && !chatProfile && !chatConnection ? activeLane : null;
  const activeModelBadge = !modelPillControl && activeNativeLane
    ? el("a", {
        class: "chat-model-badge",
        id: "chat-active-model-pill",
        href: "#/models",
        attrs: { title: "Active model: " + (activeNativeLane.label || activeNativeLane.model || activeNativeLane.id) },
        text: shortModelDisplay(activeNativeLane.model || activeNativeLane.label || activeNativeLane.id),
      })
    : null;
  const modelRail = modelPillControl || thinkingPillControl
    ? el("div", { class: "chat-model-rail", id: "chat-model-rail" }, modelPillControl, thinkingPillControl)
    : null;

  // Keywords stay visible in the draft and travel with it. Clicking a shortcut
  // edits the draft only, never sends a message or changes the account.
  const nativeOptions = chatKeywords && !chatConnection && !retryReview && !streaming && !creatingThread && !movingProject;
  const showWorkers = nativeOptions && ["orchestrator", "worktree_write"].includes(activeDot.capability);
  function promptShortcut(keyword, label, title) {
    const pattern = keyword === "orchestrate" ? /^(orchestrate|swarm)(?:\s+|$)/ : /^ultrathink(?:\s+|$)/;
    const prefix = () => input.value.match(/^(?:(?:orchestrate|swarm|ultrathink)(?:\s+|$))*/)?.[0] || "";
    const selected = () => prefix().split(/\s+/).some(word => pattern.test(word));
    const sync = () => button.setAttribute("aria-pressed", String(selected()));
    const button = el("button", {
      type: "button", class: "btn sm quiet chat-keyword", text: label,
      attrs: { title, "data-chat-keyword": keyword, "aria-description": title },
      on: { click: () => {
        const original = prefix();
        const next = selected()
          ? original.split(/(\s+)/).filter((word, i, parts) => !pattern.test(word) && !(i && pattern.test(parts[i - 1]))).join("")
          : keyword + " " + original;
        input.setRangeText(next, 0, original.length, "preserve");
        input.dispatchEvent(new Event("input", { bubbles: true }));
        input.focus({ preventScroll: true });
        if (input.selectionEnd < next.length) input.setSelectionRange(next.length, next.length);
      } },
    });
    input.addEventListener("input", sync);
    sync();
    return button;
  }
  const accessLabel = !chatProjectAccess ? "" : chatProjectTools
    ? chatProjectPolicy === "full" ? "Full access · Tools run without approval"
      : chatProjectPolicy === "smart" ? "Smart · Routine edits and checks run automatically"
      : "Edits and commands need approval"
    : selectedProject ? (allProjects.some(p => p.id === selectedProject && p.sandbox_enabled)
      ? "Read-only here · Open in Work for sandboxed edits"
      : ["build", "freeform"].includes(chatMode) ? "Project edits unavailable" : "Read-only · Build or Autonomous for edits")
      : ["build", "freeform"].includes(chatMode) ? "Choose a project to edit files" : "";
  const routeNames = chatRoutes ? [
    chatRoutes.backups.length ? "Backup order · " + chatRoutes.backups.join(" → ") : "",
    chatRoutes.worker && "Workers · " + chatRoutes.worker,
  ].filter(Boolean).join("  /  ") : "";
  const nativeBar = nativeOptions || accessLabel || chatRoutes ? el("div", { class: "chat-native-bar" },
    routeNames ? el("div",{class:"chat-alt-models"},
      el("span",{text: chatRoutes.paused ? "Alternate models paused for this agent in this tab" : routeNames,
        attrs: {title: routeNames}}),
      el("button",{type:"button",class:"btn sm quiet",disabled:streaming||creatingThread||!!retryReview,
        attrs:{"aria-label":chatRoutes.paused?"Resume alternate models":"Pause alternate models for this agent in this tab"},
        text:chatRoutes.paused?"Resume":"Pause",on:{click:toggleAgentRoutes}})
    ) : null,
    accessLabel ? el("span", { class: "chat-project-access" + (chatProjectTools && chatProjectPolicy === "full" ? " is-full-access" : ""), text: accessLabel, attrs: { role: "status" } }) : null,
    showWorkers ? promptShortcut("orchestrate", "Workers",
      "Add orchestrate to request read-only workers. Uses additional model calls. You can also type swarm.") : null,
    nativeOptions ? promptShortcut("ultrathink", "Think deeply",
      "Add ultrathink to check assumptions and edge cases. Keeps any explicit thinking level.") : null,
  ) : null;

  const footer = el(
    "div",
    { class: "chat-composer-footer" + (chatConnection ? " is-review" : ""), id: "chat-composer-footer" },
    el(
      "div",
      { class: "chat-composer-controls" },
      projectSelectControl,
      engineSelect,
      picker.select,
      modeSelectControl,
      pluginsPill,
      chatConnection || chatProfile || !selectedAgent.available ? null : signInNote,
    ),
    el("div", { class: "chat-composer-end" },
      modelRail,
      el("div", { class: "chat-composer-actions" },
        activeModelBadge,
        chatConnection ? null : openWorkLink,
        actionBtn,
      ),
    ),
  );

  const form = el(
    "form",
    {
      class: "chat-composer",
      id: "chat-composer-form",
      on: {
        submit: (ev) => {
          ev.preventDefault();
          if (!streaming && !actionBtn.disabled && input.value.trim()) {
            onSend(input.value, projectSelect.value);
          }
        },
      },
    },
    retryReview ? el("div", { class: "chat-retry-review" },
      el("span", { id: "chat-retry-note", attrs: { role: "status" },
        text: retryReview.warning || (chatConnection
          ? "Choose Agent default or an available Chat sign-in to retry. This API connection needs Work."
          : "Review the agent, account and question. Sending again can repeat earlier actions."),
      }),
      el("button", { class: "btn sm quiet", type: "button", text: "Cancel retry", on: { click: onCancelRetry } }),
    ) : null,
    streaming || msgList.length ? el("button", {
      type: "button", id: "chat-jump-latest", class: "btn sm chat-jump-latest", hidden: true,
      attrs: { "aria-label": "Jump to latest reply" }, text: "Latest ↓",
      on: { click: () => {
        const host = document.getElementById("view-host");
        if (host) host.scrollTop = host.scrollHeight;
      } },
    }) : null,
    desktopChatPanel(input, templateScope, {
      agent: activeEngine, project: selectedProject, unavailable: !!(retryReview || creatingThread || movingProject || streaming),
    }),
    referenceHint,
    retryReview || creatingThread || movingProject || streaming ? input : withTemplates(input, "Chat", templateScope),
    el("div", { id: "chat-secret-paste-bar", class: "secret-paste-bar", hidden: true }),
    nativeBar,
    footer,
    movingProject ? el("span", { id: "chat-move-progress", class: "hint", attrs: { role: "status" }, text: movingProject }) : null,
    chatSendIssue ? el("div", { class: "chat-send-issue", attrs: { role: "alert" }, text: chatSendIssue }) : null,
    picker.hint,
    !chatConnection && !chatProfileIssue && activeProjectId && activeEngine === "omp"
      ? el("span", { class: "hint chat-file-hint", text: "Chat uses project notes. Use Work for files." }) : null,
  );

  const noModelBar = practice || chatConnection || chatProfile || offerAgent || configured || selectedAgent.kind === "cli"
    ? null : buildNoModelBar(lanesData, lanesUnavailable, missing);

  view.append(
    el(
      "div",
      { class: "chat-composer-wrap" },
      noModelBar,
      form,
    ),
  );

  if (thread.querySelector?.(".chat-empty")) {
    const shortcuts = el("nav", { class: "chat-prompts", attrs: { "aria-label": "Shortcuts" } });
    const first = showFirstRunWelcome && directAccount?.ready;
    const links = first ? [
      ["work", activeProjectId ? "Project sessions" : "Start a project", activeProjectId ? "#/work/p/" + encodeURIComponent(activeProjectId) : "#/work"],
      ["plugins", "Add tools", "#/plugins"],
      ["models", "Manage accounts", "#/models"],
    ] : QUICK_LINKS;
    for (const [mark, label, href] of links) {
      shortcuts.append(el("a", { class: "chat-prompt-btn", href,
        on: mark === "plugins" ? { click: () => onReviewPlugins?.(activeDot.id, chatEngine || "harness") } : null,
      }, icon(mark), label));
    }
    view.append(shortcuts);
  }

  if (openAssistant && openAssistant === activeDot.id) {
    const switcher = sidebar.querySelector("details.chat-agent-box");
    if (switcher) switcher.open = true;
  }
  layout.append(sidebar, chatDivider(layout), view);
  root.append(layout);
  const chatSecretBar = form.querySelector ? form.querySelector("#chat-secret-paste-bar") : null;
  attachPastedSecretGuard({
    inputEl: input,
    barEl: chatSecretBar,
    onValueChange: (nextVal) => {
      autoResizeTextarea(input);
      onDraftChange(nextVal);
      syncLocalCommand();
    },
  });
  autoResizeTextarea(input);
  hydrateArtifactImages(thread);

  if (hadFocus) {
    input.focus({ preventScroll: true });
    if (selStart !== null && selEnd !== null) {
      try {
        input.setSelectionRange(selStart, selEnd);
      } catch (_err) {
        // Ignore selection errors.
      }
    }
  }
  if (filterSel) {
    const nextFilter = sidebar.querySelector(".chat-history-filter");
    if (nextFilter) {
      nextFilter.focus({ preventScroll: true });
      try {
        nextFilter.setSelectionRange(filterSel[0], filterSel[1]);
      } catch (_err) {
        // Ignore selection errors.
      }
    }
  }
}

export function renderBringChatPanel(
  container,
  {
    folder,
    loading,
    error,
    report,
    carryingId = "",
    carriedById = {},
    carryErrors = {},
    carryUnsupported = false,
    onFolderChange,
    onSubmit,
    onCarry,
  },
) {
  const prevInput = document.getElementById("bring-chat-folder");
  const hadFocus = prevInput && document.activeElement === prevInput;
  const selStart = hadFocus ? prevInput.selectionStart : null;
  const selEnd = hadFocus ? prevInput.selectionEnd : null;

  clear(container);

  const folderInput = el("input", {
    type: "text",
    id: "bring-chat-folder",
    placeholder: "/home/user/demo-repo",
    value: folder || "",
    attrs: {
      autocomplete: "off",
      spellcheck: "false",
    },
    on: {
      input: (ev) => onFolderChange(ev.target.value),
    },
  });

  const form = el(
    "form",
    {
      class: "bring-chat-form",
      on: {
        submit: (ev) => {
          ev.preventDefault();
          onSubmit(folderInput.value);
        },
      },
    },
    el(
      "div",
      { class: "bring-chat-field" },
      el("label", {
        class: "field-label",
        text: "Project folder",
        attrs: { for: "bring-chat-folder" },
      }),
      folderInput,
    ),
    el("button", {
      class: "btn primary",
      type: "submit",
      disabled: Boolean(loading),
      text: loading ? "Looking…" : "Find chats",
    }),
  );

  const panelWrap = el(
    "div",
    { class: "bring-chat-panel" },
    el("p", {
      class: "muted",
      text: "Type or paste a folder path to see recent chats from other coding tools on this computer.",
    }),
    form,
  );

  if (loading) {
    panelWrap.append(skeleton(3, "earlier chats"));
  } else if (error) {
    panelWrap.append(notice("danger", error));
  } else if (report) {
    const sessions = Array.isArray(report.sessions) ? report.sessions : [];
    if (!sessions.length) {
      panelWrap.append(
        empty("No recent chats found for that folder"),
      );
    } else {
      const list = el("div", {
        class: "bring-chat-list",
        attrs: { role: "list", "aria-label": "Recent chats from other tools" },
      });
      for (const s of sessions) {
        const toolLabel = friendlyWorkerName(s.tool || "Tool");
        const whenRel = formatDateTime(s.when);
        const whenClock = formatClockTime(s.when);
        const turnsText =
          typeof s.turns === "number"
            ? s.turns === 1
              ? "1 turn"
              : s.turns + " turns"
            : "";
        const carried = carriedById && s.id ? carriedById[s.id] : null;
        const isCarrying = Boolean(carryingId && s.id && carryingId === s.id);
        const rowErr = carryErrors && s.id ? carryErrors[s.id] : "";

        const item = el(
          "div",
          { class: "bring-chat-item" + (carried ? " is-carried" : ""), attrs: { role: "listitem" } },
          el(
            "div",
            { class: "bring-chat-item-head" },
            el("span", {
              class: "bring-chat-item-title",
              text: s.title || "Untitled chat",
            }),
            el(
              "div",
              { class: "bring-chat-item-chips" },
              chip(toolLabel),
              carried ? chip("Brought along", "ok") : null,
            ),
          ),
          el(
            "div",
            { class: "bring-chat-meta" },
            whenRel
              ? el("span", {
                  text: whenRel,
                  attrs: whenClock ? { title: whenClock } : undefined,
                })
              : null,
            turnsText ? el("span", { text: turnsText }) : null,
          ),
        );

        if (rowErr) {
          item.append(notice("danger", rowErr));
        }

        if (carried) {
          const msgCount =
            typeof carried.message_count === "number"
              ? carried.message_count === 1
                ? "1 message carried over."
                : carried.message_count + " messages carried over."
              : "Ready to continue in Eva.";
          item.append(
            el(
              "div",
              { class: "bring-chat-carried" },
              el("p", {
                class: "bring-chat-done-text",
                text: "Done — " + msgCount + " Continue it from your terminal:",
              }),
              carried.continue_command ? commandBox(carried.continue_command) : null,
            ),
          );
        } else if (!carryUnsupported && onCarry && s.id) {
          item.append(
            el(
              "div",
              { class: "bring-chat-item-actions" },
              el("button", {
                class: "btn sm",
                type: "button",
                disabled: Boolean(carryingId),
                text: isCarrying ? "Bringing…" : "Bring along",
                on: { click: () => onCarry(s) },
              }),
            ),
          );
        }

        list.append(item);
      }
      panelWrap.append(list);
    }
  }

  if (carryUnsupported) {
    panelWrap.append(
      el(
        "div",
        { class: "bring-chat-note" },
        el("p", {
          text: "Continuing these chats directly in Eva is coming soon. Today you can pick one up from the terminal with:",
        }),
        commandBox("eva history resume"),
      ),
    );
  }

  container.append(panelWrap);

  if (hadFocus) {
    folderInput.focus({ preventScroll: true });
    if (selStart !== null && selEnd !== null) {
      try {
        folderInput.setSelectionRange(selStart, selEnd);
      } catch (_err) {
        // Ignore selection errors.
      }
    }
  }
}

export function patchChatAttentionStrip(runsData) {
  const view = document.querySelector(".chat-view");
  if (!view) return;
  const existing = document.getElementById("chat-attention-strip");
  const next = buildAttentionStrip(runsData);
  if (existing && next) {
    existing.replaceWith(next);
  } else if (existing && !next) {
    existing.remove();
  } else if (!existing && next) {
    const h1 = view.querySelector("h1");
    if (h1 && h1.nextSibling) {
      view.insertBefore(next, h1.nextSibling);
    } else {
      view.prepend(next);
    }
  }
}
