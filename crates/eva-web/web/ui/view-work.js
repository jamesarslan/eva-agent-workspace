// Work space: live project sessions hub (#/work, #/work/p/:project) and session screen (#/work/s/:id).

import { announce, clear, el, formatDateTime } from "./dom.js";
import {
  buildChoiceQuestionCard,
  chip,
  commandBox,
  empty,
  kv,
  mark,
  notice,
  panel,
  skeleton,
} from "./components.js";
import { renderMarkdown } from "./markdown.js";
import {
  answerWorkSessionQuestion,
  createWorkSession,
  decideWorkSessionApproval,
  endWorkSession,
  fetchLocalPresets,
  fetchWorkSession,
  fetchWorkSessions,
  interruptWorkSession,
  patchProject,
  removeWorkSessionQueueItem,
  sendWorkSessionInput,
  streamWorkSessionEvents,
} from "./api.js";

const SANDBOX_COPY =
  "When on, agents can write only inside this project folder and a private temp folder; SSH keys and other projects stay hidden. Off by default.";

const HARNESS_CHOICES = [
  { id: "omp", label: "OMP" },
  { id: "freehand", label: "FreeHand" },
  { id: "claude", label: "Claude Code" },
  { id: "codex", label: "Codex" },
];

const TRUST_CHOICES = [
  {
    id: "strict",
    label: "Strict",
    hint: "Asks before any tool that changes files or runs commands.",
  },
  {
    id: "ask",
    label: "Ask on writes",
    hint: "Reads files freely and asks before writes or shell commands.",
  },
  {
    id: "experienced_engineer",
    label: "Experienced Engineer (Auto)",
    hint: "Approves routine steps automatically. Irreversible actions still ask.",
  },
];

const state = {
  host: null,
  root: null,
  routeKey: "",
  mode: "",
  projectFilter: "",
  sessionId: "",
  ctx: {},
  hub: null,
  hubLoading: false,
  hubError: "",
  hubBanner: null,
  hubInFlight: false,
  lastHubJson: "",
  presets: null,
  startingProjectId: "",
  openDialog: null,
  session: null,
  sessionLoading: false,
  sessionError: "",
  eventsBySeq: new Map(),
  lastSeq: 0,
  pendingApprovals: [],
  pendingQuestions: [],
  queue: [],
  todos: [],
  reconnecting: false,
  streamAbort: null,
  reconnectTimer: null,
  reconnectAttempt: 0,
  drawerOpen: false,
  openDetails: new Set(),
  questionDrafts: new Map(),
  questionBusy: new Map(),
  questionError: new Map(),
  approvalBusy: new Map(),
  approvalError: new Map(),
  approvalConfirm: new Set(),
  focusedCardIds: new Set(),
  composerBusy: false,
  composerError: "",
  composerDraft: "",
  pendingSubmissionId: "",
  headerActionBusy: "",
  headerError: "",
  hubSlots: null,
  sessionSlots: null,
  lastPendingSig: "",
};

function cssEscape(value) {
  const s = String(value || "");
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
    return CSS.escape(s);
  }
  return s.replace(/["\\]/g, "\\$&");
}

function freshSubmissionId() {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return "sub-" + Date.now().toString(36) + "-" + Math.random().toString(36).slice(2, 10);
}

function harnessLabel(raw) {
  const key = String(raw || "").trim().toLowerCase();
  switch (key) {
    case "omp":
      return "OMP";
    case "freehand":
      return "FreeHand";
    case "claude":
      return "Claude Code";
    case "codex":
      return "Codex";
    case "eva":
      return "Eva Built-in";
    default:
      return raw ? String(raw) : "Agent";
  }
}

function trustLabel(raw) {
  const key = String(raw || "").trim().toLowerCase();
  if (key === "strict") return "Strict";
  if (key === "experienced_engineer" || key === "auto") return "Experienced Engineer";
  return "Ask on writes";
}

function statusInfo(raw) {
  const key = String(raw || "").trim().toLowerCase();
  switch (key) {
    case "needs_you":
      return { label: "Needs you", chipKind: "warn", markState: "warn" };
    case "running":
    case "starting":
      return { label: key === "starting" ? "Starting" : "Running", chipKind: "accent", markState: "busy" };
    case "idle":
      return { label: "Idle", chipKind: "ok", markState: "ok" };
    case "error":
      return { label: "Error", chipKind: "danger", markState: "down" };
    case "ended":
      return { label: "Ended", chipKind: "", markState: "idle" };
    default:
      return { label: raw ? String(raw) : "Idle", chipKind: "", markState: "idle" };
  }
}

function isSessionBusyStatus(status) {
  const key = String(status || "").trim().toLowerCase();
  return key === "running" || key === "starting" || key === "needs_you";
}

function sandboxBadge(enabled) {
  return enabled ? chip("Sandboxed", "ok") : chip("Host");
}

function sandboxBackendLine(sandbox) {
  if (!sandbox || typeof sandbox !== "object") {
    return "Checking OS sandbox availability…";
  }
  const backend = String(sandbox.backend || "").toLowerCase();
  if (sandbox.available) {
    if (backend === "bubblewrap") return "Detected backend: Bubblewrap (Linux). Ready.";
    if (backend === "seatbelt") return "Detected backend: Seatbelt (macOS). Ready.";
    return "Detected backend: " + (sandbox.backend || "available") + ". Ready.";
  }
  const reason = String(sandbox.reason || "").trim();
  return reason
    ? "Sandbox backend unavailable: " + reason
    : "Sandbox backend unavailable on this computer.";
}

function profileSummary(profile) {
  if (!profile || typeof profile !== "object") return "Default profile";
  const parts = [harnessLabel(profile.harness)];
  if (profile.preset) parts.push(profile.preset);
  parts.push(trustLabel(profile.trust_mode));
  if (profile.advisor) parts.push("Advisor");
  if (profile.worktree) parts.push("Worktree");
  return parts.join(" · ");
}

function currentSandboxInfo() {
  if (state.presets && state.presets.sandbox) return state.presets.sandbox;
  if (state.hub && state.hub.sandbox) return state.hub.sandbox;
  return null;
}

function currentWorkLevel() {
  const raw = state.hub && state.hub.work_level && state.hub.work_level.level;
  const val = String(raw || "balanced").toLowerCase();
  if (val === "safe" || val === "balanced" || val === "turbo") return val;
  return "balanced";
}

function workLevelCeilingHint(level) {
  if (level === "safe") {
    return "This computer is at Safe. Ask on writes needs Balanced (eva level balanced), and Experienced Engineer needs Turbo (eva level turbo).";
  }
  if (level === "balanced") {
    return "This computer is at Balanced. Experienced Engineer requires Turbo; raise it at the computer with: eva level turbo";
  }
  return "";
}

function presetsForHarness(harness) {
  const list =
    state.presets && Array.isArray(state.presets.presets) ? state.presets.presets : [];
  return list.filter((p) => p && String(p.harness || "").toLowerCase() === harness);
}

function navigateTo(hash) {
  if (state.ctx && typeof state.ctx.navigate === "function") {
    state.ctx.navigate(hash);
  } else if (typeof window !== "undefined" && window.location.hash !== hash) {
    window.location.hash = hash;
  }
}

function reportNeedsYou(count) {
  if (state.ctx && typeof state.ctx.onNeedsYouCount === "function") {
    state.ctx.onNeedsYouCount(Math.max(0, Number(count) || 0));
  }
}

function closeOpenDialog() {
  if (state.openDialog) {
    const dlg = state.openDialog;
    state.openDialog = null;
    try {
      if (dlg.open) dlg.close();
    } catch (_err) {
      // Ignore close error on detached dialog.
    }
    dlg.remove();
  }
}

function stopStreamOnly() {
  if (state.reconnectTimer) {
    clearTimeout(state.reconnectTimer);
    state.reconnectTimer = null;
  }
  if (state.streamAbort) {
    try {
      state.streamAbort.abort();
    } catch (_err) {
      // Ignore abort error.
    }
    state.streamAbort = null;
  }
  state.reconnecting = false;
}

function teardownRuntime() {
  stopStreamOnly();
  closeOpenDialog();
}

function resetSessionState(sessionId) {
  state.sessionId = sessionId;
  state.session = null;
  state.sessionLoading = true;
  state.sessionError = "";
  state.eventsBySeq = new Map();
  state.lastSeq = 0;
  state.pendingApprovals = [];
  state.pendingQuestions = [];
  state.queue = [];
  state.todos = [];
  state.reconnecting = false;
  state.reconnectAttempt = 0;
  state.drawerOpen = false;
  state.openDetails = new Set();
  state.questionDrafts = new Map();
  state.questionBusy = new Map();
  state.questionError = new Map();
  state.approvalBusy = new Map();
  state.approvalError = new Map();
  state.approvalConfirm = new Set();
  state.focusedCardIds = new Set();
  state.composerBusy = false;
  state.composerError = "";
  state.composerDraft = "";
  state.pendingSubmissionId = "";
  state.headerActionBusy = "";
  state.headerError = "";
  state.lastPendingSig = "";
}

async function refreshNeedsYouCountQuietly() {
  try {
    const hub = await fetchWorkSessions();
    if (hub && Array.isArray(hub.needs_you)) {
      state.hub = hub;
      reportNeedsYou(hub.needs_you.length);
    }
  } catch (_err) {
    // Keep existing badge count on background failure.
  }
}

// ---------------------------------------------------------------------------
// Hub view (#/work and #/work/p/:project)
// ---------------------------------------------------------------------------

function mountHubShell(host) {
  clear(host);
  const backSlot = el("div", { class: "work-back-slot" });
  const heading = el("h1", { class: "title", text: "Work" });
  const lede = el("p", {
    class: "lede",
    text: "Start and follow live coding sessions across your projects.",
  });
  const startBtn = el("button", {
    class: "btn primary",
    type: "button",
    text: "Start session",
    attrs: { "data-work-new-session": "true" },
    on: {
      click: () => {
        const projects = getHubProjects();
        const preferred = state.projectFilter || (projects[0] ? projects[0].id : "");
        openLauncherDialog(preferred);
      },
    },
  });

  const bannerSlot = el("div", { class: "work-banner-slot" });
  const needsSlot = el("div", { class: "work-needs-slot" });
  const projectsSlot = el("div", { class: "work-projects-slot" });
  const sessionsSlot = el("div", { class: "work-sessions-slot" });

  const root = el(
    "div",
    { class: "view work-view work-hub", attrs: { "data-work-screen": "hub" } },
    el(
      "div",
      { class: "work-page-head" },
      el("div", { class: "work-page-head-main" }, backSlot, heading, lede),
      el("div", { class: "work-page-actions" }, startBtn),
    ),
    bannerSlot,
    needsSlot,
    projectsSlot,
    sessionsSlot,
  );

  host.append(root);
  state.root = root;
  state.hubSlots = {
    backSlot,
    heading,
    lede,
    startBtn,
    bannerSlot,
    needsSlot,
    projectsSlot,
    sessionsSlot,
  };
  state.sessionSlots = null;
}

function getHubProjects() {
  return state.hub && Array.isArray(state.hub.projects) ? state.hub.projects : [];
}

function getHubSessions() {
  return state.hub && Array.isArray(state.hub.sessions) ? state.hub.sessions : [];
}

function getHubNeedsYou() {
  return state.hub && Array.isArray(state.hub.needs_you) ? state.hub.needs_you : [];
}

function renderHubIntoSlots() {
  const slots = state.hubSlots;
  if (!slots) return;

  const projects = getHubProjects();
  const sessions = getHubSessions();
  const allNeeds = getHubNeedsYou();
  const filterId = state.projectFilter;
  const filteredProject = filterId ? projects.find((p) => p.id === filterId) || null : null;

  clear(slots.backSlot);
  if (filterId) {
    slots.backSlot.append(
      el("a", { class: "back-link", href: "#/work", text: "← All projects" }),
    );
    slots.heading.textContent = filteredProject ? filteredProject.name : "Work";
    slots.lede.textContent = filteredProject
      ? filteredProject.folder
      : "Showing sessions for one project.";
  } else {
    slots.heading.textContent = "Work";
    slots.lede.textContent = "Start and follow live coding sessions across your projects.";
  }

  slots.startBtn.disabled = !state.hubLoading && projects.length === 0;

  // Banner / error slot
  clear(slots.bannerSlot);
  if (state.hubError) {
    slots.bannerSlot.append(
      notice("danger", state.hubError, {
        title: "Could not load Work sessions",
        actions: [
          el("button", {
            class: "btn sm",
            type: "button",
            text: "Try again",
            on: { click: () => loadHubData() },
          }),
        ],
      }),
    );
  } else if (state.hubBanner) {
    const b = state.hubBanner;
    const actions = [];
    if (b.projectId) {
      const targetProj = projects.find((p) => p.id === b.projectId);
      if (targetProj) {
        actions.push(
          el("button", {
            class: "btn sm",
            type: "button",
            text: "Project options",
            on: { click: () => openProjectOptionsDialog(targetProj) },
          }),
        );
      }
    }
    actions.push(
      el("button", {
        class: "btn sm quiet",
        type: "button",
        text: "Dismiss",
        on: {
          click: () => {
            state.hubBanner = null;
            renderHubIntoSlots();
          },
        },
      }),
    );
    const box = notice(b.kind || "danger", b.text, { title: b.title || "", actions });
    if (b.command) {
      box.append(commandBox(b.command));
    }
    slots.bannerSlot.append(box);
  }

  // Needs-you strip (only when items exist)
  clear(slots.needsSlot);
  const visibleNeeds = filterId
    ? allNeeds.filter((item) => item.project_id === filterId)
    : allNeeds;
  if (visibleNeeds.length > 0) {
    const list = el("div", { class: "work-needs-list" });
    for (const item of visibleNeeds) {
      const kindChip =
        item.kind === "approval" ? chip("Approval", "warn") : chip("Question", "warn");
      const metaParts = [item.project_name, harnessLabel(item.harness)];
      if (item.detail) metaParts.push(item.detail);
      list.append(
        el(
          "a",
          {
            class: "work-needs-item",
            href: "#/work/s/" + encodeURIComponent(item.session_id),
            attrs: {
              "data-needs-you-session": item.session_id,
              "data-needs-you-kind": item.kind || "",
            },
          },
          el(
            "div",
            { class: "work-needs-item-main" },
            el(
              "div",
              { class: "work-needs-item-top" },
              kindChip,
              item.irreversible ? chip("Irreversible", "danger") : null,
              el("span", { class: "work-needs-item-label", text: item.title || "Waiting for you" }),
            ),
            el("div", { class: "work-needs-item-meta", text: metaParts.join(" · ") }),
          ),
          el("span", { class: "work-needs-item-cta", text: "Open →" }),
        ),
      );
    }
    slots.needsSlot.append(
      el(
        "section",
        {
          class: "work-needs-strip",
          attrs: { "aria-label": "Needs you", "data-work-needs-strip": "true" },
        },
        el(
          "div",
          { class: "work-needs-head" },
          el(
            "h2",
            { class: "work-needs-title" },
            "Needs you",
            chip(String(visibleNeeds.length), "warn"),
          ),
        ),
        list,
      ),
    );
  }

  // Projects panel
  clear(slots.projectsSlot);
  const visibleProjects = filterId
    ? projects.filter((p) => p.id === filterId)
    : projects;
  const projPanel = panel(filterId ? "Project" : "Projects", {
    count: state.hub ? visibleProjects.length : undefined,
    id: "work-projects-panel",
  });
  if (state.hubLoading && !state.hub) {
    projPanel.body.append(skeleton(3, "projects"));
  } else if (filterId && !filteredProject) {
    projPanel.body.append(
      empty("That project was not found.", {
        actions: [el("a", { class: "btn sm", href: "#/work", text: "Show all projects" })],
      }),
    );
  } else if (!visibleProjects.length) {
    projPanel.body.append(
      empty("No projects added yet.", {
        detail: "Add a project folder first, then start a Work session here.",
      }),
    );
  } else {
    const list = el("div", { class: "work-projects-list" });
    for (const project of visibleProjects) {
      const activeCount = Number(project.active_sessions) || 0;
      const activeText =
        activeCount === 0
          ? "No active sessions"
          : activeCount === 1
            ? "1 active session"
            : activeCount + " active sessions";
      const isStarting = state.startingProjectId === project.id;

      const titleNode = filterId
        ? el("span", { class: "work-project-name", text: project.name })
        : el("a", {
            class: "work-project-name",
            href: "#/work/p/" + encodeURIComponent(project.id),
            text: project.name,
          });

      const gitNode = project.git_branch
        ? el(
            "span",
            {
              class: "work-git-meta",
              attrs: { "data-git-dirty": project.git_dirty ? "true" : "false" },
            },
            el("span", { class: "mono", text: project.git_branch }),
            project.git_dirty
              ? el("span", { class: "work-git-dirty", text: "uncommitted changes" })
              : el("span", { text: "clean" }),
          )
        : null;

      const split = el(
        "div",
        { class: "work-split" },
        el("button", {
          class: "btn sm work-split-main",
          type: "button",
          disabled: isStarting,
          text: isStarting ? "Starting…" : "Start",
          attrs: {
            "data-work-start": project.id,
            "aria-label": "Start session in " + project.name + " with last profile",
          },
          on: { click: () => handleQuickStart(project) },
        }),
        el("button", {
          class: "btn sm work-split-caret",
          type: "button",
          disabled: isStarting,
          text: "▾",
          attrs: {
            "data-work-launcher": project.id,
            "aria-label": "Choose session options for " + project.name,
            "aria-haspopup": "dialog",
          },
          on: { click: () => openLauncherDialog(project.id) },
        }),
      );

      list.append(
        el(
          "div",
          {
            class: "work-project-row",
            attrs: {
              "data-project-id": project.id,
              "data-sandbox-enabled": project.sandbox_enabled ? "true" : "false",
            },
          },
          el(
            "div",
            { class: "work-project-info" },
            el(
              "div",
              { class: "work-project-title-line" },
              titleNode,
              sandboxBadge(Boolean(project.sandbox_enabled)),
              project.needs_you_count > 0
                ? chip(project.needs_you_count + " waiting", "warn")
                : null,
            ),
            el("div", { class: "work-project-folder mono", text: project.folder }),
            el(
              "div",
              { class: "work-project-meta" },
              gitNode,
              el("span", { text: activeText }),
              el("span", { text: "Last: " + profileSummary(project.last_profile) }),
            ),
          ),
          el(
            "div",
            { class: "work-project-actions" },
            el("button", {
              class: "btn sm",
              type: "button",
              text: "Options",
              attrs: {
                "data-project-options": project.id,
                "aria-label": "Project options for " + project.name,
              },
              on: { click: () => openProjectOptionsDialog(project) },
            }),
            split,
          ),
        ),
      );
    }
    projPanel.body.append(list);
  }
  slots.projectsSlot.append(projPanel.el);

  // Sessions panel
  clear(slots.sessionsSlot);
  const visibleSessions = filterId
    ? sessions.filter((s) => s.project_id === filterId)
    : sessions;
  const filterActions = [];
  if (projects.length > 0) {
    const sel = el(
      "select",
      {
        class: "work-filter-select",
        attrs: {
          "aria-label": "Filter sessions by project",
          "data-work-project-filter": "true",
        },
        on: {
          change: (ev) => {
            const picked = ev.target.value;
            navigateTo(picked ? "#/work/p/" + encodeURIComponent(picked) : "#/work");
          },
        },
      },
      el("option", { value: "", text: "All projects", selected: !filterId }),
      ...projects.map((p) =>
        el("option", {
          value: p.id,
          text: p.name,
          selected: filterId === p.id,
        }),
      ),
    );
    filterActions.push(sel);
  }
  const sessPanel = panel("Sessions", {
    count: state.hub ? visibleSessions.length : undefined,
    actions: filterActions,
    id: "work-sessions-panel",
  });
  if (state.hubLoading && !state.hub) {
    sessPanel.body.append(skeleton(3, "sessions"));
  } else if (!visibleSessions.length) {
    sessPanel.body.append(
      empty(
        filterId ? "No sessions for this project yet." : "No sessions yet.",
        { detail: "Pick a project above and choose Start to begin a live session." },
      ),
    );
  } else {
    const activeSessions = visibleSessions.filter((s) => s.status !== "ended");
    const recentSessions = visibleSessions.filter((s) => s.status === "ended");
    const renderGroup = (labelText, items) => {
      if (!items.length) return;
      if (activeSessions.length && recentSessions.length) {
        sessPanel.body.append(el("div", { class: "work-session-group-label", text: labelText }));
      }
      const list = el("div", { class: "work-sessions-list" });
      for (const s of items) {
        const st = statusInfo(s.status);
        const metaParts = [s.project_name, harnessLabel(s.harness)];
        if (s.preset) metaParts.push(s.preset);
        metaParts.push(trustLabel(s.trust_mode));
        const when = formatDateTime(s.updated_at || s.created_at);
        if (when) metaParts.push(when);
        list.append(
          el(
            "a",
            {
              class: "work-session-row",
              href: "#/work/s/" + encodeURIComponent(s.id),
              attrs: {
                "data-session-id": s.id,
                "data-session-status": s.status || "",
              },
            },
            mark(st.markState),
            el(
              "div",
              { class: "work-session-row-main" },
              el("div", { class: "work-session-row-title", text: s.title || s.id }),
              el("div", { class: "work-session-row-meta", text: metaParts.join(" · ") }),
            ),
            el(
              "div",
              { class: "work-session-row-end" },
              sandboxBadge(Boolean(s.sandbox_enabled)),
              chip(st.label, st.chipKind),
              el("span", { class: "work-session-row-open", text: "Open →" }),
            ),
          ),
        );
      }
      sessPanel.body.append(list);
    };
    renderGroup("Active", activeSessions);
    renderGroup("Recent", recentSessions);
  }
  slots.sessionsSlot.append(sessPanel.el);
}

async function loadHubData({ silent = false } = {}) {
  if (state.hubInFlight) return;
  state.hubInFlight = true;
  if (!silent && !state.hub) {
    state.hubLoading = true;
    renderHubIntoSlots();
  }
  try {
    const [hubRes, presetsRes] = await Promise.all([
      fetchWorkSessions(),
      fetchLocalPresets().catch(() => null),
    ]);
    if (state.mode !== "hub") return;
    const nextHubJson = JSON.stringify(hubRes);
    const changed = nextHubJson !== state.lastHubJson || Boolean(presetsRes && !state.presets);
    state.hub = hubRes;
    state.lastHubJson = nextHubJson;
    if (presetsRes) state.presets = presetsRes;
    state.hubError = "";
    state.hubLoading = false;
    reportNeedsYou(Array.isArray(hubRes && hubRes.needs_you) ? hubRes.needs_you.length : 0);
    if (!silent || changed) {
      renderHubIntoSlots();
    }
  } catch (err) {
    if (state.mode !== "hub") return;
    state.hubLoading = false;
    if (!silent || !state.hub) {
      state.hubError = (err && err.message) || "Could not load Work sessions.";
      renderHubIntoSlots();
    }
  } finally {
    state.hubInFlight = false;
  }
}

async function handleQuickStart(project) {
  if (!project || state.startingProjectId) return;
  state.startingProjectId = project.id;
  state.hubBanner = null;
  renderHubIntoSlots();
  try {
    const res = await createWorkSession({ project_id: project.id });
    state.startingProjectId = "";
    if (res && res.session && res.session.id) {
      announce("Started session in " + project.name);
      navigateTo("#/work/s/" + encodeURIComponent(res.session.id));
    } else {
      await loadHubData({ silent: true });
    }
  } catch (err) {
    state.startingProjectId = "";
    const code = err && err.code ? err.code : "";
    state.hubBanner = {
      kind: "danger",
      title:
        code === "sandbox_unavailable"
          ? "Sandbox is not available"
          : code === "above_work_level"
            ? "Safety level too low"
            : "Could not start session",
      text: (err && err.message) || "Could not start the session.",
      command: err && err.command ? err.command : "",
      projectId: code === "sandbox_unavailable" ? project.id : "",
    };
    renderHubIntoSlots();
  }
}

// ---------------------------------------------------------------------------
// Dialogs: Launcher & Project options
// ---------------------------------------------------------------------------

function mountDialog(dialog) {
  closeOpenDialog();
  document.body.append(dialog);
  state.openDialog = dialog;
  dialog.addEventListener("close", () => {
    if (state.openDialog === dialog) state.openDialog = null;
    dialog.remove();
  });
  dialog.addEventListener("click", (ev) => {
    if (ev.target === dialog) dialog.close();
  });
  if (typeof dialog.showModal === "function") {
    dialog.showModal();
  } else {
    dialog.setAttribute("open", "");
  }
}

function openLauncherDialog(initialProjectId = "") {
  const projects = getHubProjects();
  let selectedProjectId =
    initialProjectId && projects.some((p) => p.id === initialProjectId)
      ? initialProjectId
      : projects[0]
        ? projects[0].id
        : "";
  const findProject = () => projects.find((p) => p.id === selectedProjectId) || null;
  const initProj = findProject();
  const initProf = initProj && initProj.last_profile ? initProj.last_profile : null;

  let selectedHarness =
    initProf && initProf.harness ? String(initProf.harness).toLowerCase() : "omp";
  let selectedPreset = initProf && initProf.preset ? String(initProf.preset) : "";
  let selectedTrust =
    initProf && initProf.trust_mode
      ? String(initProf.trust_mode).toLowerCase()
      : currentWorkLevel() === "safe"
        ? "strict"
        : "ask";
  let advisor = Boolean(initProf && initProf.advisor);
  let worktree =
    initProf && typeof initProf.worktree === "boolean"
      ? initProf.worktree
      : Boolean(initProj && initProj.active_sessions > 0);
  let submitting = false;

  const dialog = el("dialog", {
    class: "dialog work-dialog",
    attrs: {
      "aria-labelledby": "work-launcher-title",
      "data-work-dialog": "launcher",
    },
  });

  const projectBadgeSlot = el("span", { class: "work-launcher-sandbox-slot" });
  const projectSelect = el(
    "select",
    {
      id: "work-launch-project",
      on: {
        change: (ev) => {
          selectedProjectId = ev.target.value;
          const p = findProject();
          if (p && p.last_profile) {
            selectedHarness = String(p.last_profile.harness || "omp").toLowerCase();
            selectedPreset = String(p.last_profile.preset || "");
            selectedTrust = String(p.last_profile.trust_mode || "ask").toLowerCase();
            advisor = Boolean(p.last_profile.advisor);
            worktree = Boolean(p.last_profile.worktree);
            advisorCheck.checked = advisor;
            worktreeCheck.checked = worktree;
            syncHarnessButtons();
            syncPresets();
            syncTrustButtons();
          }
          syncProjectWarnings();
        },
      },
    },
    ...projects.map((p) =>
      el("option", { value: p.id, text: p.name, selected: p.id === selectedProjectId }),
    ),
  );

  const harnessGroup = el("div", {
    class: "segmented",
    attrs: { role: "group", "aria-label": "Harness", "data-work-harness-group": "true" },
  });
  const harnessList = HARNESS_CHOICES.slice();
  if (selectedHarness === "eva") {
    harnessList.push({ id: "eva", label: "Eva Built-in" });
  }
  const harnessBtns = harnessList.map((h) => {
    const btn = el("button", {
      class: "seg-btn",
      type: "button",
      text: h.label,
      attrs: {
        "data-harness": h.id,
        "aria-pressed": selectedHarness === h.id ? "true" : "false",
      },
      on: {
        click: () => {
          selectedHarness = h.id;
          selectedPreset = "";
          syncHarnessButtons();
          syncPresets();
        },
      },
    });
    harnessGroup.append(btn);
    return btn;
  });

  function syncHarnessButtons() {
    for (const btn of harnessBtns) {
      btn.setAttribute("aria-pressed", btn.dataset.harness === selectedHarness ? "true" : "false");
    }
  }

  const presetSelect = el("select", {
    id: "work-launch-preset",
    on: {
      change: (ev) => {
        selectedPreset = ev.target.value;
        syncPresetDetail();
      },
    },
  });
  const presetHint = el("span", { class: "hint" });

  function syncPresetDetail() {
    const list = presetsForHarness(selectedHarness);
    const cur = list.find((p) => p.name === selectedPreset) || list[0] || null;
    if (cur && cur.detail) {
      presetHint.textContent = cur.detail;
      presetHint.hidden = false;
    } else {
      presetHint.textContent = "";
      presetHint.hidden = true;
    }
  }

  function syncPresets() {
    clear(presetSelect);
    const list = presetsForHarness(selectedHarness);
    if (!list.length) {
      presetSelect.append(el("option", { value: "default", text: "Default" }));
      selectedPreset = "default";
      syncPresetDetail();
      return;
    }
    const hasMatch = list.some((p) => p.name === selectedPreset);
    if (!hasMatch) {
      const preferred = list.find((p) => p.active && p.ready) || list.find((p) => p.ready) || list[0];
      selectedPreset = preferred ? preferred.name : list[0].name;
    }
    for (const p of list) {
      const parts = [p.label || p.name];
      if (p.model) parts.push(p.model);
      if (!p.ready) parts.push("not ready");
      presetSelect.append(
        el("option", {
          value: p.name,
          text: parts.join(" · "),
          selected: p.name === selectedPreset,
        }),
      );
    }
    syncPresetDetail();
  }

  const trustGroup = el("div", {
    class: "segmented",
    attrs: { role: "group", "aria-label": "Trust mode", "data-work-trust-group": "true" },
  });
  const trustDesc = el("span", { class: "hint" });
  const trustBtns = TRUST_CHOICES.map((t) => {
    const btn = el("button", {
      class: "seg-btn",
      type: "button",
      text: t.label,
      attrs: {
        "data-trust": t.id,
        "aria-pressed": selectedTrust === t.id ? "true" : "false",
      },
      on: {
        click: () => {
          selectedTrust = t.id;
          syncTrustButtons();
          syncProjectWarnings();
        },
      },
    });
    trustGroup.append(btn);
    return btn;
  });

  function syncTrustButtons() {
    for (const btn of trustBtns) {
      btn.setAttribute("aria-pressed", btn.dataset.trust === selectedTrust ? "true" : "false");
    }
    const found = TRUST_CHOICES.find((t) => t.id === selectedTrust);
    trustDesc.textContent = found ? found.hint : "";
  }

  const ceilingText = workLevelCeilingHint(currentWorkLevel());
  const ceilingHint = ceilingText
    ? el("span", {
        class: "hint work-ceiling-hint",
        text: ceilingText,
        attrs: { "data-work-ceiling-hint": "true" },
      })
    : null;

  const warningsSlot = el("div", { class: "work-launcher-warnings" });
  const worktreeHint = el("span", { class: "work-check-desc" });

  function syncProjectWarnings() {
    clear(projectBadgeSlot);
    clear(warningsSlot);
    const p = findProject();
    if (p) {
      projectBadgeSlot.append(sandboxBadge(Boolean(p.sandbox_enabled)));
      worktreeHint.textContent =
        p.active_sessions > 0
          ? "Suggested: another session is already active in this checkout."
          : "Work in a separate git worktree so your main checkout stays clean.";
      if (selectedTrust === "experienced_engineer" && !p.sandbox_enabled) {
        warningsSlot.append(
          notice(
            "warn",
            "Sandbox is off for this project. Experienced Engineer mode approves routine steps automatically, so commands can write outside this project folder. Turn Sandbox on in project options to limit writes to this folder.",
            { title: "Higher blast radius" },
          ),
        );
      }
      const sb = currentSandboxInfo();
      if (p.sandbox_enabled && sb && !sb.available) {
        warningsSlot.append(
          notice("warn", sandboxBackendLine(sb), { title: "Sandbox unavailable" }),
        );
      }
    }
  }

  const advisorCheck = el("input", {
    type: "checkbox",
    id: "work-launch-advisor",
    checked: advisor,
    on: { change: (ev) => { advisor = Boolean(ev.target.checked); } },
  });
  const worktreeCheck = el("input", {
    type: "checkbox",
    id: "work-launch-worktree",
    checked: worktree,
    on: { change: (ev) => { worktree = Boolean(ev.target.checked); } },
  });
  const promptInput = el("textarea", {
    id: "work-launch-prompt",
    rows: 3,
    placeholder: "Optional opening instruction…",
  });

  const errorSlot = el("div", {
    class: "work-dialog-error",
    attrs: { role: "alert", "data-launcher-error": "true" },
  });
  const submitBtn = el("button", {
    class: "btn primary",
    type: "submit",
    text: "Start session",
    attrs: { "data-launcher-submit": "true" },
  });

  const form = el(
    "form",
    {
      class: "work-dialog-form",
      on: {
        submit: async (ev) => {
          ev.preventDefault();
          if (submitting) return;
          const p = findProject();
          if (!p) {
            clear(errorSlot);
            errorSlot.append(notice("danger", "Choose a project first."));
            return;
          }
          submitting = true;
          submitBtn.disabled = true;
          submitBtn.textContent = "Starting…";
          clear(errorSlot);
          try {
            const payload = {
              project_id: p.id,
              harness: selectedHarness,
              preset: selectedPreset,
              trust_mode: selectedTrust,
              advisor,
              worktree,
            };
            const promptText = promptInput.value.trim();
            if (promptText) payload.prompt = promptText;
            const res = await createWorkSession(payload);
            dialog.close();
            if (res && res.session && res.session.id) {
              announce("Started session in " + p.name);
              navigateTo("#/work/s/" + encodeURIComponent(res.session.id));
            } else {
              loadHubData({ silent: true });
            }
          } catch (err) {
            submitting = false;
            submitBtn.disabled = false;
            submitBtn.textContent = "Start session";
            clear(errorSlot);
            const msg = (err && err.message) || "Could not start the session.";
            const box = notice("danger", msg);
            if (err && err.command) {
              box.append(commandBox(err.command));
            }
            errorSlot.append(box);
          }
        },
      },
    },
    el(
      "div",
      { class: "field" },
      el(
        "div",
        { class: "work-dialog-project-bar" },
        el("label", { class: "field-label", htmlFor: "work-launch-project", text: "Project" }),
        projectBadgeSlot,
      ),
      projectSelect,
    ),
    el(
      "div",
      { class: "field" },
      el("span", { class: "field-label", text: "Harness" }),
      harnessGroup,
    ),
    el(
      "div",
      { class: "field" },
      el("label", { class: "field-label", htmlFor: "work-launch-preset", text: "Model preset" }),
      presetSelect,
      presetHint,
    ),
    el(
      "div",
      { class: "field" },
      el("span", { class: "field-label", text: "Trust mode" }),
      trustGroup,
      trustDesc,
      ceilingHint,
    ),
    warningsSlot,
    el(
      "div",
      { class: "work-dialog-toggles" },
      el(
        "label",
        { class: "work-check-row", htmlFor: "work-launch-advisor" },
        advisorCheck,
        el(
          "span",
          { class: "work-check-copy" },
          el("span", { class: "work-check-title", text: "Advisor" }),
          el("span", {
            class: "work-check-desc",
            text: "Use a read-only second opinion on plans and tricky edits.",
          }),
        ),
      ),
      el(
        "label",
        { class: "work-check-row", htmlFor: "work-launch-worktree" },
        worktreeCheck,
        el(
          "span",
          { class: "work-check-copy" },
          el("span", { class: "work-check-title", text: "Isolated worktree" }),
          worktreeHint,
        ),
      ),
    ),
    el(
      "div",
      { class: "field" },
      el("label", {
        class: "field-label",
        htmlFor: "work-launch-prompt",
        text: "Opening prompt (optional)",
      }),
      promptInput,
    ),
    errorSlot,
    el(
      "div",
      { class: "work-dialog-actions" },
      el("button", {
        class: "btn",
        type: "button",
        text: "Cancel",
        on: { click: () => dialog.close() },
      }),
      submitBtn,
    ),
  );

  dialog.append(
    el(
      "div",
      { class: "dialog-head" },
      el("h2", { class: "dialog-title", id: "work-launcher-title", text: "Start Work session" }),
      el("button", {
        class: "btn quiet sm",
        type: "button",
        text: "Close",
        on: { click: () => dialog.close() },
      }),
    ),
    el("div", { class: "dialog-body" }, form),
  );

  syncHarnessButtons();
  syncPresets();
  syncTrustButtons();
  syncProjectWarnings();
  mountDialog(dialog);

  if (!state.presets) {
    fetchLocalPresets()
      .then((res) => {
        state.presets = res;
        if (dialog.open) {
          syncPresets();
          syncProjectWarnings();
        }
      })
      .catch(() => {});
  }
}

function openProjectOptionsDialog(project) {
  let sandboxOn = Boolean(project.sandbox_enabled);
  let saving = false;

  const dialog = el("dialog", {
    class: "dialog work-dialog",
    attrs: {
      "aria-labelledby": "work-project-options-title",
      "data-work-dialog": "project-options",
      "data-project-id": project.id,
    },
  });

  const offBtn = el("button", {
    class: "seg-btn",
    type: "button",
    text: "Off",
    attrs: { "data-sandbox-value": "off", "aria-pressed": sandboxOn ? "false" : "true" },
    on: { click: () => setSandbox(false) },
  });
  const onBtn = el("button", {
    class: "seg-btn",
    type: "button",
    text: "On",
    attrs: { "data-sandbox-value": "on", "aria-pressed": sandboxOn ? "true" : "false" },
    on: { click: () => setSandbox(true) },
  });

  const backendLine = el("div", {
    class: "work-sandbox-backend",
    text: sandboxBackendLine(currentSandboxInfo()),
  });
  const blastSlot = el("div", { class: "work-blast-slot" });
  const errorSlot = el("div", { class: "work-dialog-error", attrs: { role: "alert" } });

  function syncDialogState() {
    offBtn.setAttribute("aria-pressed", sandboxOn ? "false" : "true");
    onBtn.setAttribute("aria-pressed", sandboxOn ? "true" : "false");
    offBtn.disabled = saving;
    onBtn.disabled = saving;
    backendLine.textContent = sandboxBackendLine(currentSandboxInfo());
    clear(blastSlot);
    if (!sandboxOn) {
      const autoProfile =
        project.last_profile && project.last_profile.trust_mode === "experienced_engineer";
      if (autoProfile) {
        blastSlot.append(
          notice(
            "warn",
            "This project's last profile uses Experienced Engineer (Auto) with Sandbox off. Routine commands can write outside this project folder.",
            { title: "Higher blast radius" },
          ),
        );
      } else {
        blastSlot.append(
          el("p", {
            class: "hint",
            text: "With Sandbox off and Experienced Engineer (Auto), commands can write anywhere your account can reach.",
          }),
        );
      }
    }
  }

  async function setSandbox(nextVal) {
    if (saving || nextVal === sandboxOn) return;
    saving = true;
    clear(errorSlot);
    syncDialogState();
    try {
      const res = await patchProject(project.id, { sandbox_enabled: nextVal });
      const updated =
        res && res.project && typeof res.project.sandbox_enabled === "boolean"
          ? res.project.sandbox_enabled
          : nextVal;
      sandboxOn = updated;
      project.sandbox_enabled = updated;
      state.lastHubJson = "";
      saving = false;
      syncDialogState();
      renderHubIntoSlots();
      announce(updated ? "Sandbox turned on for " + project.name : "Sandbox turned off for " + project.name);
    } catch (err) {
      saving = false;
      syncDialogState();
      clear(errorSlot);
      errorSlot.append(
        notice("danger", (err && err.message) || "Could not update sandbox setting."),
      );
    }
  }

  dialog.append(
    el(
      "div",
      { class: "dialog-head" },
      el("h2", {
        class: "dialog-title",
        id: "work-project-options-title",
        text: project.name + " options",
      }),
      el("button", {
        class: "btn quiet sm",
        type: "button",
        text: "Close",
        on: { click: () => dialog.close() },
      }),
    ),
    el(
      "div",
      { class: "dialog-body" },
      el(
        "div",
        { class: "work-sandbox-section" },
        el("div", { class: "work-dialog-project-path mono", text: project.folder }),
        el(
          "div",
          { class: "field" },
          el("span", { class: "field-label", text: "Sandbox" }),
          el(
            "div",
            {
              class: "segmented",
              attrs: {
                role: "group",
                "aria-label": "Sandbox",
                "data-sandbox-toggle": project.id,
              },
            },
            offBtn,
            onBtn,
          ),
        ),
        el("p", { class: "work-sandbox-copy", text: SANDBOX_COPY }),
        backendLine,
        blastSlot,
        errorSlot,
        el(
          "div",
          { class: "work-dialog-actions" },
          el("button", {
            class: "btn",
            type: "button",
            text: "Done",
            on: { click: () => dialog.close() },
          }),
        ),
      ),
    ),
  );

  syncDialogState();
  mountDialog(dialog);

  if (!state.presets) {
    fetchLocalPresets()
      .then((res) => {
        state.presets = res;
        if (dialog.open) syncDialogState();
      })
      .catch(() => {});
  }
}

// ---------------------------------------------------------------------------
// Live Session view (#/work/s/:id)
// ---------------------------------------------------------------------------

function mountSessionShell(host) {
  clear(host);

  const titleEl = el("h1", { class: "work-session-title", text: "Work session" });
  const metaSlot = el("div", { class: "work-session-meta" });
  const headErrorSlot = el("div", { class: "work-head-error", attrs: { role: "alert" } });

  const interruptBtn = el("button", {
    class: "btn sm",
    type: "button",
    text: "Interrupt",
    attrs: { "data-session-interrupt": "true" },
    on: { click: () => handleInterruptSession() },
  });
  const endBtn = el("button", {
    class: "btn sm danger",
    type: "button",
    text: "End session",
    attrs: { "data-session-end": "true" },
    on: { click: () => handleEndSession() },
  });
  const drawerBtn = el("button", {
    class: "btn sm work-drawer-toggle",
    type: "button",
    text: "Details",
    attrs: {
      "aria-expanded": "false",
      "data-work-drawer-toggle": "true",
    },
    on: {
      click: () => {
        state.drawerOpen = !state.drawerOpen;
        syncDrawerState();
      },
    },
  });

  const timelineSlot = el("div", {
    class: "work-timeline",
    attrs: { "data-work-timeline": "true" },
  });
  const pendingSlot = el("div", {
    class: "work-pending-cards",
    attrs: { "data-work-pending": "true" },
  });

  // Composer stays mounted in place so text and focus are never lost on updates.
  const queueBar = el("div", {
    class: "work-queue-bar",
    hidden: true,
    attrs: { "aria-label": "Queued messages", "data-work-queue-bar": "true" },
  });
  const composerInput = el("textarea", {
    id: "work-composer-input",
    class: "work-composer-input",
    rows: 2,
    placeholder: "Message the session…",
    attrs: { "aria-label": "Session message" },
    on: {
      input: (ev) => {
        state.composerDraft = ev.target.value;
        state.pendingSubmissionId = "";
        syncComposerButtons();
      },
      keydown: (ev) => {
        if (ev.key === "Escape") {
          if (state.session && isSessionBusyStatus(state.session.status)) {
            ev.preventDefault();
            handleInterruptSession();
          }
          return;
        }
        if (ev.key === "Enter" && !ev.shiftKey && !ev.ctrlKey && !ev.metaKey) {
          if (ev.altKey) {
            ev.preventDefault();
            const canSteer = Boolean(
              state.session && state.session.capabilities && state.session.capabilities.steer,
            );
            if (!canSteer) {
              state.composerError = "This harness cannot steer mid-turn. Press Enter to queue instead.";
              syncComposerButtons();
              return;
            }
            handleComposerSubmit("steer");
            return;
          }
          ev.preventDefault();
          const mode =
            state.session && isSessionBusyStatus(state.session.status) ? "queue" : "send";
          handleComposerSubmit(mode);
        }
      },
    },
  });
  const composerHint = el("div", { class: "work-composer-hint" });
  const stopBtn = el("button", {
    class: "btn sm danger",
    type: "button",
    text: "Stop",
    hidden: true,
    attrs: { "data-composer-stop": "true" },
    on: { click: () => handleInterruptSession() },
  });
  const steerBtn = el("button", {
    class: "btn sm",
    type: "button",
    text: "Steer",
    attrs: { "data-composer-steer": "true" },
    on: { click: () => handleComposerSubmit("steer") },
  });
  const sendBtn = el("button", {
    class: "btn sm primary",
    type: "button",
    text: "Send",
    attrs: { "data-composer-send": "true" },
    on: {
      click: () => {
        const mode =
          state.session && isSessionBusyStatus(state.session.status) ? "queue" : "send";
        handleComposerSubmit(mode);
      },
    },
  });
  const composerErrorEl = el("div", {
    class: "work-composer-error",
    hidden: true,
    attrs: { role: "alert", "data-composer-error": "true" },
  });
  const composer = el(
    "div",
    { class: "work-composer", attrs: { "data-work-composer": "true" } },
    queueBar,
    composerInput,
    el(
      "div",
      { class: "work-composer-actions" },
      composerHint,
      el("div", { class: "work-composer-btns" }, stopBtn, steerBtn, sendBtn),
    ),
    composerErrorEl,
  );

  // Side pane / drawer
  const tasksSlot = el("div", { class: "work-side-section", attrs: { "data-side-section": "tasks" } });
  const sideQueueSlot = el("div", {
    class: "work-side-section",
    attrs: { "data-side-section": "queue" },
  });
  const proofsSlot = el("div", {
    class: "work-side-section",
    attrs: { "data-side-section": "proofs" },
  });
  const infoSlot = el("div", { class: "work-side-section", attrs: { "data-side-section": "info" } });

  const sidePane = el(
    "aside",
    { class: "work-side", attrs: { "aria-label": "Session details", "data-work-side": "true" } },
    el(
      "div",
      { class: "work-side-drawer-head" },
      el("span", { class: "work-side-drawer-title", text: "Session details" }),
      el("button", {
        class: "btn sm quiet",
        type: "button",
        text: "Close",
        on: {
          click: () => {
            state.drawerOpen = false;
            syncDrawerState();
          },
        },
      }),
    ),
    tasksSlot,
    sideQueueSlot,
    proofsSlot,
    infoSlot,
  );

  const layout = el(
    "div",
    { class: "work-session-layout", attrs: { "data-drawer-open": "false" } },
    el(
      "div",
      { class: "work-main-col" },
      el("div", { class: "work-stream-col" }, timelineSlot, pendingSlot, composer),
    ),
    sidePane,
  );

  const root = el(
    "div",
    { class: "view work-view work-session-view", attrs: { "data-work-screen": "session" } },
    el(
      "header",
      { class: "work-session-head" },
      el(
        "div",
        { class: "work-session-head-top" },
        el("a", { class: "back-link", href: "#/work", text: "← Work" }),
        el("div", { class: "work-session-head-actions" }, drawerBtn, interruptBtn, endBtn),
      ),
      titleEl,
      metaSlot,
      headErrorSlot,
    ),
    layout,
  );

  host.append(root);
  state.root = root;
  state.hubSlots = null;
  state.sessionSlots = {
    titleEl,
    metaSlot,
    headErrorSlot,
    interruptBtn,
    endBtn,
    drawerBtn,
    layout,
    timelineSlot,
    pendingSlot,
    queueBar,
    composerInput,
    composerHint,
    stopBtn,
    steerBtn,
    sendBtn,
    composerErrorEl,
    tasksSlot,
    sideQueueSlot,
    proofsSlot,
    infoSlot,
  };
}

function syncDrawerState() {
  const slots = state.sessionSlots;
  if (!slots) return;
  slots.layout.setAttribute("data-drawer-open", state.drawerOpen ? "true" : "false");
  slots.drawerBtn.setAttribute("aria-expanded", state.drawerOpen ? "true" : "false");
  const count = state.todos.length + state.queue.length + collectProofs().length;
  slots.drawerBtn.textContent = state.drawerOpen
    ? "Hide details"
    : count > 0
      ? "Details (" + count + ")"
      : "Details";
}

function sortedEvents() {
  return Array.from(state.eventsBySeq.values()).sort((a, b) => (a.seq || 0) - (b.seq || 0));
}

function collectProofs() {
  const out = [];
  for (const ev of sortedEvents()) {
    if (ev.kind === "proof" && ev.payload && typeof ev.payload === "object") {
      out.push({ seq: ev.seq, created_at: ev.created_at, ...ev.payload });
    }
  }
  return out;
}

function proofChip(rawStatus) {
  const s = String(rawStatus || "unproven").toLowerCase();
  if (s === "verified") return chip("Verified", "ok");
  if (s === "failed") return chip("Failed", "danger");
  return chip("Unproven", "warn");
}

function normalizeProofStatus(rawStatus) {
  const s = String(rawStatus || "unproven").toLowerCase();
  if (s === "verified" || s === "failed" || s === "unproven") return s;
  return "unproven";
}

function buildProofCard(proof) {
  const status = normalizeProofStatus(proof.status);
  const sha = String(proof.candidate_sha || "").trim();
  const shortSha = sha ? sha.slice(0, 8) : "";
  const checks = Array.isArray(proof.command_checks) ? proof.command_checks : [];
  const artifacts = Array.isArray(proof.artifacts) ? proof.artifacts : [];

  const card = el(
    "article",
    {
      class: "work-proof-card",
      attrs: { "data-proof-status": status },
    },
    el(
      "div",
      { class: "work-proof-head" },
      el(
        "div",
        { class: "work-proof-head-left" },
        el("span", { class: "work-proof-title", text: "Proof" }),
        proofChip(status),
      ),
      shortSha ? el("span", { class: "work-proof-sha", text: shortSha }) : null,
    ),
    proof.summary ? el("p", { class: "work-proof-summary", text: proof.summary }) : null,
  );

  if (checks.length) {
    const list = el("ul", { class: "work-proof-checks" });
    for (const c of checks) {
      const outcome = String(c.outcome || "").toLowerCase();
      const outcomeChip =
        outcome === "passed" || outcome === "ok"
          ? chip("Passed", "ok")
          : outcome === "failed" || outcome === "error"
            ? chip("Failed" + (c.exit_code !== undefined ? " (exit " + c.exit_code + ")" : ""), "danger")
            : chip(c.outcome || "Recorded", "warn");
      list.append(
        el(
          "li",
          { class: "work-proof-check" },
          el(
            "div",
            { class: "work-proof-check-head" },
            el("span", { class: "work-proof-check-cmd", text: c.command || "Check" }),
            outcomeChip,
          ),
          c.output_excerpt
            ? el("div", { class: "work-proof-check-excerpt", text: c.output_excerpt })
            : null,
        ),
      );
    }
    card.append(list);
  }

  if (artifacts.length) {
    const names = artifacts
      .map((a) => (typeof a === "string" ? a : a.path || a.screenshot_path || a.url || "artifact"))
      .join(", ");
    card.append(el("div", { class: "work-proof-artifacts", text: "Artifacts: " + names }));
  } else {
    card.append(el("div", { class: "work-proof-artifacts", text: "No artifacts recorded." }));
  }
  return card;
}

function summarizeToolArgs(toolName, args, intent) {
  if (intent && String(intent).trim()) return String(intent).trim();
  if (!args) return "";
  if (typeof args === "string") return args.trim();
  if (typeof args === "object") {
    const pick = args.command || args.path || args.file || args.query || args.pattern || args.url;
    if (typeof pick === "string" && pick.trim()) return pick.trim();
    try {
      return JSON.stringify(args);
    } catch (_err) {
      return "";
    }
  }
  return String(toolName || "");
}

function formatPreValue(val) {
  if (val === undefined || val === null) return "";
  if (typeof val === "string") return val;
  try {
    return JSON.stringify(val, null, 2);
  } catch (_err) {
    return String(val);
  }
}

function buildTimelineBlocks(events) {
  const blocks = [];
  const toolByCallId = new Map();

  for (const ev of events) {
    const kind = ev.kind || "";
    const p = ev.payload && typeof ev.payload === "object" ? ev.payload : {};
    const prev = blocks.length ? blocks[blocks.length - 1] : null;

    if (kind === "user_message") {
      blocks.push({
        type: "user",
        seq: ev.seq,
        mode: p.mode || "send",
        message: p.message || "",
        created_at: ev.created_at,
      });
    } else if (kind === "thinking_delta") {
      const delta = typeof p.delta === "string" ? p.delta : "";
      if (!delta) continue;
      if (prev && prev.type === "thinking" && (!p.message_id || prev.messageId === p.message_id)) {
        prev.text += delta;
      } else {
        blocks.push({
          type: "thinking",
          key: "thinking-" + ev.seq,
          messageId: p.message_id || "",
          text: delta,
        });
      }
    } else if (kind === "text_delta") {
      const delta = typeof p.delta === "string" ? p.delta : "";
      if (!delta) continue;
      if (
        prev &&
        prev.type === "assistant" &&
        !prev.closed &&
        (!p.message_id || prev.messageId === p.message_id)
      ) {
        prev.text += delta;
      } else {
        blocks.push({
          type: "assistant",
          key: "assistant-" + ev.seq,
          messageId: p.message_id || "",
          text: delta,
        });
      }
    } else if (kind === "tool_start") {
      const callId = String(p.tool_call_id || "seq-" + ev.seq);
      const block = {
        type: "tool",
        key: "tool-" + callId,
        callId,
        toolName: p.tool_name || "tool",
        args: p.args,
        intent: p.intent || "",
        result: null,
        isError: false,
        done: false,
      };
      toolByCallId.set(callId, block);
      blocks.push(block);
    } else if (kind === "tool_end") {
      const callId = String(p.tool_call_id || "seq-" + ev.seq);
      const existing = toolByCallId.get(callId);
      if (existing) {
        existing.result = p.result;
        existing.isError = Boolean(p.is_error);
        existing.done = true;
      } else {
        const block = {
          type: "tool",
          key: "tool-" + callId,
          callId,
          toolName: p.tool_name || "tool",
          args: null,
          intent: "",
          result: p.result,
          isError: Boolean(p.is_error),
          done: true,
        };
        toolByCallId.set(callId, block);
        blocks.push(block);
      }
    } else if (kind === "proof") {
      blocks.push({ type: "proof", seq: ev.seq, proof: { ...p, created_at: ev.created_at } });
    } else if (kind === "error") {
      blocks.push({ type: "error", seq: ev.seq, message: p.message || "An error occurred." });
    } else if (kind === "turn_end") {
      if (p.status === "aborted") {
        blocks.push({ type: "milestone", seq: ev.seq, text: "Turn stopped." });
      } else if (prev && prev.type === "assistant") {
        prev.closed = true;
      }
    } else if (kind === "status") {
      const st = String(p.state || "").toLowerCase();
      if (
        st === "approval_decided" ||
        st === "question_answered" ||
        st === "policy_auto_approved" ||
        st === "interrupt_requested" ||
        st === "ended"
      ) {
        blocks.push({ type: "milestone", seq: ev.seq, text: p.text || st });
      }
    }
  }
  return blocks;
}

function renderSessionHeader() {
  const slots = state.sessionSlots;
  if (!slots) return;
  const s = state.session;

  slots.titleEl.textContent = s ? s.title || s.id : state.sessionError ? "Session unavailable" : "Loading session…";

  clear(slots.metaSlot);
  if (s) {
    const st = statusInfo(s.status);
    if (s.project_id) {
      slots.metaSlot.append(
        el("a", {
          class: "link",
          href: "#/work/p/" + encodeURIComponent(s.project_id),
          text: s.project_name || s.project_id,
        }),
      );
    } else if (s.project_name) {
      slots.metaSlot.append(el("span", { text: s.project_name }));
    }
    slots.metaSlot.append(el("span", { class: "work-meta-sep", text: "·", attrs: { "aria-hidden": "true" } }));
    slots.metaSlot.append(el("span", { text: harnessLabel(s.harness) }));
    if (s.preset) {
      slots.metaSlot.append(el("span", { class: "work-meta-sep", text: "·", attrs: { "aria-hidden": "true" } }));
      slots.metaSlot.append(el("span", { text: s.preset }));
    }
    slots.metaSlot.append(chip(trustLabel(s.trust_mode)));
    slots.metaSlot.append(sandboxBadge(Boolean(s.sandbox_enabled)));
    slots.metaSlot.append(chip(st.label, st.chipKind));
    if (state.reconnecting) {
      slots.metaSlot.append(chip("Reconnecting…", "warn"));
    }
  }

  const ended = !s || s.status === "ended";
  const busy = s ? isSessionBusyStatus(s.status) : false;
  const canInterrupt = Boolean(
    s && (!s.capabilities || s.capabilities.interrupt !== false) && busy,
  );
  slots.interruptBtn.disabled = !canInterrupt || state.headerActionBusy === "interrupt";
  slots.interruptBtn.textContent = state.headerActionBusy === "interrupt" ? "Stopping…" : "Interrupt";
  slots.endBtn.disabled = ended || state.headerActionBusy === "end";
  slots.endBtn.textContent =
    state.headerActionBusy === "end" ? "Ending…" : ended ? "Ended" : "End session";

  clear(slots.headErrorSlot);
  if (state.headerError) {
    slots.headErrorSlot.append(notice("danger", state.headerError));
  }
  syncDrawerState();
}

function renderTimeline() {
  const slots = state.sessionSlots;
  if (!slots) return;
  clear(slots.timelineSlot);

  if (state.sessionLoading && !state.session) {
    slots.timelineSlot.append(skeleton(4, "session stream"));
    return;
  }
  if (state.sessionError && !state.session) {
    slots.timelineSlot.append(
      notice("danger", state.sessionError, {
        title: "Could not load session",
        actions: [
          el("button", {
            class: "btn sm",
            type: "button",
            text: "Try again",
            on: { click: () => loadSessionData(state.sessionId) },
          }),
        ],
      }),
    );
    return;
  }

  const blocks = buildTimelineBlocks(sortedEvents());
  if (!blocks.length) {
    slots.timelineSlot.append(
      empty("Session is ready.", { detail: "Type an instruction below to start working." }),
    );
    return;
  }

  for (const block of blocks) {
    if (block.type === "user") {
      const modeChip =
        block.mode === "steer"
          ? chip("Steer", "accent")
          : block.mode === "queue"
            ? chip("Queued")
            : null;
      slots.timelineSlot.append(
        el(
          "article",
          { class: "work-user-msg", attrs: { "data-event-kind": "user_message" } },
          el("div", { class: "work-msg-head" }, el("span", { text: "You" }), modeChip),
          el("div", { class: "work-user-text", text: block.message }),
        ),
      );
    } else if (block.type === "thinking") {
      const details = el(
        "details",
        {
          class: "work-thinking",
          open: state.openDetails.has(block.key),
          attrs: { "data-thinking-key": block.key },
          on: {
            toggle: (ev) => {
              if (ev.target.open) state.openDetails.add(block.key);
              else state.openDetails.delete(block.key);
            },
          },
        },
        el(
          "summary",
          { class: "work-thinking-summary" },
          el("span", { text: "Thinking" }),
          el("span", { class: "muted", text: "Toggle" }),
        ),
        el("div", { class: "work-thinking-body", text: block.text }),
      );
      slots.timelineSlot.append(details);
    } else if (block.type === "assistant") {
      const mdWrap = el("div", { class: "md-body" });
      mdWrap.append(renderMarkdown(block.text));
      slots.timelineSlot.append(
        el("article", { class: "work-assistant-msg", attrs: { "data-event-kind": "assistant" } }, mdWrap),
      );
    } else if (block.type === "tool") {
      const stateText = !block.done ? "Running" : block.isError ? "Error" : "Done";
      const stateClass =
        "work-tool-state" + (block.done ? (block.isError ? " is-error" : " is-ok") : "");
      const intentText = summarizeToolArgs(block.toolName, block.args, block.intent);
      const bodyChildren = [];
      if (block.args !== null && block.args !== undefined) {
        bodyChildren.push(
          el(
            "div",
            null,
            el("div", { class: "work-tool-label", text: "Input" }),
            el("pre", { class: "work-code-pre", text: formatPreValue(block.args) }),
          ),
        );
      }
      if (block.done) {
        bodyChildren.push(
          el(
            "div",
            null,
            el("div", { class: "work-tool-label", text: block.isError ? "Error output" : "Output" }),
            el("pre", {
              class: "work-code-pre",
              text: formatPreValue(block.result) || "(no output)",
            }),
          ),
        );
      }
      const details = el(
        "details",
        {
          class: "work-tool",
          open: state.openDetails.has(block.key),
          attrs: {
            "data-tool-call-id": block.callId,
            "data-tool-error": block.isError ? "true" : "false",
          },
          on: {
            toggle: (ev) => {
              if (ev.target.open) state.openDetails.add(block.key);
              else state.openDetails.delete(block.key);
            },
          },
        },
        el(
          "summary",
          { class: "work-tool-summary" },
          el("span", { class: "work-tool-name", text: block.toolName }),
          el("span", { class: "work-tool-intent", text: intentText || "Tool call" }),
          el("span", { class: stateClass, text: stateText }),
        ),
        el("div", { class: "work-tool-body" }, bodyChildren),
      );
      slots.timelineSlot.append(details);
    } else if (block.type === "proof") {
      slots.timelineSlot.append(buildProofCard(block.proof));
    } else if (block.type === "error") {
      slots.timelineSlot.append(notice("danger", block.message));
    } else if (block.type === "milestone") {
      slots.timelineSlot.append(el("div", { class: "work-milestone", text: block.text }));
    }
  }
}

function buildApprovalCard(approval, { isPrimaryAction = false } = {}) {
  const reqId = approval.request_id;
  const busy = Boolean(state.approvalBusy.get(reqId));
  const errText = state.approvalError.get(reqId) || "";
  const irreversible = Boolean(approval.irreversible);
  const confirming = state.approvalConfirm.has(reqId);

  const card = el("section", {
    class: "work-approval-card",
    tabIndex: -1,
    attrs: {
      "aria-label": approval.title || "Approval needed",
      "data-approval-id": reqId,
      "data-irreversible": irreversible ? "true" : "false",
    },
    on: {
      keydown: (ev) => {
        if (busy || ev.defaultPrevented || ev.ctrlKey || ev.metaKey || ev.altKey) return;
        if (ev.key === "Escape") {
          ev.preventDefault();
          ev.stopPropagation();
          if (confirming) {
            state.approvalConfirm.delete(reqId);
            renderPendingCards({ force: true });
          } else {
            handleDecideApproval(reqId, "deny");
          }
          return;
        }
        if (ev.key === "Enter" && ev.target === card) {
          ev.preventDefault();
          if (irreversible && !confirming) {
            state.approvalConfirm.add(reqId);
            renderPendingCards({ force: true });
          } else {
            handleDecideApproval(reqId, "allow");
          }
        }
      },
    },
  });

  card.append(
    el(
      "div",
      { class: "work-approval-head" },
      el(
        "div",
        { class: "work-approval-head-left" },
        el("span", { class: "work-approval-title", text: approval.title || "Approval needed" }),
        approval.tool_name ? chip(approval.tool_name) : null,
        irreversible ? chip("Irreversible", "danger") : chip("Approval", "warn"),
      ),
    ),
  );

  if (approval.detail) {
    card.append(el("pre", { class: "work-code-pre", text: approval.detail }));
  }
  if (approval.reason) {
    card.append(el("p", { class: "work-approval-reason", text: approval.reason }));
  }

  if (irreversible) {
    card.append(
      notice(
        "danger",
        "This action cannot be undone. Check the command above before allowing it.",
      ),
    );
  }

  if (errText) {
    card.append(notice("danger", errText));
  }

  if (irreversible && confirming) {
    card.append(
      el(
        "div",
        { class: "work-approval-confirm", attrs: { "data-approval-confirm-step": reqId } },
        el("span", {
          text: "Confirm that you want to run this irreversible action once.",
        }),
        el(
          "div",
          { class: "work-approval-actions" },
          el("button", {
            class: "btn sm danger",
            type: "button",
            disabled: busy,
            text: busy ? "Sending…" : "Confirm irreversible action",
            attrs: { "data-approval-action": "confirm-allow", "data-approval-id": reqId },
            on: { click: () => handleDecideApproval(reqId, "allow") },
          }),
          el("button", {
            class: "btn sm",
            type: "button",
            disabled: busy,
            text: "Go back",
            attrs: { "data-approval-action": "cancel-confirm", "data-approval-id": reqId },
            on: {
              click: () => {
                state.approvalConfirm.delete(reqId);
                renderPendingCards({ force: true });
              },
            },
          }),
        ),
      ),
    );
  } else {
    const allowBtn = el(
      "button",
      {
        class: "btn sm" + (isPrimaryAction && !irreversible ? " primary" : ""),
        type: "button",
        disabled: busy,
        attrs: { "data-approval-action": "allow", "data-approval-id": reqId },
        on: {
          click: () => {
            if (irreversible) {
              state.approvalConfirm.add(reqId);
              renderPendingCards({ force: true });
            } else {
              handleDecideApproval(reqId, "allow");
            }
          },
        },
      },
      irreversible ? "Allow…" : "Allow ",
      !irreversible ? el("span", { class: "work-btn-key", text: "⏎" }) : null,
    );
    const denyBtn = el(
      "button",
      {
        class: "btn sm",
        type: "button",
        disabled: busy,
        attrs: { "data-approval-action": "deny", "data-approval-id": reqId },
        on: { click: () => handleDecideApproval(reqId, "deny") },
      },
      "Deny ",
      el("span", { class: "work-btn-key", text: "Esc" }),
    );
    const allowSessionBtn = !irreversible
      ? el("button", {
          class: "btn sm",
          type: "button",
          disabled: busy,
          text: "Allow in session",
          attrs: { "data-approval-action": "allow_session", "data-approval-id": reqId },
          on: { click: () => handleDecideApproval(reqId, "allow_session") },
        })
      : null;

    card.append(el("div", { class: "work-approval-actions" }, allowBtn, denyBtn, allowSessionBtn));
  }

  return card;
}

function pendingSignature() {
  const qPart = state.pendingQuestions
    .map(
      (q) =>
        q.request_id +
        ":" +
        (state.questionBusy.get(q.request_id) ? "1" : "0") +
        ":" +
        (state.questionError.get(q.request_id) || ""),
    )
    .join("|");
  const aPart = state.pendingApprovals
    .map(
      (a) =>
        a.request_id +
        ":" +
        (state.approvalBusy.get(a.request_id) ? "1" : "0") +
        ":" +
        (state.approvalConfirm.has(a.request_id) ? "1" : "0") +
        ":" +
        (state.approvalError.get(a.request_id) || ""),
    )
    .join("|");
  return qPart + "##" + aPart;
}

function maybeFocusNewPendingCard() {
  const slots = state.sessionSlots;
  if (!slots) return;
  const composerHasText = Boolean(slots.composerInput.value.trim());
  if (composerHasText) return;
  const active = document.activeElement;
  if (active === slots.composerInput) return;
  if (active && slots.pendingSlot.contains(active)) return;

  for (const q of state.pendingQuestions) {
    if (!state.focusedCardIds.has(q.request_id)) {
      state.focusedCardIds.add(q.request_id);
      const card = slots.pendingSlot.querySelector(
        '[data-question-batch-id="' + cssEscape(q.request_id) + '"]',
      );
      const target =
        card && (card.querySelector("input.question-option-input") || card.querySelector("input, textarea"));
      if (target) target.focus({ preventScroll: true });
      return;
    }
  }
  for (const a of state.pendingApprovals) {
    if (!state.focusedCardIds.has(a.request_id)) {
      state.focusedCardIds.add(a.request_id);
      const card = slots.pendingSlot.querySelector(
        '[data-approval-id="' + cssEscape(a.request_id) + '"]',
      );
      if (card) card.focus({ preventScroll: true });
      return;
    }
  }
}

function renderPendingCards({ force = false } = {}) {
  const slots = state.sessionSlots;
  if (!slots) return;
  const sig = pendingSignature();
  if (!force && sig === state.lastPendingSig) return;
  state.lastPendingSig = sig;

  clear(slots.pendingSlot);
  const hasQuestions = state.pendingQuestions.length > 0;

  for (const q of state.pendingQuestions) {
    const rawOpts = Array.isArray(q.options) ? q.options : [];
    const options =
      !rawOpts.length && q.method === "confirm" ? ["Yes", "No"] : rawOpts;
    const card = buildChoiceQuestionCard({
      id: q.request_id,
      title: q.title || "Question",
      message: q.message || "",
      options,
      allowCustom: q.method !== "confirm",
      busy: Boolean(state.questionBusy.get(q.request_id)),
      error: state.questionError.get(q.request_id) || "",
      draft: state.questionDrafts.get(q.request_id) || null,
      onChangeDraft: (batchId, draft) => {
        state.questionDrafts.set(batchId, draft);
      },
      onSubmit: (answerText) => handleAnswerQuestion(q.request_id, answerText, false),
      onCancel: () => handleAnswerQuestion(q.request_id, "", true),
    });
    if (card) slots.pendingSlot.append(card);
  }

  state.pendingApprovals.forEach((a, idx) => {
    const isPrimaryAction = !hasQuestions && idx === 0;
    slots.pendingSlot.append(buildApprovalCard(a, { isPrimaryAction }));
  });

  syncComposerButtons();
  maybeFocusNewPendingCard();
}

function renderQueueChips() {
  const slots = state.sessionSlots;
  if (!slots) return;
  clear(slots.queueBar);
  if (!state.queue.length) {
    slots.queueBar.hidden = true;
    return;
  }
  slots.queueBar.hidden = false;
  state.queue.forEach((item, index) => {
    const modeLabel = item.mode === "steer" ? "Steer" : "Queued";
    slots.queueBar.append(
      el(
        "span",
        {
          class: "work-queue-chip",
          attrs: { "data-queue-index": String(index), "data-queue-mode": item.mode || "queue" },
        },
        el("span", { class: "work-queue-chip-mode", text: modeLabel }),
        el("span", { class: "work-queue-chip-text", text: item.message || "" }),
        el("button", {
          class: "work-queue-chip-remove",
          type: "button",
          text: "×",
          attrs: {
            "aria-label": "Remove queued message: " + (item.message || ""),
            "data-queue-remove": String(index),
          },
          on: { click: () => handleRemoveQueueItem(index) },
        }),
      ),
    );
  });
}

function syncComposerButtons() {
  const slots = state.sessionSlots;
  if (!slots) return;
  const s = state.session;
  const ended = !s || s.status === "ended";
  const busy = s ? isSessionBusyStatus(s.status) : false;
  const canSteer = Boolean(s && s.capabilities && s.capabilities.steer);
  const hasText = Boolean(slots.composerInput.value.trim());
  const pendingHoldsPrimary =
    state.pendingQuestions.length > 0 ||
    state.pendingApprovals.some((a) => !a.irreversible);

  slots.composerInput.disabled = ended || state.composerBusy;
  slots.composerInput.placeholder = ended
    ? "This session has ended."
    : busy
      ? "Queue a follow-up… (Enter to queue, Alt+Enter to steer, Esc to stop)"
      : "Message the session… (Enter to send, Shift+Enter for a new line)";

  slots.sendBtn.textContent = state.composerBusy
    ? "Sending…"
    : busy
      ? "Queue"
      : "Send";
  slots.sendBtn.className = "btn sm" + (pendingHoldsPrimary ? "" : " primary");
  slots.sendBtn.disabled = ended || state.composerBusy || !hasText;

  slots.steerBtn.disabled = ended || state.composerBusy || !canSteer || !hasText;
  if (!canSteer && s) {
    const reason = harnessLabel(s.harness) + " does not support steering mid-turn.";
    slots.steerBtn.title = reason;
    slots.steerBtn.setAttribute("aria-disabled", "true");
    slots.steerBtn.setAttribute("data-steer-disabled-reason", reason);
  } else {
    slots.steerBtn.title = "Send new direction now (Alt+Enter)";
    slots.steerBtn.removeAttribute("aria-disabled");
    slots.steerBtn.removeAttribute("data-steer-disabled-reason");
  }

  slots.stopBtn.hidden = !busy;
  slots.stopBtn.disabled = state.headerActionBusy === "interrupt";

  if (ended) {
    slots.composerHint.textContent = "Session ended. Start a new session from Work to continue.";
  } else if (!canSteer && s) {
    slots.composerHint.textContent =
      (busy ? "Enter queues · Esc stops · " : "Enter sends · Shift+Enter newline · ") +
      harnessLabel(s.harness) +
      " does not support steering mid-turn.";
  } else if (busy) {
    slots.composerHint.textContent = "Enter queues · Alt+Enter steers · Esc stops · Shift+Enter newline";
  } else {
    slots.composerHint.textContent = "Enter sends · Shift+Enter newline";
  }

  if (state.composerError) {
    slots.composerErrorEl.textContent = state.composerError;
    slots.composerErrorEl.hidden = false;
  } else {
    slots.composerErrorEl.textContent = "";
    slots.composerErrorEl.hidden = true;
  }
}

function todoStatusLabel(raw) {
  const s = String(raw || "pending").toLowerCase();
  if (s === "completed" || s === "done") return { key: "completed", text: "Done" };
  if (s === "in_progress" || s === "active") return { key: "in_progress", text: "In progress" };
  return { key: "pending", text: "Pending" };
}

function renderSidePane() {
  const slots = state.sessionSlots;
  if (!slots) return;

  // 1. Tasks (todos)
  clear(slots.tasksSlot);
  const doneCount = state.todos.filter((t) => todoStatusLabel(t.status).key === "completed").length;
  slots.tasksSlot.append(
    el(
      "div",
      { class: "work-side-head" },
      el("h2", { class: "work-side-title", text: "Tasks" }),
      el("span", {
        class: "work-side-count",
        text: state.todos.length ? doneCount + "/" + state.todos.length : "0",
      }),
    ),
  );
  if (!state.todos.length) {
    slots.tasksSlot.append(el("p", { class: "work-side-empty", text: "No tasks reported yet." }));
  } else {
    const ul = el("ul", { class: "work-todo-list" });
    for (const item of state.todos) {
      const st = todoStatusLabel(item.status);
      ul.append(
        el(
          "li",
          { class: "work-todo-item", attrs: { "data-todo-status": st.key } },
          el(
            "div",
            { class: "work-todo-top" },
            el("span", { class: "work-todo-status", text: st.text }),
            el("span", { class: "work-todo-title", text: item.title || item.id || "Task" }),
          ),
          item.phase ? el("span", { class: "work-todo-phase", text: item.phase }) : null,
        ),
      );
    }
    slots.tasksSlot.append(ul);
  }

  // 2. Queue
  clear(slots.sideQueueSlot);
  slots.sideQueueSlot.append(
    el(
      "div",
      { class: "work-side-head" },
      el("h2", { class: "work-side-title", text: "Queue" }),
      el("span", { class: "work-side-count", text: String(state.queue.length) }),
    ),
  );
  if (!state.queue.length) {
    slots.sideQueueSlot.append(el("p", { class: "work-side-empty", text: "Queue is empty." }));
  } else {
    const ul = el("ul", { class: "work-side-queue-list" });
    state.queue.forEach((item, index) => {
      ul.append(
        el(
          "li",
          { class: "work-side-queue-item" },
          el(
            "div",
            { class: "work-side-queue-copy" },
            el("span", {
              class: "work-side-queue-mode",
              text: item.mode === "steer" ? "Steer" : "Queued",
            }),
            el("span", { class: "work-side-queue-text", text: item.message || "" }),
          ),
          el("button", {
            class: "work-queue-chip-remove",
            type: "button",
            text: "×",
            attrs: {
              "aria-label": "Remove queued item " + (index + 1),
              "data-side-queue-remove": String(index),
            },
            on: { click: () => handleRemoveQueueItem(index) },
          }),
        ),
      );
    });
    slots.sideQueueSlot.append(ul);
  }

  // 3. Proofs
  clear(slots.proofsSlot);
  const proofs = collectProofs();
  slots.proofsSlot.append(
    el(
      "div",
      { class: "work-side-head" },
      el("h2", { class: "work-side-title", text: "Proofs" }),
      el("span", { class: "work-side-count", text: String(proofs.length) }),
    ),
  );
  if (!proofs.length) {
    slots.proofsSlot.append(el("p", { class: "work-side-empty", text: "No proofs recorded yet." }));
  } else {
    const list = el("div", { class: "work-side-proofs" });
    for (const pr of proofs) {
      const status = normalizeProofStatus(pr.status);
      const shortSha = pr.candidate_sha ? String(pr.candidate_sha).slice(0, 8) : "";
      list.append(
        el(
          "div",
          { class: "work-side-proof", attrs: { "data-proof-status": status } },
          el(
            "div",
            { class: "work-side-proof-top" },
            proofChip(status),
            shortSha ? el("span", { class: "work-proof-sha", text: shortSha }) : null,
          ),
          pr.summary ? el("p", { class: "work-side-proof-summary", text: pr.summary }) : null,
        ),
      );
    }
    slots.proofsSlot.append(list);
  }

  // 4. Project sandbox & preset info
  clear(slots.infoSlot);
  slots.infoSlot.append(
    el("div", { class: "work-side-head" }, el("h2", { class: "work-side-title", text: "Session info" })),
  );
  const s = state.session;
  if (!s) {
    slots.infoSlot.append(el("p", { class: "work-side-empty", text: "Loading session details…" }));
  } else {
    const sandboxText = s.sandbox_enabled
      ? "Sandboxed" + (s.sandbox_backend ? " (" + s.sandbox_backend + ")" : "")
      : "Host (sandbox off)";
    slots.infoSlot.append(
      kv([
        ["Project", s.project_name || "—"],
        ["Folder", el("span", { class: "mono", text: s.cwd || "—" })],
        ["Harness", harnessLabel(s.harness)],
        ["Preset", s.preset || "Default"],
        ["Trust", trustLabel(s.trust_mode)],
        ["Sandbox", sandboxText],
        ["Advisor", s.advisor ? "On" : "Off"],
        ["Worktree", s.worktree ? "Isolated worktree" : "Main checkout"],
      ]),
    );
  }
  syncDrawerState();
}

function renderSessionAll({ forcePending = false } = {}) {
  renderSessionHeader();
  renderTimeline();
  renderPendingCards({ force: forcePending });
  renderQueueChips();
  syncComposerButtons();
  renderSidePane();
}

function applyIncomingEvent(ev) {
  if (!ev || typeof ev !== "object") return;
  const seq = Number(ev.seq) || 0;
  if (seq > 0) {
    if (state.eventsBySeq.has(seq)) return;
    state.eventsBySeq.set(seq, ev);
    if (seq > state.lastSeq) state.lastSeq = seq;
  } else {
    const synthetic = state.lastSeq + 1;
    state.eventsBySeq.set(synthetic, { ...ev, seq: synthetic });
    state.lastSeq = synthetic;
  }

  const kind = ev.kind || "";
  const p = ev.payload && typeof ev.payload === "object" ? ev.payload : {};
  let pendingChanged = false;
  let queueChanged = false;
  let sideChanged = false;
  let headerChanged = false;

  if (kind === "status" && state.session) {
    const st = String(p.state || "").toLowerCase();
    if (st === "starting" || st === "idle" || st === "running" || st === "needs_you" || st === "ended" || st === "error") {
      state.session.status = st;
      if (st === "ended") {
        state.session.live = false;
        state.pendingApprovals = [];
        state.pendingQuestions = [];
        state.queue = [];
        pendingChanged = true;
        queueChanged = true;
        sideChanged = true;
        stopStreamOnly();
      }
      headerChanged = true;
    } else if (st === "question_answered" && p.request_id) {
      const before = state.pendingQuestions.length;
      state.pendingQuestions = state.pendingQuestions.filter((q) => q.request_id !== p.request_id);
      if (state.pendingQuestions.length !== before) pendingChanged = true;
    } else if (st === "approval_decided" && p.request_id) {
      const before = state.pendingApprovals.length;
      state.pendingApprovals = state.pendingApprovals.filter((a) => a.request_id !== p.request_id);
      if (state.pendingApprovals.length !== before) pendingChanged = true;
    }
  } else if (kind === "todo_update") {
    if (Array.isArray(p.items)) {
      state.todos = p.items;
      sideChanged = true;
    }
  } else if (kind === "queue_update") {
    if (Array.isArray(p.items)) {
      state.queue = p.items;
      queueChanged = true;
      sideChanged = true;
    }
  } else if (kind === "question" && p.request_id) {
    if (!state.pendingQuestions.some((q) => q.request_id === p.request_id)) {
      state.pendingQuestions = [
        ...state.pendingQuestions,
        {
          request_id: p.request_id,
          method: p.method || "select",
          title: p.title || "Question",
          message: p.message || "",
          options: Array.isArray(p.options) ? p.options : [],
          questions: p.questions || null,
          created_at: ev.created_at || "",
        },
      ];
      pendingChanged = true;
    }
  } else if (kind === "approval_request" && p.request_id) {
    if (!state.pendingApprovals.some((a) => a.request_id === p.request_id)) {
      state.pendingApprovals = [
        ...state.pendingApprovals,
        {
          request_id: p.request_id,
          tool_name: p.tool_name || "tool",
          title: p.title || "Approval needed",
          detail: p.detail || "",
          options: Array.isArray(p.options) ? p.options : [],
          irreversible: Boolean(p.irreversible),
          reason: p.reason || "",
          created_at: ev.created_at || "",
        },
      ];
      pendingChanged = true;
    }
  } else if (kind === "proof") {
    sideChanged = true;
  } else if (kind === "error" && state.session) {
    state.session.last_error = p.message || "Error";
  }

  renderTimeline();
  if (headerChanged) {
    renderSessionHeader();
    syncComposerButtons();
  }
  if (pendingChanged) {
    renderPendingCards();
    refreshNeedsYouCountQuietly();
  }
  if (queueChanged) renderQueueChips();
  if (sideChanged) renderSidePane();
}

function startSessionStream(sessionId) {
  stopStreamOnly();
  if (state.mode !== "session" || state.sessionId !== sessionId) return;
  if (state.session && state.session.status === "ended") return;

  const controller = new AbortController();
  state.streamAbort = controller;

  const run = async () => {
    while (!controller.signal.aborted && state.mode === "session" && state.sessionId === sessionId) {
      if (state.session && state.session.status === "ended") break;
      let cleanClose = false;
      try {
        await streamWorkSessionEvents(sessionId, {
          after: state.lastSeq,
          signal: controller.signal,
          onOpen: () => {
            state.reconnectAttempt = 0;
            if (state.reconnecting) {
              state.reconnecting = false;
              renderSessionHeader();
            }
          },
          onEvent: (ev) => {
            if (controller.signal.aborted || state.sessionId !== sessionId) return;
            applyIncomingEvent(ev);
          },
        });
        cleanClose = true;
      } catch (err) {
        if (controller.signal.aborted || (err && err.name === "AbortError")) return;
        if (err && (err.status === 401 || err.status === 404)) {
          state.reconnecting = false;
          renderSessionHeader();
          return;
        }
      }

      if (controller.signal.aborted || state.mode !== "session" || state.sessionId !== sessionId) return;
      if (state.session && state.session.status === "ended") return;

      const delayMs = cleanClose
        ? 250
        : Math.min(8000, 500 * Math.pow(2, state.reconnectAttempt));
      if (!cleanClose) {
        state.reconnectAttempt += 1;
        state.reconnecting = true;
        renderSessionHeader();
      }
      await new Promise((resolve) => {
        state.reconnectTimer = setTimeout(() => {
          state.reconnectTimer = null;
          resolve();
        }, delayMs);
      });
    }
  };

  run();
}

async function loadSessionData(sessionId) {
  state.sessionLoading = true;
  state.sessionError = "";
  renderSessionAll();
  try {
    const detail = await fetchWorkSession(sessionId);
    if (state.mode !== "session" || state.sessionId !== sessionId) return;
    state.sessionLoading = false;
    state.session = detail.session || null;
    state.pendingApprovals = Array.isArray(detail.pending_approvals) ? detail.pending_approvals : [];
    state.pendingQuestions = Array.isArray(detail.pending_questions) ? detail.pending_questions : [];
    state.queue = Array.isArray(detail.queue) ? detail.queue : [];
    state.todos = Array.isArray(detail.todos) ? detail.todos : [];
    state.eventsBySeq.clear();
    state.lastSeq = 0;
    const events = Array.isArray(detail.events) ? detail.events : [];
    for (const ev of events) {
      const seq = Number(ev.seq) || 0;
      if (seq > 0) {
        state.eventsBySeq.set(seq, ev);
        if (seq > state.lastSeq) state.lastSeq = seq;
      }
    }
    renderSessionAll({ forcePending: true });
    if (state.session && state.session.status !== "ended") {
      startSessionStream(sessionId);
    }
    refreshNeedsYouCountQuietly();
  } catch (err) {
    if (state.mode !== "session" || state.sessionId !== sessionId) return;
    state.sessionLoading = false;
    state.sessionError = (err && err.message) || "Could not load this Work session.";
    renderSessionAll();
  }
}

async function handleComposerSubmit(mode) {
  const slots = state.sessionSlots;
  if (!slots || state.composerBusy || !state.session) return;
  const text = slots.composerInput.value.trim();
  if (!text) return;

  if (!state.pendingSubmissionId) {
    state.pendingSubmissionId = freshSubmissionId();
  }
  const submissionId = state.pendingSubmissionId;
  state.composerBusy = true;
  state.composerError = "";
  syncComposerButtons();

  try {
    const res = await sendWorkSessionInput(state.sessionId, {
      mode,
      message: text,
      submissionId,
    });
    if (state.mode !== "session") return;
    state.composerBusy = false;
    state.pendingSubmissionId = "";
    state.composerDraft = "";
    slots.composerInput.value = "";
    if (res && res.session) state.session = res.session;
    if (res && Array.isArray(res.queue)) state.queue = res.queue;
    renderSessionHeader();
    renderQueueChips();
    syncComposerButtons();
    renderSidePane();
    slots.composerInput.focus({ preventScroll: true });
  } catch (err) {
    if (state.mode !== "session") return;
    state.composerBusy = false;
    state.composerError = (err && err.message) || "Could not send message.";
    syncComposerButtons();
  }
}

async function handleRemoveQueueItem(index) {
  if (!state.session) return;
  state.composerError = "";
  try {
    const res = await removeWorkSessionQueueItem(state.sessionId, index);
    if (state.mode !== "session") return;
    if (res && Array.isArray(res.queue)) {
      state.queue = res.queue;
    } else {
      state.queue = state.queue.filter((_item, idx) => idx !== index);
    }
    renderQueueChips();
    renderSidePane();
    announce("Removed queued message");
  } catch (err) {
    state.composerError = (err && err.message) || "Could not remove queued message.";
    syncComposerButtons();
  }
}

async function handleAnswerQuestion(requestId, answerText, cancelled) {
  if (!state.session || state.questionBusy.get(requestId)) return;
  state.questionBusy.set(requestId, true);
  state.questionError.delete(requestId);
  renderPendingCards();
  try {
    const payload = cancelled
      ? { request_id: requestId, cancelled: true }
      : { request_id: requestId, answer: answerText };
    const res = await answerWorkSessionQuestion(state.sessionId, payload);
    if (state.mode !== "session") return;
    state.questionBusy.delete(requestId);
    state.questionDrafts.delete(requestId);
    state.pendingQuestions = state.pendingQuestions.filter((q) => q.request_id !== requestId);
    if (res && res.session) state.session = res.session;
    renderSessionHeader();
    renderPendingCards();
    syncComposerButtons();
    announce(cancelled ? "Question skipped" : "Answer sent");
    refreshNeedsYouCountQuietly();
  } catch (err) {
    if (state.mode !== "session") return;
    state.questionBusy.delete(requestId);
    state.questionError.set(requestId, (err && err.message) || "Could not send answer.");
    renderPendingCards();
  }
}

async function handleDecideApproval(requestId, decision) {
  if (!state.session || state.approvalBusy.get(requestId)) return;
  state.approvalBusy.set(requestId, true);
  state.approvalError.delete(requestId);
  renderPendingCards();
  try {
    const res = await decideWorkSessionApproval(state.sessionId, { requestId, decision });
    if (state.mode !== "session") return;
    state.approvalBusy.delete(requestId);
    state.approvalConfirm.delete(requestId);
    state.pendingApprovals = state.pendingApprovals.filter((a) => a.request_id !== requestId);
    if (res && res.session) state.session = res.session;
    renderSessionHeader();
    renderPendingCards();
    syncComposerButtons();
    announce(decision === "deny" ? "Action denied" : "Action allowed");
    refreshNeedsYouCountQuietly();
  } catch (err) {
    if (state.mode !== "session") return;
    state.approvalBusy.delete(requestId);
    state.approvalError.set(requestId, (err && err.message) || "Could not record decision.");
    renderPendingCards();
  }
}

async function handleInterruptSession() {
  if (!state.session || state.headerActionBusy) return;
  state.headerActionBusy = "interrupt";
  state.headerError = "";
  renderSessionHeader();
  syncComposerButtons();
  try {
    const res = await interruptWorkSession(state.sessionId);
    if (state.mode !== "session") return;
    state.headerActionBusy = "";
    if (res && res.session) state.session = res.session;
    state.pendingApprovals = [];
    state.pendingQuestions = [];
    renderSessionHeader();
    renderPendingCards();
    syncComposerButtons();
    announce("Stopped current turn");
    refreshNeedsYouCountQuietly();
  } catch (err) {
    if (state.mode !== "session") return;
    state.headerActionBusy = "";
    state.headerError = (err && err.message) || "Could not interrupt session.";
    renderSessionHeader();
    syncComposerButtons();
  }
}

async function handleEndSession() {
  if (!state.session || state.headerActionBusy || state.session.status === "ended") return;
  state.headerActionBusy = "end";
  state.headerError = "";
  renderSessionHeader();
  try {
    const res = await endWorkSession(state.sessionId);
    if (state.mode !== "session") return;
    state.headerActionBusy = "";
    if (res && res.session) state.session = res.session;
    state.pendingApprovals = [];
    state.pendingQuestions = [];
    state.queue = [];
    stopStreamOnly();
    renderSessionAll({ forcePending: true });
    announce("Session ended");
    refreshNeedsYouCountQuietly();
  } catch (err) {
    if (state.mode !== "session") return;
    state.headerActionBusy = "";
    state.headerError = (err && err.message) || "Could not end session.";
    renderSessionHeader();
  }
}

// ---------------------------------------------------------------------------
// Public entry points wired by app.js
// ---------------------------------------------------------------------------

export function renderWork(host, ctx = {}) {
  if (!host) return host;
  state.host = host;
  state.ctx = ctx || {};

  const params = (ctx && ctx.route && ctx.route.params) || {};
  const nextSessionId = params.session ? String(params.session) : "";
  const nextProjectId = !nextSessionId && params.project ? String(params.project) : "";
  const nextMode = nextSessionId ? "session" : "hub";
  const nextRouteKey = nextSessionId
    ? "session:" + nextSessionId
    : nextProjectId
      ? "project:" + nextProjectId
      : "hub";

  const alreadyMounted =
    state.routeKey === nextRouteKey && Boolean(state.root) && host.contains(state.root);

  if (alreadyMounted) {
    if (nextMode === "hub") {
      loadHubData({ silent: true });
    } else if (
      nextMode === "session" &&
      !state.streamAbort &&
      !state.reconnectTimer &&
      state.session &&
      state.session.status !== "ended"
    ) {
      startSessionStream(nextSessionId);
    }
    return host;
  }

  teardownRuntime();
  state.mode = nextMode;
  state.routeKey = nextRouteKey;
  state.projectFilter = nextProjectId;

  if (nextMode === "hub") {
    state.sessionId = "";
    state.hubBanner = null;
    mountHubShell(host);
    renderHubIntoSlots();
    loadHubData({ silent: Boolean(state.hub) });
  } else {
    resetSessionState(nextSessionId);
    mountSessionShell(host);
    loadSessionData(nextSessionId);
  }
  return host;
}

export function stopWork() {
  teardownRuntime();
  state.root = null;
  state.routeKey = "";
  state.mode = "";
  state.hubSlots = null;
  state.sessionSlots = null;
}
