// Work space: live project sessions hub (#/work, #/work/p/:project) and session screen (#/work/s/:id).

import { workPluginLaunch, workPluginPicker } from "./work-plugins.js";
import { handoff, relayCard } from "./watch-sources.js";
import { announce, clear, el, formatDateTime, shortRunTitle } from "./dom.js";
import { chip, commandBox, customSelect, empty, icon, kv, mark, notice, skeleton, tabBar } from "./components.js";
import { mountEmbeddedWatch, stopWatch } from "./view-watch.js";
import { openAddProjectDialog } from "./view-projects.js";
import { folderCheck } from "./device-checks.js";
import { reviewWorkPlan } from "./work-plan.js";
import { remoteSessions } from "./remote-watch.js";
import { renderMarkdown } from "./markdown.js";
import { attachPastedSecretGuard, protectedDraftText } from "./secrets.js";
import { handleTemplateCommand, withTemplates } from "./template-picker.js";
import {
  directChatAccounts, formatOmpProviderLabel, hasModelConnections, hasSignIns, manageAccountsLink, modelConnectionInfo,
  modelConnectionPicker, ompModelOptions, shortModelDisplay, signIns, usesSignIns,
} from "./model-connections.js";
import {
  answerWorkSessionQuestion,
  bindMemoryScope,
  createWorkSession,
  decideWorkSessionApproval,
  endWorkSession,
  fetchLocalPresets,
  fetchMemoryScopes,
  fetchModelConnections,
  fetchWorkLevel,
  fetchWorkSession,
  fetchWorkSessionHistory,
  fetchWorkSessionModels,
  fetchWorkSessions,
  interruptWorkSession,
  patchProject,
  removeWorkSessionQueueItem,
  resumeWorkSession,
  sendWorkSessionInput,
  switchWorkSessionModel,
  streamWorkSessionEvents,
  trialPage,
} from "./api.js";

export const WORK_LEDE = "Coding sessions that run in your projects, even when this page is closed.";

const SANDBOX_TITLE = "Run Work sessions for this project in a sandbox";
const SANDBOX_COPY =
  "Agents can then change files only in this project folder and cannot see your SSH keys or other projects. Off by default.";
const NATIVE_AUTO_ACCESS = "Automatic order may run a command-line tool with its configured arguments and access.";
const NATIVE_DIRECT_ACCESS = "A direct provider has no agent tools.";
const NATIVE_CHAT_DEFAULT = "agent-default";

// How many events a session screen loads first, and how many each "Show earlier" adds.
const TAIL_SIZE = 300;
const HISTORY_PAGE = 200;
// The live stream reconnects after these pauses (then stays at the last one).
const RECONNECT_DELAYS_MS = [1000, 2000, 5000, 10000];
// A stream that stayed open this long counts as healthy, so the next pause starts short again.
const HEALTHY_STREAM_MS = 15000;
const OMP_PLUGIN_STOP = "omp_plugins_unavailable";
// Commands longer than this many lines start folded on approval cards.
const COMMAND_PREVIEW_LINES = 4;
const COMMAND_PREVIEW_CHARS = 360;
// Tool output longer than this shows only its end.
const OUTPUT_MAX_CHARS = 6000;

const HARNESS_CHOICES = [
  { id: "omp", label: "OMP" },
  { id: "claude", label: "Claude Code" },
  { id: "codex", label: "Codex" },
  { id: "freehand", label: "FreeHand" },
  { id: "eva", label: "Eva Native" },
];

// Used only when the server does not list its trust modes.
const TRUST_FALLBACK = [
  {
    id: "strict",
    label: "Ask for everything",
    description: "Asks before every change and command.",
    allowed: true,
    dangerous: false,
  },
  {
    id: "ask",
    label: "Ask for changes",
    description: "Runs tests and reads on its own. Asks before edits and other commands.",
    allowed: true,
    dangerous: false,
  },
  {
    id: "experienced_engineer",
    label: "Smart",
    description:
      "Works on its own inside the project. Asks before pushing, deleting, installing, network writes, secrets, or anything outside the project.",
    allowed: true,
    dangerous: false,
  },
  {
    id: "turbo",
    label: "Bypass all permissions (Turbo)",
    description:
      "Bypasses all Eva permission prompts, including pushes, deletes, installs, network writes, secrets, and paths outside the project. External CLIs keep their own settings.",
    allowed: false,
    dangerous: true,
  },
];

const OMP_THINKING_LEVELS = new Set(["off", "minimal", "low", "medium", "high", "xhigh", "max"]);

function formatEffortLabel(level) {
  const key = String(level || "").trim().toLowerCase();
  if (!key) return "Default";
  if (key === "xhigh") return "XHigh";
  return key.charAt(0).toUpperCase() + key.slice(1);
}

function evaPresetCategory(p) {
  if (!p) return { group: "", badge: "", badgeKind: "" };
  if (p.name === "local" || p.name === NATIVE_CHAT_DEFAULT) {
    return { group: "Default", badge: "Default", badgeKind: "accent" };
  }
  const prov = String(p.provider || "").trim().toLowerCase();
  const lbl = String(p.label || "").toLowerCase();
  const mdl = String(p.model || "").toLowerCase();
  if (prov === "vertex" || lbl.includes("vertex")) {
    return { group: "Google Vertex AI", badge: "Vertex AI", badgeKind: "ok" };
  }
  if (prov === "openrouter" || lbl.includes("openrouter") || mdl.startsWith("openrouter/")) {
    return { group: "OpenRouter", badge: "OpenRouter", badgeKind: "accent" };
  }
  if (p.source === "shared_provider") {
    return { group: "API Accounts", badge: "API", badgeKind: "accent" };
  }
  return { group: "Local", badge: "Local", badgeKind: "" };
}

function ompAvailableModels() {
  const list = state.presets?.omp?.models;
  return Array.isArray(list)
    ? list
        .filter((m) => m && typeof m.selector === "string" && m.selector.includes("/") && typeof m.provider === "string" && (typeof m.model === "string" || typeof m.id === "string"))
        .map((m) => ({ ...m, model: String(m.model || m.id) }))
    : [];
}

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
  presets: null,
  trustNamesLoading: false,
  // Questions skipped from this page; Eva logs every answer as "Question answered".
  skippedQuestions: new Set(),
  startingProjectId: "",
  openDialog: null,
  session: null,
  sessionLoading: false,
  sessionError: "",
  eventsBySeq: new Map(),
  lastSeq: 0,
  hasMoreBefore: false,
  loadingEarlier: false,
  earlierError: "",
  pendingApprovals: [],
  pendingQuestions: [],
  queue: [],
  todos: [],
  connected: false,
  streamError: "",
  reconnecting: false,
  streamAbort: null,
  reconnectTimer: null,
  drawerOpen: false,
  openDetails: new Set(),
  expandedCommands: new Set(),
  questionDrafts: new Map(),
  questionBusy: new Map(),
  questionError: new Map(),
  approvalBusy: new Map(),
  approvalError: new Map(),
  approvalConfirm: new Set(),
  composerBusy: false,
  composerError: "",
  composerDraft: "",
  pendingSubmissionId: "",
  headerActionBusy: "",
  headerError: "",
  resumeBusy: false,
  resumeError: "",
  hubSlots: null,
  sessionSlots: null,
  lastPendingSig: "",
  dirty: new Set(),
  renderQueued: false,
  scrolledInitially: false,
};

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

function cssEscape(value) {
  const s = String(value || "");
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
    return CSS.escape(s);
  }
  return s.replace(/["\\]/g, "\\$&");
}

function safeId(value) {
  return String(value || "").replace(/[^a-zA-Z0-9_-]/g, "_");
}

function freshSubmissionId() {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return "sub-" + Date.now().toString(36) + "-" + Math.random().toString(36).slice(2, 10);
}

function plural(n, one, many) {
  return n + " " + (n === 1 ? one : many);
}

function joinWords(list) {
  if (list.length <= 1) return list.join("");
  return list.slice(0, -1).join(", ") + " and " + list[list.length - 1];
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
      return "Eva Native";
    default:
      return raw ? String(raw) : "Agent";
  }
}

// The server names the trust modes (GET /api/local/presets `trust_modes`); these words are only
// for older servers and for the moment before presets have loaded.
function trustLabel(raw) {
  const key = String(raw || "").trim().toLowerCase();
  const id = key === "auto" || key === "smart" ? "experienced_engineer"
    : key === "bypass" || key === "bypass_all" || key === "full_auto" ? "turbo"
    : key === "strict" || key === "experienced_engineer" || key === "turbo" ? key : "ask";
  const list = state.presets && Array.isArray(state.presets.trust_modes) ? state.presets.trust_modes : [];
  const named = list.find((m) => m && String(m.id || "") === id && m.label);
  if (named) return String(named.label);
  const fallback = TRUST_FALLBACK.find((m) => m.id === id);
  return fallback ? fallback.label : "Ask for changes";
}

function sessionAccess(s) {
  if (s.native_tools) return "Project tools · " + trustLabel(s.trust_mode);
  if (s.harness === "eva" && String(s.preset || "").startsWith("lane:")) return "Messages only";
  return trustLabel(s.trust_mode);
}

function statusInfo(raw) {
  const key = String(raw || "").trim().toLowerCase();
  switch (key) {
    case "needs_you":
      return { key, label: "Needs you", chipKind: "warn", markState: "warn" };
    case "running":
      return { key, label: "Working", chipKind: "accent", markState: "busy" };
    case "starting":
      return { key, label: "Starting", chipKind: "accent", markState: "busy" };
    case "idle":
      return { key, label: "Ready", chipKind: "ok", markState: "ok" };
    case "interrupted":
      return { key, label: "Interrupted", chipKind: "warn", markState: "idle" };
    case "failed":
    case "error":
      return { key: "failed", label: "Failed", chipKind: "danger", markState: "down" };
    case "ended":
      return { key, label: "Ended", chipKind: "", markState: "idle" };
    default:
      return { key, label: key ? String(raw) : "Unknown", chipKind: "", markState: "idle" };
  }
}

function isSessionBusyStatus(status) {
  const key = String(status || "").trim().toLowerCase();
  return key === "running" || key === "starting" || key === "needs_you";
}

function isLiveSession(s) {
  if (!s) return false;
  if (typeof s.live === "boolean") return s.live;
  const key = String(s.status || "").toLowerCase();
  return key !== "ended" && key !== "interrupted" && key !== "failed" && key !== "error";
}

function isResumable(s) {
  return Boolean(s && !isLiveSession(s) && s.resumable && s.status !== "ended");
}

function sandboxBadge(enabled) {
  return el("span", { class: "work-project-scope", text: enabled ? "Sandboxed" : "Host" });
}

function sandboxBackendLine(sandbox) {
  if (!sandbox || typeof sandbox !== "object") {
    return "Checking whether this computer can run a sandbox…";
  }
  const backend = String(sandbox.backend || "").toLowerCase();
  if (sandbox.available) {
    if (backend === "bubblewrap") return "This computer uses Bubblewrap (Linux) for the sandbox. Ready.";
    if (backend === "seatbelt") return "This computer uses Seatbelt (macOS) for the sandbox. Ready.";
    return "Sandbox ready (" + (sandbox.backend || "available") + ").";
  }
  const reason = String(sandbox.reason || "").trim();
  return reason ? "The sandbox is not available: " + reason : "The sandbox is not available on this computer.";
}

function sessionAgentLabel(s) {
  return [s.assignment_name,harnessLabel(s.harness)].filter(Boolean).join(" · ");
}
function workPresetLabel(session) {
  const preset = session.preset || "";
  if (session.harness === "freehand" && preset && preset !== "default") return "Saved FreeHand preset";
  if (session.harness !== "eva") return preset;
  return presetsForHarness("eva").find((p) => p.name === preset)?.label || (preset.startsWith("lane:") ? "Saved model" : preset);
}

function profileSummary(profile) {
  if (!profile || typeof profile !== "object") return "";
  const parts = [harnessLabel(profile.harness)];
  if (profile.preset) parts.push(workPresetLabel(profile));
  if (profile.model_connection) parts.push(workConnectionInfo(state.presets, profile.harness, profile.model_connection).label);
  if (profile.trust_mode) parts.push(profile.native_tools ? "Project tools · " + trustLabel(profile.trust_mode) : trustLabel(profile.trust_mode));
  return parts.join(" · ");
}

function currentSandboxInfo() {
  if (state.presets && state.presets.sandbox) return state.presets.sandbox;
  if (state.hub && state.hub.sandbox) return state.hub.sandbox;
  return null;
}

function currentWorkLevel(report = state.hub?.work_level) {
  const val = String(report?.level || "").toLowerCase();
  return ["safe", "balanced", "turbo"].includes(val) ? val : "";
}

function trustModes() {
  const list = state.presets && Array.isArray(state.presets.trust_modes) ? state.presets.trust_modes : null;
  const level = currentWorkLevel();
  const safe = level === "safe";
  const turbo = level === "turbo";
  if (list && list.length) {
    return list
      .filter((m) => m && m.id)
      .map((m) => {
        const id = String(m.id);
        const allowedByLevel = id === "strict" ? true : id === "turbo" ? turbo : !safe;
        return {
          id,
          label: m.label || trustLabel(id),
          description: m.description || "",
          allowed: m.allowed !== false && allowedByLevel,
          dangerous: Boolean(m.dangerous) || id === "turbo",
          reason: m.reason || "",
          isDefault: Boolean(m.default),
        };
      });
  }
  // Older servers: the safety level decides (Safe allows only Strict, Turbo unlocks Bypass all).
  return TRUST_FALLBACK.map((m) => ({
    ...m,
    allowed: m.id === "strict" ? true : m.id === "turbo" ? turbo : !safe,
    reason: m.id === "turbo" && !turbo
      ? "Needs the Turbo safety level. Raise it at the computer with: eva level turbo --confirm turbo"
      : safe && m.id !== "strict"
        ? "Needs the Balanced safety level. Raise it at the computer with: eva level balanced"
        : "",
    isDefault: false,
  }));
}

// The trust mode a new session starts with: the project's saved choice when it is still allowed,
// then the server's default, then the most capable allowed mode (Smart from the
// Balanced level up, Ask for everything at Safe).
function defaultTrust(profileTrust) {
  const modes = trustModes();
  const allowed = (id) => modes.some((m) => m.id === id && m.allowed);
  const saved = String(profileTrust || "").toLowerCase();
  if (saved && allowed(saved)) return saved;
  const marked = modes.find((m) => m.isDefault && m.allowed);
  if (marked) return marked.id;
  if (allowed("experienced_engineer")) return "experienced_engineer";
  if (allowed("ask")) return "ask";
  return "strict";
}

function presetsForHarness(harness) {
  const list = state.presets && Array.isArray(state.presets.presets) ? state.presets.presets : [];
  // FreeHand's ACP interface cannot select a named connection from its host
  // configuration. Eva's verified sign-ins and API accounts have a separate picker.
  if (harness === "freehand") return [{
    harness, name: "default", label: "FreeHand default",
    detail: "FreeHand chooses the model. Change the active connection in FreeHand.",
  }];
  return list.filter((p) => p && String(p.harness || "").toLowerCase() === harness);
}

function missingWorkPreset(harness, preset, connection) {
  if (harness === "eva" && preset === NATIVE_CHAT_DEFAULT) return !nativeChatPresetAvailable(state.presets, preset);
  if (harness === "freehand" && preset && preset !== "default") return true;
  if (harness === "eva" && preset?.startsWith("lane:")) {
    return !presetsForHarness("eva").some(p => p.name === preset && p.ready !== false);
  }
  if (harness === "omp" && !connection && preset && preset !== "default" && !preset.includes("/") &&
      typeof state.presets?.omp_work_preset === "string") {
    const matches = presetsForHarness("omp").filter(p => p.name === preset);
    return matches.length !== 1 || matches[0].ready === false;
  }
  return false;
}

// Old daemons don't report Native readiness. A named lane has its own check.
function followsNativeOrder(harness, preset) {
  return harness === "eva" && preset !== NATIVE_CHAT_DEFAULT && !String(preset || "").startsWith("lane:");
}
function needsNativeModel(harness, preset, report = state.presets) {
  return followsNativeOrder(harness, preset) && (report?.native_work_configured === false ||
    report?.presets?.some(p => p.harness === "eva" && p.name === "local" && p.ready === false));
}

// Named accounts have separate sign-in and binary checks. A FreeHand
// connection may need login even when the program is already installed.
function missingAgent(harness, connection) {
  if (connection) return false;
  if (harness === "omp" || harness === "freehand") return state.presets?.[harness]?.installed === false;
  return (harness === "codex" || harness === "claude") &&
    presetsForHarness(harness).some(p => p.name === "default" && p.source === "builtin" && p.ready === false);
}

function sessionStatus(s, report = state.presets) {
  const status = statusInfo(s.status);
  return status.key === "idle" && needsNativeModel(s.harness, s.preset, report)
    ? { key: "needs_you", label: "Needs model", chipKind: "warn", markState: "warn" }
    : status;
}

// One quiet line that says what a preset uses.
function presetUsesLine(p) {
  if (!p) return "";
  if (p.ready === false) return p.detail || "Not ready yet.";
  const harness = String(p.harness || "").toLowerCase();
  if (harness === "omp") {
    const parsed = splitOmpModelSelector(p.model, state.presets?.omp?.models || []);
    const effort = p.thinking_level || parsed.thinking;
    return parsed.base ? "Uses " + parsed.base + (effort ? ", " + effort + " thinking" : "") + "." : p.detail || "";
  }
  if (harness === "freehand") {
    return p.model ? "Uses " + p.model + " through " + (p.label || p.name) + "." : p.detail || "";
  }
  if (harness === "claude") return "Uses your Claude Code sign-in on this computer.";
  if (harness === "codex") return "Uses your Codex sign-in on this computer.";
  if (harness === "eva") return p.detail || (p.model ? "Uses " + p.model + "." : "Uses Eva's own models.");
  return p.detail || "";
}

function sessionTitle(s, events = null) {
  let raw = s && s.title ? String(s.title) : "";
  if (!raw.trim() && events) {
    const first = events.find((ev) => ev && ev.kind === "user_message" && ev.payload && ev.payload.message);
    if (first) raw = String(first.payload.message);
  }
  if (!raw.trim()) return s && s.project_name ? "New session in " + s.project_name : "New session";
  // Show the source of a pasted link without exposing its query string or path.
  if (!events && /^https?:\/\/\S+$/i.test(raw.trim())) {
    try {
      return shortRunTitle("Link from " + new URL(raw.trim()).hostname, 72);
    } catch { /* Treat incomplete URLs like any other title. */ }
  }
  return shortRunTitle(raw, 72);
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
  state.connected = false;
  state.streamError = "";
}

function teardownRuntime() {
  state.startingProjectId = "";
  state.hubSlots?.narrow.removeEventListener("change", adaptWorkPreview);
  state.hubSlots?.request?.abort();
  document.removeEventListener("visibilitychange", handleWorkVisibility);
  state.sessionSlots?.removeScrollListener();
  stopStreamOnly();
  closeOpenDialog();
}

function resetSessionState(sessionId) {
  // Going to Models and back keeps only this session's unsent draft, in
  // memory. Never carry it to another conversation or replay a send in flight.
  const sameDraft = !state.composerBusy && (state.sessionId || state.session?.id) === sessionId;
  state.sessionId = sessionId;
  state.session = null;
  state.sessionLoading = true;
  state.sessionError = "";
  state.eventsBySeq = new Map();
  state.lastSeq = 0;
  state.hasMoreBefore = false;
  state.loadingEarlier = false;
  state.earlierError = "";
  state.pendingApprovals = [];
  state.pendingQuestions = [];
  state.queue = [];
  state.todos = [];
  state.reconnecting = false;
  state.drawerOpen = false;
  state.openDetails = new Set();
  state.expandedCommands = new Set();
  state.questionDrafts = new Map();
  state.questionBusy = new Map();
  state.questionError = new Map();
  state.approvalBusy = new Map();
  state.approvalError = new Map();
  state.approvalConfirm = new Set();
  state.composerBusy = false;
  state.composerError = "";
  if (!sameDraft) {
    state.composerDraft = "";
    state.pendingSubmissionId = "";
  }
  state.headerActionBusy = "";
  state.headerError = "";
  state.resumeBusy = false;
  state.resumeError = "";
  state.lastPendingSig = "";
  state.dirty = new Set();
  state.scrolledInitially = false;
  state.renderQueued = false;
  state.skippedQuestions = new Set();
  state.tailRefreshing = false;
  state.tailRefreshAgain = false;
  state.streamError = "";
  state.connected = false;
}

async function refreshNeedsYouCountQuietly() {
  const slots = state.sessionSlots;
  try {
    const hub = await fetchWorkSessions({ activity: true });
    if (slots && slots === state.sessionSlots && hub && Array.isArray(hub.needs_you)) {
      reportNeedsYou(hub.needs_you.length);
    }
  } catch (_err) {
    // Keep existing badge count on background failure.
  }
}

function scrollHost() {
  return typeof document !== "undefined" ? document.getElementById("view-host") : null;
}

function isNearBottom() {
  const host = scrollHost();
  if (!host) return false;
  return host.scrollHeight - host.scrollTop - host.clientHeight < 160;
}

function scrollToBottom() {
  const host = scrollHost();
  if (host) host.scrollTop = host.scrollHeight;
}

// ---------------------------------------------------------------------------
// Hub view (#/work and #/work/p/:project)
// ---------------------------------------------------------------------------

// Hand off a prompt within this tab. Chat also keeps the project and account off the URL.
// The user still reviews the project, agent, permissions and prompt before launch.
let preparedLaunch = null;

// Chat may select a shared account, a managed API account, or an agent's
// own sign-in. Never use a matching display name or another agent's default.
export function routeFromChat(agent, profile, accountReport) {
  const harness = agent === "harness" ? "eva" : agent;
  if ((harness !== "eva" && !usesSignIns(harness)) || typeof profile !== "string") return null;
  let preset = harness === "eva" ? NATIVE_CHAT_DEFAULT : "default";
  let model_connection = profile;
  if (profile && isSignIn(profile)) {
    if (!signIns(accountReport).some(row => row.id === profile && row.agent === harness)) return null;
  } else if (profile) {
    const accounts = accountReport?.model_connections;
    if (!Array.isArray(accounts) || accounts.filter(row => row?.id === profile).length !== 1) return null;
    if (harness === "eva") {
      if (!directChatAccounts(accountReport, "harness").some(row => row.id === profile)) return null;
      const lane = profile.replace(/^shared:/, "");
      if (!/^[a-zA-Z0-9._-]+$/.test(lane) || nativeChatAccount(lane) !== profile) return null;
      preset = "lane:" + lane;
      model_connection = "";
    } else if (harness !== "omp" && harness !== "freehand") return null;
  }
  return {
    harness, model_connection, chatSource: harnessLabel(harness),
    sourceProfile: { harness, preset, model_connection, trust_mode: "strict" },
  };
}

function nativeChatAccount(lane) {
  return /^mc_[a-f0-9]{32}$/i.test(lane) ? lane : "shared:" + lane;
}

function nativeChatPresetAvailable(report, preset) {
  if (!Array.isArray(report?.presets)) return false;
  const choices = report.presets.filter(row => row?.harness === "eva" && row.name === preset);
  if (choices.length !== 1 || choices[0].ready !== true) return false;
  if (preset === NATIVE_CHAT_DEFAULT) return choices[0].id === "eva:" + preset && choices[0].source === "builtin";
  // A removed provider can expose a previously shadowed local lane of the
  // same name. Require both the original account and a provider-backed preset.
  const id = nativeChatAccount(preset.slice("lane:".length));
  const row = directChatAccounts(report, "harness").find(account => account.id === id);
  return row?.ready === true && choices[0].source === "shared_provider" && choices[0].model === row.model;
}
let pausedLauncher = null;
export function prepareWorkLaunch(projectId, prompt, choice = null) {
  preparedLaunch = { projectId: String(projectId || ""), prompt: String(prompt || ""), choice };
}

export function discardWorkLaunch() {
  preparedLaunch = null;
  pausedLauncher = null;
  state.composerDraft = "";
  state.pendingSubmissionId = "";
}

function watchLink(session, preview = false) {
  const project = session.project_id ? "project=" + encodeURIComponent(session.project_id) + "&" : "";
  return el("a", {
    class: preview ? "work-peek-watch" : "btn quiet sm",
    href: "#/watch-factory?" + project + "session=" + encodeURIComponent(session.id),
    text: preview ? "Live stats" : "Session activity",
    title: "Open this session’s activity and available resource readings",
  });
}

function mountHubShell(host) {
  clear(host);
  const backSlot = el("div", { class: "work-back-slot" });
  const heading = el("h1", { class: "title", text: "Work" });
  const overview = el("span", { class: "work-overview" });
  const lede = el("p", { class: "lede work-lede", text: WORK_LEDE });
  const summary = el("p", {
    class: "work-summary sr-only",
    attrs: { "data-work-summary": "true", "aria-live": "polite" },
  });
  const addFolder = el("button", {
    id: "work-add-project", class: "btn", type: "button", text: "Add project",
    on: { click: () => {
      const current = state.hubSlots;
      openAddProjectDialog({
        projects: orderedProjects(), openerId: "work-add-project",
        onAdded: (project) => {
          if (!project?.id || !current || current !== state.hubSlots || state.mode !== "hub") return;
          current.launch = { projectId: project.id, prompt: "" };
          loadHubData({ silent: true });
        },
      });
    } },
  });
  const startBtn = el("button", {
    class: "btn primary",
    type: "button",
    attrs: { "data-work-new-session": "true" },
    on: {
      click: () => {
        const projects = orderedProjects();
        const preferred = state.projectFilter || (projects[0] ? projects[0].id : "");
        openLauncherDialog(preferred);
      },
    },
  });

  startBtn.append(icon("plus"), "Start session");
  const planBtn = el("button",{class:"btn",type:"button",text:"Plan Work",attrs:{title:"Review up to four jobs in separate folders"},on:{click:()=>{
    const here=state.hubSlots;
    reviewWorkPlan({project:state.projectFilter || "",onChange:()=>{
      if(here && here===state.hubSlots && state.mode==="hub")loadHubData({silent:true});
    }});
  }}});
  const bannerSlot = el("div", { class: "work-banner-slot" });
  const needsSlot = el("div", { class: "work-needs-slot" });
  const groupsSlot = el("div", { class: "work-groups-slot" });
  const search = el("input", {
    class: "work-find",
    type: "search",
    attrs: { placeholder: "Search work", "aria-label": "Find a project or session", autocomplete: "off" },
    on: { input: () => renderHubProjects() },
  });
  const filters = el("div", {
    class: "session-filters",
    attrs: { role: "group", "aria-label": "Filter sessions by status" },
  });
  const compact = el("select", {
    class: "work-status-select",
    attrs: { "aria-label": "Filter sessions by status" },
    on: {
      change: () => {
        state.hubSlots.status = compact.value;
        renderHubProjects();
      },
    },
  });
  const toolbar = el("div", { class: "work-toolbar" }, filters, compact,
    el("label", { class: "work-search" }, icon("search"), search));
  const inspection = el("aside", {
    class: "work-inspection", hidden: true, attrs: { "aria-label": "Session preview" },
  });
  const board = el("div", { class: "work-board" },
    el("div", { class: "work-project-column" }, needsSlot, toolbar, groupsSlot),
    inspection);

  const watchHost = el("div", { class: "work-watch-host", hidden: true });
  let hubViewMode = "sessions";
  const modeTabs = tabBar({
    id: "work-mode-tabs",
    ariaLabel: "Work view mode",
    active: "sessions",
    items: [
      { id: "sessions", label: "Sessions" },
      { id: "watch", label: "Watch" },
    ],
    onSelect: (nextTab) => {
      hubViewMode = nextTab;
      if (nextTab === "watch") {
        board.hidden = true;
        watchHost.hidden = false;
        const slots = state.hubSlots;
        const selected = slots.pinned && slots.available.find(s => s.id === slots.selected);
        mountEmbeddedWatch(watchHost, {
          projectId: state.projectFilter || (selected ? selected.project_id || "" : orderedProjects()[0]?.id || ""),
          sessionId: selected?.id,
          onTerminal: () => navigateTo("#/terminal"),
        });
      } else {
        stopWatch();
        watchHost.hidden = true;
        board.hidden = false;
      }
    },
  });

  const root = el(
    "div",
    { class: "view work-view work-hub", attrs: { "data-work-screen": "hub" } },
    el(
      "div",
      { class: "work-page-head" },
      el("div", { class: "work-page-head-main" }, backSlot,
        el("div", { class: "work-heading-line" }, heading, overview), lede, summary),
      el("div", { class: "work-page-actions" }, modeTabs,
        el("button",{type:"button",class:"btn",text:"Remote sessions",on:{click:()=>remoteSessions()}}),
        addFolder, planBtn, startBtn),
    ),
    bannerSlot,
    board,
    watchHost,
  );

  host.append(root);
  state.root = root;
  state.hubSlots = {
    backSlot, heading, lede, summary, startBtn, addFolder, bannerSlot, needsSlot, groupsSlot,
    search, toolbar, filters, compact, status: "all", overview, board, inspection, watchHost,
    getViewMode: () => hubViewMode,
    selected: "", expanded: new Set(), snapshot: "", request: null, refreshPending: false,
    visible: [], available: [], history: [], preferred: "", pinned: false, dismissed: false,
    narrow: window.matchMedia("(max-width: 1159px)"),
  };
  state.hubSlots.narrow.addEventListener("change", adaptWorkPreview);
  document.addEventListener("visibilitychange", handleWorkVisibility);
  state.sessionSlots = null;
}

function adaptWorkPreview() {
  const slots = state.hubSlots;
  if (!slots) return;
  const automatic = slots.narrow.matches || slots.dismissed ? "" : slots.preferred;
  showPreview(slots, slots.pinned ? slots.selected : automatic);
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

function sessionTime(s) {
  const t = Date.parse(s && (s.updated_at || s.created_at) ? s.updated_at || s.created_at : "");
  return Number.isFinite(t) ? t : 0;
}

// Keep the launcher's saved order. The hub sorts live work before history.
function orderedProjects() {
  const projects = getHubProjects();
  const latest = new Map();
  for (const s of getHubSessions()) {
    if (!s.project_id) continue;
    latest.set(s.project_id, Math.max(latest.get(s.project_id) || 0, sessionTime(s)));
  }
  return projects
    .map((p, idx) => ({ p, idx, t: latest.get(p.id) || 0 }))
    .sort((a, b) => b.t - a.t || a.idx - b.idx)
    .map((x) => x.p);
}

// The request queue counts individual decisions. Status filters count sessions.
function sessionGroup(session) {
  switch (sessionStatus(session).key) {
    case "starting":
    case "running": return "working";
    case "needs_you": return "waiting";
    case "idle": return "ready";
    case "interrupted":
    case "failed": return "stopped";
    case "ended": return "ended";
    default: return "other";
  }
}

function updateSessionFilters(slots, sessions) {
  const counts = new Map();
  for (const session of sessions) {
    const group = sessionGroup(session);
    counts.set(group, (counts.get(group) || 0) + 1);
  }
  const filters = [
    ["all", "All"],
    ["working", "Working"],
    ["waiting", "Needs you"],
    ["ready", "Ready"],
    ["stopped", "Stopped"],
    ["ended", "Ended"],
    ["other", "Other"],
  ];
  const summary = [];
  for (const [id, label] of filters) {
    const count = counts.get(id) || 0;
    const visible = id === "all" || count > 0 || id === slots.status;
    if (count) summary.push(count + " " + (id === "waiting" && count > 1 ? "need you" : label.toLowerCase()));
    let btn = slots.filters.querySelector('[data-work-filter="' + id + '"]');
    if (!btn) {
      btn = el("button", {
        class: "focus-filter",
        type: "button",
        attrs: { "data-work-filter": id },
        on: {
          click: () => {
            slots.status = id;
            renderHubProjects();
          },
        },
      }, label, el("span", { class: "filter-count" }));
      slots.filters.append(btn);
      slots.compact.append(el("option", { value: id }));
    }
    const option = slots.compact.querySelector('[value="' + id + '"]');
    option.hidden = !visible;
    option.disabled = !visible;
    option.textContent = id === "all" ? "All sessions (" + sessions.length + ")" : label + " (" + count + ")";
    btn.hidden = !visible;
    btn.setAttribute("aria-pressed", String(slots.status === id));
    btn.querySelector(".filter-count").textContent = id === "all" ? String(sessions.length) : String(count);
  }
  slots.compact.value = slots.status;
  const text = summary.join(" · ");
  if (slots.summary.textContent !== text) slots.summary.textContent = text;
}

// Everything in the preview comes from the same Work read. Merely selecting
// a row must not fetch a transcript, take a decision, start or resume an agent.
function activityFor(s) {
  const snapshot = state.hub?.progress?.[s.id];
  if (!s.live || !isSessionBusyStatus(s.status) || !snapshot) return null;
  const { current, done, total } = snapshot;
  if (!Number.isSafeInteger(done) || !Number.isSafeInteger(total) || total < 1 || done < 0 || done > total) return null;
  return { done, total, current: typeof current === "string" ? current.trim() : "" };
}

function sessionPreview(slots, s) {
  const box = slots.inspection;
  box.hidden = !s;
  box.replaceChildren();
  if (!s) return;
  const st = sessionStatus(s);
  const title = sessionTitle(s);
  const project = s.project_name || "Work session";
  const progress = activityFor(s);
  const queue = Number.isSafeInteger(s.queue_len) && s.queue_len > 0 && s.live ? s.queue_len : 0;
  const requests = getHubNeedsYou().filter((item) => item.session_id === s.id);
  const details = el("dl", { class: "work-peek-details" });
  const fact = (key, value) => {
    if (value) details.append(el("div", {}, el("dt", { text: key }), el("dd", { text: value })));
  };
  fact("Agent", sessionAgentLabel(s));
  if (s.preset && s.preset !== "default") fact("Preset", workPresetLabel(s));
  if (s.model_connection) fact("Connection", workConnectionInfo(state.presets, s.harness, s.model_connection).label);
  if (s.trust_mode) fact("Access", sessionAccess(s));
  fact("Location", s.sandbox_enabled ? "Sandboxed" : s.worktree ? "Host · worktree" : "Host");
  if (queue) fact("Queued", plural(queue, "message", "messages"));
  if (requests.length) fact("Waiting", plural(requests.length, "request", "requests"));
  fact("Updated", formatDateTime(s.updated_at || s.created_at));
  const open = el("a", {
    class: "work-peek-open", href: "#/work/s/" + encodeURIComponent(s.id),
  }, requests.length ? "Review requests" : isResumable(s) ? "Open to resume" :
    s.status === "ended" ? "Read session" : "Open session", icon("forward"));
  const head = el("div", { class: "work-peek-heading" },
    el("span", { class: "work-peek-project" }, icon("folder"), project),
    el("span", { class: "work-peek-status", attrs: { "data-tone": st.chipKind || "idle" } }, mark(st.markState), st.label));
  box.append(head, el("h2", { class: "work-peek-title", text: title }));
  if (progress) {
    const { done, total, current } = progress;
    box.append(el("div", { class: "work-progress" },
      el("div", { class: "work-progress-label" }, "Tasks", el("span", { text: done + " of " + total + " done" })),
      el("progress", { value: done, max: total, attrs: { "aria-label": "Tasks complete" } }),
      current ? el("p", { text: current }) : null));
  }
  box.append(details, s.live ? el("div", { class: "work-peek-links" }, open, watchLink(s, true)) : open);
}

function showPreview(slots, id) {
  const s = slots.available.find((row) => row.id === id);
  const changed = slots.selected !== (s?.id || "");
  slots.selected = s?.id || "";
  const buttons = slots.groupsSlot.querySelectorAll("[data-preview-session]");
  let active;
  for (const button of buttons) {
    const selected = s && button.dataset.previewSession === s.id;
    button.setAttribute("aria-pressed", String(Boolean(selected)));
    if (selected) active = button;
  }
  const compact = slots.narrow.matches;
  const show = s && active && (!compact || slots.pinned);
  if (show && compact) active.closest(".work-session-line").after(slots.inspection);
  else if (slots.inspection.parentNode !== slots.board) slots.board.append(slots.inspection);
  sessionPreview(slots, show ? s : null);
  if (changed && show && slots.pinned) announce("Previewing " + sessionTitle(s));
}

function buildSessionRow(s) {
  const st = sessionStatus(s);
  const when = formatDateTime(s.updated_at || s.created_at);
  const title = sessionTitle(s);
  const queued = s.live && Number.isSafeInteger(s.queue_len) && s.queue_len > 0 ? s.queue_len + " queued" : "";
  const line = el("div", { class: "work-session-line" });
  line.append(el("a", {
    class: "work-session-row", href: "#/work/s/" + encodeURIComponent(s.id),
    attrs: { "data-session-id": s.id, "data-session-status": s.status || "" },
  },
  mark(st.markState),
  el("span", { class: "work-session-row-main" },
    el("span", { class: "work-session-row-title", text: title }),
    el("span", { class: "work-session-row-meta" },
      el("span", { class: "work-status-word", attrs: { "data-tone": st.chipKind || "idle" }, text: st.label }),
      el("span", { class: "work-agent-label", text: sessionAgentLabel(s) }),
      queued ? el("span", { class: "work-row-queued", text: queued }) : null,
      when ? el("span", { class: "work-row-date", text: when }) : null))));
  line.append(el("button", {
    class: "work-peek-button", type: "button", title: "Preview session",
    attrs: { "data-preview-session": s.id, "aria-label": "Preview " + title, "aria-pressed": "false" },
    on: {
      click: () => {
        const slots = state.hubSlots;
        const chosen = slots.selected === s.id;
        slots.pinned = !chosen;
        slots.dismissed = chosen;
        showPreview(slots, chosen ? "" : s.id);
        if (!chosen && slots.narrow.matches) slots.inspection.scrollIntoView({ block: "nearest", behavior: "instant" });
      },
    },
  }, icon("inspect")));
  return line;
}

function buildProjectRow(project, sessions, filterId) {
  const isStarting = state.startingProjectId === project.id;
  const titleNode = filterId
    ? el("span", { class: "work-project-name", text: project.name })
    : el("a", {
        class: "work-project-name",
        href: "#/work/p/" + encodeURIComponent(project.id),
        text: project.name,
      });

  const metaBits = [];
  if (project.git_branch) {
    metaBits.push(
      el(
        "span",
        { class: "work-git-meta", attrs: { "data-git-dirty": project.git_dirty ? "true" : "false" } },
        el("span", { class: "mono", text: project.git_branch }),
        project.git_dirty
          ? el("span", { class: "work-git-dirty", text: "uncommitted changes" })
          : el("span", { text: "clean" }),
      ),
    );
  }
  metaBits.push(sandboxBadge(Boolean(project.sandbox_enabled)));
  const active = getHubSessions().filter((s) => s.project_id === project.id && s.live).length;
  if (active) metaBits.push(el("span", { text: plural(active, "active session", "active sessions") }));
  if (!sessions.length) metaBits.push(el("span", {
    class: "work-project-empty",
    text: state.hub?.has_more ? "No recent sessions" : "No sessions yet.",
  }));

  const profile = project.last_profile || (state.presets && workDefault(state.presets));
  const lastProfile = profileSummary(profile);
  const needsModel = needsNativeModel(profile?.harness, profile?.preset);
  const needsAgent = missingAgent(profile?.harness, profile?.model_connection);
  const unavailable = state.presets && missingWorkPreset(profile?.harness, profile?.preset, profile?.model_connection);
  const choose = needsAgent ? "Choose agent" : needsModel || unavailable ? "Choose model" : "";
  // Start always opens the editor. Quick start explicitly reuses the saved choices.
  let access = "";
  if (needsAgent) {
    metaBits.push(el("span", { text: harnessLabel(profile.harness) + " is not installed." }));
  } else if (profile?.harness === "eva") {
    access = needsModel ? "Choose a model to start." :
      profile.native_tools ? "Project tools · " + trustLabel(profile.trust_mode) :
      state.presets?.native_work_tools && String(profile.preset || "").startsWith("lane:") ? "Messages only" :
      String(profile.preset || "").startsWith("lane:") ? NATIVE_DIRECT_ACCESS : NATIVE_AUTO_ACCESS;
    metaBits.push(el("span", { text: "Eva Native · " + access }));
  } else if (profile?.model_connection) {
    const info = workConnectionInfo(state.presets, profile.harness, profile.model_connection, profile.trust_mode);
    access = info.tools;
    metaBits.push(el("span", {
      class: "work-project-account",
      text: [harnessLabel(profile.harness), info.label, access].filter(Boolean).join(" · "),
    }));
  } else if (profile?.harness === "omp" && profile.preset && profile.preset !== "default") {
    metaBits.push(el("span", { text: "OMP · " + workPresetLabel(profile) }));
  }
  const split = el(
    "div",
    { class: "work-split" },
    el("button", {
      class: "btn sm work-split-main",
      type: "button",
      disabled: isStarting,
      text: choose || "Start",
      title: "Choose model, access and task",
      attrs: {
        "data-work-launcher": project.id,
        "data-work-start": choose && state.presets ? project.id : null,
        "aria-label": "Choose how to start a session in " + project.name,
        "aria-haspopup": "dialog",
      },
      on: { click: () => openLauncherDialog(project.id) },
    }),
    !choose && state.presets ? el("button", {
      class: "btn sm work-split-caret",
      type: "button",
      disabled: isStarting,
      title: lastProfile ? "Quick start with " + lastProfile : "Quick start",
      attrs: {
        "data-work-start": project.id,
        "aria-label": "Quick start a session in " + project.name + (lastProfile ? " with " + lastProfile : "") +
          (access ? ". " + access : ""),
      },
      on: { click: () => handleQuickStart(project) },
    }, el("span", { class: "work-quick-label", text: isStarting ? "Starting…" : "Quick start" }), icon("forward")) : null,
  );

  const memoryOn = Boolean(folderMemoryScope(project)?.enabled);
  if (memoryOn) metaBits.push(el("span", { class: "work-memory-enabled", text: "Memory on" }));

  return el(
      "div",
      {
        class: "work-project-row" + (choose ? " needs-setup" : ""),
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
          icon("folder"),
          el("h2", { class: "work-project-heading" }, titleNode),
        ),
        el("div", { class: "work-project-meta" }, metaBits),
      ),
      el(
        "div",
        { class: "work-project-actions" },
        el("button", {
          class: "btn sm quiet work-options",
          type: "button",
          title: "Project options and folder memory",
          attrs: {
            "data-project-options": project.id,
            "aria-label": "Options for " + project.name,
          },
          on: { click: () => openProjectOptionsDialog(project) },
        }, icon("settings")),
        split,
      ),
  );
}

function buildProjectCard(project, sessions, filterId, showRecent) {
  const card = el("section", {
    class: "work-project-card",
    attrs: { "aria-label": project.name, "data-project-card": project.id },
  }, buildProjectRow(project, sessions, filterId));
  // Secondary inventory only affects the heading. Never detach session rows
  // or an open history disclosure because a model or memory lookup finished.
  state.hubSlots.updateHeaders.push(() => {
    const active = document.activeElement;
    const row = card.firstElementChild;
    const key = row.contains(active) && ["data-work-launcher", "data-work-start", "data-project-options", "href"]
      .find(name => active.hasAttribute(name));
    const next = buildProjectRow(project, sessions, filterId);
    row.replaceWith(next);
    if (key) (next.querySelector("[" + key + "]") || next.querySelector("[data-work-launcher]"))?.focus({ preventScroll: true });
  });

  if (!sessions.length) return card;
  const slots = state.hubSlots;
  const full = filterId || slots.search.value.trim() || slots.status !== "all";
  // Keep the most recent result within reach when every session has
  // finished. Older work stays folded while open jobs keep full priority.
  const recent = !full && showRecent ? sessions[0] : null;
  const history = sessions.filter((s) => !full && s !== recent && sessionGroup(s) === "ended");
  const list = el("div", { class: "work-sessions-list" });
  for (const s of sessions) {
    if (!full && s !== recent && sessionGroup(s) === "ended") continue;
    slots.visible.push(s);
    list.append(buildSessionRow(s));
  }
  if (list.childElementCount) card.append(list);
  if (history.length) {
    const more = el("details", { class: "work-history", open: slots.expanded.has(project.id) },
      el("summary", { attrs: { "data-history-for": project.id } }, icon("chevron"), recent
        ? plural(history.length, "earlier session", "earlier sessions")
        : plural(history.length, "ended session", "ended sessions")),
      ...history.map(buildSessionRow));
    more.addEventListener("toggle", () => {
      if (!more.isConnected || slots !== state.hubSlots) return;
      if (more.open === slots.expanded.has(project.id)) return;
      if (more.open) slots.expanded.add(project.id);
      else slots.expanded.delete(project.id);
      syncPreview(slots);
    });
    slots.history.push({ more, history });
    card.append(more);
  }
  return card;
}

function syncPreview(slots) {
  const available = [...slots.visible, ...slots.history.flatMap(({ more, history }) => more.open ? history : [])];
  const next = available.find((s) => s.status === "running" && s.live)
    || available.find((s) => s.live)
    || available.find(isResumable)
    || available[0];
  slots.preferred = next?.id || "";
  if (!available.some((s) => s.id === slots.selected)) slots.pinned = false;
  slots.available = available;
  adaptWorkPreview();
}

function renderHubIntoSlots() {
  const slots = state.hubSlots;
  if (!slots) return;

  const projects = getHubProjects();
  const allNeeds = getHubNeedsYou();
  const filterId = state.projectFilter;
  const filteredProject = filterId ? projects.find((p) => p.id === filterId) || null : null;

  clear(slots.backSlot);
  if (filterId) {
    slots.backSlot.append(el("a", { class: "back-link", href: "#/work", text: "← All projects" }));
    slots.heading.textContent = filteredProject ? filteredProject.name : "Work";
    slots.lede.textContent = filteredProject ? filteredProject.folder : "Sessions for one project.";
    slots.lede.classList.toggle("mono", Boolean(filteredProject));
  } else {
    slots.heading.textContent = "Work";
    slots.lede.textContent = WORK_LEDE;
    slots.lede.classList.remove("mono");
  }

  slots.lede.hidden = !filterId && state.hub?.sessions?.length > 0;

  slots.startBtn.disabled = projects.length === 0;
  slots.startBtn.hidden = !projects.length;
  slots.addFolder.classList.toggle("primary", !projects.length);

  // Banner / error slot
  clear(slots.bannerSlot);
  if (state.hubError) {
    slots.bannerSlot.append(
      notice("danger", state.hubError, {
        title: "Could not load Work sessions",
        actions: [
          el("button", { class: "btn sm", type: "button", text: "Try again", on: { click: () => loadHubData() } }),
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
    if (b.command) box.append(commandBox(b.command));
    slots.bannerSlot.append(box);
  }

  // Needs-you strip (only when items exist)
  const activeRequest = slots.needsSlot.contains(document.activeElement) ? document.activeElement : null;
  clear(slots.needsSlot);
  const visibleNeeds = filterId ? allNeeds.filter((item) => item.project_id === filterId) : allNeeds;
  if (visibleNeeds.length > 0) {
    const list = el("div", { class: "work-needs-list" });
    for (const item of visibleNeeds) {
      const kindText = item.kind === "approval" ? "Approval" : "Question";
      const eyebrow = [kindText, item.project_name].filter(Boolean).join(" · ");
      list.append(
        el(
          "a",
          {
            class: "work-needs-item",
            href: "#/work/s/" + encodeURIComponent(item.session_id),
            attrs: {
              "data-needs-you-session": item.session_id,
              "data-needs-you-kind": item.kind || "",
              "data-irreversible": item.irreversible ? "true" : "false",
            },
          },
          icon(item.kind === "approval" ? "notice-approval" : "chat", { large: true }),
          el(
            "span",
            { class: "work-needs-item-main" },
            el("span", {
              class: "work-needs-item-kind",
              text: item.irreversible ? eyebrow + " · Cannot be undone" : eyebrow,
            }),
            el("span", { class: "work-needs-item-label", text: item.title || "Waiting for you" }),
          ),
          el("span", { class: "work-needs-item-cta", text: item.kind === "approval" ? "Review ›" : "Answer ›" }),
        ),
      );
    }
    slots.needsSlot.append(
      el(
        "section",
        { class: "work-needs-strip", attrs: { "aria-label": "Needs you", "data-work-needs-strip": "true" } },
        el(
          "h2",
          { class: "work-needs-title" },
          "Requests",
          el("span", { class: "work-needs-count", text: String(visibleNeeds.length) }),
        ),
        list,
      ),
    );
  }

  renderHubProjects();
  if (activeRequest) {
    const match = [...slots.needsSlot.querySelectorAll(".work-needs-item")].find((item) =>
      item.href === activeRequest.href && item.dataset.needsYouKind === activeRequest.dataset.needsYouKind);
    (match || slots.search).focus({ preventScroll: true });
  }
}

// Keep the search field and filter buttons mounted while polling. A search
// never hides a pending approval or question above the project list.
function renderHubProjects() {
  const slots = state.hubSlots;
  if (!slots) return;
  const filterId = state.projectFilter;
  const projects = orderedProjects();
  const filteredProject = filterId ? projects.find((p) => p.id === filterId) : null;
  const sessions = getHubSessions().filter((s) => !filterId || filterId === s.project_id);
  const known = new Set(projects.map((p) => p.id));
  const live = new Set(sessions.filter((s) => s.live).map((s) => s.project_id));
  // Stable order within each group. A recently closed project can't displace a live one.
  const visibleProjects = filterId ? (filteredProject ? [filteredProject] : []) :
    projects.sort((a, b) => Number(live.has(b.id)) - Number(live.has(a.id)));
  const liveCount = sessions.filter((s) => s.live).length;
  const folders = plural(visibleProjects.length, "project", "projects");
  const subset = state.hub?.has_more ? " in recent sessions" : "";
  slots.overview.textContent = state.hub && (!filterId || filteredProject)
    ? [filterId ? "" : folders, liveCount + " live" + subset].filter(Boolean).join(" · ") : "";
  slots.toolbar.hidden = !visibleProjects.length && (!sessions.length || Boolean(filterId));
  const previewFocus = slots.inspection.contains(document.activeElement) && document.activeElement.getAttribute("href");
  const focused = slots.groupsSlot.contains(document.activeElement) && !previewFocus ? document.activeElement : null;
  const keep = focused && ["data-preview-session", "data-session-id", "data-work-start", "data-work-launcher",
    "data-project-options", "data-history-for", "href"].find((k) => focused.hasAttribute(k));
  slots.visible = [];
  slots.updateHeaders = [];
  slots.history = [];
  slots.available = [];
  slots.board.append(slots.inspection);
  slots.inspection.hidden = true;
  slots.inspection.replaceChildren();
  clear(slots.groupsSlot);
  if (!state.hub && state.hubError) {
    slots.summary.textContent = "";
    return;
  }
  if (!state.hub) {
    slots.groupsSlot.append(skeleton(4, "projects and sessions"));
    return;
  }
  if (filterId && !filteredProject) {
    slots.groupsSlot.append(
      empty("That project was not found.", {
        actions: [el("a", { class: "btn sm", href: "#/work", text: "Show all projects" })],
      }),
    );
    return;
  }
  if (!visibleProjects.length && !sessions.length) {
    slots.groupsSlot.append(
      empty("Start with a folder", {
        detail: "Open an existing project or create a new folder. Choose your agent and permissions before work starts.",
        actions: [el("button", { class: "btn sm", type: "button", text: "Choose folder",
          on: { click: () => slots.addFolder.click() } })],
      }),
    );
    return;
  }
  const query = slots.search.value.trim().toLowerCase();
  const matches = (value) => String(value || "").toLowerCase().includes(query);
  const selected = new Set(visibleProjects.filter((p) => matches(p.name) || matches(p.git_branch)).map((p) => p.id));
  const results = sessions.filter((s) =>
    selected.has(s.project_id) || matches(s.project_name) || matches(s.title || sessionTitle(s))
      || matches(sessionAgentLabel(s)) || matches(activityFor(s)?.current),
  );
  updateSessionFilters(slots, results);
  const byProject = new Map();
  for (const s of results) {
    if (slots.status !== "all" && sessionGroup(s) !== slots.status) continue;
    const key = known.has(s.project_id) ? s.project_id : null;
    if (!byProject.has(key)) byProject.set(key, []);
    byProject.get(key).push(s);
  }
  for (const list of byProject.values()) list.sort((a, b) =>
    Number(b.live) - Number(a.live) || sessionTime(b) - sessionTime(a));
  const groups = el("div", { class: "work-project-groups", attrs: { "aria-label": "Projects", role: "group" } });
  // Sessions outlive a folder being removed from the sidebar. Preserve their
  // links without implying that a new session can be launched there.
  const unlisted = byProject.get(null) || [];
  if (unlisted.length) {
    slots.visible.push(...unlisted);
    groups.append(el("section", { class: "work-project-card" },
      el("h2", { class: "work-unlisted", text: "Other sessions" }),
      ...unlisted.map(buildSessionRow)));
  }
  const quiet = [];
  const showRecent = results.length > 0 && results.every(s => sessionGroup(s) === "ended");
  for (const project of visibleProjects) {
    const rows = byProject.get(project.id) || [];
    if (!rows.length && (slots.status !== "all" || !selected.has(project.id))) continue;
    const card = buildProjectCard(project, rows, filterId, showRecent);
    if (!query && !filterId && slots.status === "all" && rows.every((s) => sessionGroup(s) === "ended")) quiet.push(card);
    else groups.append(card);
  }
  if (quiet.length) {
    if (groups.childElementCount) groups.append(el("h2", { class: "work-quiet-label", text: "Other projects" }));
    groups.append(el("div", { class: "work-quiet-list" }, ...quiet));
  }
  if (!groups.childElementCount) {
    slots.groupsSlot.append(empty("No matching sessions.", {
      actions: [el("button", {
        class: "btn sm",
        type: "button",
        text: "Clear filters",
        on: {
          click: () => {
            slots.status = "all";
            slots.search.value = "";
            renderHubProjects();
            slots.search.focus();
          },
        },
      })],
    }));
    return;
  }
  slots.groupsSlot.append(groups);
  syncPreview(slots);
  if (previewFocus) {
    const same = Array.from(slots.inspection.querySelectorAll("a")).find(n => n.getAttribute("href") === previewFocus);
    (same || slots.search).focus({ preventScroll: true });
  }
  if (keep) {
    const target = Array.from(slots.groupsSlot.querySelectorAll("[" + keep + "]"))
      .find((node) => node.getAttribute(keep) === focused.getAttribute(keep));
    (target || slots.search).focus({ preventScroll: true });
  }
}

function handleWorkVisibility() {
  if (document.hidden) state.hubSlots?.request?.abort();
  else refreshWorkActivity();
}

// Use the shell's visible-only timer. A session has its own event stream.
export function refreshWorkActivity() {
  if (document.hidden || state.mode !== "hub" || state.openDialog || state.startingProjectId) return;
  loadHubData({ silent: true, activity: true });
}

// A visit owns its inventory. Share in-flight requests and a short display
// cache, never credentials or approvals. The server verifies again on start.
function workInventory(slots, { signal, fresh = false, launching = false } = {}) {
  if (!slots) return fetchLocalPresets({ signal });
  if (slots.inventory) return slots.inventory;
  if (!fresh && state.presets && Date.now() - slots.inventoryAt < 10000) {
    const cached = state.presets;
    if (!launching) return Promise.resolve(cached);
    return fetchLocalPresets({ signal, accessOnly: true }).then(report => {
      // Older versions return a complete report. Never inherit a capability
      // missing from the new response, even within the same visit.
      if (!report?.launch_access) return report;
      const { trust_modes, omp_session_trust, omp_primary, session_only_launch, omp_preset_tools, native_work_tools, device_readiness } = report.launch_access;
      return { ...cached, trust_modes, omp_session_trust, omp_primary, session_only_launch, omp_preset_tools, native_work_tools, device_readiness };
    });
  }
  const request = fetchLocalPresets({ signal }).then(report => {
    if (state.hubSlots === slots && !signal?.aborted) {
      state.presets = report;
      slots.inventoryAt = Date.now();
    }
    return report;
  }).finally(() => { if (slots.inventory === request) slots.inventory = null; });
  slots.inventory = request;
  return request;
}

async function loadHubData({ silent = false, activity = false } = {}) {
  const slots = state.hubSlots;
  if (!slots) return;
  if (slots.request) {
    if (!activity || slots.request.signal.aborted) slots.refreshPending = true;
    return;
  }
  const compact = activity && Boolean(state.hub) && !slots.launch;
  const controller = new AbortController();
  slots.request = controller;
  const signal = controller.signal;
  if (!silent && !state.hub) {
    state.hubLoading = true;
    renderHubIntoSlots();
  }
  try {
    const inventory = compact ? null : workInventory(slots, { signal }).catch(() => null);
    const memory = compact ? null : fetchMemoryScopes().catch(() => null);
    const data = await fetchWorkSessions({ signal, activity: compact });
    if (state.hubSlots !== slots || signal.aborted) return;
    if (!Array.isArray(data?.sessions) || !Array.isArray(data?.needs_you) ||
        (!compact && !Array.isArray(data?.projects))) throw new Error("Work is unavailable. Try again.");
    const hubRes = compact ? { ...state.hub, ...data, progress: data.progress || {} } : data;
    // checked_at advances even when nothing else changed. Keep focus and open
    // disclosures intact instead of replacing all session links on every tick.
    const nextHubJson = JSON.stringify({ ...hubRes, checked_at: undefined });
    const changed =
      nextHubJson !== slots.snapshot ||
      Boolean(state.hubError);
    state.hub = hubRes;
    if (data.work_level && currentWorkLevel(data.work_level)) state.ctx.onWorkLevel?.(data.work_level);
    slots.snapshot = nextHubJson;
    state.hubError = "";
    state.hubLoading = false;
    reportNeedsYou(Array.isArray(hubRes && hubRes.needs_you) ? hubRes.needs_you.length : 0);
    if (!silent || changed) renderHubIntoSlots();
    if (!compact) {
      const displayed = state.presets;
      // Memory and models can arrive in either order. A background session
      // tick shouldn't discard a catalog that belongs to this visit.
      inventory.then(report => {
        if (state.hubSlots === slots && !signal.aborted && report && displayed !== state.presets) {
          slots.updateHeaders.forEach(update => update());
        }
      });
      memory.then(response => {
        if (state.hubSlots !== slots || signal.aborted) return;
        const scopes = response?.scopes;
        const memoryChanged = Array.isArray(scopes) && JSON.stringify(scopes) !== JSON.stringify(state.memoryScopes || []);
        if (Array.isArray(scopes)) state.memoryScopes = scopes;
        if (memoryChanged) slots.updateHeaders.forEach(update => update());
      });
    }
    const launch = state.hubSlots.launch;
    if (launch && !state.openDialog) {
      state.hubSlots.launch = null;
      const needsProject = launch.choice?.fromChat || launch.choice?.fromSession;
      if ((!needsProject || launch.projectId) && orderedProjects().some((p) => !launch.projectId || p.id === launch.projectId)) {
        openLauncherDialog(launch.projectId, launch.prompt, launch.choice, launch.options);
      } else if (launch.choice?.fromSession || launch.choice?.setup || launch.options) {
        state.hubBanner = {
          kind: "warn", title: "Project unavailable",
          text: "The original project is unavailable. No new session was started.",
        };
        renderHubIntoSlots();
      } else if (launch.choice) {
        state.hubBanner = {
          kind: "warn", title: "Choose a project in Chat",
          text: "The selected project is unavailable for Work. Your draft is still in Chat.",
        };
        renderHubIntoSlots();
      }
    }
  } catch (err) {
    if (state.hubSlots !== slots || signal.aborted) return;
    state.hubLoading = false;
    slots.snapshot = "";
    state.hub = null;
    state.hubError = (err && err.message) || "Could not load Work sessions.";
    renderHubIntoSlots();
  } finally {
    slots.request = null;
    if (slots.refreshPending && state.hubSlots === slots && !document.hidden) {
      slots.refreshPending = false;
      loadHubData({ silent: true });
    }
  }
}

// Check vendor sign-ins separately from API accounts. Keep explicit choices
// visible even if the agent changes or the report is stale.
const isSignIn = (id) => typeof id === "string" && id.startsWith("vp_");
const supportsAccounts = (report) => hasSignIns(report) || hasModelConnections(report);

function signInIssue(row) {
  if (row.state === "busy") return "This account is being updated. Refresh when it finishes.";
  if (row.state === "claude_update") return "Use Claude Code 2.1.268 or newer, then check the account in Models.";
  if (row.installed !== true) return "Install " + harnessLabel(row.agent) + " on the computer running Eva.";
  if (row.state === "changed") return "The sign-in changed. Restore the original account in Models.";
  if (row.state === "multiple") return "Choose an OMP profile with one signed-in provider.";
  if (row.ready !== true || (row.state && row.state !== "ready")) return "Check this sign-in in Models before continuing.";
  return "";
}

function signInTools(agent, trust) {
  let tools;
  if (agent === "omp") tools = "OMP uses Eva’s approval rules. Extensions are off.";
  else if (agent === "freehand") tools = "FreeHand runs commands without asking.";
  else if (agent === "claude" && trust === "strict") tools = "Claude Code runs in plan mode.";
  else if (agent === "codex" && trust === "strict") tools = "Codex runs in a read-only sandbox.";
  else tools = harnessLabel(agent) + " manages tools and permissions.";
  return tools;
}

function workConnectionInfo(report, harness, id, trust) {
  if (!isSignIn(id)) return modelConnectionInfo(report, harness, id);
  const row = signIns(report).find((p) => p.id === id);
  const billing = row?.agent === "omp" ? "OMP profile" : row?.agent === "claude" ? "Claude account" : "ChatGPT account";
  let reason = "";
  if (!hasSignIns(report)) reason = "Could not verify the saved sign-in. Refresh to try again.";
  else if (!row) reason = "The saved sign-in is missing. Choose another account or Agent default.";
  else if (row.agent !== harness) reason = "This sign-in needs " + harnessLabel(row.agent) + ". Choose that agent or another account.";
  else reason = signInIssue(row);
  return {
    row, reason, blocked: Boolean(reason),
    label: row ? [row.label, row.model, billing].filter(Boolean).join(" · ") : hasSignIns(report) ? "Missing sign-in" : "Unverified sign-in",
    tools: row && row.agent === harness ? signInTools(harness, trust) + " Eva plugins are unavailable here." : "",
  };
}

function workConnectionPicker({ report, harness, value, trust, conflict, onChange }) {
  const named = isSignIn(value);
  const api = modelConnectionPicker({ report, harness, value: named ? "" : value, conflict, onChange });
  const free = (row) => row.provider === "OpenRouter" && row.model === "openrouter/free" && !row.keyless;
  if (!named && api.row && hasSignIns(report) && !["omp", "freehand"].includes(harness)) {
    api.reason = harness === "eva" && api.row.shared
      ? "Choose Agent default here to use the Eva Native model preset."
      : (free(api.row) ? "OpenRouter Free" : "This connection") + " needs OMP or FreeHand. Choose another account or Agent default.";
    api.hint.replaceChildren(api.reason + " ", manageAccountsLink("Manage in Models"));
  }
  if (!named && (!hasSignIns(report) || !usesSignIns(harness))) return api;
  const info = named ? workConnectionInfo(report, harness, value, trust) : api;
  const rows = signIns(report).filter((row) => row.agent === harness);
  const id = "work-launch-connection";
  const select = el("select", {
    id,
    attrs: { "aria-describedby": id + "-hint", "aria-invalid": info.blocked || conflict ? "true" : null },
    on: { change: (event) => onChange(event.target.value) },
  }, el("option", { value: "", text: "Agent default" }));
  if (rows.length) {
    select.append(el("optgroup", { label: harnessLabel(harness) + " sign-ins" }, rows.map((row) => {
      const issue = signInIssue(row);
      const source = row.existing ? "linked" : "separate";
      return el("option", {
        value: row.id, disabled: Boolean(issue),
        text: row.label + (row.model ? " · " + row.model : "") + " · " + source + (row.state === "busy" ? " (busy)" :
          row.state === "claude_update" ? " (check version)" : issue ? " (needs attention)" : ""),
      });
    })));
  }
  const options = Array.from(api.select?.options || []).filter((o) =>
    o.value && !isSignIn(o.value) && (api.row || o.value !== value));
  if (options.length && ["omp", "freehand"].includes(harness)) {
    const label = api.choices.length && api.choices.every(free) ? "OpenRouter Free" : "API accounts";
    select.append(el("optgroup", { label, disabled: !api.supported }, options));
  }
  if (value && !Array.from(select.options).some((o) => o.value === value)) {
    select.append(el("option", { value, text: info.label, disabled: true }));
  }
  select.value = value;
  select.disabled = !value && !rows.length && !(api.supported && options.length);
  if (value && !named) return { ...api, select };
  const hint = el("span", {
    class: "hint model-connection-hint" + (info.blocked || conflict ? " is-blocked" : ""),
    id: id + "-hint", attrs: { "aria-live": "polite" },
  });
  if (named && info.row) {
    hint.append(el("strong", { text: info.label }), info.row.existing ? " on the Eva host. " : " with a separate sign-in. ");
  }
  const note = named ? [info.reason || conflict, info.tools].filter(Boolean).join(" ")
    : "Uses " + harnessLabel(harness) + "’s default sign-in and billing.";
  hint.append(note + " ", manageAccountsLink(rows.length || value || options.length ? "Manage in Models" : "Add in Models"));
  return { ...info, visible: true, select, hint };
}

// A named connection isolates model selection. Never make a project's existing
// preset, sandbox, Advisor or trust settings disappear to make a pin fit.
function connectionConflict(project, { harness, preset, advisor, trust_mode }) {
  if (project?.sandbox_enabled) return "This project requires a sandbox. Choose Agent default to keep using it.";
  if (harness === "freehand" && currentWorkLevel() !== "turbo") {
    return "A FreeHand connection requires Turbo on this computer. Choose Agent default instead.";
  }
  const changes = [];
  if (preset && preset !== "default") changes.push("select the Default preset");
  if (advisor) changes.push("turn off Advisor");
  if (harness === "freehand" && !["experienced_engineer", "turbo"].includes(trust_mode)) changes.push("select Smart");
  return changes.length ? "Please " + changes.join(" and ") + " or use Agent default." : "";
}

function workDefault(report, selected = "") {
  const profile = signIns(report).find((row) => row.preferred && usesSignIns(row.agent));
  const harness = selected || profile?.agent ||
    (report?.preferred_harness === "eva" || report?.omp?.installed === false ? "eva" : "omp");
  if (harness === "omp" && report?.omp_work_preset) {
    return { harness, model_connection: "", preset: report.omp_work_preset };
  }
  const shared = report?.default_harnesses?.[harness];
  if (harness === "freehand" && shared?.preset && shared.preset !== "default" && !shared.model_connection) {
    return { harness, model_connection: "", preset: shared.preset };
  }
  if (profile?.agent === harness && !(harness === "freehand" && shared?.model_connection)) {
    return { harness, model_connection: profile.id, preset: "default" };
  }
  if (harness === "eva" && !shared?.model_connection) {
    const active = report?.presets?.find(p => p.harness === "eva" && p.active && p.ready);
    const preset = shared?.preset === "default" ? "local" : shared?.preset || active?.name || "local";
    return { harness, model_connection: "", preset };
  }
  return { harness, model_connection: shared?.model_connection || "", preset: shared?.preset || "" };
}

async function handleQuickStart(project) {
  if (!project || state.startingProjectId) return;
  const slots = state.hubSlots;
  state.startingProjectId = project.id;
  state.hubBanner = null;
  renderHubIntoSlots();
  try {
    const payload = { project_id: project.id };
    const profile = project.last_profile || workDefault(state.presets);
    if ((profile.native_tools && (!state.presets?.native_work_tools || project.sandbox_enabled ||
        (profile.preset === NATIVE_CHAT_DEFAULT && !state.presets.native_default_tools))) ||
        needsNativeModel(profile.harness, profile.preset) || missingAgent(profile.harness, profile.model_connection) ||
        missingWorkPreset(profile.harness, profile.preset, profile.model_connection)) {
      state.startingProjectId = "";
      renderHubIntoSlots();
      openLauncherDialog(project.id);
      return;
    }
    if (profile.native_tools) {
      payload.native_tools = true;
      payload.trust_mode = profile.trust_mode;
      payload.harness = "eva";
      payload.preset = profile.preset;
    }
    if (!project.last_profile) {
      payload.harness = profile.harness;
      if (profile.preset) payload.preset = profile.preset;
    }
    if (supportsAccounts(state.presets)) payload.model_connection = "";
    if (profile?.model_connection) {
      const report = await fetchModelConnections().catch(() => null);
      if (state.hubSlots !== slots || state.mode !== "hub") return;
      if (state.openDialog) {
        state.startingProjectId = "";
        renderHubIntoSlots();
        return;
      }
      if (workConnectionInfo(report, profile.harness, profile.model_connection).blocked ||
          connectionConflict(project, profile)) {
        state.startingProjectId = "";
        renderHubIntoSlots();
        openLauncherDialog(project.id);
        return;
      }
      payload.harness = profile.harness;
      payload.model_connection = profile.model_connection;
    }
    const res = await createWorkSession(payload);
    if (state.hubSlots !== slots || state.mode !== "hub") return;
    state.startingProjectId = "";
    if (res && res.session && res.session.id) {
      announce("Started a session in " + project.name);
      navigateTo("#/work/s/" + encodeURIComponent(res.session.id));
    } else {
      await loadHubData({ silent: true });
    }
  } catch (err) {
    if (state.hubSlots !== slots || state.mode !== "hub") return;
    state.startingProjectId = "";
    const code = err && err.code ? err.code : "";
    state.hubBanner = {
      kind: "danger",
      title:
        code === "sandbox_unavailable"
          ? "Sandbox is not available"
          : code === "above_work_level"
            ? "Safety level too low"
            : "Could not start the session",
      text: trialPage && code === "above_work_level" ? "Choose a trust mode available at this trial’s safety level."
        : (err && err.message) || "Could not start the session.",
      command: err && err.command && !(trialPage && code === "above_work_level") ? err.command : "",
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

function openLauncherDialog(initialProjectId = "", initialPrompt = "", choice = null, options = null) {
  const projects = orderedProjects();
  let selectedProjectId =
    initialProjectId && projects.some((p) => p.id === initialProjectId)
      ? initialProjectId
      : projects[0]
        ? projects[0].id
        : "";
  const findProject = () => projects.find((p) => p.id === selectedProjectId) || null;
  const initProj = findProject();
  const setupAgent = choice?.setup ? choice.harness : "";
  if (choice?.setup) choice = null;
  const initProf = options || choice?.sourceProfile || initProj?.last_profile;
  const reviewedProfile = choice?.fromChat ? choice.sourceProfile : null;
  let reviewedNative = options?.reviewedNative || (reviewedProfile?.harness === "eva" ? reviewedProfile.preset : "");

  const defaults = (agent) => workDefault(state.presets, agent);
  const defaultHarness = () => defaults().harness;
  let selectedHarness = String(options?.harness || choice?.harness || initProf?.harness || setupAgent || defaultHarness()).toLowerCase();
  // Setup pins an agent, but its default account may still be loading.
  // An explicit choice in this dialog always wins over a late response.
  let modelTouched = Boolean(options || choice);
  let selectedPreset = "";
  let selectedThinking = "";
  let selectedPrimary = "";
  function loadPresetValue(raw) {
    selectedPrimary = "";
    if (selectedHarness === "omp") {
      const parsed = splitOmpModelSelector(raw, ompAvailableModels());
      selectedPreset = parsed.base;
      selectedThinking = parsed.thinking;
    } else {
      selectedPreset = String(raw || "");
      selectedThinking = "";
    }
  }
  loadPresetValue(initProf?.harness === selectedHarness ? String(initProf.preset || "")
    : choice ? "" : defaults(selectedHarness).preset);
  if (initProf?.omp_primary && selectedHarness === "omp") {
    selectedPrimary = initProf.omp_primary.selector;
    selectedThinking = initProf.omp_primary.effort || "";
  }
  let connection = options?.model_connection ?? choice?.model_connection ?? initProf?.model_connection ??
    (!initProf?.harness && !choice ? defaults(selectedHarness).model_connection : "");
  function ompDefaultPresetMeta() {
    const def = presetsForHarness("omp").find((p) => p && String(p.name || "").toLowerCase() === "default");
    const sum = state.presets?.active_summary?.work;
    const rawModel = String(
      def?.model ||
      state.presets?.omp_default_model ||
      state.presets?.omp?.default_model ||
      (sum?.harness === "omp" && !sum?.account_id ? sum.model : "") ||
      "",
    ).trim();
    const parsed = splitOmpModelSelector(rawModel, ompAvailableModels());
    const model = parsed.base || rawModel;
    const thinking = String(
      def?.thinking_level ||
      state.presets?.omp_default_thinking ||
      state.presets?.omp?.default_thinking ||
      (sum?.harness === "omp" && !sum?.account_id ? sum.thinking_level : "") ||
      parsed.thinking ||
      "",
    )
      .trim()
      .toLowerCase();
    return { preset: def || null, model, thinking };
  }
  function effectiveWorkPreset() {
    if (selectedHarness === "omp" && !connection && selectedThinking) {
      if (selectedPreset.includes("/")) {
        return selectedPreset + ":" + selectedThinking;
      }
      if (selectedPreset === "default" && !supportsPrimary()) {
        const def = ompDefaultPresetMeta();
        if (def.model && def.model.includes("/")) {
          return def.model + ":" + selectedThinking;
        }
      }
    }
    return selectedPreset;
  }
  let connectionReport = state.presets;
  let inheritedConnection = options || choice ? null : connection;
  let explicitDefault = false;
  let refreshing = true;
  let launchCheckFailed = false;
  let savedTrust = initProf && initProf.trust_mode ? String(initProf.trust_mode).toLowerCase() : "";
  function initialTrust() {
    if (!choice?.fromChat) return defaultTrust(savedTrust);
    // Chat grants never carry over. Only restore an explicit Work draft choice.
    const modes = trustModes();
    const allowed = id => modes.some(m => m.id === id && m.allowed);
    if (options?.trust_mode && allowed(options.trust_mode)) return options.trust_mode;
    return allowed("strict") ? "strict" : "";
  }
  let selectedTrust = initialTrust();
  let trustTouched = false;
  let canUseOnce = false;
  // Keeping a project profile is independent of permission levels. A handoff
  // from Chat starts as a one-off unless the user chooses to keep it.
  let canKeepProfile = false;
  let nativeTools = initProf?.harness === "eva" ? initProf.native_tools !== false : true;
  let rememberLaunch = options?.rememberLaunch ?? !choice?.fromChat;
  const rememberInput = el("input", {
    type: "checkbox", id: "work-launch-remember",
    on: { change: event => { rememberLaunch = event.target.checked; } },
  });
  const rememberRow = el("label", {
    class: "work-check-row work-launch-remember", htmlFor: rememberInput.id, hidden: true,
    attrs: { title: "Keep the agent, account, preset and access for this project. Main model overrides and tool selections stay in this session." },
  }, rememberInput, el("span", { text: "Remember settings for Quick start" }));
  let once = null;
  let advisor = Boolean(initProf && initProf.advisor);
  const savedTree = initProf?.worktree ?? (reviewedProfile ? initProj?.last_profile?.worktree : undefined);
  let worktree = typeof savedTree === "boolean" ? savedTree : Boolean(initProj?.active_sessions > 0);
  let submitting = false;

  const dialog = el("dialog", {
    class: "dialog work-dialog",
    attrs: { "aria-labelledby": "work-launcher-title", "data-work-dialog": "launcher" },
  });

  const pinnedProject = Boolean(choice?.fromSession || choice?.fromChat);
  const source = choice?.fromChat && typeof choice.chatSource === "string" ? choice.chatSource.trim() : "";
  const chatChange = el("span", { attrs: { "aria-live": "polite" } });
  const chatReview = choice?.fromChat ? el("div", { class: "work-chat-review", id: "work-chat-review" },
    el("strong", { text: source ? "From " + source + " Chat" : "From Chat" }),
    " · Only this draft comes along. ", chatChange,
  ) : null;
  const projectBadgeSlot = el("span", { class: "work-launcher-sandbox-slot" });
  const projectPath = el("span", { class: "work-launch-path hint", hidden: true });
  const projectSelectControl = customSelect({
    id: "work-launch-project",
    ariaLabel: pinnedProject && initProj ? "Project · " + initProj.name : "Project",
    disabled: pinnedProject,
    value: selectedProjectId,
    options: projects.map((p) => ({ value: p.id, label: p.name, subtitle: p.folder || "" })),
    onChange: (nextVal) => {
      if (pinnedProject) return;
      once = null;
      selectedProjectId = nextVal;
      const p = findProject();
      const profile = p?.last_profile || {};
      modelTouched = Boolean(choice);
      selectedHarness = String(choice?.harness || profile.harness || setupAgent || defaultHarness()).toLowerCase();
      loadPresetValue(profile.harness === selectedHarness ? String(profile.preset || "")
        : choice ? "" : defaults(selectedHarness).preset);
      connection = choice?.model_connection ?? profile.model_connection ??
        (!profile.harness && !choice ? defaults(selectedHarness).model_connection : "");
      inheritedConnection = choice ? null : connection;
      explicitDefault = false;
      nativeTools = profile.harness !== "eva" || profile.native_tools !== false;
      savedTrust = String(profile.trust_mode || "").toLowerCase();
      advisorCheck.checked = advisor = Boolean(profile.advisor);
      worktreeCheck.checked = worktree = profile.worktree ?? Boolean(p?.active_sessions);
      trustTouched = false;
      selectedTrust = defaultTrust(savedTrust);
      syncHarnessButtons();
      syncPresets();
      syncTrust();
      syncProjectWarnings();
    },
  });
  const projectSelect = projectSelectControl;

  const harnessGroup = el("div", {
    class: "segmented",
    attrs: { role: "group", "aria-label": "Agent", "data-work-harness-group": "true" },
  });
  const harnessHint = el("span", { class: "hint", id: "work-harness-hint" });
  const agentGuide = el("div", { class: "work-agent-guide" });
  const accessGuide = el("div", { class: "work-agent-guide" });
  const nativeInput = el("input", {
    id: "work-native-tools", type: "checkbox",
    on: { change: event => {
      nativeTools = event.target.checked;
      syncTrust();
      syncPresetDetail();
    } },
  });
  const nativeHint = el("span", { class: "work-check-desc", id: "work-native-hint" });
  nativeInput.setAttribute("aria-describedby", "work-native-hint");
  const nativeRow = el("label", { class: "work-check-row work-native-choice", hidden: true },
    nativeInput,
    el("span", { class: "work-check-copy" }, el("strong", { text: "Project tools" }), nativeHint),
  );
  function canUseNativeTools() {
    return selectedHarness === "eva" && state.presets?.native_work_tools === true && !connection &&
      Boolean(findProject()) && !findProject().sandbox_enabled &&
      (selectedPreset.startsWith("lane:") ||
       (selectedPreset === NATIVE_CHAT_DEFAULT && state.presets.native_default_tools === true)) &&
      !presetUnavailable();
  }
  function usingNativeTools() {
    return nativeTools && canUseNativeTools();
  }
  function nativeMessagesOnly() {
    return selectedHarness === "eva" && !usingNativeTools() && (selectedPreset.startsWith("lane:") ||
      (state.presets?.native_default_tools === true && selectedPreset === NATIVE_CHAT_DEFAULT));
  }
  function syncNativeTools() {
    nativeRow.hidden = selectedHarness !== "eva" || state.presets?.native_work_tools !== true || Boolean(connection);
    nativeInput.disabled = !canUseNativeTools();
    nativeInput.checked = usingNativeTools();
    if (!nativeRow.hidden) {
      nativeHint.textContent = findProject()?.sandbox_enabled
        ? "Native project tools are unavailable in an OS sandbox."
        : nativeInput.disabled
          ? "Choose a ready, direct model to use files and commands."
          : nativeInput.checked
            ? "Keep conversation history, edit files and run commands. The model may receive project contents."
            : "Messages only. Each question goes to the model on its own.";
    }
    accessDetails.hidden = nativeMessagesOnly() && state.presets?.native_work_tools === true;
    if (usingNativeTools() && selectedTrust === "turbo" && !trustTouched &&
        !(initProf?.native_tools && initProf.harness === "eva" && findProject()?.id === initProj?.id)) {
      selectedTrust = defaultTrust("");
      paintTrust();
    }
  }
  // A Chat account is a provider preset in Native and an account ID in OMP.
  // Carry the ID through unsupported agents too, so the picker blocks launch
  // until the user picks a compatible agent or explicitly changes accounts.
  function carryChatAccount(next) {
    if (!reviewedProfile) return;
    if (selectedHarness === "eva" && !connection && selectedPreset.startsWith("lane:") &&
        (reviewingNativePreset() || nativeChatPresetAvailable(state.presets, selectedPreset))) {
      reviewedNative = selectedPreset;
      connection = nativeChatAccount(selectedPreset.slice("lane:".length));
    } else if (next === "eva" && connection && !isSignIn(connection)) {
      const native = routeFromChat("harness", connection, connectionReport);
      if (native) {
        reviewedNative = native.sourceProfile.preset;
        connection = "";
      }
    }
  }
  harnessGroup.setAttribute("aria-describedby", harnessHint.id);
  const harnessBtns = HARNESS_CHOICES.map((h) => {
    const short = h.id === "eva" ? "Eva" : h.id === "claude" ? "Claude" : h.label;
    const btn = el("button", {
      class: "seg-btn",
      type: "button",
      attrs: { "data-harness": h.id, "aria-label": h.label, "aria-pressed": selectedHarness === h.id ? "true" : "false" },
      on: {
        click: () => {
          if (selectedHarness === h.id) return;
          modelTouched = true;
          const profile = findProject()?.last_profile;
          // A project's shared default belongs to its agent. Keep explicit
          // choices, account handoffs and unavailable pins visible for review.
          const current = connection && workConnectionInfo(connectionReport, selectedHarness, connection);
          const savedPin = profile?.harness === selectedHarness && profile.model_connection === connection;
          const inherited = connection === inheritedConnection && !current?.blocked && (!savedPin || current?.row?.shared === true);
          carryChatAccount(h.id);
          selectedHarness = h.id;
          const preferred = defaults(selectedHarness);
          const saved = profile?.harness === selectedHarness;
          if (!choice && !explicitDefault && (!connection || inherited)) {
            connection = saved ? profile.model_connection || "" : preferred.model_connection;
            inheritedConnection = connection;
          }
          loadPresetValue(reviewedProfile && connection ? "default"
            : selectedHarness === "eva" && reviewedNative ? reviewedNative
            : reviewedProfile?.harness === selectedHarness ? reviewedProfile.preset
            : saved ? String(profile.preset || "") : connection ? "default" : preferred.preset);
          syncHarnessButtons();
          syncPresets();
        },
      },
    }, short === h.label ? h.label : [
      el("span", { class: "work-agent-full", text: h.label }),
      el("span", { class: "work-agent-short", text: short }),
    ]);
    harnessGroup.append(btn);
    return btn;
  });

  function syncHarnessButtons() {
    advisorCheck.disabled = selectedHarness === "eva";
    advisorCheck.checked = !advisorCheck.disabled && advisor;
    if (chatReview) {
      const agent = harnessLabel(selectedHarness);
      const changed = source ? source.toLowerCase() !== agent.toLowerCase() : choice.harness !== selectedHarness;
      chatChange.textContent = [
        changed && "Work will use " + agent + ".",
        choice.chatPlugins && "Chat tools stay in Chat.",
        choice.chatPlugins && selectedHarness === "omp" && "Choose Work tools separately.",
      ].filter(Boolean).join(" ");
    }
    harnessHint.textContent = selectedHarness === "omp"
      ? "Session approvals cover one file tool in one folder. Approving reads doesn’t grant write access."
      : selectedHarness === "freehand"
        ? "Queue a follow-up or interrupt the current turn to change direction."
        : "";
    if (!state.presets?.native_work_tools && selectedHarness === "eva" && !needsNativeModel(selectedHarness, selectedPreset)) {
      if (chatReview) harnessHint.textContent = selectedPreset.startsWith("lane:") ? NATIVE_DIRECT_ACCESS : NATIVE_AUTO_ACCESS;
      else harnessHint.append(
        NATIVE_DIRECT_ACCESS + " " + NATIVE_AUTO_ACCESS,
        el("br"),
        el("a", { class: "link", href: "#/", text: "Open Chat for Eva’s project tools →", on: { click: () => dialog.close() } }),
      );
    }
    harnessHint.hidden = !harnessHint.textContent || missingAgent(selectedHarness, connection);
    // Keep Native routing limits next to the model. File grants are explained
    // alongside the access choices they apply to.
    (selectedHarness === "eva" ? agentGuide : accessGuide).append(harnessHint);
    for (const btn of harnessBtns) {
      btn.setAttribute("aria-pressed", btn.dataset.harness === selectedHarness ? "true" : "false");
    }
  }

  const presetSelectControl = customSelect({
    id: "work-launch-preset",
    ariaLabel: "Model or preset",
    searchable: true,
    filterGroups: true,
    searchThreshold: 6,
    wideMenu: true,
    value: selectedPreset || "",
    options: [{ value: "default", label: "Default" }],
    onChange: (nextVal) => {
      modelTouched = true;
      selectedPreset = nextVal;
      selectedPrimary = "";
      selectedThinking = "";
      if (selectedHarness === "omp" && connection && nextVal.includes("/")) {
        connection = "";
        inheritedConnection = null;
        explicitDefault = true;
        syncPresets();
        announce("Using OMP’s own model and sign-in.");
        return;
      }
      if (selectedHarness === "eva") syncHarnessButtons();
      if (reviewedProfile) return syncPresets();
      syncThinkingField();
      syncPresetDetail();
      syncConnection();
    },
  });
  const presetSelect = presetSelectControl;
  const presetLabel = el("label", { class: "field-label", htmlFor: "work-launch-preset", text: "Model / preset" });
  // This overrides only OMP's primary. A preset can still route its planner,
  // reviewer and other roles independently.
  function supportsPrimary() {
    return selectedHarness === "omp" && !connection && state.presets?.omp_primary === true;
  }
  function basePrimary() {
    if (selectedPreset.includes("/")) return { model: selectedPreset, thinking: "" };
    if (selectedPreset === "default") return ompDefaultPresetMeta();
    const row = presetsForHarness("omp").find(p => p.name === selectedPreset);
    const parsed = splitOmpModelSelector(row?.model || "", ompAvailableModels());
    return { model: parsed.base, thinking: row?.thinking_level || parsed.thinking };
  }
  function sessionPrimary() {
    if (!supportsPrimary() || selectedPreset.includes("/") || (!selectedPrimary && !selectedThinking)) return null;
    return { selector: selectedPrimary || basePrimary().model, effort: selectedThinking };
  }
  function presetToolTarget() {
    if (!supportsPrimary() || !state.presets?.omp_preset_tools || presetUnavailable() || primaryUnavailable()) return "";
    const target = sessionPrimary()?.selector || basePrimary().model;
    return target && ompAvailableModels().some(row => row.selector === target) ? target : "";
  }
  function primaryUnavailable() {
    if (!supportsPrimary()) return Boolean(selectedPrimary);
    const selected = sessionPrimary();
    if (!selected && !selectedPreset.includes("/")) return false;
    const target = selected?.selector || selectedPreset;
    const model = ompAvailableModels().find(m => m.selector === target);
    return !model || Boolean(selectedThinking && !model.thinking?.includes(selectedThinking));
  }
  const mainSelect = customSelect({
    id: "work-launch-model", ariaLabel: "Main model", searchable: true, searchThreshold: 1,
    filterGroups: true, wideMenu: true,
    onChange: value => {
      modelTouched = true;
      if (selectedPreset.includes("/")) selectedPreset = value;
      else selectedPrimary = value;
      selectedThinking = "";
      syncPresets();
    },
  });
  const primaryReset = el("button", {
    class: "link", type: "button", text: "Reset", title: "Use the preset’s model and thinking level",
    on: { click: () => { selectedThinking = ""; selectedPrimary = ""; syncPresets(); } },
  });
  const mainModelField = el("div", { class: "field work-primary-field", hidden: true },
    el("div", { class: "work-field-head" },
      el("label", { class: "field-label", htmlFor: "work-launch-model", text: "Main model" }), primaryReset),
    mainSelect);
  let primaryReport;
  let primaryOptions;
  function syncPrimary() {
    const direct = selectedPreset.includes("/");
    const available = supportsPrimary() && !missingAgent("omp", "") && (selectedPrimary ||
      (state.presets.omp?.models?.length && (direct || !missingWorkPreset("omp", selectedPreset, ""))));
    mainModelField.hidden = !available;
    presetLabel.textContent = available ? "Preset" : "Model / preset";
    if (!available) return;
    if (primaryReport !== state.presets) {
      primaryReport = state.presets;
      primaryOptions = ompModelOptions(ompAvailableModels(), shortModelDisplay);
    }
    const base = basePrimary();
    const value = direct ? selectedPreset : selectedPrimary;
    const inherited = base.model && primaryOptions.find(row => row.value === base.model);
    const rows = direct ? [] : [{
      value: "", label: inherited?.label || shortModelDisplay(base.model) || "OMP default",
      subtitle: base.model || "Use OMP settings", group: selectedPreset === "default" ? "Default" : "From preset",
    }];
    if (value && !primaryOptions.some(row => row.value === value)) {
      rows.push({ value, label: value + " (unavailable)", disabled: true });
    }
    mainSelect.setOptions(rows.concat(primaryOptions), value);
    primaryReset.hidden = direct || !sessionPrimary();
  }

  const thinkingSelectControl = customSelect({
    id: "work-launch-thinking",
    ariaLabel: "Thinking effort",
    align: "right",
    value: selectedThinking || "",
    options: [{ value: "", label: "Model default" }],
    onChange: (nextVal) => {
      modelTouched = true;
      selectedThinking = nextVal;
      primaryReset.hidden = !sessionPrimary();
      syncPresetDetail();
      syncConnection();
    },
  });
  const thinkingField = el("div", { class: "field work-thinking-field", hidden: true },
    el("label", { class: "field-label", htmlFor: "work-launch-thinking", text: "Thinking effort" }),
    thinkingSelectControl);
  const presetHint = el("span", {
    class: "hint work-preset-uses", id: "work-launch-preset-uses", attrs: { "aria-live": "polite" },
  });
  const connectionField = el("div", { class: "field work-connection-field" });
  const connectionHint = el("div", { class: "work-connection-summary" });
  const quickSwitchBar = el("div", { class: "work-quick-switch", hidden: true });
  const accessValue = el("span", { class: "work-setting-value" });
  const fullAccess = el("span", {
    class: "work-setting-value", id: "work-turbo-status-pill", text: "Full access", hidden: true,
  });
  let previousNonTurboTrust = selectedTrust === "turbo" ? "experienced_engineer" : selectedTrust;
  const turboBypassTitle = el("strong", { class: "work-turbo-bypass-title" });
  const turboBypassHint = el("span", { id: "work-turbo-bypass-hint", class: "hint" });
  const turboBypassBtn = el("button", {
    class: "btn sm danger",
    type: "button",
    id: "work-turbo-bypass-btn",
    attrs: { "aria-describedby": "work-turbo-bypass-hint", "aria-pressed": "false" },
    on: {
      click: () => {
        if (submitting || turboBypassBtn.disabled || turboBypassBox.hidden) return;
        once = null;
        if (selectedTrust === "turbo") {
          const modes = trustModes();
          selectedTrust = previousNonTurboTrust && previousNonTurboTrust !== "turbo" &&
            modes.some((m) => m.id === previousNonTurboTrust && m.allowed)
            ? previousNonTurboTrust
            : "experienced_engineer";
        } else {
          previousNonTurboTrust = selectedTrust || "experienced_engineer";
          selectedTrust = "turbo";
        }
        trustTouched = true;
        syncTrust();
        syncProjectWarnings();
        announce(selectedTrust === "turbo"
          ? "Bypass all permissions enabled for this session."
          : "Bypass all permissions turned off.");
      },
    },
  });
  const turboBypassBox = el("div", { class: "work-turbo-bypass", id: "work-turbo-bypass", hidden: true },
    el("div", { class: "work-turbo-bypass-copy" },
      turboBypassTitle,
      turboBypassHint),
    turboBypassBtn);
  const onceTitle = el("strong");
  const onceHint = el("span", { id: "work-once-hint", class: "hint" });
  const onceButton = el("button", {
    class: "btn sm", type: "button", id: "work-once-btn",
    attrs: { "aria-describedby": "work-once-hint" },
    on: { click: () => {
      if (submitting || onceButton.disabled || onceBox.hidden) return;
      if (once) {
        selectedTrust = once.previous;
        once = null;
      } else {
        once = { previous: selectedTrust, scope: launchScope() };
        selectedTrust = "experienced_engineer";
      }
      trustTouched = true;
      syncTrust();
      syncProjectWarnings();
      announce(once ? "Hands-free for this session. Project settings stay unchanged." : "Previous access restored.");
    } },
  });
  const onceBox = el("div", { class: "work-once", hidden: true },
    el("div", {}, onceTitle, onceHint), onceButton);
  const launchScope = () => JSON.stringify([selectedProjectId, selectedHarness, effectiveWorkPreset(), sessionPrimary(), connection, worktree, advisor]);

  function syncTurboBypass() {
    const turboAllowed = !accessDetails.hidden && currentWorkLevel() === "turbo" &&
      trustModes().some((m) => m.id === "turbo" && m.allowed);
    const armed = turboAllowed && selectedTrust === "turbo";
    fullAccess.hidden = !armed;
    accessValue.hidden = armed;
    turboBypassBox.hidden = !turboAllowed;
    accessDetails?.classList.toggle("is-turbo-armed", armed);
    if (!turboAllowed) return;
    turboBypassBox.classList.toggle("is-armed", armed);
    turboBypassTitle.hidden = armed;
    turboBypassTitle.textContent = "Full access available";
    turboBypassHint.textContent = armed
      ? "Eva won’t ask. External agents keep their own rules."
      : "Skip all Eva approvals, including risky actions outside this project.";
    turboBypassBtn.textContent = armed ? "Disable bypass" : "Bypass all permissions";
    turboBypassBtn.setAttribute("aria-pressed", armed ? "true" : "false");
    turboBypassBtn.disabled = submitting;
  }

  function syncSessionAccess() {
    syncTurboBypass();
    const show = canUseOnce && selectedHarness === "omp" && Boolean(findProject()) &&
      Array.isArray(state.presets?.trust_modes);
    const allowed = show && ["balanced", "turbo"].includes(currentWorkLevel()) &&
      state.presets.trust_modes.some(m => m?.id === "experienced_engineer" && m.allowed === true);
    // A one-session choice never follows a change of folder, account or agent.
    if (once && (!allowed || once.scope !== launchScope())) {
      selectedTrust = once.previous;
      once = null;
      paintTrust();
      syncProjectWarnings();
    }
    rememberRow.hidden = !canKeepProfile || !findProject();
    rememberInput.checked = !once && rememberLaunch;
    rememberInput.disabled = Boolean(once) || refreshing;
    onceBox.hidden = !show;
    if (!show) return;
    onceBox.classList.toggle("is-selected", Boolean(once));
    const active = !once && selectedTrust === "experienced_engineer";
    onceButton.hidden = active && canKeepProfile;
    onceTitle.textContent = once ? "Hands-free this session"
      : selectedTrust === "turbo" ? "Limit access for one session"
      : active && !canKeepProfile ? "Keep project defaults" : "Hands-free edits and tests";
    onceHint.textContent = !allowed ? "Requires at least Balanced on the computer running Eva."
      : once ? "OMP still asks before pushes, installs and secrets. Project settings stay unchanged."
      : selectedTrust === "turbo" ? "Ask before pushes, installs and secrets."
      : active && canKeepProfile ? "Pushes, installs and secrets still need approval."
      : active ? "Try these settings without changing Quick start."
      : "Let OMP make routine changes here without asking. Pushes, installs and secrets still need approval.";
    onceButton.disabled = !allowed || refreshing;
    onceButton.textContent = once ? "Undo" : "Use once";
    onceButton.setAttribute("aria-label", once ? "Undo hands-free access for this session"
      : active ? "Use these settings once" : "Use once for hands-free work in this session");
  }
  const optionsValue = el("span", { class: "work-setting-value" });
  const optionsPanel = el("details", { class: "work-advanced" });
  const pluginPicker = workPluginPicker();
  dialog.addEventListener("close", pluginPicker.dispose, { once: true });
  if (choice?.fromChat) {
    // Closing a review with Escape, the backdrop or the close button should
    // return to the same draft. A successful launch or navigation owns its route.
    dialog.addEventListener("close", () => {
      if (!submitting && state.openDialog === dialog && window.location.hash === "#/work?launch=review") {
        navigateTo("#/");
      }
    }, { once: true });
  }

  async function refreshConnections() {
    if (refreshing) return;
    refreshing = true;
    syncConnection();
    const native = reviewingNativePreset();
    const report = await (native ? fetchLocalPresets() : fetchModelConnections()).catch(() => null);
    if (state.openDialog !== dialog || !dialog.open || submitting) return;
    connectionReport = report;
    refreshing = false;
    if (native) {
      if (report) state.presets = report;
      syncPresets();
      if (!presetUnavailable()) clear(errorSlot);
      buildTrustOptions();
      syncTrust();
      return;
    }
    syncConnection();
  }

  function reviewingNativePreset() {
    return selectedHarness === "eva" && Boolean(reviewedNative) && selectedPreset === reviewedNative;
  }

  function presetUnavailable() {
    return missingWorkPreset(selectedHarness, selectedPreset, connection) ||
      (reviewingNativePreset() && (!connectionReport || !nativeChatPresetAvailable(state.presets, selectedPreset)));
  }

  function conflict() {
    return connection && connectionConflict(findProject(), {
      harness: selectedHarness, preset: selectedPreset, advisor, trust_mode: selectedTrust,
    });
  }

  function rememberDraft(ev) {
    if (ev.metaKey || ev.ctrlKey || ev.shiftKey || ev.altKey || submitting) return;
    pausedLauncher = {
      routeKey: state.routeKey, launch: state.launch, projectId: selectedProjectId,
      prompt: promptInput.value, choice,
      options: {
        harness: selectedHarness, preset: effectiveWorkPreset(), omp_primary: sessionPrimary(), model_connection: connection,
        trust_mode: once?.previous ?? selectedTrust, advisor, worktree, rememberLaunch, reviewedNative, native_tools: nativeTools,
      },
    };
  }

  function syncConnection() {
    syncNativeTools();
    syncSessionAccess();
    const picker = workConnectionPicker({
      report: connectionReport, harness: selectedHarness, value: connection, trust: selectedTrust, conflict: conflict(),
      onChange: (value) => {
        connection = value;
        selectedPrimary = "";
        selectedThinking = "";
        inheritedConnection = null;
        explicitDefault = !value;
        modelTouched = true;
        syncPresets();
      },
    });
    const absent = missingAgent(selectedHarness, connection);
    const focused = connectionField.contains(document.activeElement);
    connectionField.hidden = !picker.visible || absent;
    connectionField.replaceChildren();
    connectionHint.replaceChildren();
    quickSwitchBar.replaceChildren();
    quickSwitchBar.hidden = true;
    if (picker.visible && !absent) {
      if (picker.blocked) {
        picker.hint.append(" ", el("button", {
          type: "button", class: "btn quiet sm", disabled: refreshing,
          text: refreshing ? "Refreshing…" : "Refresh", on: { click: refreshConnections },
        }));
      }
      connectionField.append(
        el("label", {
          class: "field-label", htmlFor: picker.select.id,
          text: hasSignIns(connectionReport) || isSignIn(connection) ? "Account" : "Model connection",
        }),
        picker.select,
      );
      connectionHint.append(picker.hint);
      picker.hint.querySelector("a").addEventListener("click", rememberDraft);
      if (focused) picker.select.focus({ preventScroll: true });
      if (selectedHarness === "omp" && connection && !picker.blocked) {
        const hasOmpModels = ompAvailableModels().length > 0;
        const btns = [];
        if (conflict() && selectedPreset && selectedPreset !== "default") {
          btns.push(el("button", {
            type: "button",
            class: "btn sm",
            text: "Use Default preset",
            on: {
              click: () => {
                modelTouched = true;
                selectedPreset = "default";
                selectedThinking = "";
                syncPresets();
              },
            },
          }));
        }
        if (hasOmpModels) {
          btns.push(el("button", {
            type: "button",
            class: "btn sm quiet",
            text: "Use OMP’s models",
            on: {
              click: () => {
                connection = "";
                inheritedConnection = null;
                explicitDefault = true;
                modelTouched = true;
                syncPresets();
              },
            },
          }));
        }
        if (btns.length) {
          quickSwitchBar.append(...btns);
          quickSwitchBar.hidden = false;
        }
      }
    }
    // Describe the flags actually used by each CLI. OMP alone uses Eva's
    // per-tool approval policy for external agents.
    const modes = trustModes();
    accessValue.textContent = once ? "Smart · once" : selectedTrust
      ? modes.find(m => m.id === selectedTrust)?.label || trustLabel(selectedTrust)
      : "Choose access";
    optionsValue.textContent = [
      advisorCheck.checked && "Advisor on",
      worktree && "Separate worktree",
    ].filter(Boolean).join(" · ") || "Main checkout";
    if (advisorCheck.checked && conflict()) optionsPanel.open = true;
    for (const input of trustInputs) {
      const mode = modes.find((m) => m.id === input.value);
      if (!mode?.allowed) continue;
      const copy = input.closest(".work-trust-option").querySelector(".work-trust-desc");
      const native = isSignIn(connection) && picker.row?.agent === selectedHarness;
      copy.textContent = usingNativeTools() && mode.id === "experienced_engineer"
        ? "Allow project edits and familiar checks. Ask about risky commands and sensitive files."
        : native && selectedHarness !== "omp"
        ? (selectedHarness === "freehand" && !["experienced_engineer", "turbo"].includes(input.value)
          ? "This sign-in needs Smart." : signInTools(selectedHarness, input.value))
        : mode.description;
    }
    pluginPicker.sync({
      enabled: state.ctx.ompWorkPlugins && !absent, project: findProject(), agent: selectedHarness, account: connection,
      preset: effectiveWorkPreset(), target: presetToolTarget(), effort: selectedThinking,
      trust: selectedTrust, worktree, advisor, unavailable: refreshing || picker.blocked,
    });
    // Let people type as soon as the dialog opens. Wait for the model and
    // access checks before a click or Enter can submit an older selection.
    submitBtn.disabled = submitting || refreshing || launchCheckFailed || !state.presets || picker.blocked || absent ||
      !selectedTrust || primaryUnavailable() || presetUnavailable() ||
      needsNativeModel(selectedHarness, selectedPreset) || Boolean(conflict());
    syncLaunchLabel();
  }

  function syncPresetDetail() {
    syncNativeTools();
    syncProjectWarnings();
    const list = presetsForHarness(selectedHarness);
    const cur = list.find((p) => p.name === selectedPreset) || (selectedHarness === "omp" ? null : list[0]);
    if (missingAgent(selectedHarness, connection)) {
      presetHint.hidden = false;
      presetHint.replaceChildren(harnessLabel(selectedHarness) + " is not installed. Choose another agent or ",
        el("a", { class: "link", href: "#/models?tab=agents", text: "open agent setup", on: { click: rememberDraft } }), ".");
      return;
    }
    if (needsNativeModel(selectedHarness, selectedPreset)) {
      const options = list.some(p => p.ready && p.name !== "local");
      presetHint.hidden = false;
      presetHint.replaceChildren(options ? "Choose a saved preset above or " : "",
        el("a", { class: "link", href: "#/models", text: options ? "connect a model" : "Connect a model",
          on: { click: rememberDraft } }), " to start. Your draft stays here.");
      return;
    }
    if (primaryUnavailable()) {
      presetHint.hidden = false;
      presetHint.textContent = "The selected model or thinking level is unavailable. Choose another or reset the preset.";
      return;
    }
    if (sessionPrimary()) {
      const { selector, effort } = sessionPrimary();
      presetHint.hidden = false;
      presetHint.textContent = [selector, effort && formatEffortLabel(effort), "This session only"].filter(Boolean).join(" · ");
      return;
    }
    if (!connection && selectedHarness === "omp" && (selectedPreset.includes("/") || (selectedPreset === "default" && selectedThinking))) {
      const eff = effectiveWorkPreset();
      const targetBase = selectedPreset === "default" ? ompDefaultPresetMeta().model : selectedPreset;
      const liveModel = ompAvailableModels().find((m) => m.selector === targetBase);
      const providerName = formatOmpProviderLabel(liveModel ? liveModel.provider : targetBase.split("/")[0]);
      presetHint.textContent = "Uses " + providerName + " (OMP sign-in) · " + eff + ".";
      presetHint.hidden = false;
      return;
    }
    let line = !connection && cur ? presetUsesLine(cur) : "";
    if ((!state.presets?.native_work_tools || (!usingNativeTools() && !nativeMessagesOnly())) && !connection && selectedHarness === "eva" && cur?.ready !== false) {
      const access = selectedPreset.startsWith("lane:")
        ? "Text replies only, one message at a time."
        : "Work trust modes don’t limit a command-line tool’s own access.";
      line = [line, access].filter(Boolean).join(" ");
    }
    presetHint.textContent = line;
    presetHint.hidden = !line;
  }

  function syncThinkingField() {
    syncPrimary();
    const ompModels = selectedHarness === "omp" && !connection ? ompAvailableModels() : [];
    const defMeta = selectedHarness === "omp" && !connection ? basePrimary() : null;
    const targetSelector = selectedHarness === "omp" && !connection
      ? (supportsPrimary() ? selectedPrimary || defMeta.model : selectedPreset === "default" ? defMeta.model : selectedPreset)
      : "";
    const liveModel = targetSelector
      ? ompModels.find((m) => m.selector === targetSelector)
      : null;
    const levels = Array.isArray(liveModel?.thinking) ? liveModel.thinking : [];
    if (levels.length) {
      if (selectedThinking && !levels.includes(selectedThinking) && !supportsPrimary()) selectedThinking = "";
      thinkingField.hidden = false;
      const defThink = !selectedPrimary ? defMeta?.thinking : "";
      thinkingSelectControl.setOptions([
        {
          value: "",
          label: defThink ? "Default (" + formatEffortLabel(defThink) + ")" : "Model default",
          shortLabel: defThink ? formatEffortLabel(defThink) : "Default",
        },
        ...levels.map((lvl) => ({
          value: lvl,
          label: formatEffortLabel(lvl),
          shortLabel: formatEffortLabel(lvl),
        })),
      ], selectedThinking);
    } else {
      thinkingField.hidden = true;
      if (!supportsPrimary() && !selectedPreset.includes("/")) selectedThinking = "";
    }
  }

  function syncPresets() {
    // The launcher can open as soon as the project list appears. Preserve a
    // named preset or Chat handoff until there is a real catalog to check.
    if (!state.presets) {
      presetSelectControl.setOptions([{
        value: selectedPreset, label: refreshing ? "Loading presets…" : "Presets unavailable", disabled: true,
      }], selectedPreset);
      presetHint.hidden = true;
      syncConnection();
      return;
    }
    const ompModels = selectedHarness === "omp" ? ompAvailableModels() : [];
    if (selectedHarness === "omp" && selectedPreset.includes("/") && !selectedThinking) {
      const parsed = splitOmpModelSelector(selectedPreset, ompModels);
      selectedPreset = parsed.base;
      selectedThinking = parsed.thinking;
    }
    const list = presetsForHarness(selectedHarness).filter(p =>
      selectedHarness !== "eva" || p.name !== NATIVE_CHAT_DEFAULT ||
      state.presets?.native_default_tools === true || selectedPreset === NATIVE_CHAT_DEFAULT || reviewedProfile?.preset === NATIVE_CHAT_DEFAULT);
    if (reviewedProfile && selectedPreset === "default" && !list.some(p => p.name === "default")) {
      list.unshift({ name: "default", label: "Agent default" });
    }
    if (selectedHarness === "omp" && !list.some(p => p.name === "default") &&
        (typeof state.presets?.omp_work_preset === "string" || ompModels.length)) {
      list.unshift({ name: "default", label: "OMP default", ready: state.presets?.omp?.installed !== false });
    }
    if (connection && usesSignIns(selectedHarness)) {
      if (!selectedPreset) selectedPreset = "default";
      if (!list.some((p) => p.name === "default")) list.unshift({ name: "default", label: "Default" });
      if (!list.some((p) => p.name === selectedPreset)) {
        list.push({ name: selectedPreset, label: selectedPreset, ready: false });
      }
    }
    syncConnection();
    if (presetUnavailable()) {
      // Never silently switch a saved or explicitly chosen model to another provider.
      const unavailableOpts = [
        { value: selectedPreset, disabled: true, label: workPresetLabel({ harness: selectedHarness, preset: selectedPreset }) + " (unavailable)" },
        ...list.filter(p => p.name !== selectedPreset).map((p) => ({
          value: p.name, label: p.label || p.name,
          disabled: selectedHarness === "omp" && !connection && p.ready === false,
          subtitle: p.ready === false ? p.detail : "",
        })),
      ];
      if (selectedHarness === "omp" && !connection) {
        unavailableOpts.push(...ompModelOptions(ompModels, shortModelDisplay, new Set(unavailableOpts.map(p => p.value))));
      }
      presetSelectControl.setOptions(unavailableOpts, selectedPreset);
      syncThinkingField();
      presetHint.textContent = selectedHarness === "omp" ? "Choose an available OMP preset or OMP default."
        : selectedHarness === "freehand" ? "Choose FreeHand default, then select an account. Work can’t select a host preset."
        : "Choose an available model before starting this session.";
      presetHint.hidden = false;
      if (reviewingNativePreset()) {
        presetHint.replaceChildren("The Chat model is unavailable. Choose a different preset or ",
          el("button", { class: "btn sm quiet", type: "button", text: "Refresh", on: { click: refreshConnections } }));
      }
      if (missingAgent(selectedHarness, connection)) syncPresetDetail();
      else syncProjectWarnings();
      return;
    }
    const useOmpLiveModels = selectedHarness === "omp" && ompModels.length > 0;
    if (!list.length && !useOmpLiveModels) {
      selectedPreset = "default";
      selectedThinking = "";
      presetSelectControl.setOptions([{ value: "default", label: "Default" }], "default");
      syncThinkingField();
      syncPresetDetail();
      return;
    }
    const hasDirectChoice = selectedHarness === "omp" && !connection && selectedPreset.includes("/");
    if (!hasDirectChoice && !list.some((p) => p.name === selectedPreset)) {
      const preferred = list.find((p) => p.active && p.ready) || list.find((p) => p.ready) || list[0];
      selectedPreset = preferred ? preferred.name : "default";
    }
    const opts = [];
    const seen = new Set();
    const defMeta = selectedHarness === "omp" && !connection ? ompDefaultPresetMeta() : null;
    for (const p of list) {
      if (seen.has(p.name)) continue;
      seen.add(p.name);
      const isDefault = p.name === "default";
      let name = connection && isDefault ? "Default" : p.label || p.name;
      let shortLabel = "";
      let subtitle = "";
      let group = "";
      let badge = "";
      let badgeKind = "";
      if (selectedHarness === "omp" && !connection && isDefault) {
        const modelStr = defMeta?.model || "";
        const thinkStr = defMeta?.thinking || "";
        const shortM = shortModelDisplay(modelStr);
        name = shortM
          ? "OMP default · " + shortM + (thinkStr ? " (" + formatEffortLabel(thinkStr) + ")" : "")
          : "OMP default";
        shortLabel = "OMP default";
        subtitle = modelStr || "";
      } else if (selectedHarness === "omp" && !connection && !isDefault) {
        subtitle = p.ready === false ? p.detail || p.model :
          [p.model, p.thinking_level ? formatEffortLabel(p.thinking_level) : ""].filter(Boolean).join(" · ");
        group = useOmpLiveModels ? "Presets" : "";
      } else if (selectedHarness === "eva" && !connection) {
        const cat = evaPresetCategory(p);
        group = list.length > 1 ? cat.group : "";
        badge = cat.badge;
        badgeKind = cat.badgeKind;
        subtitle = p.model && !String(name).includes(p.model) ? p.model : "";
      }
      opts.push({
        value: p.name,
        label: p.ready === false && !(connection && isDefault) ? name + " (not ready)" : name,
        disabled: selectedHarness === "omp" && !connection && !isDefault && p.ready === false,
        shortLabel,
        subtitle,
        group,
        badge,
        badgeKind,
      });
    }
    if (useOmpLiveModels && !supportsPrimary()) {
      opts.push(...ompModelOptions(ompModels, shortModelDisplay, seen));
    }
    if (hasDirectChoice && !seen.has(selectedPreset)) {
      opts.push({
        value: selectedPreset,
        label: supportsPrimary() ? "Direct model" : selectedPreset,
        shortLabel: supportsPrimary() ? "Direct model" : shortModelDisplay(selectedPreset),
        group: useOmpLiveModels ? "Selected model" : "",
      });
    }
    presetSelectControl.setOptions(opts, selectedPreset);
    syncThinkingField();
    syncPresetDetail();
  }

  const trustList = el("div", {
    class: "work-trust-list",
    attrs: { role: "radiogroup", "aria-labelledby": "work-launch-trust-label", "data-work-trust-group": "true" },
  });
  const levelBadge = el("span", { id: "work-launch-level" });
  function showLevel(level) {
    levelBadge.textContent = level ? "Level: " + level.replace(/^./, (c) => c.toUpperCase()) : "Level unavailable";
    levelBadge.classList.toggle("is-turbo", level === "turbo");
  }
  showLevel(currentWorkLevel());
  const trustHint = el("span", { class: "hint", id: "work-trust-hint", hidden: true });
  let trustInputs = [];

  function buildTrustOptions() {
    clear(trustList);
    trustInputs = [];
    const modes = trustModes();
    const locked = modes.filter((m) => !m.allowed);
    // Both Balanced-gated modes share the same requirement. Show it once and keep
    // their descriptions while letting Turbo show its own Turbo-level requirement.
    const balancedLocked = locked.filter((m) => m.reason.includes("eva level balanced"));
    const sameLimit = balancedLocked.length > 1;
    trustHint.hidden = !locked.length || (!trialPage && !sameLimit);
    trustHint.textContent = trustHint.hidden ? "" : trialPage
      ? "If your launcher offers Trial safety, choose Balanced there and reopen Work."
      : "To unlock Ask for changes and Smart, run eva level balanced once on the computer running Eva.";
    for (const m of modes) {
      const inputId = "work-trust-" + safeId(m.id);
      const usesSharedHint = !m.allowed && !trustHint.hidden && (trialPage || m.reason.includes("eva level balanced"));
      const input = el("input", {
        type: "radio",
        id: inputId,
        name: "work-launch-trust",
        value: m.id,
        disabled: !m.allowed,
        checked: m.id === selectedTrust,
        attrs: {
          "data-trust": m.id,
          "aria-describedby": inputId + "-desc" + (usesSharedHint ? " " + trustHint.id : ""),
        },
        on: {
          change: () => {
            if (!m.allowed) return;
            once = null;
            if (m.id !== "turbo") previousNonTurboTrust = m.id;
            selectedTrust = m.id;
            trustTouched = true;
            syncTrust();
            syncProjectWarnings();
          },
        },
      });
      trustInputs.push(input);
      trustList.append(
        el(
          "label",
          {
            class: "work-trust-option" + (m.dangerous ? " is-danger" : ""),
            htmlFor: inputId,
            attrs: { "data-allowed": m.allowed ? "true" : "false", "data-trust-option": m.id },
          },
          input,
          el(
            "span",
            { class: "work-trust-copy" },
            el("span", { class: "work-trust-head" },
              el("span", { class: "work-trust-title", text: m.label }),
              m.dangerous ? chip("Dangerous", "danger") : null,
            ),
            el("span", {
              class: "work-trust-desc",
              id: inputId + "-desc",
              text: m.allowed || usesSharedHint ? m.description : m.reason || "Not allowed at this computer's safety level.",
            }),
          ),
        ),
      );
    }
  }

  function paintTrust() {
    const modes = trustModes();
    if (!modes.some((m) => m.id === selectedTrust && m.allowed)) {
      selectedTrust = initialTrust();
    }
    if (!selectedTrust) accessDetails.open = true;
    for (const input of trustInputs) {
      input.checked = input.value === selectedTrust;
      const row = input.closest(".work-trust-option");
      if (row) row.classList.toggle("is-selected", input.checked);
    }
  }

  function syncTrust() {
    paintTrust();
    syncConnection();
  }

  const warningsSlot = el("div", { class: "work-launcher-warnings" });
  const worktreeHint = el("span", { class: "work-check-desc" });

  function syncLaunchLabel() {
    const direct = nativeMessagesOnly();
    const turbo = selectedTrust === "turbo" && !direct;
    submitBtn.setAttribute("aria-busy", String(submitting || refreshing));
    submitBtn.textContent = submitting ? "Starting…" : refreshing ? "Checking setup…"
      : turbo ? "Start with full access" : "Start session";
  }

  function syncProjectWarnings() {
    clear(projectBadgeSlot);
    clear(warningsSlot);
    const p = findProject();
    projectPath.hidden = !p?.folder;
    if (!p) return;
    projectPath.title = p.folder || "";
    projectPath.replaceChildren(p.folder || "");
    const check = folderCheck(state.presets, p);
    if (check) projectPath.append(" ", check);
    projectBadgeSlot.textContent = p.sandbox_enabled ? "Sandboxed" : "Host";
    projectBadgeSlot.classList.toggle("is-sandboxed", Boolean(p.sandbox_enabled));
    worktreeHint.textContent =
      p.active_sessions > 0
        ? "Another session is already working in this folder."
        : "Work in a separate git worktree so your main checkout stays clean.";
    const direct = nativeMessagesOnly();
    const turboArmed = selectedTrust === "turbo" && !direct;
    submitBtn.classList.toggle("danger", turboArmed);
    submitBtn.classList.toggle("primary", !turboArmed);
    syncLaunchLabel();
    if (turboArmed) {
      warningsSlot.append(
        notice(
          "danger",
          "Pushes, deletes, installs, secrets and files outside the project are allowed without asking.",
          { title: "Bypass all permissions active" },
        ),
      );
    } else if (selectedTrust === "experienced_engineer" && !p.sandbox_enabled && !direct) {
      warningsSlot.append(
        notice(
          "warn",
          "Commands run as you and can reach files outside this project.",
          { title: "Project sandbox off" },
        ),
      );
    }
    const sb = currentSandboxInfo();
    if (p.sandbox_enabled && sb && !sb.available) {
      warningsSlot.append(notice("warn", sandboxBackendLine(sb), { title: "Sandbox unavailable" }));
    }
  }

  const advisorCheck = el("input", {
    type: "checkbox",
    id: "work-launch-advisor",
    checked: advisor,
    on: { change: (ev) => { advisor = Boolean(ev.target.checked); syncConnection(); } },
  });
  const worktreeCheck = el("input", {
    type: "checkbox",
    id: "work-launch-worktree",
    checked: worktree,
    on: { change: (ev) => { worktree = Boolean(ev.target.checked); syncConnection(); } },
  });
  const promptInput = el("textarea", {
    id: "work-launch-prompt",
    rows: 5,
    value: initialPrompt,
    placeholder: "Describe the task, constraints and how to verify it…",
    attrs: { "aria-keyshortcuts": "Control+Enter Meta+Enter", "aria-describedby": chatReview?.id || null },
    on: {
      keydown: (ev) => {
        if (ev.key !== "Enter" || !(ev.metaKey || ev.ctrlKey) || ev.isComposing || ev.repeat) return;
        ev.preventDefault();
        form.requestSubmit();
      },
    },
  });

  const promptSecrets = el("div", { id: "work-launch-secret-bar", class: "secret-paste-bar", hidden: true });
  attachPastedSecretGuard({ inputEl: promptInput, barEl: promptSecrets });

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

  optionsPanel.append(
    el("summary", {}, "Session options", optionsValue, icon("chevron")),
    el("div", { class: "work-dialog-toggles" },
      el("label", { class: "work-check-row", htmlFor: "work-launch-advisor" },
        advisorCheck,
        el("span", { class: "work-check-copy" },
          el("span", { class: "work-check-title", text: "Advisor" }),
          el("span", { class: "work-check-desc", text: "A read-only second opinion on plans and tricky edits." }))),
      el("label", { class: "work-check-row", htmlFor: "work-launch-worktree" },
        worktreeCheck,
        el("span", { class: "work-check-copy" },
          el("span", { class: "work-check-title", text: "Separate worktree" }), worktreeHint))),
  );

  const accessDetails = el("details", { class: "work-access" },
    el("summary", {},
      el("span", { id: "work-launch-trust-label", text: "Access" }), accessValue, fullAccess, icon("chevron")),
    trustList, trustHint, accessGuide);

  const form = el(
    "form",
    {
      class: "work-dialog-form",
      on: {
        submit: async (ev) => {
          ev.preventDefault();
          if (!submitting && handleTemplateCommand(promptInput, "Work")) return;
          if (submitting || submitBtn.disabled || !selectedTrust || presetUnavailable() || primaryUnavailable() || conflict() ||
              workConnectionInfo(connectionReport, selectedHarness, connection).blocked) return;
          const p = findProject();
          if (!p || (pinnedProject && p.id !== initialProjectId)) {
            clear(errorSlot);
            errorSlot.append(notice("danger", "Choose a project first."));
            return;
          }
          submitting = true;
          form.inert = true;
          submitBtn.disabled = true;
          syncLaunchLabel();
          clear(errorSlot);
          try {
            const payload = {
              project_id: p.id,
              harness: selectedHarness,
              preset: effectiveWorkPreset(),
              trust_mode: once ? "experienced_engineer_once" : selectedTrust,
              advisor: !advisorCheck.disabled && advisor,
              worktree,
            };
            if (usingNativeTools()) payload.native_tools = true;
            const tools = pluginPicker.accounts();
            if (canKeepProfile && !rememberLaunch && !once) payload.session_only = true;
            if (sessionPrimary()) payload.omp_primary = sessionPrimary();
            if (tools.length) {
              payload.omp_plugins = tools;
              if (!connection) {
                const target = presetToolTarget();
                if (!target) throw new Error("Review the model and tools again.");
                payload.omp_tool_model = target;
                payload.model_connection = "";
                if (selectedPreset === "default" && !payload.omp_primary) {
                  payload.omp_primary = { selector: target, effort: basePrimary().thinking || "" };
                }
              }
            }
            const promptText = protectedDraftText(promptInput.value.trim());
            if (promptText) payload.prompt = promptText;
            if (connection || explicitDefault || reviewedProfile || supportsAccounts(connectionReport) || p.last_profile?.model_connection) {
              payload.model_connection = connection;
            }
            if (reviewingNativePreset()) {
              const latest = await fetchLocalPresets().catch(() => null);
              if (state.openDialog !== dialog || !dialog.open) return;
              if (!nativeChatPresetAvailable(latest, selectedPreset)) {
                connectionReport = latest;
                if (latest) state.presets = latest;
                syncPresets();
                throw new Error("Could not verify the Chat model. Your draft is still here.");
              }
            }
            if (connection) {
              connectionReport = await fetchModelConnections().catch(() => null);
              if (state.openDialog !== dialog || !dialog.open) return;
              const info = workConnectionInfo(connectionReport, selectedHarness, connection);
              if (info.blocked) throw new Error(info.reason);
            }
            const res = await createWorkSession(payload);
            if (state.openDialog !== dialog) return;
            dialog.close();
            if (res && res.session && res.session.id) {
              choice?.onStarted?.(promptText);
              announce("Started a session in " + p.name);
              navigateTo("#/work/s/" + encodeURIComponent(res.session.id));
            } else {
              loadHubData({ silent: true });
            }
          } catch (err) {
            if (state.openDialog !== dialog) return;
            submitting = false;
            form.inert = false;
            syncConnection();
            syncProjectWarnings();
            clear(errorSlot);
            const trialLimit = trialPage && err?.code === "above_work_level";
            const box = notice("danger", trialLimit ? "Reopen the launcher to see the trust modes available in this trial."
              : (err && err.message) || "Could not start the session.");
            if (err && err.command && !trialLimit) box.append(commandBox(err.command));
            errorSlot.append(box);
          }
        },
      },
    },
    el("div", { class: "dialog-body work-launcher-grid" },
      chatReview,
      el("div", { class: "work-launch-main" },
        el("div", { class: "field work-dialog-project-bar" },
          el("label", { class: "field-label", htmlFor: "work-launch-project" }, icon("folder"), "Project"),
          projectSelect,
          el("div", { class: "work-launch-scope" }, levelBadge, projectBadgeSlot),
          projectPath,
        ),
        el("div", { class: "field work-launch-task" },
          el("label", { class: "field-label", htmlFor: "work-launch-prompt" },
            "Task", el("span", { class: "work-task-optional", text: "Optional" })),
          withTemplates(promptInput, "Work"),
          promptSecrets,
        ),
        el("div", { class: "work-launch-settings" }, optionsPanel, pluginPicker.box, rememberRow),
      ),
      el("div", { class: "work-launch-config" },
        el("div", { class: "field work-launch-agent" },
          el("span", { class: "field-label", text: "Agent" }), harnessGroup, agentGuide),
        el("div", { class: "work-model-fields" },
          el("div", { class: "work-model-pair" },
            el("div", { class: "field work-preset-field" },
              presetLabel,
              presetSelect),
            mainModelField,
          ),
          connectionField,
          thinkingField,
          presetHint,
          connectionHint,
          quickSwitchBar,
          nativeRow,
        ),
        el("div", { class: "work-launch-settings" },
          accessDetails,
          turboBypassBox,
          onceBox,
        ),
      ),
    ),
    el("div", { class: "work-launch-footer" },
      warningsSlot,
      errorSlot,
      el("div", { class: "work-dialog-actions" },
        choice?.fromChat
          ? el("a", { class: "btn quiet", href: "#/", text: "Back to Chat", on: { click: () => dialog.close() } })
          : el("button", { class: "btn quiet", type: "button", text: "Cancel", on: { click: () => dialog.close() } }),
        submitBtn,
      ),
    ),
  );

  // Reveal controls below the fold only after the user expands a section.
  // Background checks can open Session options without moving the editor.
  for (const summary of form.querySelectorAll(".work-launch-settings > details > summary")) {
    summary.addEventListener("click", () => requestAnimationFrame(() => {
      const section = summary.parentElement;
      if (dialog.open && section?.open) section.scrollIntoView({ block: "nearest", behavior: "instant" });
    }));
  }
  // The folder can arrive before the first catalog. Keep the editor usable,
  // but don't offer an inferred agent or an incomplete account list. A
  // disabled select with a missing option can turn a choice into "".
  const config = form.querySelector(".work-launch-config");
  const pendingConfig = el("div", { class: "work-launch-config", attrs: { role: "status" } });
  if (!state.presets) config.replaceWith(pendingConfig);

  dialog.append(
    el("div", { class: "dialog-head" },
      el("h2", {
        class: "dialog-title", id: "work-launcher-title",
        text: choice?.fromSession ? "Review a new session" : "Start a Work session",
      }),
      el("button", {
        class: "btn quiet icon", type: "button", attrs: { "aria-label": "Close" },
        on: { click: () => dialog.close() },
      }, icon("close")),
    ),
    form,
  );

  syncHarnessButtons();
  syncPresets();
  buildTrustOptions();
  syncTrust();
  syncProjectWarnings();
  mountDialog(dialog);

  promptInput.focus({ preventScroll: true });

  // Ask again each time: the safety level may have changed at the computer since the page loaded.
  async function checkLaunchOptions(fresh = false) {
    const previousLevel = currentWorkLevel();
    const [report, level] = await Promise.all([
      workInventory(state.hubSlots, { launching: true, fresh: fresh || Boolean(choice || connection) }),
      previousLevel ? fetchWorkLevel().catch(() => null) : null,
    ]);
    const liveLevel = currentWorkLevel(level);
    const changed = liveLevel && previousLevel && liveLevel !== previousLevel;
    return [changed ? await workInventory(state.hubSlots, { fresh: true }) : report, level];
  }
  function loadLaunchOptions(fresh = false) {
    refreshing = true;
    launchCheckFailed = false;
    if (pendingConfig.parentNode) pendingConfig.replaceChildren(skeleton(4, "models and accounts"));
    checkLaunchOptions(fresh)
    .then(([res, level]) => {
      if (state.openDialog !== dialog || !dialog.open || submitting) return;
      refreshing = false;
      clear(errorSlot);
      const liveLevel = currentWorkLevel(level);
      if (liveLevel && state.hub) {
        state.hub.work_level = level;
        state.ctx.onWorkLevel?.(level);
      }
      showLevel(liveLevel);
      connectionReport = res;
      if (!res || typeof res !== "object" || Array.isArray(res)) throw new Error("Missing model catalog");
      state.presets = res;
      canKeepProfile = res.session_only_launch === true;
      canUseOnce = Boolean(liveLevel) && res.omp_session_trust === "experienced_engineer_once" && res.omp?.installed === true &&
        res.omp.supports_rpc_ui === true && res.omp.supports_approval_mode === true;
      if (!modelTouched && !findProject()?.last_profile?.harness) {
        const resolved = defaults(setupAgent);
        selectedHarness = resolved.harness;
        connection = resolved.model_connection;
        inheritedConnection = connection;
        loadPresetValue(resolved.preset);
        syncHarnessButtons();
      }
      syncPresets();
      if (!trustTouched && (!connection || choice?.fromChat)) selectedTrust = initialTrust();
      buildTrustOptions();
      syncTrust();
      syncProjectWarnings();
      pendingConfig.replaceWith(config);
    })
    .catch(() => {
      if (state.openDialog !== dialog || submitting) return;
      pendingConfig.textContent = "Models unavailable.";
      refreshing = false;
      launchCheckFailed = true;
      connectionReport = null;
      syncPresets();
      clear(errorSlot);
      errorSlot.append(notice("warn", state.presets ? "Could not check access." : "Could not load models."), el("button", {
        type: "button", class: "btn sm", text: "Try again",
        on: { click: () => { if (!refreshing) { loadLaunchOptions(true); syncPresets(); } } },
      }));
    });
  }
  loadLaunchOptions();
}

function folderMemoryScope(project) {
  const normalize = (s) => {
    if (typeof s !== "string" || !s.trim()) return null;
    // A backslash is part of the folder name on macOS and Linux.
    const windows = /^[a-z]:[\\/]/i.test(s) || s.startsWith("\\\\") || s.startsWith("//");
    const path = windows ? s.replace(/\\/g, "/").replace(/^\/\/\?\//, "").toLowerCase() : s;
    return path.replace(/\/+$/, "") || "/";
  };
  const folder = normalize(project.folder);
  return folder && state.memoryScopes?.find(sc => sc?.kind === "folder" && normalize(sc.path) === folder);
}

function projectMemoryControl(project) {
  // An empty path at this endpoint refers to global memory.
  const path = project.folder;
  if (typeof path !== "string" || !path.trim()) return null;
  const slots = state.hubSlots;
  const error = el("span", { class: "field-error", hidden: true, attrs: { role: "alert" } });
  const input = el("input", {
    type: "checkbox", checked: Boolean(folderMemoryScope(project)?.enabled),
    disabled: !Array.isArray(state.memoryScopes), attrs: { "data-work-memory": project.id },
    on: { change: async () => {
      if (input.disabled || state.hubSlots !== slots) return;
      input.disabled = true;
      error.hidden = true;
      const current = folderMemoryScope(project);
      try {
        const { scope } = await bindMemoryScope({
          path,
          label: current?.label || project.name,
          enabled: input.checked,
          auto_practices: Boolean(current?.auto_practices),
        });
        if (state.hubSlots !== slots) return;
        if (scope?.kind !== "folder" || !scope.id) throw new Error("Missing folder scope");
        input.checked = Boolean(scope.enabled);
        state.memoryScopes = [...state.memoryScopes.filter(sc => sc?.id !== scope.id), scope];
        renderHubProjects();
        announce(input.checked ? "Folder memory enabled." : "Folder memory disabled.");
      } catch {
        input.checked = Boolean(current?.enabled);
        error.textContent = "Could not update folder memory. Try again.";
        error.hidden = false;
      } finally {
        input.disabled = false;
      }
    } },
  });
  return el("label", { class: "work-check-row work-memory-control" }, input,
    el("span", { class: "work-check-copy" },
      el("span", { class: "work-check-title", text: "Use memory for this folder" }),
      el("span", { class: "work-check-desc", text: input.disabled
        ? "Could not check memory. Refresh Work to try again."
        : "Turning this off keeps saved notes for this folder path." }),
      error,
    ));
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

  const backendLine = el("p", { class: "work-sandbox-backend", text: sandboxBackendLine(currentSandboxInfo()) });
  const blastSlot = el("div", { class: "work-blast-slot" });
  const errorSlot = el("div", { class: "work-dialog-error", attrs: { role: "alert" } });
  const resources = [
    (project.has_agents_md || project.agents_md) && "AGENTS.md",
    Number(project.skills_count) > 0 && plural(Number(project.skills_count), "skill", "skills"),
    Number(project.plugins_count) > 0 && plural(Number(project.plugins_count), "plugin", "plugins"),
  ].filter(Boolean);

  function syncDialogState() {
    offBtn.setAttribute("aria-pressed", sandboxOn ? "false" : "true");
    onBtn.setAttribute("aria-pressed", sandboxOn ? "true" : "false");
    offBtn.disabled = saving;
    onBtn.disabled = saving;
    backendLine.textContent = sandboxBackendLine(currentSandboxInfo());
    clear(blastSlot);
    const autoProfile = project.last_profile && ["experienced_engineer", "turbo"].includes(project.last_profile.trust_mode);
    if (!sandboxOn && autoProfile) {
      blastSlot.append(
        notice(
          "warn",
          "This project's last session used " +
            trustLabel(project.last_profile.trust_mode) +
            " with the sandbox off, so routine commands could reach files outside the project.",
          { title: "Project sandbox off" },
        ),
      );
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
        res && res.project && typeof res.project.sandbox_enabled === "boolean" ? res.project.sandbox_enabled : nextVal;
      sandboxOn = updated;
      project.sandbox_enabled = updated;
      if (state.hubSlots) state.hubSlots.snapshot = "";
      saving = false;
      syncDialogState();
      renderHubIntoSlots();
      announce(updated ? "Sandbox turned on for " + project.name : "Sandbox turned off for " + project.name);
    } catch (err) {
      saving = false;
      syncDialogState();
      clear(errorSlot);
      errorSlot.append(notice("danger", (err && err.message) || "Could not update the sandbox setting."));
    }
  }

  dialog.append(
    el(
      "div",
      { class: "dialog-head" },
      el("h2", { class: "dialog-title", id: "work-project-options-title", text: project.name }),
      el("button", { class: "btn quiet sm", type: "button", text: "Close", on: { click: () => dialog.close() } }),
    ),
    el(
      "div",
      { class: "dialog-body" },
      el(
        "div",
        { class: "work-sandbox-section" },
        el("div", { class: "work-dialog-project-path mono", text: project.folder }),
        resources.length ? el("p", { class: "work-project-resources", text: resources.join(" · ") }) : null,
        el(
          "div",
          { class: "work-sandbox-row" },
          el(
            "div",
            { class: "work-sandbox-copy-col" },
            el("span", { class: "work-sandbox-title", id: "work-sandbox-title", text: SANDBOX_TITLE }),
            el("p", { class: "work-sandbox-copy", text: SANDBOX_COPY }),
          ),
          el(
            "div",
            {
              class: "segmented",
              attrs: { role: "group", "aria-labelledby": "work-sandbox-title", "data-sandbox-toggle": project.id },
            },
            offBtn,
            onBtn,
          ),
        ),
        backendLine,
        blastSlot,
        errorSlot,
        projectMemoryControl(project),
        el(
          "div",
          { class: "work-dialog-actions" },
          el("button", { class: "btn", type: "button", text: "Done", on: { click: () => dialog.close() } }),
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
  const metaSlot = el("div", { class: "work-session-meta", id: "work-session-context" });
  const headErrorSlot = el("div", { class: "work-head-error", attrs: { role: "alert" } });
  const bannerSlot = el("div", {
    class: "work-session-banner", tabIndex: -1,
    attrs: { "data-work-session-banner": "true", role: "region", "aria-label": "Session notice" },
  });
  const nextSlot = el("div", { class: "work-next-session" });

  const interruptBtn = el("button", {
    class: "btn sm work-stop-turn",
    type: "button",
    text: "Stop turn",
    title: "Interrupt the current turn and keep this session open.",
    attrs: { "data-session-interrupt": "true" },
    on: { click: () => handleInterruptSession() },
  });
  const endBtn = el("button", {
    class: "btn sm quiet",
    type: "button",
    text: "End session",
    title: "Close this session and clear its queue.",
    attrs: { "data-session-end": "true" },
    on: { click: () => handleEndSession() },
  });
  const drawerBtn = el("button", {
    class: "btn sm work-drawer-toggle",
    type: "button",
    text: "Details",
    attrs: { "aria-expanded": "false", "aria-controls": "work-session-details", "data-work-drawer-toggle": "true" },
    on: {
      click: () => {
        state.drawerOpen = !state.drawerOpen;
        syncDrawerState();
        if (state.drawerOpen) {
          sidePane.scrollIntoView({ block: "nearest" });
          sidePane.focus({ preventScroll: true });
        }
      },
    },
  });

  const earlierSlot = el("div", { class: "work-earlier", attrs: { "data-work-earlier": "true" } });
  const timelineSlot = el("div", {
    class: "work-timeline",
    attrs: { "data-work-timeline": "true", "aria-live": "off" },
  });
  const pendingSlot = el("div", { class: "work-pending-cards", attrs: { "data-work-pending": "true" } });

  // Composer stays mounted in place so text and focus are never lost on updates.
  const queueBar = el("div", {
    class: "work-queue-bar",
    hidden: true,
    attrs: { "aria-label": "Queued messages", "data-work-queue-bar": "true" },
  });
  const composerInput = el("textarea", {
    id: "work-composer-input",
    class: "work-composer-input",
    value: state.composerDraft,
    rows: 2,
    placeholder: "Message the agent…",
    attrs: { "aria-label": "Message to the agent", "aria-describedby": metaSlot.id },
    on: {
      input: (ev) => {
        state.composerDraft = ev.target.value;
        state.pendingSubmissionId = "";
        syncComposerButtons();
      },
      keydown: (ev) => {
        if (ev.isComposing || ev.keyCode === 229) return;
        if (ev.repeat && (ev.key === "Escape" || ev.key === "Enter")) {
          ev.preventDefault();
          return;
        }
        if (ev.key === "Escape") {
          if (state.session && isSessionBusyStatus(state.session.status) && isLiveSession(state.session)) {
            ev.preventDefault();
            handleInterruptSession();
          }
          return;
        }
        if (ev.key === "Enter" && !ev.shiftKey && !ev.ctrlKey && !ev.metaKey) {
          if (ev.altKey && composerMode() === "queue") {
            ev.preventDefault();
            const canSteer = Boolean(state.session && state.session.capabilities && state.session.capabilities.steer);
            if (!canSteer) {
              state.composerError = "This agent cannot change course mid-turn. Press Enter to queue instead.";
              syncComposerButtons();
              return;
            }
            handleComposerSubmit("steer");
            return;
          }
          ev.preventDefault();
          handleComposerSubmit(composerMode());
        }
      },
    },
  });
  const composerHint = el("div", { class: "work-composer-hint" });
  const modelSlot = el("div", { class: "work-session-model" });
  const stopBtn = el("button", {
    class: "btn sm work-stop-turn",
    type: "button",
    text: "Stop",
    title: "Interrupt the current turn and keep this session open (Esc).",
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
    on: { click: () => handleComposerSubmit(composerMode()) },
  });
  const composerErrorEl = el("div", {
    class: "work-composer-error",
    hidden: true,
    attrs: { role: "alert", "data-composer-error": "true" },
  });
  const stage = el("span", {
    class: "work-stage",
    attrs: { role: "status", "aria-atomic": "true", "data-work-stage": "" },
  });
  const destination = el("span", { class: "work-destination" });
  const latestBtn = el("button", {
    type: "button", class: "btn sm quiet", text: "Latest ↓", hidden: true,
    on: { click: scrollToBottom },
  });
  const reviewBtn = el("button", {
    type: "button", class: "btn sm", hidden: true,
    attrs: { "data-work-review": "true" },
    on: {
      click: () => {
        // Only move keyboard focus to a decision when the operator chooses Review.
        const card = pendingSlot.firstElementChild || bannerSlot;
        card.tabIndex = -1;
        card.scrollIntoView({ block: "start" });
        card.focus({ preventScroll: true });
      },
    },
  });
  const retryBtn = el("button", {
    type: "button", class: "btn sm", text: "Reconnect", hidden: true,
    on: { click: () => startSessionStream(state.sessionId) },
  });
  const composerActions = el(
    "div",
    { class: "work-composer-actions" },
    modelSlot,
    composerHint,
    el("div", { class: "work-composer-btns" }, stopBtn, steerBtn, sendBtn),
  );
  const workSecretBar = el("div", { id: "work-secret-paste-bar", class: "secret-paste-bar", hidden: true });
  attachPastedSecretGuard({
    inputEl: composerInput,
    barEl: workSecretBar,
    onValueChange: (val) => {
      state.composerDraft = val;
      state.pendingSubmissionId = "";
      syncComposerButtons();
    },
  });
  const composer = el(
    "div",
    { class: "work-composer", attrs: { "data-work-composer": "true" } },
    el("div", { class: "work-monitor" }, stage, destination, reviewBtn, retryBtn, latestBtn),
    queueBar,
    workSecretBar,
    withTemplates(composerInput, "Work"),
    composerActions,
    nextSlot,
    composerErrorEl,
  );

  // Side pane / drawer
  const tasksSlot = el("div", { class: "work-side-section", attrs: { "data-side-section": "tasks" } });
  const sideQueueSlot = el("div", { class: "work-side-section", attrs: { "data-side-section": "queue" } });
  const proofsSlot = el("div", { class: "work-side-section", attrs: { "data-side-section": "proofs" } });
  const infoSlot = el("div", { class: "work-side-section", attrs: { "data-side-section": "info" } });

  const closeDetails = () => {
    state.drawerOpen = false;
    syncDrawerState();
    drawerBtn.focus();
  };
  const sidePane = el(
    "aside",
    {
      class: "work-side", id: "work-session-details", tabIndex: -1,
      attrs: { "aria-label": "Session details", "data-work-side": "true" },
      on: { keydown: (ev) => {
        if (ev.key !== "Escape" || !state.drawerOpen || !drawerBtn.getClientRects().length) return;
        ev.preventDefault();
        closeDetails();
      } },
    },
    el(
      "div",
      { class: "work-side-drawer-head" },
      el("span", { class: "work-side-drawer-title", text: "Session details" }),
      el("button", {
        class: "btn sm quiet",
        type: "button",
        text: "Close",
        on: { click: closeDetails },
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
      el("div", { class: "work-stream-col" }, earlierSlot, timelineSlot, pendingSlot, bannerSlot, composer),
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
        el("a", { class: "back-link", href: "#/work", text: "‹ Work" }),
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
  const scroller = scrollHost();
  const onScroll = () => { latestBtn.hidden = isNearBottom(); };
  scroller?.addEventListener("scroll", onScroll, { passive: true });
  state.sessionSlots = {
    removeScrollListener: () => scroller?.removeEventListener("scroll", onScroll),
    stage,
    destination,
    reviewBtn,
    retryBtn,
    timelineRows: new Map(),
    titleEl,
    metaSlot,
    headErrorSlot,
    bannerSlot,
    nextSlot,
    interruptBtn,
    endBtn,
    drawerBtn,
    layout,
    earlierSlot,
    timelineSlot,
    pendingSlot,
    queueBar,
    composerInput,
    composerActions,
    modelSlot,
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

function composerMode() {
  return state.session && isLiveSession(state.session) && isSessionBusyStatus(state.session.status) ? "queue" : "send";
}

function syncDrawerState() {
  const slots = state.sessionSlots;
  if (!slots) return;
  slots.layout.setAttribute("data-drawer-open", state.drawerOpen ? "true" : "false");
  slots.drawerBtn.setAttribute("aria-expanded", state.drawerOpen ? "true" : "false");
  slots.drawerBtn.textContent = state.drawerOpen ? "Hide details" : "Details";
}

function sortedEvents() {
  return Array.from(state.eventsBySeq.values()).sort((a, b) => (a.seq || 0) - (b.seq || 0));
}

function firstLoadedSeq() {
  let min = 0;
  for (const seq of state.eventsBySeq.keys()) {
    if (seq > 0 && (min === 0 || seq < min)) min = seq;
  }
  return min;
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
    { class: "work-proof-card", attrs: { "data-proof-status": status } },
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
            el("code", { class: "work-proof-check-cmd", text: c.command || "Check" }),
            outcomeChip,
          ),
          c.output_excerpt ? el("div", { class: "work-proof-check-excerpt", text: c.output_excerpt }) : null,
        ),
      );
    }
    card.append(list);
  }

  if (artifacts.length) {
    const names = artifacts
      .map((a) => (typeof a === "string" ? a : a.path || a.screenshot_path || a.url || "artifact"))
      .join(", ");
    card.append(el("div", { class: "work-proof-artifacts", text: "Files: " + names }));
  }
  return card;
}

// ---------------------------------------------------------------------------
// Timeline: tool calls in plain words
// ---------------------------------------------------------------------------

function firstLine(text, max = 90) {
  const line = String(text || "").split("\n").find((l) => l.trim()) || "";
  const clean = line.trim();
  return clean.length > max ? clean.slice(0, max - 1) + "…" : clean;
}

function argsObject(args) {
  return args && typeof args === "object" && !Array.isArray(args) ? args : {};
}

function pickString(obj, keys) {
  for (const k of keys) {
    const v = obj[k];
    if (typeof v === "string" && v.trim()) return v.trim();
  }
  return "";
}

function toolPath(args) {
  const a = argsObject(args);
  const direct = pickString(a, ["path", "file_path", "file", "filename", "target", "notebook_path"]);
  if (direct) return direct;
  // OMP hash-anchored edits start with "[file#HASH]".
  const input = typeof a.input === "string" ? a.input : typeof args === "string" ? args : "";
  const m = /^\s*\[([^\]#\n]+)#?[^\]\n]*\]/.exec(input);
  return m ? m[1].trim() : "";
}

function shortPath(path) {
  const clean = String(path || "");
  const parts = clean.split("/").filter(Boolean);
  if (parts.length <= 3) return clean;
  return "…/" + parts.slice(-2).join("/");
}

function stripScheme(url) {
  return String(url || "").replace(/^[a-z][a-z0-9+.-]*:\/\//i, "");
}

function toolKind(name) {
  const n = String(name || "").toLowerCase();
  if (["bash", "shell", "exec", "run", "run_command", "terminal", "command", "sh"].includes(n)) return "command";
  if (["read", "read_file", "view", "cat", "open_file"].includes(n)) return "read";
  if (["edit", "edit_file", "str_replace", "str_replace_editor", "apply_patch", "patch", "multi_edit", "multiedit"].includes(n)) return "edit";
  if (["write", "write_file", "create", "create_file"].includes(n)) return "write";
  if (["grep", "search", "rg", "ripgrep", "search_files"].includes(n)) return "search";
  if (["find", "glob", "ls", "list", "list_dir", "list_files"].includes(n)) return "list";
  if (["fetch", "web_fetch", "webfetch", "browse", "open_url"].includes(n)) return "fetch";
  if (["web_search", "websearch", "search_web"].includes(n)) return "websearch";
  if (["todo", "todowrite", "todo_write", "todos", "update_plan"].includes(n)) return "todo";
  if (["eval", "python", "run_code", "notebook"].includes(n)) return "script";
  if (["commit", "git_commit"].includes(n)) return "commit";
  if (["task", "agent", "subagent", "spawn"].includes(n)) return "helper";
  if (["ask", "question", "ask_user"].includes(n)) return "ask";
  return "other";
}

function humanToolName(name) {
  const clean = String(name || "a tool").replace(/[_-]+/g, " ").trim();
  return clean || "a tool";
}

// Returns { lead, code, rest } so commands can be shown in code type: "Ran `npm test`".
function describeTool(item) {
  const a = argsObject(item.args);
  const done = item.done;
  const kind = toolKind(item.toolName);
  const path = toolPath(item.args);
  const intent = typeof item.intent === "string" ? item.intent.trim() : "";
  if (item.unconfirmed || item.isError) {
    const cmd = kind === "command" ? pickString(a, ["command", "cmd", "script"]) : "";
    return { lead: humanToolName(item.toolName), code: firstLine(cmd || path || intent, 80) };
  }
  switch (kind) {
    case "command": {
      const cmd = pickString(a, ["command", "cmd", "script"]) || (typeof item.args === "string" ? item.args : "");
      if (!cmd) return { lead: done ? "Ran a command" : "Running a command" };
      return { lead: done ? "Ran" : "Running", code: firstLine(cmd, 80) };
    }
    case "read":
      return { lead: (done ? "Read " : "Reading ") + (path ? shortPath(path) : "a file") };
    case "edit":
      return { lead: (done ? "Edited " : "Editing ") + (path ? shortPath(path) : "a file") };
    case "write":
      return { lead: (done ? "Wrote " : "Writing ") + (path ? shortPath(path) : "a file") };
    case "search": {
      const q = pickString(a, ["pattern", "query", "regex", "q"]);
      return q ? { lead: done ? "Searched for" : "Searching for", code: firstLine(q, 60) } : { lead: done ? "Searched the code" : "Searching the code" };
    }
    case "list": {
      const pattern = pickString(a, ["pattern", "glob"]);
      if (pattern) return { lead: done ? "Looked for files matching" : "Looking for files matching", code: firstLine(pattern, 60) };
      return { lead: (done ? "Listed " : "Listing ") + (path ? shortPath(path) : "files") };
    }
    case "fetch": {
      const url = pickString(a, ["url", "uri", "href"]);
      return { lead: (done ? "Opened " : "Opening ") + (url ? firstLine(stripScheme(url), 70) : "a web page") };
    }
    case "websearch": {
      const q = pickString(a, ["query", "q"]);
      return { lead: (done ? "Searched the web for " : "Searching the web for ") + (q ? "“" + firstLine(q, 60) + "”" : "an answer") };
    }
    case "todo": {
      if (Array.isArray(a.items) || Array.isArray(a.todos)) {
        const n = (a.items || a.todos).length;
        return { lead: "Planned " + plural(n, "task", "tasks") };
      }
      const task = pickString(a, ["task", "title", "content"]);
      const op = String(a.op || a.action || "").toLowerCase();
      if (task && (op === "done" || op === "complete" || op === "completed")) return { lead: "Finished “" + firstLine(task, 60) + "”" };
      if (task && (op === "start" || op === "in_progress")) return { lead: "Started “" + firstLine(task, 60) + "”" };
      return { lead: "Updated the task list" };
    }
    case "script":
      return { lead: intent || (done ? "Ran a short script" : "Running a short script") };
    case "commit": {
      const msg = pickString(a, ["message", "msg", "title"]);
      return msg ? { lead: done ? "Committed" : "Committing", code: firstLine(msg, 60) } : { lead: done ? "Made a commit" : "Making a commit" };
    }
    case "helper": {
      const what = pickString(a, ["description", "task", "prompt"]);
      return { lead: (done ? "Asked a helper to " : "Asking a helper to ") + (what ? firstLine(what, 60).replace(/^[A-Z]/, (c) => c.toLowerCase()) : "help") };
    }
    case "ask":
      return { lead: "Asked you a question" };
    default:
      if (intent) return { lead: intent };
      return { lead: (done ? "Used " : "Using ") + humanToolName(item.toolName) };
  }
}

function contentText(value) {
  if (Array.isArray(value)) {
    const texts = value
      .map((part) => typeof part === "string" ? part : part?.text ?? part?.content?.text)
      .filter((text) => typeof text === "string")
      .filter(Boolean);
    if (texts.length) return texts.join("\n");
  }
  return "";
}

// Turns any tool result into plain text or a small list; never raw JSON unless nothing else fits.
function outputNode(result) {
  if (result === undefined || result === null || result === "") return null;
  let text = "";
  if (typeof result === "string") text = result;
  else if (typeof result === "number" || typeof result === "boolean") text = String(result);
  else if (Array.isArray(result)) text = contentText(result) || result.map((r) => (typeof r === "string" ? r : "")).filter(Boolean).join("\n");
  else if (typeof result === "object") {
    text = contentText(result.content) || pickString(result, ["text", "output", "stdout", "message", "result"]);
    if (!text) {
      const pairs = [];
      for (const [k, v] of Object.entries(result)) {
        if (v === null || v === undefined || typeof v === "object") continue;
        pairs.push([humanToolName(k).replace(/^./, (c) => c.toUpperCase()), String(v)]);
      }
      if (pairs.length) return kv(pairs);
      try {
        text = JSON.stringify(result, null, 2);
      } catch (_err) {
        text = String(result);
      }
    }
  }
  if (!text.trim()) return null;
  let note = null;
  if (text.length > OUTPUT_MAX_CHARS) {
    text = text.slice(-OUTPUT_MAX_CHARS);
    note = el("p", { class: "work-tool-note", text: "Showing the end of a long output." });
  }
  return el("div", null, note, el("pre", { class: "work-code-pre", text }));
}

function argsListNode(args) {
  if (args === null || args === undefined) return null;
  if (typeof args === "string") return args.trim() ? el("pre", { class: "work-code-pre", text: args }) : null;
  const pairs = [];
  for (const [k, v] of Object.entries(argsObject(args))) {
    if (v === null || v === undefined || v === "") continue;
    let shown = "";
    if (typeof v === "string") shown = v;
    else if (typeof v === "number" || typeof v === "boolean") shown = String(v);
    else if (Array.isArray(v) && v.every((x) => typeof x === "string")) shown = v.join("\n");
    else continue;
    pairs.push([humanToolName(k).replace(/^./, (c) => c.toUpperCase()), el("span", { class: "work-kv-value", text: shown })]);
  }
  return pairs.length ? kv(pairs) : null;
}

function toolBodyNodes(item) {
  const a = argsObject(item.args);
  const kind = toolKind(item.toolName);
  const nodes = [];
  if (kind === "command") {
    const cmd = pickString(a, ["command", "cmd", "script"]) || (typeof item.args === "string" ? item.args : "");
    if (cmd) nodes.push(el("pre", { class: "work-code-pre work-code-cmd", text: "$ " + cmd }));
  } else if (kind === "edit") {
    const input = typeof a.input === "string" ? a.input : "";
    const oldText = pickString(a, ["old_text", "old_string", "old"]);
    const newText = pickString(a, ["new_text", "new_string", "new"]);
    const patch = pickString(a, ["patch", "diff"]);
    let diff = "";
    if (input) diff = input.replace(/^\s*\[[^\]\n]*\]\s*\n?/, "");
    else if (patch) diff = patch;
    else if (oldText || newText) {
      diff =
        oldText.split("\n").map((l) => "- " + l).join("\n") +
        "\n" +
        newText.split("\n").map((l) => "+ " + l).join("\n");
    }
    if (diff.trim()) nodes.push(el("pre", { class: "work-code-pre work-code-diff", text: diff }));
  } else if (kind === "write") {
    const content = pickString(a, ["content", "text", "data"]);
    if (content) {
      const lines = content.split("\n");
      const shown = lines.length > 40 ? lines.slice(0, 40).join("\n") + "\n…" : content;
      nodes.push(el("pre", { class: "work-code-pre", text: shown }));
    }
  } else if (!["read", "todo", "list", "search", "fetch", "websearch"].includes(kind)) {
    const list = argsListNode(item.args);
    if (list) nodes.push(list);
  }
  if (item.done) {
    const out = outputNode(item.result);
    if (out) nodes.push(out);
  } else {
    if (item.partial) nodes.push(outputNode(item.partial));
    if (item.unconfirmed || !item.partial) {
      nodes.push(el("p", { class: "work-tool-note", text: item.unconfirmed ? "No result was reported." : "Still running…" }));
    }
  }
  return nodes;
}

function toolLineNode(desc) {
  return el(
    "span",
    { class: "work-tool-line" },
    desc.lead,
    desc.code ? " " : null,
    desc.code ? el("code", { class: "work-tool-code", text: desc.code }) : null,
  );
}

function toolStateText(item) {
  return item.unconfirmed ? "No result" : !item.done ? "Running" : item.isError ? "Failed" : "Done";
}

function buildDisclosure(key, summaryChildren, bodyNodes, attrs = {}) {
  const hasBody = bodyNodes.length > 0;
  if (!hasBody) {
    return el("div", { class: "work-tool work-tool-static", attrs }, el("div", { class: "work-tool-summary" }, summaryChildren));
  }
  return el(
    "details",
    {
      class: "work-tool",
      open: state.openDetails.has(key),
      attrs: { ...attrs, "data-detail-key": key },
      on: {
        toggle: (ev) => {
          if (!ev.target.isConnected) return;
          if (ev.target.open) state.openDetails.add(key);
          else state.openDetails.delete(key);
        },
      },
    },
    el("summary", { class: "work-tool-summary" }, summaryChildren, el("span", { class: "work-tool-chev", attrs: { "aria-hidden": "true" } })),
    el("div", { class: "work-tool-body" }, bodyNodes),
  );
}

function buildToolRow(item) {
  const stateKey = item.unconfirmed ? "unknown" : !item.done ? "running" : item.isError ? "error" : "ok";
  const summaryChildren = [
    el("span", { class: "work-tool-dot", attrs: { "aria-hidden": "true", "data-state": stateKey } }),
    toolLineNode(describeTool(item)),
    el("span", { class: "sr-only", text: " (" + toolStateText(item) + ")" }),
    item.isError ? el("span", { class: "work-tool-failed", text: "Failed" }) : null,
    item.unconfirmed ? el("span", { class: "work-tool-note", text: "No result" }) : null,
  ];
  const body = toolKind(item.toolName) === "todo" && item.done && !item.isError ? [] : toolBodyNodes(item);
  return buildDisclosure(item.key, summaryChildren, body, {
    "data-tool-call-id": item.callId,
    "data-tool-error": item.isError ? "true" : "false",
    "data-tool-state": stateKey,
    "data-tool-kind": toolKind(item.toolName),
  });
}

function buildReadGroupRow(items) {
  const key = "reads-" + items[0].callId;
  const summaryChildren = [
    el("span", { class: "work-tool-dot", attrs: { "aria-hidden": "true", "data-state": "ok" } }),
    el("span", { class: "work-tool-line", text: "Read " + plural(items.length, "file", "files") }),
  ];
  const list = el("ul", { class: "work-read-list" });
  for (const it of items) {
    list.append(el("li", { class: "mono", text: toolPath(it.args) || humanToolName(it.toolName) }));
  }
  return buildDisclosure(key, summaryChildren, [list], {
    "data-tool-call-id": items[0].callId,
    "data-tool-error": "false",
    "data-tool-state": "ok",
    "data-tool-kind": "read-group",
  });
}

function autoNoun(tool) {
  const kind = toolKind(tool);
  if (kind === "command" || kind === "script") return ["command", "commands"];
  if (kind === "edit" || kind === "write") return ["file change", "file changes"];
  if (kind === "commit") return ["commit", "commits"];
  return ["step", "steps"];
}

function autoApprovalText(tools) {
  const counts = new Map();
  const order = [];
  for (const t of tools) {
    const [one, many] = autoNoun(t);
    if (!counts.has(one)) {
      counts.set(one, { n: 0, many });
      order.push(one);
    }
    counts.get(one).n += 1;
  }
  const words = order.map((one) => {
    const c = counts.get(one);
    return plural(c.n, one, c.many);
  });
  return "Approved automatically: " + joinWords(words) + ".";
}

function buildActivity(block) {
  const box = el("div", { class: "work-activity", attrs: { "data-work-activity": "true" } });
  let readRun = [];
  const flushReads = () => {
    if (!readRun.length) return;
    box.append(readRun.length === 1 ? buildToolRow(readRun[0]) : buildReadGroupRow(readRun));
    readRun = [];
  };
  for (const item of block.items) {
    if (toolKind(item.toolName) === "read" && item.done && !item.isError) {
      readRun.push(item);
      continue;
    }
    flushReads();
    box.append(buildToolRow(item));
  }
  flushReads();
  const nodes = [];
  if (box.childNodes.length) nodes.push(box);
  if (block.autos.length) {
    nodes.push(el("p", { class: "work-auto-note", attrs: { "data-work-auto-approved": String(block.autos.length) }, text: autoApprovalText(block.autos) }));
  }
  return nodes;
}

// ---------------------------------------------------------------------------
// Timeline: blocks from events
// ---------------------------------------------------------------------------

function buildTimelineBlocks(events, session) {
  const blocks = [];
  const toolByCallId = new Map();
  const approvalInfo = new Map();
  const questionInfo = new Map();
  let activity = null;
  let prevStatus = "";

  const finishTools = () => {
    for (const item of toolByCallId.values()) item.unconfirmed = true;
    toolByCallId.clear();
    closeActivity();
  };
  const closeActivity = () => {
    activity = null;
  };
  const ensureActivity = (seq) => {
    if (!activity) {
      activity = { type: "activity", key: "act-" + seq, items: [], autos: [] };
      blocks.push(activity);
    }
    return activity;
  };
  const push = (block) => {
    closeActivity();
    blocks.push(block);
  };

  for (const ev of events) {
    const kind = ev.kind || "";
    const p = ev.payload && typeof ev.payload === "object" ? ev.payload : {};
    const seq = Number(ev.seq) || 0;
    const prev = blocks.length ? blocks[blocks.length - 1] : null;

    if (kind === "user_message") {
      push({ type: "user", key: "user-" + seq, mode: p.mode || "send", message: p.message || "" });
    } else if (kind === "thinking_text") {
      const text = typeof p.text === "string" ? p.text : "";
      if (text.trim()) push({ type: "thinking", key: "thinking-" + seq, text, live: false });
    } else if (kind === "thinking_delta") {
      const delta = typeof p.delta === "string" ? p.delta : "";
      if (!delta) continue;
      if (prev && prev.type === "thinking" && prev.live && (!p.message_id || prev.messageId === p.message_id)) {
        prev.text += delta;
      } else {
        push({ type: "thinking", key: "thinking-" + seq, messageId: p.message_id || "", text: delta, live: true });
      }
    } else if (kind === "assistant_text") {
      const text = typeof p.text === "string" ? p.text : "";
      if (text.trim()) push({ type: "assistant", key: "assistant-" + seq, text, streaming: false });
    } else if (kind === "text_delta") {
      const delta = typeof p.delta === "string" ? p.delta : "";
      if (!delta) continue;
      if (prev && prev.type === "assistant" && prev.streaming && (!p.message_id || prev.messageId === p.message_id)) {
        prev.text += delta;
      } else {
        push({ type: "assistant", key: "assistant-" + seq, messageId: p.message_id || "", text: delta, streaming: true });
      }
    } else if (kind === "tool_start" || kind === "tool_update" || kind === "tool_end") {
      const callId = String(p.tool_call_id || "seq-" + seq);
      let item = toolByCallId.get(callId);
      // The first event in a tail may already be a partial or final output.
      if (!item || kind === "tool_start") {
        item = {
          key: "tool-" + callId,
          callId,
          toolName: p.tool_name || "tool",
          args: p.args,
          intent: p.intent || "",
        };
        toolByCallId.set(callId, item);
        ensureActivity(seq).items.push(item);
      }
      item.version = seq;
      if (kind === "tool_update") {
        // OMP sends snapshots. FreeHand sends ACP content blocks, including nested text.
        const value = p.partial_result;
        const text = typeof value === "string" ? value : contentText(value?.content || value)
          || pickString(value || {}, ["text", "output", "stdout", "message", "delta"]);
        if (text) item.partial = text;
      } else if (kind === "tool_end") {
        item.result = p.result;
        item.isError = Boolean(p.is_error);
        item.done = true;
        toolByCallId.delete(callId);
      }
    } else if (kind === "approval_request") {
      approvalInfo.set(String(p.request_id || ""), p);
    } else if (kind === "question") {
      questionInfo.set(String(p.request_id || ""), p);
    } else if (kind === "status") {
      const st = String(p.state || "").toLowerCase();
      const relay = handoff(p);
      if (relay) {
        push({ type: "relay", key: "relay-" + seq, relay });
      } else if (st === "policy_auto_approved") {
        ensureActivity(seq).autos.push(p.tool_name || "");
      } else if (st === "approval_decided") {
        const info = approvalInfo.get(String(p.request_id || "")) || {};
        const what = info.summary || info.title || "a " + humanToolName(p.tool_name || info.tool_name) + " step";
        const decision = String(p.decision || "").toLowerCase();
        const text =
          decision === "deny"
            ? "You denied: " + what
            : decision === "allow_session"
              ? "You approved for this session: " + what
              : "You approved: " + what;
        push({ type: "milestone", key: "m-" + seq, text });
      } else if (st === "question_answered") {
        const q = questionInfo.get(String(p.request_id || "")) || {};
        const raw = String(p.text || "");
        const secret =
          Boolean(q.secret) ||
          (Array.isArray(q.fields) && q.fields.some((f) => f && f.kind === "password"));
        let text = "You answered the question.";
        if (/skipped|cancel/i.test(raw) || state.skippedQuestions.has(String(p.request_id || ""))) {
          text = "You skipped the question.";
        } else if (!secret && /^Answered: /.test(raw)) {
          text = "You answered: " + raw.slice("Answered: ".length);
        }
        push({ type: "milestone", key: "m-" + seq, text });
      } else if (st === "expired") {
        push({ type: "milestone", key: "m-" + seq, text: p.text || "Pending requests expired when Eva restarted." });
      } else if (st === "context_lost") {
        push({
          type: "milestone",
          key: "m-" + seq,
          note: st,
          text: p.text || "The agent could not find its earlier conversation, so it starts fresh.",
        });
      } else if (st === "handled_without_turn") {
        push({
          type: "milestone",
          key: "m-" + seq,
          note: st,
          text: p.text || "The agent handled this command without starting a turn.",
        });
      } else if (st === "interrupt_requested") {
        push({ type: "milestone", key: "m-" + seq, text: "Stop requested" });
      } else if (st === "model_selected" || st === "model_changed" || st === "thinking_level_changed") {
        const name = typeof p.model === "string" ? p.model : p.model?.id || p.model?.name;
        const level = p.effort || p.thinking_level;
        if (!name && !level) continue;
        // A single selection may emit a model event and a thinking event in
        // addition to Eva's verified readback. Keep just the latest selection.
        if (prev?.note === "selection") blocks.pop();
        const text = [name, level && formatEffortLabel(level) + " thinking"].filter(Boolean).join(" · ");
        push({ type: "milestone", key: "m-" + seq, note: "selection", text });
      } else if (["info", "warn", "warning", "error"].includes(st) && p.text) {
        const tone = st === "error" ? "danger" : st.startsWith("warn") ? "warn" : "";
        const fixed = String(p.text).startsWith("Compaction cannot create headroom");
        const text = fixed
          ? "OMP paused automatic summaries. For longer tasks, choose a larger context window or load fewer tools."
          : p.text;
        push({ type: "milestone", key: "m-" + seq, text, tone, detail: fixed ? p.text : "" });
      } else if (st === "command_output") {
        const out = String(p.text || "").replace(/\s+$/, "");
        if (out.trim()) push({ type: "output", key: "out-" + seq, text: out });
      }
    } else if (kind === "session_status") {
      const st = String(p.status || "").toLowerCase();
      if (["idle", "ended", "interrupted", "failed"].includes(st)) finishTools();
      if (st === "interrupted") {
        push({ type: "milestone", key: "m-" + seq, tone: "warn", text: "Eva restarted here, so the session stopped." });
      } else if (st === "failed" && p.last_error_code === OMP_PLUGIN_STOP) {
        if (prev?.type === "error" && prev.message === p.last_error) blocks.pop();
        push({ type: "milestone", key: "m-" + seq, tone: "warn", text: "Eva stopped this session because plugin access changed." });
      } else if (st === "failed") {
        push({ type: "milestone", key: "m-" + seq, tone: "danger", text: "The agent stopped unexpectedly." });
      } else if (st === "ended") {
        push({ type: "milestone", key: "m-" + seq, text: "Session ended." });
      } else if (st === "starting" && (prevStatus === "interrupted" || prevStatus === "failed")) {
        push({ type: "milestone", key: "m-" + seq, text: "Resumed." });
      }
      if (st) prevStatus = st;
    } else if (kind === "proof") {
      push({ type: "proof", key: "proof-" + seq, proof: { ...p, created_at: ev.created_at } });
    } else if (kind === "error") {
      push({ type: "error", key: "error-" + seq, message: p.message || "Something went wrong." });
    } else if (kind === "turn_end") {
      if (["aborted", "cancelled", "error"].includes(p.status)) finishTools();
      if (p.status === "aborted") {
        push({ type: "milestone", key: "m-" + seq, text: "You stopped this turn." });
      }
      for (let i = blocks.length - 1; i >= 0; i -= 1) {
        const b = blocks[i];
        if (b.type === "user") break;
        if ((b.type === "assistant" || b.type === "thinking") && (b.streaming || b.live)) {
          b.streaming = false;
          b.live = false;
        }
      }
    }
  }

  // The newest unfinished text is the message being typed while the agent works.
  const typing = Boolean(session && isLiveSession(session) && isSessionBusyStatus(session.status));
  if (!typing) finishTools();
  for (let i = blocks.length - 1; i >= 0; i -= 1) {
    const b = blocks[i];
    if (b.type === "user") break;
    if (b.type === "assistant" && b.streaming) {
      b.typing = typing;
      break;
    }
  }
  const active = [...toolByCallId.values()].pop();
  const current = active && describeTool(active);
  return { blocks, activeTool: current ? [current.lead, current.code].filter(Boolean).join(" ") : "" };
}

function buildUserBlock(block) {
  const modeText = block.mode === "steer" ? "Changed course" : block.mode === "queue" ? "Queued" : "";
  return el(
    "article",
    { class: "work-user-msg", attrs: { "data-event-kind": "user_message" } },
    modeText ? el("div", { class: "work-msg-head", text: modeText }) : null,
    el("div", { class: "work-user-text", text: block.message }),
  );
}

function buildThinkingBlock(block) {
  return el(
    "details",
    {
      class: "work-thinking",
      open: state.openDetails.has(block.key),
      attrs: { "data-thinking-key": block.key, "data-detail-key": block.key },
      on: {
        toggle: (ev) => {
          if (!ev.target.isConnected) return;
          if (ev.target.open) state.openDetails.add(block.key);
          else state.openDetails.delete(block.key);
        },
      },
    },
    el(
      "summary",
      { class: "work-thinking-summary" },
      el("span", { text: block.live ? "Thinking…" : "Thinking" }),
      el("span", { class: "work-tool-chev", attrs: { "aria-hidden": "true" } }),
    ),
    el("div", { class: "work-thinking-body", text: block.text }),
  );
}

function buildAssistantBlock(block) {
  const mdWrap = el("div", { class: "md-body" });
  mdWrap.append(renderMarkdown(block.text));
  const article = el(
    "article",
    {
      class: "work-assistant-msg" + (block.typing ? " is-typing" : ""),
      attrs: { "data-event-kind": "assistant", "data-typing": block.typing ? "true" : "false" },
    },
    mdWrap,
  );
  if (block.typing) {
    article.append(
      el("span", { class: "work-typing", attrs: { "aria-hidden": "true" } }, el("span"), el("span"), el("span")),
      el("span", { class: "sr-only", text: "The agent is still writing." }),
    );
  }
  return article;
}

function renderEarlierControl() {
  const slots = state.sessionSlots;
  if (!slots) return;
  const key = [Boolean(state.session), state.hasMoreBefore, state.loadingEarlier, state.earlierError].join("/");
  if (slots.earlierKey === key) return;
  slots.earlierKey = key;
  clear(slots.earlierSlot);
  if (!state.session || !state.hasMoreBefore) return;
  slots.earlierSlot.append(
    el("button", {
      class: "btn sm work-earlier-btn",
      type: "button",
      disabled: state.loadingEarlier,
      text: state.loadingEarlier ? "Loading…" : "Show earlier",
      attrs: { "data-work-show-earlier": "true" },
      on: { click: () => loadEarlier() },
    }),
  );
  if (state.earlierError) {
    slots.earlierSlot.append(el("p", { class: "work-earlier-error", attrs: { role: "alert" }, text: state.earlierError }));
  }
}

function renderTimeline() {
  const slots = state.sessionSlots;
  if (!slots) return;
  renderEarlierControl();
  if (!slots.timelineRows.size) clear(slots.timelineSlot);

  if (state.sessionLoading && !state.session) {
    slots.timelineSlot.append(skeleton(4, "session"));
    return;
  }
  if (state.sessionError && !state.session) {
    slots.timelineSlot.append(
      notice("danger", state.sessionError, {
        title: "Could not load this session",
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

  const { blocks, activeTool } = buildTimelineBlocks(sortedEvents(), state.session);
  slots.activeTool = activeTool;
  const visible = blocks.filter((b) => b.type !== "activity" || b.items.length || b.autos.length);
  if (!visible.length) {
    slots.timelineRows.clear();
    slots.timelineSlot.replaceChildren();
    if (!isLiveSession(state.session) || sessionConnection().blocked) {
      slots.timelineSlot.append(empty("No messages yet."));
    }
    return;
  }

  // Keep earlier Markdown, focus, selection and expanded tools mounted as tokens arrive.
  const next = new Map();
  for (const block of visible) {
    // Events are immutable by sequence, except merged text. Never serialise large tool bodies.
    const signature = block.type === "activity"
      ? block.items.map((it) => it.version + (it.unconfirmed ? "?" : "")).join(",") + ":" + block.autos.length
      : block.type === "assistant" || block.type === "thinking"
        ? (block.typing || block.live ? "+" : "-") + block.text
        : block.text || "";
    const old = slots.timelineRows.get(block.key);
    if (old && old.signature === signature) next.set(block.key, old);
    else {
      // A token can arrive between a click and the asynchronous toggle event.
      for (const node of old?.nodes || []) {
        const details = node.matches("details") ? [node] : node.querySelectorAll("details[data-detail-key]");
        for (const detail of details) {
          if (detail.open) state.openDetails.add(detail.dataset.detailKey);
          else state.openDetails.delete(detail.dataset.detailKey);
        }
      }
      next.set(block.key, { signature, nodes: renderBlock(block) });
    }
  }
  for (const [key, row] of slots.timelineRows) {
    if (row !== next.get(key)) row.nodes.forEach((node) => node.remove());
  }
  let cursor = slots.timelineSlot.firstChild;
  for (const row of next.values()) {
    for (const node of row.nodes) {
      if (node === cursor) cursor = cursor.nextSibling;
      else slots.timelineSlot.insertBefore(node, cursor);
    }
  }
  slots.timelineRows = next;
}

function renderBlock(block) {
  const fragment = document.createDocumentFragment();
  if (block.type === "user") {
    fragment.append(buildUserBlock(block));
  } else if (block.type === "thinking") {
    fragment.append(buildThinkingBlock(block));
  } else if (block.type === "assistant") {
    fragment.append(buildAssistantBlock(block));
  } else if (block.type === "activity") {
    fragment.append(...buildActivity(block));
  } else if (block.type === "proof") {
    fragment.append(buildProofCard(block.proof));
  } else if (block.type === "error") {
    fragment.append(notice("danger", block.message));
  } else if (block.type === "relay") {
    fragment.append(relayCard(block.relay));
  } else if (block.type === "milestone") {
    if (block.detail) {
      fragment.append(el("details", { class: "work-milestone", attrs: { "data-tone": block.tone } },
        el("summary", { text: block.text }), el("p", { class: "hint", text: block.detail })));
    } else fragment.append(
      el("p", {
        class: "work-milestone",
        attrs: { "data-tone": block.tone || "", "data-note": block.note || null },
        text: block.text,
      }),
    );
  } else if (block.type === "output") {
    // What a command such as /model printed: a quiet note, kept as it was written.
    fragment.append(el("pre", { class: "work-command-output", attrs: { "data-note": "command_output" }, text: block.text }));
  }
  return Array.from(fragment.childNodes);
}

// ---------------------------------------------------------------------------
// Header, banners, cards
// ---------------------------------------------------------------------------

function sessionPrimaryLabel(s) {
  if (!s?.model_override) return "";
  return [s.model_override, s.model_effort && formatEffortLabel(s.model_effort)].filter(Boolean).join(" · ");
}

function renderSessionHeader() {
  const slots = state.sessionSlots;
  if (!slots) return;
  const s = state.session;

  slots.titleEl.textContent = s
    ? sessionTitle(s, sortedEvents())
    : state.sessionError
      ? "Session unavailable"
      : "Loading session…";
  if (s && s.title) slots.titleEl.title = s.title;

  clear(slots.metaSlot);
  slots.destination.textContent = "";
  if (s) {
    const st = sessionStatus(s, slots.connections ?? state.presets);
    slots.metaSlot.append(
      el(
        "span",
        { class: "work-status-pill", attrs: { "data-tone": st.chipKind || "idle", "data-status": st.key } },
        mark(st.markState),
        el("span", { text: st.label }),
      ),
    );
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
    const agent = sessionAgentLabel(s);
    const account = s.model_connection ? sessionConnection().label : "";
    const preset = s.preset && !(account && s.preset === "default") ? workPresetLabel(s) : "";
    const scope = [sessionAccess(s), s.sandbox_enabled ? "Sandboxed" : "Host"].join(" · ");
    const target = [agent, account || sessionPrimaryLabel(s) || (s.preset !== "default" && preset), s.project_name].filter(Boolean).join(" · ");
    // The composer may remain visible after the session heading scrolls away.
    slots.destination.textContent = target;
    slots.destination.title = [target, scope].filter(Boolean).join(" · ");
    slots.metaSlot.append(
      el("span", { class: "work-session-agent" },
        el("strong", { text: agent }),
        preset ? " " + preset : "",
        s.model_override ? " · " + sessionPrimaryLabel(s) : "",
        account ? [" · ", manageAccountsLink(account)] : null),
      el("span", { class: "work-session-scope", text: scope }),
      watchLink(s),
    );
    if (state.reconnecting) slots.metaSlot.append(chip("Reconnecting…", "warn"));
  }

  const live = isLiveSession(s);
  const ended = !s || s.status === "ended";
  const busy = Boolean(s && live && isSessionBusyStatus(s.status));
  const canInterrupt = Boolean(s && (!s.capabilities || s.capabilities.interrupt !== false) && busy);
  slots.interruptBtn.hidden = !canInterrupt && state.headerActionBusy !== "interrupt";
  slots.interruptBtn.disabled = Boolean(state.headerActionBusy);
  slots.interruptBtn.textContent = state.headerActionBusy === "interrupt" ? "Stopping…" : "Stop turn";
  slots.endBtn.hidden = ended;
  slots.endBtn.disabled = Boolean(state.headerActionBusy);
  slots.endBtn.textContent = state.headerActionBusy === "end" ? "Ending…" : "End session";

  clear(slots.headErrorSlot);
  if (state.headerError) slots.headErrorSlot.append(notice("danger", state.headerError));
  renderSessionBanner();
  syncDrawerState();
}

function sessionConnection() {
  const slots = state.sessionSlots;
  const session = state.session;
  if (followsNativeOrder(session?.harness, session?.preset)) {
    if (slots?.connections === undefined) return { blocked: true, reason: "" };
    if (needsNativeModel(session.harness, session.preset, slots.connections ?? state.presets)) {
      return { blocked: true, needsModel: true, reason: "Connect a model to keep working in this session." };
    }
  }
  const info = workConnectionInfo(slots?.connections, session?.harness, session?.model_connection, session?.trust_mode);
  if (info.blocked && slots?.connections === undefined) {
    info.label = "Checking account…";
    info.reason = "";
  }
  return info;
}

// Re-read metadata before sending or resuming. Never switch to a different
// account if this one has been removed in another tab.
async function refreshSessionConnection(slots) {
  const request = {};
  slots.connectionRequest = request;
  const report = await fetchModelConnections().catch(() => null);
  if (state.sessionSlots !== slots || state.mode !== "session" || slots.connectionRequest !== request) return false;
  // An account notice can arrive after the initial scroll and push the draft offscreen.
  const atTail = isNearBottom();
  if (report || !slots.connections || !followsNativeOrder(state.session?.harness, state.session?.preset)) {
    slots.connections = report;
  }
  renderSessionHeader();
  if (followsNativeOrder(state.session?.harness, state.session?.preset)) renderTimeline();
  renderSidePane();
  syncComposerButtons();
  if (atTail) scrollToBottom();
  return true;
}

// A final check in the agent can change the sign-in after the inventory
// preflight. Keep both actions busy until the updated account is visible.
async function refreshRejectedSignIn(slots, err) {
  if (state.sessionSlots !== slots || !isSignIn(state.session?.model_connection) ||
      !["driver_start_failed", "model_unavailable"].includes(err?.code)) return false;
  return await refreshSessionConnection(slots) && sessionConnection().blocked;
}

function reviewNewSession(slots) {
  const s = state.session;
  if (state.sessionSlots !== slots || !s?.project_id || state.composerBusy || state.resumeBusy || slots.switching) return;
  prepareWorkLaunch(s.project_id, slots.composerInput.value, {
    fromSession: true,
    sourceProfile: {
      harness: s.harness, preset: s.preset, model_connection: s.model_connection,
      native_tools: s.native_tools, trust_mode: s.trust_mode, advisor: s.advisor, worktree: s.worktree,
    },
  });
  navigateTo("#/work?launch=review");
}

function reviewModelSwitch(slots, expected, target, thinking = null) {
  const id = state.sessionId;
  const provider = formatOmpProviderLabel(target.split("/")[0]);
  const effortOnly = expected === target && Boolean(thinking?.effort);
  const dialog = el("dialog", {
    class: "dialog work-dialog", attrs: { "aria-labelledby": "work-switch-title", "data-work-dialog": "switch" },
  });
  const apply = async () => {
    if (state.sessionSlots !== slots || slots.switching) return;
    slots.switching = true;
    state.composerError = "";
    dialog.close();
    syncComposerButtons();
    try {
      const result = await switchWorkSessionModel(id, expected, target, thinking);
      if (state.sessionSlots !== slots) return;
      if (result?.current !== target) throw new Error("Could not confirm the selected model.");
      if (thinking?.effort && result.effort !== thinking.effort) throw new Error("Could not confirm the thinking level.");
      state.session.model_override = target;
      state.session.model_effort = thinking?.effort || "";
      renderSessionHeader();
      renderSidePane();
      announce(effortOnly ? "Thinking level changed to " + formatEffortLabel(result.effort) : "Model changed to " + target);
    } catch (error) {
      if (state.sessionSlots !== slots) return;
      state.composerError = error?.message || "Could not switch models. Check the current model before sending.";
      refreshTailQuietly();
    } finally {
      if (state.sessionSlots === slots) {
        slots.switching = false;
        syncComposerButtons();
        slots.composerInput.focus({ preventScroll: true });
      }
    }
  };
  dialog.append(
    el("div", { class: "dialog-head" }, el("h2", { id: "work-switch-title", class: "dialog-title",
      text: effortOnly ? "Change thinking level?" : "Switch model?" })),
    el("div", { class: "dialog-body" },
      el("strong", { text: target }),
      el("p", { text: effortOnly
        ? formatEffortLabel(thinking.expected_effort) + " → " + formatEffortLabel(thinking.effort) + " for this session. Session approvals reset."
        : "Your next turn shares this conversation with " + provider + ". Only the main model changes. Session approvals reset." }),
      el("div", { class: "work-dialog-actions" },
        el("button", { class: "btn quiet", type: "button", text: "Cancel", on: { click: () => dialog.close() } }),
        el("button", { class: "btn primary", type: "button", text: effortOnly ? "Change level" : "Switch model", on: { click: apply } }))));
  mountDialog(dialog);
}

// Fetch the live process's catalog on demand. A saved API or vendor account
// stays pinned, and changing the whole agent always starts a separate thread.
function syncSessionModel(slots, s) {
  const eligible = s?.harness === "omp" && !s.model_connection && s.status === "idle" &&
    isLiveSession(s) && !state.queue.length && !state.pendingQuestions.length && !state.pendingApprovals.length;
  const canStart = Boolean(s?.project_id);
  const disabled = Boolean(state.composerBusy || state.resumeBusy || slots.switching);
  const supportsThinking = state.presets?.omp_primary === true;
  const key = JSON.stringify([s?.id, eligible, canStart, disabled, s?.model_override, s?.model_effort, slots.switching, supportsThinking]);
  if (slots.modelKey === key) return;
  slots.modelKey = key;
  const slot = slots.modelSlot;
  clear(slot);
  if (!eligible) {
    if (canStart && isLiveSession(s)) slot.append(el("button", {
      class: "btn sm quiet", type: "button", text: "New session…", disabled,
      title: "Choose an agent or preset in this project. Only your draft carries over.",
      on: { click: () => reviewNewSession(slots) },
    }));
    return;
  }
  const label = slots.switching ? "Switching…" : shortModelDisplay(s.model_override) || "Switch model";
  const launch = canStart ? [{ value: "new", label: "New session…", subtitle: "Change agent or preset. Only your draft carries over." }] : [];
  let current = "";
  let observed = null;
  let request = 0;
  const control = customSelect({
    id: "work-session-model", ariaLabel: "Switch session model", disabled, compact: true, dropUp: true,
    searchable: true, filterGroups: true, searchThreshold: 1, wideMenu: true,
    options: [{ value: "", label }],
    onOpen: async () => {
      const token = ++request;
      current = "";
      control.setOptions([{ value: "", label: "Loading models…", shortLabel: label, disabled: true }, ...launch], "");
      try {
        const data = await fetchWorkSessionModels(s.id, supportsThinking);
        if (!control.isConnected || token !== request) return;
        if (!data?.current || !Array.isArray(data.models)) throw new Error();
        current = data.current;
        if (data.tools_pinned) {
          control.setOptions([{ value: current, label: current, shortLabel: shortModelDisplay(current),
            subtitle: "Project tools are pinned to this model. Start a new session to change it." }, ...launch], current);
          return;
        }
        observed = typeof data.effort === "string" ? { expected_effort: data.effort, effort: "" } : null;
        const catalog = data.models.map(selector => ({ selector }));
        const rows = ompModelOptions(catalog, shortModelDisplay, new Set([current]));
        // A preset can change multiple roles. Offer its main model here and
        // leave application of the complete preset to the launcher.
        const aliases = new Map();
        for (const preset of presetsForHarness("omp")) {
          if (!preset.model || !preset.name || preset.name === "default" || preset.ready === false) continue;
          const model = splitOmpModelSelector(preset.model, catalog).base;
          if (!aliases.has(model)) aliases.set(model, []);
          aliases.get(model).push(preset.name);
        }
        for (const row of rows) {
          if (aliases.has(row.value)) row.subtitle = "Main model for " + aliases.get(row.value).join(", ");
        }
        control.setOptions([
          { value: current, label: current, shortLabel: shortModelDisplay(current) },
          ...launch, ...rows,
        ], current);
      } catch (error) {
        if (!control.isConnected || token !== request) return;
        control.setOptions([{ value: "", label: "Models unavailable", shortLabel: label, disabled: true,
          subtitle: error?.message || "Open the picker again to retry." }, ...launch], "");
      }
    },
    onChange: value => {
      control.setValue(current);
      if (value === "new") reviewNewSession(slots);
      else if (current && value && value !== current && control.isConnected) reviewModelSwitch(slots, current, value, observed);
    },
  });
  slot.append(control);
  if (supportsThinking) slot.append(sessionThinkingControl(slots, s, disabled));
}

// Query OMP when the menu opens. A preset can change on disk while this
// conversation is still using the previous model or thinking level.
function sessionThinkingControl(slots, s, disabled) {
  const label = s.model_effort ? formatEffortLabel(s.model_effort) : "Thinking";
  let request = 0;
  let selection = null;
  const control = customSelect({
    id: "work-session-thinking", ariaLabel: "Thinking level for this session", compact: true, dropUp: true, disabled,
    options: [{ value: "", label }],
    onOpen: async () => {
      selection = null;
      const token = ++request;
      control.setOptions([{ value: "", label: "Checking OMP…", shortLabel: label, disabled: true }], "");
      try {
        const data = await fetchWorkSessionModels(s.id, true);
        if (!control.isConnected || token !== request) return;
        if (!data?.current || typeof data.effort !== "string") throw new Error("Could not check the current level.");
        const levels = ompAvailableModels().find(m => m.selector === data.current)?.thinking;
        if (!levels?.length) throw new Error("No levels listed for this model.");
        selection = data;
        control.setOptions([...new Set([data.effort, ...levels])].map(value => ({
          value, label: formatEffortLabel(value), subtitle: value === data.effort ? "Current" : "",
        })), data.effort);
      } catch (error) {
        if (!control.isConnected || token !== request) return;
        control.setOptions([{ value: "", label: "Thinking unavailable", shortLabel: label, disabled: true,
          subtitle: error?.message || "Open the picker again to retry." }], "");
      }
    },
    onChange: effort => {
      if (!selection || !control.isConnected || !effort || effort === selection.effort) return;
      control.setValue(selection.effort);
      reviewModelSwitch(slots, selection.current, selection.current, { expected_effort: selection.effort, effort });
    },
  });
  return control;
}

function renderSessionBanner() {
  const slots = state.sessionSlots;
  if (!slots) return;
  clear(slots.bannerSlot);
  clear(slots.nextSlot);
  const s = state.session;
  if (!s) return;
  const key = statusInfo(s.status).key;
  const info = sessionConnection();
  const canReview = Boolean(s.project_id && !state.composerBusy && !state.resumeBusy);
  function reviewButton() {
    return el("button", {
      class: "btn sm", type: "button", text: "Review new session",
      attrs: { "data-connection-review": "true" },
      on: { click: () => reviewNewSession(slots) },
    });
  }
  if (key === "ended") {
    const draft = slots.composerInput.value.trim();
    slots.nextSlot.append(
      el("p", { text: draft && canReview
        ? "Read-only. A new session starts with just your unsent draft."
        : "Read-only. A new session starts without this conversation." }),
      canReview ? reviewButton() : el("a", { class: "btn sm", href: "#/work", text: "Back to Work" }),
    );
    return;
  }
  if (isSignIn(s.model_connection) && (info.blocked || key === "failed" || key === "interrupted")) {
    if (info.blocked && !info.reason) return;
    const stopped = key === "failed" || key === "interrupted";
    const resumable = isResumable(s);
    const actions = [];
    if (resumable) actions.push(el("button", {
      class: "btn sm primary", type: "button", disabled: info.blocked || state.resumeBusy || state.composerBusy,
      text: state.resumeBusy || state.composerBusy ? "Resuming…" : "Resume",
      attrs: { "data-session-resume": "true" }, on: { click: handleResumeSession },
    }));
    if (info.blocked) actions.push(el("button", {
      class: "btn sm", type: "button", text: "Refresh", on: { click: () => refreshSessionConnection(slots) },
    }));
    if (canReview) actions.push(reviewButton());
    actions.push(manageAccountsLink("Models"));
    const text = [
      key === "failed" && s.last_error, info.reason,
      stopped && !resumable && "This conversation cannot resume.",
      resumable && !info.blocked && "Resume keeps this sign-in. Check completed steps first.",
      canReview && "Only your draft goes to a new session.",
    ].filter(Boolean).join(" ");
    const title = info.blocked ? "Check the selected sign-in" :
      key === "interrupted" ? "Eva restarted" : resumable ? "Review before resuming" : "Session stopped";
    const box = notice(key === "failed" ? "danger" : "warn", text, { title, actions });
    box.classList.add("work-account-status");
    if (stopped) box.setAttribute("data-banner-kind", key);
    if (state.resumeError && !info.blocked) box.append(el("p", { class: "work-banner-error", text: state.resumeError }));
    slots.bannerSlot.append(box);
    return;
  }
  if (info.blocked && info.reason) {
    const next = info.needsModel ? " Your draft stays here." :
      canReview ? " A new session starts with just your unsent draft in this project." : "";
    slots.bannerSlot.append(notice("warn", info.reason + next, {
      title: info.needsModel ? "Eva Native needs a model" : "Model connection unavailable",
      actions: [
        manageAccountsLink(info.needsModel ? "Connect a model" : undefined),
        el("button", {
          class: "btn sm", type: "button", text: "Refresh",
          on: { click: () => refreshSessionConnection(slots) },
        }),
        canReview ? reviewButton() : null,
      ],
    }));
  }
  if (key !== "interrupted" && key !== "failed") return;
  const pluginStop = key === "failed" && s.last_error_code === OMP_PLUGIN_STOP;
  const resumable = isResumable(s);
  const actions = [];
  if (resumable) {
    actions.push(
      el("button", {
        class: "btn sm primary",
        type: "button",
        disabled: info.blocked || state.resumeBusy || state.composerBusy,
        text: state.resumeBusy || (state.composerBusy && !isLiveSession(s)) ? "Resuming…" : "Resume",
        attrs: { "data-session-resume": "true" },
        on: { click: () => handleResumeSession() },
      }),
    );
  }
  let text;
  let title = "";
  if (s.model_connection && !info.blocked && !pluginStop) actions.push(manageAccountsLink("Manage connection"));
  if (s.harness === "freehand" && !resumable && missingWorkPreset(s.harness, s.preset)) {
    title = "Choose a FreeHand account";
    text = "Work can’t select the saved host preset. Start a new session with FreeHand default or a saved account.";
  } else if (key === "interrupted") {
    text = resumable
      ? "Eva restarted while this session was open. Resume to continue where it left off."
      : "Eva restarted while this session was open. This agent cannot pick up where it left off, so start a new session to keep working.";
  } else if (pluginStop) {
    title = "Plugin access changed";
    text = resumable
      ? "Resume keeps this conversation and model account without plugin tools."
      : "This session cannot resume.";
    text += " To use plugins, choose tools again in a new session.";
    if (canReview && !info.blocked) actions.push(reviewButton());
  } else {
    title = "The agent stopped";
    const reason = String(s.last_error || "").trim() || "The agent stopped unexpectedly.";
    if (s.model_connection) {
      text = reason;
      if (resumable && !info.blocked) text += " Resume keeps this account. Check completed steps before sending again.";
      if (!resumable) text += " This session cannot resume.";
      if (canReview && !info.blocked) {
        text += " To change accounts, review a new session with just your unsent draft.";
        actions.push(reviewButton());
      }
      if (info.tools) text += " " + info.tools;
    } else {
      text = resumable
        ? reason + " Resume to try again from where it stopped."
        : reason + " It cannot be resumed, so start a new session to keep working.";
    }
  }
  const box = notice(key === "failed" && !pluginStop ? "danger" : "warn", text, { title, actions });
  box.setAttribute("data-banner-kind", key);
  if (state.resumeError) box.append(el("p", { class: "work-banner-error", text: state.resumeError }));
  slots.bannerSlot.append(box);
}

function approvalCommand(a) {
  if (typeof a.command === "string" && a.command.trim()) return a.command;
  if (a.path) return "";
  const detail = String(a.detail || "");
  if (/^Command:\s*\n?/i.test(detail)) return detail.replace(/^Command:\s*\n?/i, "");
  return "";
}

function buildCommandBlock(reqId, command) {
  const lines = command.replace(/\s+$/, "").split("\n");
  const long = lines.length > COMMAND_PREVIEW_LINES + 1 || command.length > COMMAND_PREVIEW_CHARS;
  const expanded = state.expandedCommands.has(reqId);
  let shown = command;
  if (long && !expanded) {
    shown =
      lines.length > COMMAND_PREVIEW_LINES + 1
        ? lines.slice(0, COMMAND_PREVIEW_LINES).join("\n")
        : command.slice(0, COMMAND_PREVIEW_CHARS - 40);
    shown = shown.replace(/\s+$/, "") + "\n…";
  }
  const wrap = el(
    "div",
    { class: "work-approval-cmd-wrap" },
    el("pre", {
      class: "work-approval-cmd",
      text: shown,
      attrs: { "data-approval-command": reqId, "data-collapsed": long && !expanded ? "true" : "false" },
    }),
  );
  if (long) {
    wrap.append(
      el("button", {
        class: "btn link sm work-show-all",
        type: "button",
        text: expanded ? "Show less" : lines.length > 1 ? "Show all " + lines.length + " lines" : "Show all",
        attrs: { "aria-expanded": expanded ? "true" : "false", "data-approval-show-all": reqId },
        on: {
          click: () => {
            if (state.expandedCommands.has(reqId)) state.expandedCommands.delete(reqId);
            else state.expandedCommands.add(reqId);
            renderPendingCards({ force: true });
            const again = state.sessionSlots && state.sessionSlots.pendingSlot.querySelector('[data-approval-show-all="' + cssEscape(reqId) + '"]');
            if (again) {
              again.focus({ preventScroll: true });
              (again.closest(".work-approval-card") || again).scrollIntoView({ block: "nearest" });
            }
          },
        },
      }),
    );
  }
  return wrap;
}

// Request the proposed text only while reviewing a live Native change.
// A replay contains the filename and decision, never the proposed contents.
function nativeChangeReview(approval) {
  const box = el("details", { class: "work-change-review" });
  const preview = el("pre", { class: "work-approval-cmd", tabIndex: 0 });
  const sessionId = state.sessionId;
  let fetching = false;
  box.append(el("summary", { text: "Review change" }), preview);
  box.addEventListener("toggle", async () => {
    if (!box.open || fetching) return;
    if (approval.detail && approval.detail !== approval.summary) {
      preview.textContent = approval.detail;
      return;
    }
    fetching = true;
    preview.textContent = "Loading change…";
    try {
      const current = await fetchWorkSession(sessionId, { after: state.lastSeq });
      if (!box.isConnected || state.sessionId !== sessionId) return;
      const match = current.pending_approvals?.find(a => a.request_id === approval.request_id);
      preview.textContent = match?.detail || "This request is no longer waiting.";
    } catch {
      preview.textContent = "Couldn’t load the change. Close and reopen this preview to retry.";
    } finally {
      fetching = false;
    }
  });
  return box;
}

function buildApprovalCard(approval, { isPrimaryAction = false } = {}) {
  const reqId = approval.request_id;
  const busy = Boolean(state.approvalBusy.get(reqId));
  const errText = state.approvalError.get(reqId) || "";
  const irreversible = Boolean(approval.irreversible);
  const confirming = state.approvalConfirm.has(reqId);
  const headline = String(approval.summary || approval.title || "The agent wants to continue");
  const headId = "work-approval-" + safeId(reqId);
  const contextId = headId + "-context";

  const card = el("section", {
    class: "work-approval-card",
    tabIndex: -1,
    attrs: {
      "aria-labelledby": headId,
      "aria-describedby": contextId,
      "aria-keyshortcuts": "Enter Escape",
      "data-approval-id": reqId,
      "data-irreversible": irreversible ? "true" : "false",
    },
    on: {
      keydown: (ev) => {
        if (busy || ev.defaultPrevented || ev.ctrlKey || ev.metaKey || ev.altKey) return;
        // Review moves focus here. A held key must not also decide the request.
        if ((ev.repeat || ev.isComposing) && (ev.key === "Enter" || ev.key === "Escape")) {
          ev.preventDefault();
          return;
        }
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

  const isOutsideFolder = Boolean(
    approval.outside_folder ||
      approval.reason === "read_outside" ||
      approval.session_allow_key === "read_outside" ||
      approval.session_allow_key === "write_outside",
  );
  // Keep the session identity separate from the tool's summary and command.
  const session = state.session;
  const origin = [session?.harness && harnessLabel(session.harness), session?.project_name || session?.project_id];
  card.append(
    el("p", {
      class: "work-card-eyebrow", id: contextId,
      attrs: { "data-tone": irreversible ? "danger" : "warn" },
    },
      el("span", { text: irreversible
        ? "Needs your OK · Cannot be undone"
        : isOutsideFolder
          ? "Needs your OK · Outside project folder"
          : "Needs your OK" }),
      el("bdi", { class: "work-approval-context", text: origin.filter(Boolean).join(" · ") }),
    ),
    el("h2", { class: "work-card-title", id: headId, text: headline }),
  );

  const command = approvalCommand(approval);
  if (command) {
    card.append(buildCommandBlock(reqId, command));
  } else if (approval.path) {
    if (!headline.endsWith(" " + approval.path) && headline !== approval.path) {
      card.append(el("p", { class: "work-approval-path mono", text: approval.path }));
    }
    if (session?.native_tools && ["edit_file", "write_file"].includes(approval.tool_name)) {
      card.append(nativeChangeReview(approval));
    }
  } else if (approval.detail && approval.detail !== headline) {
    card.append(el("p", { class: "work-approval-detail", text: approval.detail }));
  }
  if (approval.reason) {
    card.append(el("p", { class: "work-approval-reason", text: approval.reason }));
  }
  if (errText) card.append(notice("danger", errText));

  if (irreversible && confirming) {
    card.append(
      el(
        "div",
        { class: "work-approval-confirm", attrs: { "data-approval-confirm-step": reqId } },
        el("p", { text: "This cannot be undone. Approve it once?" }),
        el(
          "div",
          { class: "work-approval-actions" },
          el("button", {
            class: "btn sm danger",
            type: "button",
            disabled: busy,
            text: busy ? "Sending…" : "Yes, approve once",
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
    return card;
  }

  const allowBtn = el("button", {
    class: "btn sm" + (isPrimaryAction && !irreversible ? " primary" : ""),
    type: "button",
    disabled: busy,
    text: busy ? "Sending…" : irreversible ? "Approve…" : isOutsideFolder || session?.native_tools ? "Approve once" : "Approve",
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
  });
  // Current servers send null when this request can only be decided once.
  const canRemember = !irreversible && (approval.session_allow_key ||
    (!isOutsideFolder && !Object.prototype.hasOwnProperty.call(approval, "session_allow_key")));
  const allowSessionBtn = canRemember
    ? el("button", {
        class: "btn sm",
        type: "button",
        disabled: busy,
        text: isOutsideFolder ? "Allow for this session" : "Approve for this session",
        title: isOutsideFolder || approval.session_allow_key === "file"
          ? "Allow this tool on ordinary files in the same folder for this live session."
          : "Allow routine calls to this tool for this live session.",
        attrs: { "data-approval-action": "allow_session", "data-approval-id": reqId },
        on: { click: () => handleDecideApproval(reqId, "allow_session") },
      })
    : null;
  const denyBtn = el("button", {
    class: "btn sm quiet",
    type: "button",
    disabled: busy,
    text: isOutsideFolder ? "Skip" : "Deny",
    attrs: { "data-approval-action": "deny", "data-approval-id": reqId },
    on: { click: () => handleDecideApproval(reqId, "deny") },
  });
  card.append(el("div", { class: "work-approval-actions" }, allowBtn, allowSessionBtn, denyBtn));
  return card;
}

function questionText(q) {
  const text = String(q.text || q.message || "").trim();
  return text || "The agent has a question.";
}

function fieldDraft(reqId) {
  if (!state.questionDrafts.has(reqId)) state.questionDrafts.set(reqId, {});
  return state.questionDrafts.get(reqId);
}

function fieldInitial(reqId, field) {
  const draft = state.questionDrafts.get(reqId);
  if (draft && Object.prototype.hasOwnProperty.call(draft, field.name)) return draft[field.name];
  return field.value === undefined ? null : field.value;
}

function fieldOptions(field) {
  return (Array.isArray(field.options) ? field.options : [])
    .map((o) => (o && typeof o === "object" ? { value: String(o.value ?? o.label ?? ""), label: String(o.label ?? o.value ?? "") } : { value: String(o), label: String(o) }))
    .filter((o) => o.label || o.value);
}

function buildFormField(reqId, field, busy, headingId = "") {
  const name = String(field.name || "");
  const kind = String(field.kind || "text").toLowerCase();
  const baseId = "wq-" + safeId(reqId) + "-" + safeId(name);
  const required = Boolean(field.required);
  const label = String(field.label || name || "Answer");
  const initial = fieldInitial(reqId, field);
  const setDraft = (val) => {
    fieldDraft(reqId)[name] = val;
  };
  // A single prompt can name the card from inside its native label or legend.
  const prompt = headingId ? el("span", {
    class: "work-card-title", id: headingId, text: label, attrs: { role: "heading", "aria-level": "2" },
  }) : label;
  const labelChildren = [prompt, required ? el("span", { class: "work-q-required", text: " Required" }) : null];
  const wrap = el("div", { class: "work-q-field", attrs: { "data-field-name": name, "data-field-kind": kind } });
  const options = fieldOptions(field);

  if (kind === "radio" || (kind === "checkbox" && options.length)) {
    const isRadio = kind === "radio";
    const current = isRadio ? String(initial ?? "") : Array.isArray(initial) ? initial.map(String) : [];
    const fs = el("fieldset", { class: "work-q-choices", attrs: { "aria-required": required ? "true" : "false" } }, el("legend", { class: "work-q-label" }, labelChildren));
    options.forEach((opt, idx) => {
      const optId = baseId + "-" + idx;
      fs.append(
        el(
          "label",
          { class: "work-q-choice", htmlFor: optId },
          el("input", {
            type: isRadio ? "radio" : "checkbox",
            id: optId,
            name: baseId,
            value: opt.value,
            disabled: busy,
            checked: isRadio ? current === opt.value : current.includes(opt.value),
            on: {
              change: () => {
                if (isRadio) setDraft(opt.value);
                else {
                  const checked = Array.from(fs.querySelectorAll("input:checked")).map((n) => n.value);
                  setDraft(checked);
                }
              },
            },
          }),
          el("span", { text: opt.label || opt.value }),
        ),
      );
    });
    wrap.append(fs);
    return wrap;
  }

  if (kind === "checkbox") {
    wrap.append(
      el(
        "label",
        { class: "work-q-choice work-q-single-check", htmlFor: baseId },
        el("input", {
          type: "checkbox",
          id: baseId,
          disabled: busy,
          checked: initial === true || initial === "true" || initial === "on",
          on: { change: (ev) => setDraft(Boolean(ev.target.checked)) },
        }),
        el("span", null, labelChildren),
      ),
    );
    return wrap;
  }

  wrap.append(el("label", { class: "work-q-label", htmlFor: baseId }, labelChildren));
  let control;
  if (kind === "select") {
    const current = initial === null || initial === undefined ? "" : String(initial);
    control = el("select", {
      id: baseId,
      disabled: busy,
      required,
      on: { change: (ev) => setDraft(ev.target.value) },
    });
    if (!options.some((o) => o.value === current)) {
      control.append(el("option", { value: "", text: "Choose…", selected: true, disabled: required }));
    }
    for (const opt of options) {
      control.append(el("option", { value: opt.value, text: opt.label || opt.value, selected: opt.value === current }));
    }
  } else if (kind === "textarea") {
    control = el("textarea", {
      id: baseId,
      rows: 3,
      disabled: busy,
      required,
      value: initial === null || initial === undefined ? "" : String(initial),
      on: { input: (ev) => setDraft(ev.target.value) },
    });
  } else {
    const type = ["url", "email", "number", "password"].includes(kind) ? kind : "text";
    control = el("input", {
      id: baseId,
      type,
      disabled: busy,
      required,
      value: initial === null || initial === undefined ? "" : String(initial),
      attrs: {
        autocomplete: type === "password" ? "new-password" : "off",
        spellcheck: type === "text" ? null : "false",
        inputmode: type === "url" ? "url" : null,
      },
      on: { input: (ev) => setDraft(ev.target.value) },
    });
  }
  wrap.append(control);
  return wrap;
}

function collectFormData(form, fields) {
  const data = {};
  let missing = null;
  for (const field of fields) {
    const name = String(field.name || "");
    if (!name) continue;
    const kind = String(field.kind || "text").toLowerCase();
    const wrap = form.querySelector('[data-field-name="' + cssEscape(name) + '"]');
    if (!wrap) continue;
    let value;
    if (kind === "radio") {
      const picked = wrap.querySelector("input:checked");
      value = picked ? picked.value : "";
    } else if (kind === "checkbox") {
      const boxes = Array.from(wrap.querySelectorAll('input[type="checkbox"]'));
      value = fieldOptions(field).length ? boxes.filter((b) => b.checked).map((b) => b.value) : Boolean(boxes[0] && boxes[0].checked);
    } else {
      const control = wrap.querySelector("input, select, textarea");
      value = control ? control.value : "";
      if (kind !== "password" && typeof value === "string") value = value.trim();
    }
    data[name] = value;
    const isEmpty = value === "" || value === false || (Array.isArray(value) && !value.length);
    if (field.required && isEmpty && !missing) missing = { field, wrap };
  }
  return { data, missing };
}

function buildQuestionCard(q) {
  const reqId = q.request_id;
  const busy = Boolean(state.questionBusy.get(reqId));
  const errText = state.questionError.get(reqId) || "";
  const fields = Array.isArray(q.fields) ? q.fields.filter((f) => f && f.name) : [];
  const method = String(q.method || "").toLowerCase();
  // OMP ask supplies the labels joined by newlines when it has no separate
  // message. Drop only the exact list, preserving any additional instructions.
  const fieldList = fields.map(f => String(f.label || f.name).trim()).join("\n");
  const text = fields.length ? String(q.text || q.message || "").trim() : questionText(q);
  const [title, description] = [String(q.title || "").trim(), text]
    .filter((line, i, all) => line && line !== fieldList && all.indexOf(line) === i);
  const headId = "work-question-" + safeId(reqId);
  const options = (Array.isArray(q.options) ? q.options : [])
    .map((o) => (o && typeof o === "object" ? String(o.label || o.value || o.id || "") : String(o || "")))
    .filter((s) => s.trim());

  const card = el("section", {
    class: "work-question-card",
    attrs: {
      "aria-labelledby": headId,
      "data-question-id": reqId,
      "data-question-method": fields.length ? "form" : method || "input",
    },
  });
  if (!title && fields.length > 1) {
    card.append(el("h2", { class: "work-card-eyebrow", id: headId, attrs: { "data-tone": "accent" },
      text: fields.length + " questions" }));
  } else {
    card.append(el("p", { class: "work-card-eyebrow", attrs: { "data-tone": "accent" }, text: "Question" }));
    if (title) card.append(el("h2", { class: "work-card-title", id: headId, text: title }));
    if (description) card.append(el("p", { class: "work-question-text", text: description }));
  }

  const errorNode = el("div", { class: "work-question-error", attrs: { role: "alert" } });
  if (errText) errorNode.append(notice("danger", errText));
  const skipBtn = el("button", {
    class: "btn sm quiet",
    type: "button",
    disabled: busy,
    text: "Skip",
    attrs: { "data-question-skip": reqId },
    on: { click: () => handleAnswerQuestion(reqId, { cancelled: true }) },
  });

  if (fields.length) {
    const form = el("form", {
      class: "work-question-form",
      noValidate: true,
      on: {
        submit: (ev) => {
          ev.preventDefault();
          if (busy) return;
          const { data, missing } = collectFormData(form, fields);
          if (missing) {
            const label = missing.field.label || missing.field.name;
            state.questionError.set(reqId, "Fill in “" + label + "” first.");
            clear(errorNode);
            errorNode.append(notice("danger", "Fill in “" + label + "” first."));
            const control = missing.wrap.querySelector("input, select, textarea");
            if (control) {
              control.setAttribute("aria-invalid", "true");
              control.focus();
            }
            return;
          }
          handleAnswerQuestion(reqId, { data });
        },
      },
    });
    const headingId = !title && fields.length === 1 ? headId : "";
    for (const field of fields) form.append(buildFormField(reqId, field, busy, headingId));
    form.append(
      errorNode,
      el(
        "div",
        { class: "work-question-actions" },
        el("button", {
          class: "btn sm primary",
          type: "submit",
          disabled: busy,
          text: busy ? "Sending…" : "Send answer",
          attrs: { "data-question-submit": reqId },
        }),
        skipBtn,
      ),
    );
    card.append(form);
    return card;
  }

  if (method === "confirm" || method === "select" || options.length) {
    const choices = method === "confirm" && !options.length ? [{ label: "Yes", answer: "yes" }, { label: "No", answer: "no" }] : options.map((o) => ({ label: o, answer: method === "confirm" ? o.toLowerCase() : o }));
    const row = el("div", {
      class: "work-question-options",
      attrs: { role: "group", "aria-labelledby": headId, "aria-keyshortcuts": "1 2 3 4 5 6 7 8 9" },
      on: {
        keydown: (ev) => {
          if (busy || ev.ctrlKey || ev.metaKey || ev.altKey || !/^[1-9]$/.test(ev.key)) return;
          const btn = row.querySelectorAll("[data-question-option]")[Number(ev.key) - 1];
          if (btn) {
            ev.preventDefault();
            btn.click();
          }
        },
      },
    });
    choices.forEach((c, idx) => {
      row.append(
        el("button", {
          class: "btn work-question-option" + (idx === 0 && method === "confirm" ? " primary" : ""),
          type: "button",
          disabled: busy,
          text: c.label,
          attrs: { "data-question-option": String(idx), "data-question-id": reqId },
          on: { click: () => handleAnswerQuestion(reqId, { answer: c.answer }) },
        }),
      );
    });
    card.append(row, errorNode, el("div", { class: "work-question-actions" }, skipBtn));
    return card;
  }

  // A plain question: one text box.
  const draft = state.questionDrafts.get(reqId);
  const box = el("textarea", {
    class: "work-question-input",
    rows: 2,
    disabled: busy,
    value: draft && typeof draft.__text === "string" ? draft.__text : "",
    attrs: { "aria-labelledby": headId, "data-question-input": reqId },
    on: { input: (ev) => { fieldDraft(reqId).__text = ev.target.value; } },
  });
  const form = el(
    "form",
    {
      class: "work-question-form",
      on: {
        submit: (ev) => {
          ev.preventDefault();
          const answer = box.value.trim();
          if (!answer) {
            box.focus();
            return;
          }
          handleAnswerQuestion(reqId, { answer });
        },
      },
    },
    box,
    errorNode,
    el(
      "div",
      { class: "work-question-actions" },
      el("button", {
        class: "btn sm primary",
        type: "submit",
        disabled: busy,
        text: busy ? "Sending…" : "Send answer",
        attrs: { "data-question-submit": reqId },
      }),
      skipBtn,
    ),
  );
  box.addEventListener("keydown", (ev) => {
    if (ev.key === "Enter" && !ev.shiftKey && !ev.isComposing) {
      ev.preventDefault();
      if (typeof form.requestSubmit === "function") form.requestSubmit();
    }
  });
  card.append(form);
  return card;
}

function pendingSignature() {
  const qPart = state.pendingQuestions
    .map((q) => q.request_id + ":" + (state.questionBusy.get(q.request_id) ? "1" : "0") + ":" + (state.questionError.get(q.request_id) || ""))
    .join("|");
  const aPart = state.pendingApprovals
    .map(
      (a) =>
        a.request_id +
        ":" +
        a.session_allow_key +
        ":" +
        (state.approvalBusy.get(a.request_id) ? "1" : "0") +
        ":" +
        (state.approvalConfirm.has(a.request_id) ? "1" : "0") +
        ":" +
        (state.expandedCommands.has(a.request_id) ? "1" : "0") +
        ":" +
        (state.approvalError.get(a.request_id) || ""),
    )
    .join("|");
  return qPart + "##" + aPart;
}

function renderPendingCards({ force = false } = {}) {
  const slots = state.sessionSlots;
  if (!slots) return;
  const sig = pendingSignature();
  if (!force && sig === state.lastPendingSig) return;
  state.lastPendingSig = sig;

  clear(slots.pendingSlot);
  const hasQuestions = state.pendingQuestions.length > 0;
  state.pendingApprovals.forEach((a, idx) => {
    slots.pendingSlot.append(buildApprovalCard(a, { isPrimaryAction: !hasQuestions && idx === 0 }));
  });
  for (const q of state.pendingQuestions) {
    slots.pendingSlot.append(buildQuestionCard(q));
  }
  syncComposerButtons();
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
    const modeLabel = item.mode === "steer" ? "Next" : "Queued";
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

function syncMonitor() {
  const slots = state.sessionSlots;
  if (!slots) return;
  const s = state.session;
  const pending = state.pendingApprovals.length + state.pendingQuestions.length;
  const busy = s && isLiveSession(s) && isSessionBusyStatus(s.status);
  const active = state.todos.find((t) => todoStatusLabel(t.status).key === "in_progress");
  const completed = state.todos.filter((t) => todoStatusLabel(t.status).key === "completed").length;
  const progress = state.todos.length ? completed + "/" + state.todos.length + " done" : "";
  const task = active && [active.phase, active.title].filter(Boolean).join(" › ");
  const activity = busy && (task || slots.activeTool);
  let status = "Unavailable";
  if (!s && state.sessionLoading) status = "Loading…";
  else if (s && !isLiveSession(s)) status = statusInfo(s.status).label;
  else if (state.streamError) status = state.streamError;
  else if (state.reconnecting) status = "Reconnecting…";
  else if (s && !state.connected) status = "Connecting…";
  else if (pending) status = "Needs you";
  else if (s) status = activity || sessionStatus(s, slots.connections ?? state.presets).label;
  const label = [status, progress].filter(Boolean).join(" · ");
  if (slots.stage.textContent !== label) {
    slots.stage.textContent = label;
    slots.stage.title = label;
  }
  slots.stage.dataset.tone = pending || state.streamError || state.reconnecting ? "warn"
    : state.connected && isLiveSession(s) ? "live" : "idle";
  slots.reviewBtn.hidden = !pending && !slots.bannerSlot.childElementCount;
  const review = pending ? "Review (" + pending + ")" : "See issue";
  if (slots.reviewBtn.textContent !== review) slots.reviewBtn.textContent = review;
  slots.retryBtn.hidden = !state.streamError;
}

function syncComposerButtons() {
  const slots = state.sessionSlots;
  if (!slots) return;
  const s = state.session;
  const live = isLiveSession(s);
  const resumable = isResumable(s);
  const ended = !s || s.status === "ended";
  const closed = ended || (!live && !resumable);
  const busy = Boolean(s && live && isSessionBusyStatus(s.status));
  const canSteer = Boolean(s && live && s.capabilities && s.capabilities.steer);
  syncMonitor();
  syncSessionModel(slots, s);
  const freehand = s?.harness === "freehand";
  const canQueue = s?.capabilities?.queue !== false;
  const canInterrupt = s?.capabilities?.interrupt !== false;
  const hasText = Boolean(slots.composerInput.value.trim());
  const pendingHoldsPrimary =
    state.pendingQuestions.length > 0 || state.pendingApprovals.some((a) => !a.irreversible);

  slots.composerInput.disabled = closed || state.composerBusy || state.resumeBusy;
  slots.composerInput.hidden = ended && !hasText;
  slots.composerActions.hidden = ended;
  slots.composerInput.placeholder = ended
    ? "This session has ended."
    : closed
      ? "This session stopped. Start a new one to keep working."
      : resumable
        ? "Message the agent to resume where it left off…"
        : busy
          ? (canQueue ? "Queue a follow-up…" : "Draft your next message…")
          : slots.timelineRows.size
            ? "Message the agent…"
            : "What should the agent do in this project?";

  slots.sendBtn.textContent = state.composerBusy ? (resumable ? "Resuming…" : "Sending…") : busy ? "Queue" : "Send";
  slots.sendBtn.className = "btn sm" + (pendingHoldsPrimary ? "" : " primary");
  const blocked = sessionConnection().blocked;
  slots.sendBtn.disabled = blocked || closed || state.composerBusy || state.resumeBusy || slots.switching || !hasText || (busy && !canQueue);
  slots.steerBtn.textContent = freehand ? "Interrupt & send" : "Steer";

  slots.steerBtn.hidden = !busy;
  slots.steerBtn.disabled = blocked || closed || state.composerBusy || !canSteer || !hasText;
  if (!canSteer && s) {
    const reason = harnessLabel(s.harness) + " cannot change course in the middle of a turn.";
    slots.steerBtn.title = reason;
    slots.steerBtn.setAttribute("aria-disabled", "true");
    slots.steerBtn.setAttribute("data-steer-disabled-reason", reason);
  } else {
    slots.steerBtn.title = freehand
      ? "Cancel the current turn and send this next (Alt+Enter)"
      : "Change direction during this turn (Alt+Enter)";
    slots.steerBtn.removeAttribute("aria-disabled");
    slots.steerBtn.removeAttribute("data-steer-disabled-reason");
  }

  slots.stopBtn.hidden = !busy || !canInterrupt;
  slots.stopBtn.disabled = Boolean(state.headerActionBusy);
  slots.stopBtn.textContent = state.headerActionBusy === "interrupt" ? "Stopping…" : "Stop";

  if (closed) {
    slots.composerHint.textContent = "";
  } else if (blocked && isSignIn(s.model_connection)) {
    slots.composerHint.textContent = "Check your sign-in in Models before sending.";
  } else if (resumable) {
    slots.composerHint.textContent = "Sending a message resumes the session first.";
  } else if (busy) {
    slots.composerHint.textContent = [
      canQueue && "Enter queues",
      canSteer && (freehand ? "Alt+Enter interrupts & sends" : "Alt+Enter steers"),
      canInterrupt && "Esc stops",
    ].filter(Boolean).join(" · ");
  } else {
    slots.composerHint.textContent = "Enter sends · Shift+Enter for a new line";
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
  return { key: "pending", text: "To do" };
}

function sideHead(title, count) {
  return el(
    "div",
    { class: "work-side-head" },
    el("h2", { class: "work-side-title", text: title }),
    count !== undefined ? el("span", { class: "work-side-count", text: count }) : null,
  );
}

function renderSidePane() {
  const slots = state.sessionSlots;
  if (!slots) return;

  // 1. Tasks. A phase name is shown only when the list really has more than one phase.
  clear(slots.tasksSlot);
  const doneCount = state.todos.filter((t) => todoStatusLabel(t.status).key === "completed").length;
  slots.tasksSlot.hidden = !state.todos.length;
  if (state.todos.length) {
    slots.tasksSlot.append(sideHead("Tasks", doneCount + " of " + state.todos.length));
    const phases = Array.from(new Set(state.todos.map((t) => String(t.phase || "").trim()).filter(Boolean)));
    const showPhases = phases.length > 1;
    const ul = el("ul", { class: "work-todo-list" });
    let lastPhase = "";
    for (const item of state.todos) {
      const phase = String(item.phase || "").trim();
      if (showPhases && phase && phase !== lastPhase) {
        ul.append(el("li", { class: "work-todo-phase", attrs: { role: "presentation" }, text: phase }));
        lastPhase = phase;
      }
      const st = todoStatusLabel(item.status);
      ul.append(
        el(
          "li",
          { class: "work-todo-item", attrs: { "data-todo-status": st.key } },
          el("span", { class: "work-todo-mark", attrs: { "aria-hidden": "true" } }),
          el("span", { class: "work-todo-title", text: item.title || item.id || "Task" }),
          el("span", { class: "sr-only", text: " (" + st.text + ")" }),
        ),
      );
    }
    slots.tasksSlot.append(ul);
  }

  // 2. Queue (only when something waits)
  clear(slots.sideQueueSlot);
  slots.sideQueueSlot.hidden = !state.queue.length;
  if (state.queue.length) {
    slots.sideQueueSlot.append(sideHead("Waiting to send", String(state.queue.length)));
    const ul = el("ul", { class: "work-side-queue-list" });
    state.queue.forEach((item, index) => {
      ul.append(
        el(
          "li",
          { class: "work-side-queue-item" },
          el(
            "div",
            { class: "work-side-queue-copy" },
            el("span", { class: "work-side-queue-mode", text: item.mode === "steer" ? "Next" : "Queued" }),
            el("span", { class: "work-side-queue-text", text: item.message || "" }),
          ),
          el("button", {
            class: "work-queue-chip-remove",
            type: "button",
            text: "×",
            attrs: { "aria-label": "Remove queued message " + (index + 1), "data-side-queue-remove": String(index) },
            on: { click: () => handleRemoveQueueItem(index) },
          }),
        ),
      );
    });
    slots.sideQueueSlot.append(ul);
  }

  // 3. Proofs (only when recorded)
  clear(slots.proofsSlot);
  const proofs = collectProofs();
  slots.proofsSlot.hidden = !proofs.length;
  if (proofs.length) {
    slots.proofsSlot.append(sideHead("Proofs", String(proofs.length)));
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

  // 4. Session info
  clear(slots.infoSlot);
  slots.infoSlot.append(sideHead("About this session"));
  const s = state.session;
  if (!s) {
    slots.infoSlot.append(el("p", { class: "work-side-empty", text: "Loading…" }));
  } else {
    const sandboxText = s.sandbox_enabled
      ? "On" + (s.sandbox_backend ? " (" + s.sandbox_backend + ")" : "")
      : "Off";
    const launch = workPluginLaunch(s);
    const connection = s.model_connection ? sessionConnection() : null;
    slots.infoSlot.append(
      kv([
        ["Project", s.project_name || "—"],
        ["Folder", el("span", { class: "mono", text: s.cwd || "—" })],
        ["Agent", sessionAgentLabel(s)],
        ["Preset", workPresetLabel(s) || "Default"],
        ...(s.model_override ? [["Main model", s.model_override]] : []),
        ...(s.model_effort ? [["Thinking", formatEffortLabel(s.model_effort)]] : []),
        ...(connection ? [["Model connection", connection.label],
          ["Tools", launch ? connection.detail : connection.tools]] : []),
        ["Trust", sessionAccess(s)],
        ["Sandbox", sandboxText],
        ["Advisor", s.advisor ? "On" : "Off"],
        ["Worktree", s.worktree ? "Separate worktree" : "Main checkout"],
      ]),
    );
    if (launch) slots.infoSlot.append(launch);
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

// Many live events can arrive at once; draw at most once per frame.
function scheduleSessionRender(parts) {
  for (const p of parts) state.dirty.add(p);
  if (state.renderQueued) return;
  const ticket = {};
  state.renderQueued = ticket;
  const flush = () => {
    if (state.renderQueued !== ticket) return;
    state.renderQueued = false;
    flushSessionRender();
  };
  if (typeof requestAnimationFrame === "function") requestAnimationFrame(flush);
  setTimeout(flush, 120);
}

function flushSessionRender() {
  if (!state.sessionSlots) {
    state.dirty.clear();
    return;
  }
  const dirty = state.dirty;
  state.dirty = new Set();
  const pin = dirty.has("timeline") && isNearBottom();
  if (dirty.has("header")) renderSessionHeader();
  if (dirty.has("timeline")) renderTimeline();
  if (dirty.has("pending")) renderPendingCards();
  if (dirty.has("queue")) renderQueueChips();
  if (dirty.has("header") || dirty.has("pending") || dirty.has("composer")) syncComposerButtons();
  if (dirty.has("side")) renderSidePane();
  syncMonitor();
  if (pin) scrollToBottom();
}

// ---------------------------------------------------------------------------
// Events and the live stream
// ---------------------------------------------------------------------------

// When a turn's whole text arrives, drop the typed pieces of that turn so the message shows once.
// The turn starts after the last finished text, turn end or user message, so a stopped turn's
// partial text stays (the server keeps it too).
// Eva merges each run of consecutive deltas into one finished message that keeps the seq of the
// first delta it replaced. When that message arrives, drop the rest of the run.
function dropMergedRun(finalSeq, deltaKind) {
  const later = Array.from(state.eventsBySeq.keys())
    .filter((seq) => seq > finalSeq)
    .sort((x, y) => x - y);
  for (const seq of later) {
    if (state.eventsBySeq.get(seq).kind !== deltaKind) break;
    state.eventsBySeq.delete(seq);
  }
}

function isMergeOf(next, existing) {
  return (
    (next.kind === "assistant_text" && existing.kind === "text_delta") ||
    (next.kind === "thinking_text" && existing.kind === "thinking_delta")
  );
}

function applyIncomingEvent(ev) {
  if (!ev || typeof ev !== "object") return;
  const seq = Number(ev.seq) || 0;
  if (seq > 0) {
    const existing = state.eventsBySeq.get(seq);
    if (existing && !isMergeOf(ev, existing)) return;
    state.eventsBySeq.set(seq, ev);
    if (seq > state.lastSeq) state.lastSeq = seq;
  } else {
    const synthetic = state.lastSeq + 1;
    state.eventsBySeq.set(synthetic, { ...ev, seq: synthetic });
    state.lastSeq = synthetic;
  }

  const kind = ev.kind || "";
  const p = ev.payload && typeof ev.payload === "object" ? ev.payload : {};
  const parts = ["timeline"];
  let needsYouChanged = false;

  if (kind === "session_status" && state.session) {
    const next = String(p.status || "").toLowerCase();
    if (next) {
      const wasLive = isLiveSession(state.session);
      state.session.status = next;
      state.session.live = ["starting", "running", "needs_you", "idle"].includes(next);
      if (Object.prototype.hasOwnProperty.call(p, "last_error")) state.session.last_error = p.last_error;
      state.session.last_error_code = p.last_error_code || "";
      parts.push("header", "composer");
      needsYouChanged = true;
      if (!state.session.live) {
        state.pendingApprovals = [];
        state.pendingQuestions = [];
        parts.push("pending");
        if (wasLive) {
          stopStreamOnly();
          // Fetch the tail once more: the turn's text is merged now, and it says whether the
          // session can be resumed.
          refreshTailQuietly();
        }
      } else if (next === "idle") {
        // The turn ended. Eva merged its deltas into finished messages that are not sent over
        // the stream, so read the tail again instead of trusting the pieces held here.
        refreshTailQuietly();
      }
    }
  } else if (kind === "status") {
    const st = String(p.state || "").toLowerCase();
    if (st === "model_selected" && state.session && typeof p.model === "string") {
      state.session.model_override = p.model;
      state.session.model_effort = typeof p.effort === "string" ? p.effort : "";
      parts.push("header", "side", "composer");
    } else if (st === "ui_cancelled" && p.target_id) {
      state.pendingQuestions = state.pendingQuestions.filter((q) => q.request_id !== p.target_id);
      state.pendingApprovals = state.pendingApprovals.filter((a) => a.request_id !== p.target_id);
      state.questionDrafts.delete(p.target_id);
      state.approvalConfirm.delete(p.target_id);
      parts.push("pending");
      needsYouChanged = true;
    } else if (st === "question_answered" && p.request_id) {
      const before = state.pendingQuestions.length;
      state.pendingQuestions = state.pendingQuestions.filter((q) => q.request_id !== p.request_id);
      if (state.pendingQuestions.length !== before) {
        parts.push("pending");
        needsYouChanged = true;
      }
    } else if (st === "approval_decided" && p.request_id) {
      const before = state.pendingApprovals.length;
      state.pendingApprovals = state.pendingApprovals.filter((a) => a.request_id !== p.request_id);
      if (state.pendingApprovals.length !== before) {
        parts.push("pending");
        needsYouChanged = true;
      }
    } else if (st === "expired") {
      state.pendingApprovals = [];
      state.pendingQuestions = [];
      parts.push("pending");
      needsYouChanged = true;
    }
  } else if (kind === "assistant_text") {
    dropMergedRun(seq, "text_delta");
  } else if (kind === "thinking_text") {
    dropMergedRun(seq, "thinking_delta");
  } else if (kind === "todo_update") {
    if (Array.isArray(p.items)) {
      state.todos = p.items;
      parts.push("side");
    }
  } else if (kind === "queue_update") {
    // Match the daemon's index order so removing a chip addresses the right message.
    if (Array.isArray(p.items)) state.queue = p.items;
    else if (Array.isArray(p.steering) || Array.isArray(p.follow_up)) {
      const messages = (list, mode) => Array.isArray(list)
        ? list.filter((m) => typeof m === "string").map((message) => ({ mode, message }))
        : [];
      state.queue = [...messages(p.steering, "steer"), ...messages(p.follow_up, "queue")];
    }
    parts.push("queue", "side");
  } else if (kind === "question" && p.request_id) {
    if (!state.pendingQuestions.some((q) => q.request_id === p.request_id)) {
      state.pendingQuestions = [...state.pendingQuestions, { ...p, created_at: ev.created_at || "" }];
      parts.push("pending");
      needsYouChanged = true;
    }
  } else if (kind === "approval_request" && p.request_id) {
    if (!state.pendingApprovals.some((a) => a.request_id === p.request_id)) {
      state.pendingApprovals = [...state.pendingApprovals, { ...p, created_at: ev.created_at || "" }];
      parts.push("pending");
      needsYouChanged = true;
    }
  } else if (kind === "proof") {
    parts.push("side");
  } else if (kind === "error" && state.session) {
    state.session.last_error = p.message || "Error";
  }

  scheduleSessionRender(parts);
  if (needsYouChanged) refreshNeedsYouCountQuietly();
}

function applyDetail(detail, { replaceEvents = false } = {}) {
  if (!detail) return;
  if (detail.session) state.session = detail.session;
  if (Array.isArray(detail.pending_approvals)) state.pendingApprovals = detail.pending_approvals;
  if (Array.isArray(detail.pending_questions)) state.pendingQuestions = detail.pending_questions;
  if (Array.isArray(detail.queue)) state.queue = detail.queue;
  if (Array.isArray(detail.todos)) state.todos = detail.todos;
  const events = Array.isArray(detail.events) ? detail.events : [];
  if (replaceEvents) {
    state.eventsBySeq = new Map();
    state.lastSeq = 0;
    state.hasMoreBefore = Boolean(detail.events_has_more_before);
    for (const ev of events) {
      const seq = Number(ev.seq) || 0;
      if (seq > 0) {
        state.eventsBySeq.set(seq, ev);
        if (seq > state.lastSeq) state.lastSeq = seq;
      }
    }
    const last = Number(detail.events_last_seq) || 0;
    if (last > state.lastSeq) state.lastSeq = last;
  } else {
    for (const ev of events) applyIncomingEvent(ev);
  }
}

// Re-reads the latest events and puts them in place of what is held for the same seq range.
// Older pages loaded with "Show earlier" and newer events that arrived meanwhile are kept.
async function refreshTailQuietly() {
  const id = state.sessionId;
  if (!id) return;
  const slots = state.sessionSlots;
  if (state.tailRefreshing) {
    state.tailRefreshAgain = true;
    return;
  }
  state.tailRefreshing = true;
  state.tailRefreshAgain = false;
  try {
    const detail = await fetchWorkSession(id, { tail: TAIL_SIZE });
    if (state.sessionSlots !== slots || !detail) return;
    const events = Array.isArray(detail.events) ? detail.events : [];
    const seqs = events.map((ev) => Number(ev.seq) || 0).filter((seq) => seq > 0);
    const first = Number(detail.events_first_seq) || (seqs.length ? Math.min(...seqs) : 0);
    const last = Number(detail.events_last_seq) || (seqs.length ? Math.max(...seqs) : 0);
    const current = last >= state.lastSeq;
    if (first > 0 && last >= first) {
      for (const seq of Array.from(state.eventsBySeq.keys())) {
        if (seq >= first && seq <= last) state.eventsBySeq.delete(seq);
      }
      for (const ev of events) {
        const seq = Number(ev.seq) || 0;
        if (seq > 0) state.eventsBySeq.set(seq, ev);
      }
      if (last > state.lastSeq) state.lastSeq = last;
    }
    // The snapshot's session, cards and queue are only newer when nothing arrived after it.
    if (current) applyDetail({ ...detail, events: [] });
    scheduleSessionRender(["header", "timeline", "pending", "queue", "side", "composer"]);
  } catch (_err) {
    // The next event or user action shows any error.
  } finally {
    if (state.sessionSlots === slots) {
      state.tailRefreshing = false;
      if (state.tailRefreshAgain) {
        state.tailRefreshAgain = false;
        refreshTailQuietly();
      }
    }
  }
}

function waitMs(ms, signal) {
  return new Promise((resolve) => {
    const finish = () => {
      signal.removeEventListener("abort", finish);
      clearTimeout(state.reconnectTimer);
      state.reconnectTimer = null;
      resolve();
    };
    signal.addEventListener("abort", finish, { once: true });
    state.reconnectTimer = setTimeout(finish, ms);
  });
}

// Opens the event stream only while the session is live. When the stream closes, it fetches the
// session again and reconnects only if it is still live, waiting 1s, 2s, 5s, then 10s.
function startSessionStream(sessionId) {
  stopStreamOnly();
  if (state.mode !== "session" || state.sessionId !== sessionId) return;
  if (!isLiveSession(state.session)) return;

  const controller = new AbortController();
  state.streamAbort = controller;
  syncMonitor();
  const stopped = (err) => {
    if (![401, 403, 404].includes(err?.status)) return false;
    state.streamError = err.status === 401 ? "Sign in to reconnect"
      : err.status === 403 ? "Access denied" : "Session unavailable";
    state.connected = false;
    state.reconnecting = false;
    scheduleSessionRender(["header"]);
    return true;
  };
  const stale = () => controller.signal.aborted || state.mode !== "session" || state.sessionId !== sessionId;

  const run = async () => {
    let attempt = 0;
    while (!stale()) {
      if (!isLiveSession(state.session)) return;
      let openedAt = 0;
      let gotEvents = false;
      try {
        await streamWorkSessionEvents(sessionId, {
          after: state.lastSeq,
          signal: controller.signal,
          onOpen: () => {
            if (stale()) return;
            openedAt = Date.now();
            state.connected = true;
            state.reconnecting = false;
            scheduleSessionRender(["header"]);
          },
          onEvent: (ev) => {
            if (stale()) return;
            gotEvents = true;
            applyIncomingEvent(ev);
          },
        });
      } catch (err) {
        if (stale() || stopped(err)) return;
      }
      if (stale()) return;
      if (!isLiveSession(state.session)) return;

      if (gotEvents || (openedAt && Date.now() - openedAt > HEALTHY_STREAM_MS)) attempt = 0;
      const delay = RECONNECT_DELAYS_MS[Math.min(attempt, RECONNECT_DELAYS_MS.length - 1)];
      attempt += 1;
      state.connected = false;
      if (!state.reconnecting) {
        state.reconnecting = true;
        scheduleSessionRender(["header"]);
      }
      await waitMs(delay, controller.signal);
      if (stale()) return;

      // Re-fetch first: catch up on anything missed and learn whether it is still live.
      try {
        const detail = await fetchWorkSession(sessionId, { after: state.lastSeq });
        if (stale()) return;
        // Replay history without allowing superseded pending cards or statuses to
        // overwrite the authoritative snapshot. Refresh merged deltas around the gap.
        for (const ev of detail.events || []) {
          const seq = Number(ev.seq);
          if (seq > 0) state.eventsBySeq.set(seq, ev);
          if (seq > state.lastSeq) state.lastSeq = seq;
        }
        applyDetail({ ...detail, events: [] });
        if (!isLiveSession(state.session)) state.reconnecting = false;
        refreshTailQuietly();
        refreshNeedsYouCountQuietly();
        scheduleSessionRender(["header", "timeline", "pending", "queue", "side", "composer"]);
      } catch (err) {
        if (stale()) return;
        if (stopped(err)) return;
        if (!state.reconnecting) {
          state.reconnecting = true;
          scheduleSessionRender(["header"]);
        }
        continue;
      }
    }
  };

  run().finally(() => {
    if (state.streamAbort === controller) state.streamAbort = null;
  });
}

// The session header and details use the server's names for trust modes; fetch them once.
function loadTrustNamesQuietly() {
  if (state.presets || state.trustNamesLoading) return;
  state.trustNamesLoading = true;
  fetchLocalPresets()
    .then((res) => {
      state.trustNamesLoading = false;
      if (!res || state.presets) return;
      state.presets = res;
      if (state.mode === "session" && state.sessionSlots) {
        renderSessionHeader();
        renderSidePane();
        syncComposerButtons();
      }
    })
    .catch(() => {
      state.trustNamesLoading = false;
    });
}

async function loadSessionData(sessionId, { quiet = false } = {}) {
  const slots = state.sessionSlots;
  if (!quiet) {
    state.sessionLoading = true;
    state.sessionError = "";
    renderSessionAll();
  }
  try {
    const detail = await fetchWorkSession(sessionId, { tail: TAIL_SIZE });
    if (state.sessionSlots !== slots) return;
    state.sessionLoading = false;
    state.sessionError = "";
    applyDetail(detail, { replaceEvents: true });
    if (state.session?.model_connection || followsNativeOrder(state.session?.harness, state.session?.preset)) {
      refreshSessionConnection(slots);
    }
    renderSessionAll({ forcePending: true });
    if (!state.scrolledInitially) {
      state.scrolledInitially = true;
      scrollToBottom();
    }
    stopStreamOnly();
    if (isLiveSession(state.session)) startSessionStream(sessionId);
    refreshNeedsYouCountQuietly();
    loadTrustNamesQuietly();
  } catch (err) {
    if (state.sessionSlots !== slots) return;
    state.sessionLoading = false;
    state.sessionError = (err && err.message) || "Could not load this Work session.";
    renderSessionAll();
  }
}

async function loadEarlier() {
  const slots = state.sessionSlots;
  if (state.loadingEarlier || !state.hasMoreBefore || !state.session) return;
  const id = state.sessionId;
  const before = firstLoadedSeq();
  if (!before) return;
  state.loadingEarlier = true;
  state.earlierError = "";
  renderEarlierControl();
  const host = scrollHost();
  const prevHeight = host ? host.scrollHeight : 0;
  const prevTop = host ? host.scrollTop : 0;
  try {
    const res = await fetchWorkSessionHistory(id, { before, limit: HISTORY_PAGE });
    if (state.sessionSlots !== slots) return;
    const events = res && Array.isArray(res.events) ? res.events : [];
    for (const ev of events) {
      const seq = Number(ev.seq) || 0;
      if (seq > 0 && !state.eventsBySeq.has(seq)) state.eventsBySeq.set(seq, ev);
    }
    state.hasMoreBefore = Boolean(res && res.has_more_before) && events.length > 0;
    state.loadingEarlier = false;
    renderTimeline();
    renderSessionHeader();
    // Keep the reader's place: the new messages appear above what they were reading.
    if (host) host.scrollTop = prevTop + (host.scrollHeight - prevHeight);
    announce(events.length ? "Showing earlier messages" : "This is the start of the session");
    const btn = state.sessionSlots && state.sessionSlots.earlierSlot.querySelector("[data-work-show-earlier]");
    if (btn) btn.focus({ preventScroll: true });
  } catch (err) {
    if (state.sessionSlots !== slots) return;
    state.loadingEarlier = false;
    state.earlierError = (err && err.message) || "Could not load earlier messages.";
    renderEarlierControl();
  }
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

async function handleComposerSubmit(mode) {
  const slots = state.sessionSlots;
  if (!slots || slots.switching || state.composerBusy || state.resumeBusy || !state.session) return;
  if (handleTemplateCommand(slots.composerInput, "Work")) return;
  const before = state.lastSeq;
  const text = protectedDraftText(slots.composerInput.value.trim());
  if (!text) return;
  const s = state.session;
  const resuming = isResumable(s);
  if (sessionConnection().blocked) return;
  if (!isLiveSession(s) && !resuming) return;
  if (mode === "steer" && (!s.capabilities?.steer || !isSessionBusyStatus(s.status))) return;
  if (mode === "queue" && s.capabilities?.queue === false) {
    state.composerError = "This agent cannot queue messages. Send when the turn ends.";
    syncComposerButtons();
    return;
  }

  if (!state.pendingSubmissionId) state.pendingSubmissionId = freshSubmissionId();
  const submissionId = state.pendingSubmissionId;
  state.composerBusy = true;
  state.composerError = "";
  syncComposerButtons();
  if (resuming) renderSessionBanner();

  try {
    if (s.model_connection || followsNativeOrder(s.harness, s.preset)) {
      if (!await refreshSessionConnection(slots)) throw new Error("The connection changed. Review it before sending.");
      if (sessionConnection().blocked) throw new Error("Check the model connection before sending.");
    }
    const res = await sendWorkSessionInput(state.sessionId, {
      mode: resuming ? "send" : mode,
      message: text,
      submissionId,
    });
    if (state.sessionSlots !== slots) return;
    state.composerBusy = false;
    state.pendingSubmissionId = "";
    state.composerDraft = "";
    slots.composerInput.value = "";
    slots.composerInput.dispatchEvent(new Event("input"));
    if (resuming) {
      // The server resumed the session first; load it fresh and follow it live again.
      announce("Session resumed");
      await loadSessionData(state.sessionId, { quiet: true });
      if (slots !== state.sessionSlots) return;
      slots.composerInput.focus({ preventScroll: true });
      return;
    }
    if (before === state.lastSeq && res?.session) state.session = { ...state.session, ...res.session };
    if (before === state.lastSeq && Array.isArray(res?.queue)) state.queue = res.queue;
    renderSessionHeader();
    renderQueueChips();
    syncComposerButtons();
    renderSidePane();
    if (isLiveSession(state.session) && !state.streamAbort) startSessionStream(state.sessionId);
    slots.composerInput.focus({ preventScroll: true });
  } catch (err) {
    const blocked = await refreshRejectedSignIn(slots, err);
    if (state.sessionSlots !== slots) return;
    state.composerBusy = false;
    const pluginStop = err?.code === OMP_PLUGIN_STOP;
    state.composerError = blocked ? "" : pluginStop ? "Your message wasn’t sent." : (err && err.message) || "Could not send the message.";
    syncComposerButtons();
    if (resuming || blocked || pluginStop) renderSessionBanner();
    if (pluginStop && isLiveSession(state.session)) refreshTailQuietly();
  }
}

async function handleResumeSession() {
  const slots = state.sessionSlots;
  if (!state.session || state.resumeBusy || state.composerBusy || !isResumable(state.session)) return;
  if (sessionConnection().blocked) return;
  state.resumeBusy = true;
  state.resumeError = "";
  renderSessionBanner();
  syncComposerButtons();
  try {
    if (state.session.model_connection || followsNativeOrder(state.session.harness, state.session.preset)) {
      if (!await refreshSessionConnection(slots)) throw new Error("The connection changed. Review it before resuming.");
      if (sessionConnection().blocked) throw new Error("Check the model connection before resuming.");
    }
    await resumeWorkSession(state.sessionId);
    if (state.sessionSlots !== slots) return;
    state.resumeBusy = false;
    state.composerError = "";
    announce("Session resumed");
    await loadSessionData(state.sessionId, { quiet: true });
    if (slots === state.sessionSlots) slots.composerInput.focus({ preventScroll: true });
  } catch (err) {
    const blocked = await refreshRejectedSignIn(slots, err);
    if (state.sessionSlots !== slots) return;
    state.resumeBusy = false;
    state.resumeError = blocked ? "" : (err && err.message) || "Could not resume the session.";
    if (err && (err.code === "not_resumable" || err.code === "session_ended")) {
      await loadSessionData(state.sessionId, { quiet: true });
      if (slots !== state.sessionSlots) return;
    }
    renderSessionBanner();
    syncComposerButtons();
  }
}

async function handleRemoveQueueItem(index) {
  const slots = state.sessionSlots;
  const before = state.lastSeq;
  if (!state.session) return;
  state.composerError = "";
  try {
    const res = await removeWorkSessionQueueItem(state.sessionId, index);
    if (state.sessionSlots !== slots) return;
    if (before !== state.lastSeq) {
      refreshTailQuietly();
      return;
    }
    if (res && Array.isArray(res.queue)) {
      state.queue = res.queue;
    } else {
      state.queue = state.queue.filter((_item, idx) => idx !== index);
    }
    renderQueueChips();
    renderSidePane();
    announce("Removed the queued message");
  } catch (err) {
    if (state.sessionSlots !== slots) return;
    state.composerError = (err && err.message) || "Could not remove the queued message.";
    syncComposerButtons();
  }
}

// `answer` is one of { answer: "text" }, { data: { field: value } } or { cancelled: true }.
async function handleAnswerQuestion(requestId, answer) {
  const slots = state.sessionSlots;
  const before = state.lastSeq;
  if (!state.session || state.questionBusy.get(requestId)) return;
  state.questionBusy.set(requestId, true);
  state.questionError.delete(requestId);
  renderPendingCards();
  try {
    const payload = { request_id: requestId };
    if (answer && answer.cancelled) payload.cancelled = true;
    else if (answer && answer.data) payload.data = answer.data;
    else payload.answer = answer && typeof answer.answer === "string" ? answer.answer : "";
    const res = await answerWorkSessionQuestion(state.sessionId, payload);
    if (state.sessionSlots !== slots) return;
    state.questionBusy.delete(requestId);
    state.questionDrafts.delete(requestId);
    if (answer && answer.cancelled) state.skippedQuestions.add(String(requestId));
    state.pendingQuestions = state.pendingQuestions.filter((q) => q.request_id !== requestId);
    if (before === state.lastSeq && res?.session) state.session = { ...state.session, ...res.session };
    renderSessionHeader();
    renderPendingCards();
    syncComposerButtons();
    announce(answer && answer.cancelled ? "Question skipped" : "Answer sent");
    refreshNeedsYouCountQuietly();
  } catch (err) {
    if (state.sessionSlots !== slots) return;
    state.questionBusy.delete(requestId);
    state.questionError.set(requestId, (err && err.message) || "Could not send the answer.");
    renderPendingCards();
  }
}

async function handleDecideApproval(requestId, decision) {
  const slots = state.sessionSlots;
  const before = state.lastSeq;
  if (!state.session || state.approvalBusy.get(requestId)) return;
  state.approvalBusy.set(requestId, true);
  state.approvalError.delete(requestId);
  renderPendingCards();
  try {
    const res = await decideWorkSessionApproval(state.sessionId, { requestId, decision });
    if (state.sessionSlots !== slots) return;
    state.approvalBusy.delete(requestId);
    state.approvalConfirm.delete(requestId);
    state.expandedCommands.delete(requestId);
    state.pendingApprovals = state.pendingApprovals.filter((a) => a.request_id !== requestId);
    if (before === state.lastSeq && res?.session) state.session = { ...state.session, ...res.session };
    renderSessionHeader();
    renderPendingCards();
    syncComposerButtons();
    announce(decision === "deny" ? "Denied" : "Approved");
    refreshNeedsYouCountQuietly();
  } catch (err) {
    if (state.sessionSlots !== slots) return;
    state.approvalBusy.delete(requestId);
    state.approvalError.set(requestId, (err && err.message) || "Could not record your decision.");
    renderPendingCards();
  }
}

async function handleInterruptSession() {
  const slots = state.sessionSlots;
  const before = state.lastSeq;
  if (!state.session || state.headerActionBusy || !isLiveSession(state.session)
      || !isSessionBusyStatus(state.session.status) || state.session.capabilities?.interrupt === false) return;
  state.headerActionBusy = "interrupt";
  state.headerError = "";
  renderSessionHeader();
  syncComposerButtons();
  try {
    const res = await interruptWorkSession(state.sessionId);
    if (state.sessionSlots !== slots) return;
    state.headerActionBusy = "";
    if (before === state.lastSeq && res?.session) state.session = { ...state.session, ...res.session };
    renderSessionHeader();
    syncComposerButtons();
    announce("Stop requested");
    refreshTailQuietly();
    refreshNeedsYouCountQuietly();
  } catch (err) {
    if (state.sessionSlots !== slots) return;
    state.headerActionBusy = "";
    state.headerError = (err && err.message) || "Could not stop the session.";
    renderSessionHeader();
    syncComposerButtons();
  }
}

async function handleEndSession() {
  const slots = state.sessionSlots;
  if (!state.session || state.headerActionBusy || state.session.status === "ended") return;
  state.headerActionBusy = "end";
  state.headerError = "";
  renderSessionHeader();
  try {
    const res = await endWorkSession(state.sessionId);
    if (state.sessionSlots !== slots) return;
    state.headerActionBusy = "";
    if (res && res.session) state.session = { ...state.session, ...res.session };
    state.session.live = false;
    state.pendingApprovals = [];
    state.pendingQuestions = [];
    state.queue = [];
    stopStreamOnly();
    renderSessionAll({ forcePending: true });
    announce("Session ended");
    refreshNeedsYouCountQuietly();
    refreshTailQuietly();
  } catch (err) {
    if (state.sessionSlots !== slots) return;
    state.headerActionBusy = "";
    state.headerError = (err && err.message) || "Could not end the session.";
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
  const nextRouteKey = nextSessionId ? "session:" + nextSessionId : nextProjectId ? "project:" + nextProjectId : "hub";

  const launch = nextMode === "hub" && (params.launch === "1" || params.launch === "review");
  const alreadyMounted = state.routeKey === nextRouteKey && state.launch === launch && Boolean(state.root) && host.contains(state.root);

  if (alreadyMounted) {
    if (nextMode === "hub") {
      loadHubData({ silent: true });
    } else if (nextMode === "session" && !state.streamError && !state.streamAbort && !state.reconnectTimer && isLiveSession(state.session)) {
      startSessionStream(nextSessionId);
    }
    return host;
  }

  teardownRuntime();
  state.mode = nextMode;
  state.routeKey = nextRouteKey;
  state.launch = launch;
  state.projectFilter = nextProjectId;

  if (nextMode === "hub") {
    state.sessionId = "";
    // A session just started in this tab may have changed a project's
    // saved account. Only mount launch controls from this visit's read.
    state.hub = null;
    state.presets = null;
    state.memoryScopes = null;
    state.hubBanner = null;
    mountHubShell(host);
    if (pausedLauncher?.routeKey === nextRouteKey && pausedLauncher.launch === launch && !preparedLaunch) {
      state.hubSlots.launch = pausedLauncher;
    } else if (!launch && !nextProjectId && preparedLaunch?.choice?.setup) {
      // First steps has no Chat draft. Reloading after Cancel should show Work.
      state.hubSlots.launch = preparedLaunch;
    } else if (params.launch === "review" && preparedLaunch?.choice) {
      state.hubSlots.launch = preparedLaunch;
    } else if (params.launch === "review") {
      state.hubBanner = { kind: "warn", title: "Draft unavailable", text: "Return to Chat to review this draft again." };
    } else if (launch) {
      const prompt = preparedLaunch?.projectId === nextProjectId ? preparedLaunch.prompt : "";
      state.hubSlots.launch = { projectId: nextProjectId, prompt };
    }
    preparedLaunch = null;
    pausedLauncher = null;
    loadHubData();
  } else {
    pausedLauncher = null;
    resetSessionState(nextSessionId);
    mountSessionShell(host);
    loadSessionData(nextSessionId);
  }
  return host;
}

export function stopWork() {
  if (
    location.hash !== "#/models" &&
    !location.hash.startsWith("#/models?") &&
    !location.hash.startsWith("#/work")
  ) {
    pausedLauncher = null;
  }
  stopWatch();
  teardownRuntime();
  state.root = null;
  state.routeKey = "";
  state.mode = "";
  state.hubSlots = null;
  state.hub = null;
  state.presets = null;
  state.hubError = "";
  state.hubLoading = false;
  state.sessionSlots = null;
  state.renderQueued = false;
  state.dirty = new Set();
}
