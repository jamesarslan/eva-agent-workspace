// Work space: live project sessions hub (#/work, #/work/p/:project) and session screen (#/work/s/:id).

import { workPluginLaunch, workPluginPicker, workPluginTool } from "./work-plugins.js";
import { keptImages, ompSession, planCard, workSkillPicker } from "./work-omp.js";
import { draftHere, keepMessage, keptMessage, onResume, openDraft, restoreScroll, takeDraft } from "./drafts.js";
import { handoff, relayCard } from "./watch-sources.js";
import { boxIsOpen } from "./message-box.js";
import { chatModes, fullTrust, toWorkTrust } from "./box-mode.js";
import { filesWent, goodFiles, sendWithSession, sentFiles, workFiles } from "./chat-attachments.js";
import { takeFiles } from "./file-drop.js";
import { fileLinks } from "./work-links.js";
import { handleArtifactClick, hydrateArtifactImages } from "./view-chat.js";
import { workBox } from "./work-box.js";
import { ALLOW_ALL_LABEL, ALLOW_KIND, ALLOW_ONCE, LEFT_OUT, allowAllButton, allowedMark, answerKey, isLong, isQuestion, keysHint, wholeText, whyNotAll, writtenFile, writeOut } from "./approval-session.js";
import { appQuestion } from "./app-question.js";
import { folderQuestion } from "./folder-question.js";
import { sessionAsking } from "./work-asking.js";
import { learnedLine } from "./own-skills.js";
import { announce, clear, el, formatDateTime, shortRunTitle } from "./dom.js";
import { chip, commandBox, customSelect, empty, icon, kv, mark, notice, skeleton, tabBar, workLevelRaiseCommand } from "./components.js";
import { mountEmbeddedWatch, stopWatch } from "./view-watch.js";
import { openAddProjectDialog } from "./view-projects.js";
import { folderCheck } from "./device-checks.js";
import { reviewWorkPlan } from "./work-plan.js";
import { chatHref } from "./chat-references.js";
import { NEW_FOLDER, everythingChoice, newFolder, newFolderOption } from "./work-launch.js";
import { createHandover, leftCard, leftLines } from "./work-tidy.js";
import { copiesButton } from "./work-copies.js";
import {
  archivedSessions, changeReview, diffLines, endSession, renameSession, sendHeldMessage, sessionActions,
  canSteerQueued, currentQueueItem, sessionPanels, waitingMessages, waitingWord,
} from "./work-session.js";
import { sessionApps } from "./session-apps.js";
import { saysRefused } from "./plugin-key.js";
import { remoteSessions } from "./remote-watch.js";
import { sessionMenuButton, wireWorkMenus } from "./work-menus.js";
import { renderMarkdown } from "./markdown.js";
import { ownWords } from "./own-words.js";
import { lastChange, refresh as refreshLastChange, workChangePlace, workChangeTracker } from "./last-change.js";
import { sourceList } from "./sources.js";
import { attachPastedSecretGuard, keepDraftSecrets, protectedDraftText, withHiddenKeys } from "./secrets.js";
import { hasCard, messageCard } from "./message-cards.js";
import { ACP_ENGINE_LABELS, cliEfforts, effortLabel as formatEffortLabel, hostSignIn, joinCliModel, modelAndLevel, signInText, splitCliModel } from "./chat-model-picker.js";
import { modelMenu } from "./model-menu.js";
import { loadMenu, menuView, routeIn, rowName } from "./model-store.js";
import { workModelView } from "./work-model-button.js";
import { goalReport, nextSteps, persistence } from "./persistent.js";
import { foldSteps, groupTime, groupWords, helperDetails, helperProgress, MODEL_WAIT } from "./step-groups.js";
import { handleTemplateCommand, templateCommand, withTemplates } from "./template-picker.js";
import { releaseVoice, voiceButton, voiceLine, voiceListens, voiceSends } from "./voice.js";
import { joinWords } from "./voice-line.js";
import {
  directChatAccounts, formatOmpProviderLabel, hasModelConnections, hasSignIns, manageAccountsLink, modelConnectionInfo,
  modelConnectionPicker, ompModelOptions, shortModelDisplay, signIns, usesSignIns,
} from "./model-connections.js";
import {
  answerWorkSessionQuestion,
  bindMemoryScope,
  changeWorkGoal,
  checkAgentSignIn,
  createWorkSession,
  decideWorkSessionApproval,
  endWorkSession,
  fetchEarlierTurns,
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
  chooseWorkSessionModel,
  switchWorkSessionModel,
  streamWorkSessionEvents,
  workPlace,
  trialPage,
  request,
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
const OMP_MODEL_MISSING = "omp_model_missing";
// Commands longer than this many lines start folded on approval cards.
// Tool output longer than this shows only its end.
const OUTPUT_MAX_CHARS = 6000;

const HARNESS_CHOICES = [
  { id: "omp", label: "OMP" },
  { id: "claude", label: "Claude Code" },
  { id: "codex", label: "Codex" },
  { id: "freehand", label: "FreeHand" },
  { id: "eva", label: "Eva Native" },
  ...Object.entries(ACP_ENGINE_LABELS).map(([id, label]) => ({ id, label })),
];
const isAcp = id => Object.hasOwn(ACP_ENGINE_LABELS, id);
const hasOwnModels = id => id === "codex" || id === "claude" || isAcp(id);

// Used only when the server does not list its trust modes.
const TRUST_FALLBACK = chatModes("").map((mode) => ({ ...mode, id: mode.id === "smart" ? "experienced_engineer" : mode.id }));

const OMP_THINKING_LEVELS = new Set(["off", "minimal", "low", "medium", "high", "xhigh", "max"]);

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
  // The turns of a conversation from before it came into Work, as far as they were loaded.
  before: null,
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
  questionDrafts: new Map(),
  secretAnswers: new Map(),
  answerForm: null,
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
  resumeModel: "",
  modelMissing: false,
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

function harnessLabel(raw) {
  const key = String(raw || "").trim().toLowerCase();
  return HARNESS_CHOICES.find(h => h.id === key)?.label || (raw ? String(raw) : "Agent");
}

// The server names the trust modes (GET /api/local/presets `trust_modes`); these words are only
// for older servers and for the moment before presets have loaded.
function trustLabel(raw) {
  const key = String(raw || "").trim().toLowerCase();
  if (key === "read_only") return "Read only";
  const id = key === "auto" || key === "smart" ? "experienced_engineer"
    : fullTrust(key) ? "turbo"
    : key === "strict" || key === "ask" || key === "edits" || key === "experienced_engineer" ? key
    : defaultTrust("", "eva") || "ask";
  if (id === "turbo") return ALLOW_ALL_LABEL;
  const list = state.presets && Array.isArray(state.presets.trust_modes) ? state.presets.trust_modes : [];
  const named = list.find((m) => m && String(m.id || "") === id && m.label);
  if (named) return String(named.label);
  const fallback = TRUST_FALLBACK.find((m) => m.id === id);
  return fallback ? fallback.label : "Ask for changes";
}

// What this agent may do. Codex, Claude Code and FreeHand cannot ask Eva before a step, so the
// server names their access separately (`agent_access`).
function accessLabel(harness, raw) {
  const own = state.presets?.agent_access?.[harness];
  if (!Array.isArray(own) || harness === "eva") return trustLabel(raw);
  const key = String(raw || "").trim().toLowerCase();
  const id = key === "accept_edits" ? "edits" : key;
  return (own.find((m) => m.id === id) || own[own.length - 1])?.label || trustLabel(raw);
}

function sessionAccess(s, mode = "") {
  if (s.kept_by === "terminal" && !s.native_tools) return "As set in the terminal";
  const named = mode || s.access;
  if (named) return s.native_tools ? "Project tools · " + named : named;
  if (s.native_tools) return "Project tools · " + trustLabel(s.trust_mode);
  if (s.harness === "eva" && String(s.preset || "").startsWith("lane:")) return "Messages only";
  return accessLabel(s.harness, s.trust_mode);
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
    case "done":
      return { key, label: "Done", chipKind: "", markState: "idle" };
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

function isSessionBusyStatus(status, session = null) {
  const key = String(status || "").trim().toLowerCase();
  if (key === "running" || key === "starting") return true;
  if (key !== "needs_you") return false;
  // Agents without interactive approval dialogs use `needs_you` after a turn finishes with refused steps.
  const caps = session?.capabilities;
  if (caps && !caps.native_approvals && !caps.native_questions) return false;
  // A repair-needed `needs_you` has no pending approval or question card, so the turn is over.
  if (session && session === state.session) {
    return state.pendingApprovals.length + state.pendingQuestions.length > 0;
  }
  if (session && (typeof session.pending_approvals_count === "number" || typeof session.pending_questions_count === "number")) {
    return Number(session.pending_approvals_count || 0) + Number(session.pending_questions_count || 0) > 0;
  }
  return true;
}

function isLiveSession(s) {
  if (!s) return false;
  if (typeof s.live === "boolean") return s.live;
  const key = String(s.status || "").toLowerCase();
  return key !== "ended" && key !== "interrupted" && key !== "failed" && key !== "error" && key !== "done";
}

function isResumable(s) {
  return Boolean(s && !isLiveSession(s) && s.resumable && s.status !== "ended");
}

function sandboxBadge(enabled) {
  return el("span", { class: "work-project-scope", text: enabled ? "Sandboxed" : "No sandbox" });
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
// The server lists a model as "Name (id)". The name alone is enough in a line of text.
function shortLabel(preset) {
  return String(preset.label || "").replace(" (" + preset.model + ")", "").replace(" · " + preset.model, "");
}
function workPresetLabel(session) {
  const preset = session.preset || "";
  if (session.harness === "freehand" && preset && preset !== "default") return "Saved FreeHand preset";
  if (session.harness !== "eva") return preset;
  const listed = presetsForHarness("eva").find((p) => p.name === preset);
  return listed ? shortLabel(listed) : (preset.startsWith("lane:") ? session.current_model || "Saved model" : preset);
}

function effectiveTrust(profile) {
  return profile ? defaultTrust(profile.trust_mode, profile.harness) : "";
}

function profileSummary(profile, trust) {
  if (!profile || typeof profile !== "object") return "";
  const parts = [harnessLabel(profile.harness)];
  if (profile.preset) parts.push(workPresetLabel(profile));
  if (profile.model_connection) parts.push(workConnectionInfo(state.presets, profile.harness, profile.model_connection).label);
  if (profile.agent_model) parts.push(modelAndLevel(profile.agent_model));
  const mode = "trust_mode" in profile || profile.native_tools ? trust : "";
  if (mode) parts.push(profile.native_tools ? "Project tools · " + trustLabel(mode) : accessLabel(profile.harness, mode));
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

function trustModes(harness = "") {
  const list = [state.presets?.agent_access?.[harness], state.presets?.trust_modes].find(Array.isArray);
  const level = currentWorkLevel();
  const safe = level === "safe";
  if (list && list.length) {
    return list
      .filter((m) => m && m.id && !fullTrust(m.id))
      .map((m) => {
        const id = String(m.id);
        return {
          id,
          label: m.label || trustLabel(id),
          description: m.description || "",
          allowed: m.allowed !== false && (id === "strict" || id === "read_only" || !safe),
          reason: m.reason || "",
          isDefault: Boolean(m.default),
        };
      });
  }
  // Older servers: the safety level decides (Safe allows only the first).
  return TRUST_FALLBACK.map((m) => ({
    ...m,
    allowed: m.id === "strict" || !safe,
    reason: safe && m.id !== "strict" ? "Needs the Balanced safety level. Raise it at the computer with: eva level balanced" : "",
    isDefault: false,
  }));
}

// The trust mode a new session starts with: the project's saved choice when it is still allowed,
// then the server's default, then the most capable allowed mode (Smart from the
// Balanced level up, Ask for everything at Safe).
function defaultTrust(profileTrust, harness = "") {
  const modes = trustModes(harness);
  const allowed = (id) => modes.some((m) => m.id === id && m.allowed);
  const saved = String(profileTrust || "").toLowerCase();
  if (saved && allowed(saved)) return saved;
  if (saved === "read_only") return "";
  // Never replace a restriction the agent cannot honor with a more permissive default.
  if (saved) return allowed("strict") ? "strict" : "";
  const marked = modes.find((m) => m.isDefault && m.allowed);
  if (marked) return marked.id;
  if (allowed("experienced_engineer")) return "experienced_engineer";
  if (allowed("ask")) return "ask";
  return allowed("strict") ? "strict" : "";
}

function presetsForHarness(harness) {
  const list = state.presets && Array.isArray(state.presets.presets) ? state.presets.presets : [];
  // FreeHand's ACP interface cannot select a named connection from its host
  // configuration. Eva's verified sign-ins and API accounts have a separate picker.
  if (harness === "freehand") return [{
    harness, name: "default", label: "FreeHand default",
    detail: "FreeHand chooses the model. Change the active connection in FreeHand.",
  }];
  const known = list.filter((p) => p && String(p.harness || "").toLowerCase() === harness);
  return harness === "eva" ? known.concat(lentPresets(known)) : known;
}

// A model that a person typed in for a sign-in that Eva Native uses itself is only in the menu.
function lentPresets(known) {
  const names = new Set(known.map((p) => p.name));
  return (menuView()?.accounts || []).flatMap((account) => account.models
    .filter((row) => row.own && !names.has(row.route.work.preset))
    .map((row) => ({ harness: "eva", name: row.route.work.preset, label: account.name + " · " + rowName(row),
      ready: account.state !== "sign_in", thinking_level: row.default_effort, thinking_levels: row.efforts })));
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
function usesNativePreset(preset, report = state.presets) {
  return Boolean(report?.active_native_preset && (preset === NATIVE_CHAT_DEFAULT ||
    (preset === "local" && report.native_local_uses_preset)));
}
function reviewedNativePreset(harness, preset) {
  if (harness !== "eva" || String(preset || "").startsWith("lane:")) return undefined;
  return JSON.stringify(usesNativePreset(preset) ? state.presets.active_native_preset : null);
}
function needsNativeModel(harness, preset, report = state.presets) {
  return followsNativeOrder(harness, preset) && (report?.native_work_configured === false ||
    report?.presets?.some(p => p.harness === "eva" && p.name === "local" && p.ready === false));
}

// Named accounts have separate sign-in and binary checks. A FreeHand
// connection may need login even when the program is already installed.
function missingAgent(harness, connection) {
  if (connection) return false;
  if (isAcp(harness)) return state.presets?.agent_sign_in?.[harness]?.installed === false;
  if (harness === "omp" || harness === "freehand") return state.presets?.[harness]?.installed === false;
  return (harness === "codex" || harness === "claude") &&
    presetsForHarness(harness).some(p => p.name === "default" && p.source === "builtin" && p.ready === false);
}

// A conversation of `eva` in a folder. A terminal keeps it, and this page reads along.
function fromTerminal(s) {
  return Boolean(s && !isLiveSession(s) && (s.open_in_terminal || s.kept_by === "terminal"));
}

function sessionStatus(s, report = state.presets) {
  const status = statusInfo(s.status);
  if (s.open_in_terminal) return { key: "terminal", label: "In a terminal", chipKind: "accent", markState: "ok" };
  if (status.key === "done") return status;
  if (fromTerminal(s) && status.key === "interrupted") return status;
  if (fromTerminal(s)) return { key: "terminal", label: "Terminal chat", chipKind: "", markState: "idle" };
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
    releaseVoice("work-launch-voice", dlg.querySelector("#work-launch-prompt"));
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
  access.follow(null, false);
  state.hubSlots?.narrow.removeEventListener("change", adaptWorkPreview);
  state.hubSlots?.request?.abort();
  document.removeEventListener("visibilitychange", handleWorkVisibility);
  state.sessionSlots?.removeScrollListener();
  state.sessionSlots?.left.stop();
  state.sessionSlots?.panels.dispose();
  state.sessionSlots?.omp.stop();
  stopStreamOnly();
  closeOpenDialog();
}

// Half-finished answers belong to their session. A password typed into a question is never kept.
function followAnswers(sessionId) {
  const answers = new Map();
  state.answerForm?.park();
  const kept = takeDraft("answers", sessionId)?.data.answers || {};
  const given = ([, value]) => value !== "" && !(Array.isArray(value) && !value.length);
  state.answerForm = openDraft("answers", {
    key: sessionId, label: "your answer", root: state.root,
    snapshot: () => ({ answers: Object.fromEntries(answers) }),
    compare: () => [...answers].map(([id, values]) => [id, Object.entries(values).filter(given)]).filter(([, values]) => values.length),
  });
  for (const [id, values] of Object.entries(kept)) answers.set(id, values);
  state.questionDrafts = answers;
  state.secretAnswers = new Map();
}

function forgetAnswer(requestId, answers = state.questionDrafts, form = state.answerForm) {
  answers.delete(requestId);
  state.secretAnswers.delete(requestId);
  form?.update();
}

function resetSessionState(sessionId) {
  // The unsent text stays with its own session, also after a reload. Never carry it to
  // another conversation or replay a send in flight.
  const sameDraft = !state.composerBusy && (state.sessionId || state.session?.id) === sessionId;
  state.sessionId = sessionId;
  state.session = null;
  state.sessionLoading = true;
  state.sessionError = "";
  state.eventsBySeq = new Map();
  state.lastSeq = 0;
  state.hasMoreBefore = false;
  state.before = null;
  state.loadingEarlier = false;
  state.earlierError = "";
  state.pendingApprovals = [];
  state.pendingQuestions = [];
  state.queue = [];
  state.todos = [];
  state.reconnecting = false;
  state.drawerOpen = false;
  state.openDetails = new Set();
  followAnswers(sessionId);
  state.questionBusy = new Map();
  state.questionError = new Map();
  state.approvalBusy = new Map();
  state.approvalError = new Map();
  state.approvalConfirm = new Set();
  state.composerBusy = false;
  // The first message of a new session did not go out with its files, and the box says why.
  state.composerError = state.unsentReason?.session === sessionId ? state.unsentReason.text : "";
  state.unsentReason = null;
  if (!sameDraft) {
    state.composerDraft = keptMessage(sessionId);
    state.pendingSubmissionId = "";
  }
  state.headerActionBusy = "";
  state.headerError = "";
  state.resumeBusy = false;
  state.resumeError = "";
  state.resumeModel = "";
  state.modelMissing = false;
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

function hubNeedsYouCount(hub) {
  const items = Array.isArray(hub?.needs_you) ? hub.needs_you.length : 0;
  const repairs = Array.isArray(hub?.sessions)
    ? hub.sessions.filter(
        (s) => s.live && s.status === "needs_you" && s.needs_you_text && !s.pending_approvals_count && !s.pending_questions_count,
      ).length
    : 0;
  return items + repairs;
}

async function refreshNeedsYouCountQuietly() {
  const slots = state.sessionSlots;
  try {
    const hub = await fetchWorkSessions({ activity: true });
    if (slots && slots === state.sessionSlots && hub && Array.isArray(hub.needs_you)) {
      reportNeedsYou(hubNeedsYouCount(hub));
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
  return host.scrollHeight - host.scrollTop - host.clientHeight <= 2;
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
export function routeFromChat(agent, profile, accountReport, mode = "", selector = "") {
  const harness = agent === "harness" ? "eva" : agent;
  if ((harness !== "eva" && !usesSignIns(harness) && !isAcp(harness)) || typeof profile !== "string") return null;
  let preset = harness === "eva" ? NATIVE_CHAT_DEFAULT : "default";
  let model_connection = profile;
  const native = {};
  if (harness === "eva" && !profile && selector.startsWith("lane:")) {
    // Match a complete selector, including any effort suffix. Never turn
    // an explicit Native lane into the default model or a shared provider.
    const lanes = (accountReport?.catalog || []).filter(row => row?.kind === "lane" &&
      (row.selector === selector || row.thinking_levels?.some(level => row.selector + ":" + level === selector)));
    const lane = lanes[0];
    if (lanes.length !== 1 || !lane.ready || lane.can_use_in_work === false) return null;
    preset = lane.selector;
    native.lane = { preset, model: lane.model };
    if (preset !== selector) native.agent_model = "thinking:" + selector.slice(preset.length + 1);
  } else if (profile && isSignIn(profile)) {
    if (!signIns(accountReport).some(row => row.id === profile && row.agent === harness)) return null;
  } else if (profile) {
    const accounts = accountReport?.model_connections;
    if (!Array.isArray(accounts) || accounts.filter(row => row?.id === profile).length !== 1) return null;
    if (harness === "eva") {
      const account = directChatAccounts(accountReport, "harness").find(row => row.id === profile);
      if (!account) return null;
      if (selector) {
        if (!account.thinking_levels?.some(level => selector === "thinking:" + level)) return null;
        native.agent_model = selector;
      }
      const lane = profile.replace(/^shared:/, "");
      if (!/^[a-zA-Z0-9._-]+$/.test(lane) || nativeChatAccount(lane) !== profile) return null;
      preset = "lane:" + lane;
      model_connection = "";
    } else if (harness !== "omp" && harness !== "freehand") return null;
  }
  const trust_mode = harness === "eva" && mode === "read_only" ? mode : toWorkTrust(mode) || "strict";
  return {
    harness, model_connection, chatSource: harnessLabel(harness),
    sourceProfile: { harness, preset, model_connection, trust_mode, ...native },
  };
}

function nativeChatAccount(lane) {
  return /^mc_[a-f0-9]{32}$/i.test(lane) ? lane : "shared:" + lane;
}

function nativeChatPresetAvailable(report, preset, reviewed) {
  if (!Array.isArray(report?.presets)) return false;
  const choices = report.presets.filter(row => row?.harness === "eva" && row.name === preset);
  if (choices.length !== 1 || choices[0].ready !== true) return false;
  if (reviewed?.preset === preset && reviewed.agent_model &&
      !choices[0].thinking_levels?.some(level => reviewed.agent_model === "thinking:" + level)) return false;
  if (reviewed?.lane?.preset === preset) {
    return choices[0].source === "eva_lane" && choices[0].id === "eva:" + preset && choices[0].model === reviewed.lane.model;
  }
  if (preset === NATIVE_CHAT_DEFAULT) return choices[0].id === "eva:" + preset && choices[0].source === "builtin";
  // A removed provider can expose a previously shadowed local lane of the
  // same name. Require both the original account and a provider-backed preset.
  const id = nativeChatAccount(preset.slice("lane:".length));
  const row = directChatAccounts(report, "harness").find(account => account.id === id);
  return row?.ready === true && choices[0].source === "shared_provider" && choices[0].model === row.model;
}
export function prepareWorkLaunch(projectId, prompt, choice = null) {
  preparedLaunch = { projectId: String(projectId || ""), prompt: String(prompt || ""), choice };
}

// Return to an existing session without submitting a turn or replacing a newer draft.
export function returnWorkDraft(id, before, text) {
  const same = state.sessionId === id;
  const stored = keptMessage(id);
  if ((same && state.composerDraft && state.composerDraft !== before) || (stored && stored !== before)) return false;
  if (text.trim()) {
    keepMessage(id, text);
    if (keptMessage(id) !== text) {
      keepMessage(id, stored);
      return false;
    }
    if (same) { state.composerDraft = text; state.pendingSubmissionId = ""; }
  }
  navigateTo("#/work/s/" + encodeURIComponent(id));
  return true;
}

export function discardWorkLaunch() {
  preparedLaunch = null;
  state.composerDraft = "";
  state.pendingSubmissionId = "";
}

function watchLink(session, preview = false) {
  return el("a", {
    class: preview ? "work-peek-watch" : "btn quiet sm",
    href: "#/work" + (session.project_id ? "/p/" + encodeURIComponent(session.project_id) : "") +
      "?watch=" + encodeURIComponent(session.id),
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
        if (!state.hub) {
          // The projects are still on their way. loadHubData opens the dialog when they are here.
          state.hubSlots.launch ??= { projectId: state.projectFilter, prompt: "" };
          startBtn.setAttribute("aria-busy", "true");
          return;
        }
        openLauncherDialog(state.projectFilter || orderedProjects()[0]?.id || "");
      },
    },
  });

  startBtn.append(icon("plus"), "Start session");
  const planBtn = el("button",{class:"btn",type:"button",text:"Plan work",attrs:{title:"Review up to four jobs in separate folders"},on:{click:()=>{
    reviewWorkPlan({project:state.projectFilter || "",onChange:()=>{
      if(state.mode==="hub")loadHubData({silent:true});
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
  const tidy = el("p", { class: "work-tidy" },
    copiesButton(),
    el("button", { class: "btn sm quiet", type: "button", text: "Archived sessions",
      on: { click: () => archivedSessions(sessionTitle, () => loadHubData({ silent: true })) } }));
  const board = el("div", { class: "work-board" },
    el("div", { class: "work-project-column" }, needsSlot, toolbar, groupsSlot, tidy),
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
        const asked = state.hubSlots.watch;
        state.hubSlots.watch = "";
        board.hidden = true;
        watchHost.hidden = false;
        const slots = state.hubSlots;
        const selected = slots.pinned && slots.available.find(s => s.id === slots.selected);
        mountEmbeddedWatch(watchHost, {
          projectId: state.projectFilter || (selected ? selected.project_id || "" : orderedProjects()[0]?.id || ""),
          sessionId: asked || selected?.id,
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
    // What is of no use before the first project or session.
    later: [modeTabs, planBtn, tidy],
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
    case "terminal":
    case "done":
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
  slots.filters.hidden = slots.compact.hidden = !getHubSessions().length;
  const text = summary.join(" · ");
  if (slots.summary.textContent !== text) slots.summary.textContent = text;
}

// Everything in the preview comes from the same Work read. Merely selecting
// a row must not fetch a transcript, take a decision, start or resume an agent.
function activityFor(s) {
  const snapshot = state.hub?.progress?.[s.id];
  if (!s.live || !isSessionBusyStatus(s.status, s) || !snapshot) return null;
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
  fact("Works in", [s.worktree ? "Its own work copy" : "The project folder", s.sandbox_enabled && "sandboxed"].filter(Boolean).join(", "));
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
  const reload = () => { if (state.hubSlots === slots) loadHubData({ silent: true }); };
  box.append(el("div", { class: "work-peek-manage studio" }, ...sessionActions(s, title, { onRename: reload, onGone: reload })));
  // After the links, so they stay in reach on a small phone.
  const left = state.hub?.left?.[s.id];
  if (left) box.append(leftLines(left));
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
  }, icon("inspect")), sessionMenuButton(title));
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
  const active = getHubSessions().filter((s) => s.project_id === project.id && s.live).length;
  if (active) metaBits.push(el("span", { text: plural(active, "active session", "active sessions") }));
  if (!sessions.length) metaBits.push(el("span", {
    class: "work-project-empty",
    text: state.hub?.has_more ? "No recent sessions" : "No sessions yet",
  }));
  metaBits.push(sandboxBadge(Boolean(project.sandbox_enabled)));

  const profile = quickProfile(project);
  const trust = effectiveTrust(profile);
  const lastProfile = profileSummary(profile, trust);
  const needsModel = needsNativeModel(profile?.harness, profile?.preset);
  const needsAgent = missingAgent(profile?.harness, profile?.model_connection);
  const unavailable = state.presets && missingWorkPreset(profile?.harness, profile?.preset, profile?.model_connection);
  const choose = needsAgent ? "Choose agent" : needsModel || unavailable ? "Choose model"
    : fullTrust(profile?.trust_mode) || (profile && !trust) ? "Choose access"
    : state.presets?.session_only_launch !== true ? "Options…" : "";
  // Options always opens the editor. Start now explicitly reuses the saved choices.
  let access = "";
  if (needsAgent) {
    metaBits.push(el("span", { text: harnessLabel(profile.harness) + " is not installed." }));
  } else if (profile?.harness === "eva") {
    access = needsModel ? "Choose a model to start." :
      profile.native_tools ? "Project tools · " + (trust ? trustLabel(trust) : "Choose access") :
      usesNativePreset(profile.preset) || (state.presets?.native_work_tools && String(profile.preset || "").startsWith("lane:")) ? "Messages only" :
      String(profile.preset || "").startsWith("lane:") ? NATIVE_DIRECT_ACCESS : NATIVE_AUTO_ACCESS;
    metaBits.push(el("span", { text: "Eva Native · " + access }));
  } else if (profile?.model_connection) {
    const info = workConnectionInfo(state.presets, profile.harness, profile.model_connection, trust);
    access = info.tools;
    metaBits.push(el("span", {
      class: "work-project-account", title: access,
      text: [harnessLabel(profile.harness), info.label].filter(Boolean).join(" · "),
    }));
  } else if (profile?.harness === "omp" && profile.preset && profile.preset !== "default") {
    metaBits.push(el("span", { text: "OMP · " + workPresetLabel(profile) }));
  } else if (profile?.agent_model) {
    metaBits.push(el("span", { text: harnessLabel(profile.harness) + " · " + modelAndLevel(profile.agent_model) }));
  }
  const split = el(
    "div",
    { class: "work-split" },
    el("button", {
      class: "btn sm work-split-main",
      type: "button",
      disabled: isStarting,
      text: choose || "Options…",
      title: "Choose agent, model, access and task",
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
      title: lastProfile ? "Start now with " + lastProfile : "Start now",
      attrs: {
        "data-work-start": project.id,
        "aria-label": "Start a session now in " + project.name + (lastProfile ? " with " + lastProfile : "") +
          (access ? ". " + access : ""),
      },
      on: { click: () => handleQuickStart(project) },
    }, el("span", { class: "work-quick-label", text: isStarting ? "Starting…" : "Start now" })) : null,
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
        !project.sandbox_enabled && state.ctx.conversations && el("button", {
          class: "btn sm project-conversations", type: "button", title: "Continue a conversation or start one here",
          attrs: { "data-project-chat": project.id, "aria-label": "Chats in " + project.name, "aria-haspopup": "dialog" },
          on: { click: () => state.ctx.conversations(project) },
        }, icon("chat"), "Chats"),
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
    const key = row.contains(active) && ["data-project-chat", "data-work-launcher", "data-work-start", "data-project-options", "href"]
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

  // While the projects load, a press is kept, so the button stands there from the beginning.
  const nowhere = state.hub ? !projects.length : Boolean(state.hubError);
  slots.startBtn.disabled = slots.startBtn.hidden = nowhere;
  if (state.hub) slots.startBtn.removeAttribute("aria-busy");
  slots.addFolder.classList.toggle("primary", nowhere);
  const isEmpty = Boolean(state.hub) && nowhere && !getHubSessions().length && slots.getViewMode() === "sessions";
  for (const node of slots.later) node.hidden = isEmpty;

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
  slots.overview.textContent = state.hub && (filterId ? filteredProject : visibleProjects.length || sessions.length)
    ? [filterId ? "" : folders, liveCount + " live" + subset].filter(Boolean).join(" · ") : "";
  slots.toolbar.hidden = !visibleProjects.length && (!sessions.length || Boolean(filterId));
  const previewFocus = slots.inspection.contains(document.activeElement) && document.activeElement.getAttribute("href");
  const focused = slots.groupsSlot.contains(document.activeElement) && !previewFocus ? document.activeElement : null;
  const keep = focused && ["data-preview-session", "data-session-id", "data-work-start", "data-work-launcher",
    "data-project-chat", "data-project-options", "data-history-for", "href"].find((k) => focused.hasAttribute(k));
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
        detail: "Add a project you have, or make a new folder. You choose the agent before work starts.",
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
      const { trust_modes, agent_access, omp_session_trust, omp_primary, agent_model, session_only_launch, omp_preset_tools, omp_full_tools, omp_skills, native_work_tools, device_readiness } = report.launch_access;
      return { ...cached, trust_modes, agent_access, omp_session_trust, omp_primary, agent_model, session_only_launch, omp_preset_tools, omp_full_tools, omp_skills, native_work_tools, device_readiness };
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
    reportNeedsYou(hubNeedsYouCount(hubRes));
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
        openLauncherDialog(launch.projectId, launch.prompt, launch.choice);
      } else if (launch.choice?.fromSession || launch.choice?.setup) {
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
    if (!compact && !slots.resumes) {
      slots.resumes = true;
      onResume("launcher", resumeLauncher, { owner: state.root });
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
  else if (agent === "claude" && trust === "edits") tools = "Claude Code may change files in the project.";
  else if (agent === "codex" && trust === "strict") tools = "Codex runs in a read-only sandbox.";
  else if (agent === "codex" && trust === "edits") tools = "Codex may change files and run commands in the project sandbox.";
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
  if (harness === "freehand" && !["experienced_engineer", "turbo"].includes(trust_mode)) changes.push("choose “" + accessLabel(harness, "experienced_engineer") + "” under Access");
  return changes.length ? "Please " + changes.join(" and ") + " or use Agent default." : "";
}

function workDefault(report, selected = "", project = null) {
  // The model that the owner chose for Work goes before everything that follows from an account.
  const chosen = report?.work_default;
  if (chosen && (!selected || selected === chosen.harness)) return chosen;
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
    // The first ready file model can be marked active by its position alone.
    // A fresh project follows the owner's Native preset. A saved project or an
    // explicit local choice keeps its original access, including messages only.
    if (report?.active_native_preset && report.native_local_uses_preset && (!shared?.preset || shared.preset === "default")) {
      const tools = project && !project.last_profile && !project.sandbox_enabled && report.native_work_tools === true &&
        report.native_default_tools === true && nativeChatPresetAvailable(report, NATIVE_CHAT_DEFAULT);
      return { harness, model_connection: "", preset: tools ? NATIVE_CHAT_DEFAULT : "local" };
    }
    const active = report?.presets?.find(p => p.harness === "eva" && p.active && p.ready);
    const preset = shared?.preset === "default" ? "local" : shared?.preset || active?.name || "local";
    return { harness, model_connection: "", preset };
  }
  return { harness, model_connection: shared?.model_connection || "", preset: shared?.preset || "" };
}

/** What Start now uses: the settings of the project, else the usual model. Eva Native then works in the folder like in the
 *  launcher, and the level of this computer says what it asks about. */
function quickProfile(project) {
  if (project.last_profile || !state.presets) return project.last_profile;
  const profile = workDefault(state.presets, "", project);
  const tools = profile?.harness === "eva" && !profile.model_connection && state.presets.native_work_tools === true &&
    !project.sandbox_enabled && (String(profile.preset || "").startsWith("lane:") ||
      (profile.preset === NATIVE_CHAT_DEFAULT && state.presets.native_default_tools === true));
  return tools ? { ...profile, native_tools: true, trust_mode: defaultTrust("", "eva") } : profile;
}

async function handleQuickStart(project) {
  if (!project || state.startingProjectId) return;
  const slots = state.hubSlots;
  state.startingProjectId = project.id;
  state.hubBanner = null;
  renderHubIntoSlots();
  try {
    const payload = { project_id: project.id, session_only: true };
    const profile = quickProfile(project) || workDefault(state.presets);
    const nativeReview = reviewedNativePreset(profile.harness, profile.preset);
    const trust = effectiveTrust(profile);
    if ((profile.native_tools && (!state.presets?.native_work_tools || project.sandbox_enabled ||
        (profile.preset === NATIVE_CHAT_DEFAULT && !state.presets.native_default_tools))) ||
        !trust || fullTrust(profile.trust_mode) || state.presets?.session_only_launch !== true ||
        needsNativeModel(profile.harness, profile.preset) || missingAgent(profile.harness, profile.model_connection) ||
        missingWorkPreset(profile.harness, profile.preset, profile.model_connection)) {
      state.startingProjectId = "";
      renderHubIntoSlots();
      openLauncherDialog(project.id);
      return;
    }
    if (profile.trust_mode) payload.trust_mode = trust;
    if (profile.native_tools) {
      payload.native_tools = true;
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
    if (profile.agent_model) {
      Object.assign(payload, { harness: profile.harness, preset: profile.preset || "", agent_model: profile.agent_model });
    }
    const res = await createWorkSession(payload, nativeReview);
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

function mountDialog(dialog, park = () => {}) {
  closeOpenDialog();
  document.body.append(dialog);
  state.openDialog = dialog;
  dialog.addEventListener("close", () => {
    if (state.openDialog === dialog) state.openDialog = null;
    dialog.remove();
  });
  dialog.addEventListener("cancel", (ev) => { if (ev.target === dialog) park(); });
  dialog.addEventListener("click", (ev) => {
    if (ev.target !== dialog) return;
    park();
    dialog.close();
  });
  if (typeof dialog.showModal === "function") {
    dialog.showModal();
  } else {
    dialog.setAttribute("open", "");
  }
}

// The same review from Chat, or the same project, finds its unfinished launcher again.
function launcherKey(projectId, prompt, choice) {
  return choice?.fromChat ? "chat" : choice?.fromSession ? "session" : prompt ? "handoff" : "project " + projectId;
}

function resumeLauncher(draft) {
  if (state.openDialog?.open) return;
  const { projectId, prompt, choice } = draft.data;
  const gone = projectId && !orderedProjects().some((p) => p.id === projectId);
  if (gone && (choice?.fromChat || choice?.fromSession)) {
    state.hubBanner = {
      kind: "warn", title: "Project unavailable",
      text: "The original project is unavailable. No new session was started.",
    };
    renderHubIntoSlots();
    return;
  }
  openLauncherDialog(projectId, prompt, choice && { ...choice, onStarted: draft.held?.onStarted, onChat: draft.held?.onChat }, draft);
}

// The first message of a new session with its files. When that fails, the session opens with the text
// and the files still in its box.
async function firstMessage(session, message, typed, files, persistent) {
  try {
    await sendWorkSessionInput(session, { message, files: await sendWithSession(session, files), persistent });
    filesWent(session);
  } catch (err) {
    keepMessage(session, typed);
    state.unsentReason = { session, text: err?.message || "The files could not be sent. Send the message again." };
  }
}

function openLauncherDialog(initialProjectId = "", initialPrompt = "", choice = null, draft = null) {
  const projects = orderedProjects();
  const passed = choice ? JSON.parse(JSON.stringify({ ...choice, files: undefined })) : null;
  const draftKey = draft?.key || launcherKey(initialProjectId, initialPrompt, choice);
  const draftSource = draft?.held?.source || JSON.stringify([initialProjectId, initialPrompt, passed]);
  const resumed = Boolean(draft);
  // A new handoff starts from what it brings. The earlier review of the same text is one click away.
  let earlier = null;
  if (!draft) {
    const kept = takeDraft("launcher", draftKey);
    if (kept && !choice && !initialPrompt) {
      draft = kept;
      ({ projectId: initialProjectId, prompt: initialPrompt } = kept.data);
    } else if (kept?.held?.source === draftSource) earlier = { ...kept };
  }
  const saved = draft?.data || null;
  const options = saved?.options || null;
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

  const defaults = (agent) => workDefault(state.presets, agent, findProject());
  const defaultHarness = () => defaults().harness;
  let selectedHarness = String(options?.harness || choice?.harness || initProf?.harness || setupAgent || defaultHarness()).toLowerCase();
  // Setup pins an agent, but its default account may still be loading.
  // An explicit choice in this dialog always wins over a late response.
  let modelTouched = Boolean(options || choice);
  let selectedPreset = "";
  let selectedThinking = "";
  let selectedPrimary = "";
  // An explicitly selected program stays selected when a model supports multiple routes.
  let fixedProgram = Boolean(options?.fixedProgram || setupAgent);
  let cliModel = options?.cliModel || { model: "", effort: "" };
  let accountModels = {};
  const checkingAgents = new Set();
  // The model of a saved choice beside its preset: for Eva Native a level, for the others a model.
  function loadAgentModel(raw) {
    const { model, effort } = isAcp(selectedHarness) ? { model: raw || "", effort: "" } : splitCliModel(raw);
    const native = selectedHarness === "eva" && !connection;
    cliModel = native ? { model: "", effort: "" } : { model, effort };
    if (native) selectedThinking = effort;
  }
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
  if (options?.agent_model || (!options && (!choice || initProf?.agent_model))) {
    loadAgentModel((initProf?.harness ? initProf : defaults(selectedHarness)).agent_model);
  }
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
  // A new Work session can reuse the previous account, not its live grants.
  const accessProfile = (!options && choice?.fromSession) || (saved?.projectId && saved.projectId !== initProj?.id)
    ? initProj?.last_profile : initProf;
  let savedTrust = String(accessProfile?.trust_mode || "").toLowerCase();
  if (accessProfile?.harness && accessProfile.harness !== selectedHarness && savedTrust !== "read_only") savedTrust = "strict";
  let selectedTrust = "";
  function initialTrust() {
    if (!choice?.fromChat) return defaultTrust(savedTrust, selectedHarness);
    const modes = trustModes(selectedHarness);
    const allowed = id => modes.some(m => m.id === id && m.allowed);
    if (savedTrust && allowed(savedTrust)) return savedTrust;
    // A previous server or a different agent may not support Read only.
    // Ask the user to choose instead of silently granting more access.
    if (savedTrust === "read_only") return "";
    return allowed("strict") ? "strict" : "";
  }
  selectedTrust = initialTrust();
  let trustTouched = false;
  let canUseOnce = false;
  let canKeepProfile = false;
  let nativeTools = accessProfile?.harness === "eva" ? accessProfile.native_tools !== false : !choice?.fromSession;
  // Saving is a choice for this launch, never part of a restored draft.
  let rememberScope = "";
  const rememberHint = el("span", { class: "work-check-desc", id: "work-remember-hint" });
  const rememberInput = el("input", {
    type: "checkbox", id: "work-launch-remember",
    attrs: { autocomplete: "off", "aria-labelledby": "work-remember-title", "aria-describedby": rememberHint.id },
    on: { change: () => {
      rememberScope = rememberInput.checked ? launchScope(true) : "";
      syncRemember();
      syncLaunchLabel();
    } },
  });
  const rememberRow = el("label", {
    class: "work-check-row work-launch-remember", htmlFor: rememberInput.id, hidden: true,
  }, rememberInput, el("span", { class: "work-check-copy" },
    el("span", { class: "work-check-title", id: "work-remember-title", text: "Save as project defaults" }), rememberHint));
  const legacySave = el("span", { class: "hint", hidden: true,
    text: "This version of Eva saves settings, including access, for future sessions in this project." });
  let once = null;
  let advisor = Boolean(initProf && initProf.advisor);
  const hasGit = (p) => Boolean(p?.git_branch);
  const savedTree = initProf?.worktree ?? (reviewedProfile ? initProj?.last_profile?.worktree : undefined);
  let worktree = hasGit(initProj) && (typeof savedTree === "boolean" ? savedTree : Boolean(initProj?.active_sessions > 0));
  let submitting = false;
  let launchBlocked = false;

  const dialog = el("dialog", {
    class: "dialog work-dialog",
    attrs: { "aria-labelledby": "work-launcher-title", "data-work-dialog": "launcher" },
  });
  let unfinished;
  const park = () => unfinished.park();
  const draftNote = el("div", { class: "work-draft-note" });
  if (saved) {
    const lines = [
      !resumed && "Your unfinished draft is back. Cancel discards it.",
      saved.fullAccess && "“Allow everything” is off again. Turn it on here if you still want it.",
      saved.projectId && initProj?.id !== saved.projectId && "The project in your draft is unavailable. Check the project below.",
    ].filter(Boolean);
    draftNote.append(...lines.map((text) => notice("warn", text)));
  } else if (earlier) {
    draftNote.append(notice("info", "You changed this review before.", { actions: [el("button", {
      class: "btn sm", type: "button", text: "Continue the earlier review",
      on: { click: () => openLauncherDialog(earlier.data.projectId, earlier.data.prompt, choice, earlier) },
    })] }));
  }

  const pinnedProject = Boolean(choice?.fromSession || choice?.fromChat);
  const source = choice?.fromChat && typeof choice.chatSource === "string" ? choice.chatSource.trim() : "";
  const chatChange = el("span", { attrs: { "aria-live": "polite" } });
  const chatReview = choice?.fromChat ? el("div", { class: "work-chat-review", id: "work-chat-review" },
    el("strong", { text: source ? "From " + source + " Chat" : "From Chat" }),
    " · Only this draft comes along. ", chatChange,
  ) : null;
  const projectBadgeSlot = el("span", { class: "work-launcher-sandbox-slot" });
  const projectPath = el("span", { class: "work-launch-path hint", hidden: true });
  const projectOptions = () => [...projects.map((p) => ({ value: p.id, label: p.name, subtitle: p.folder || "" })), newFolderOption];
  const folderRow = newFolder({
    onMade: (project) => {
      projects.unshift(project);
      projectSelectControl.setOptions(projectOptions(), project.id);
      chooseProject(project.id);
    },
    onCancel: () => {
      projectSelectControl.setOptions(projectOptions(), selectedProjectId);
      syncProjectWarnings();
      syncSubmit();
    },
  });
  function chooseProject(nextVal) {
    if (pinnedProject) return;
    if (nextVal === NEW_FOLDER) {
      // Nothing starts in the project that was chosen before.
      folderRow.open();
      projectPath.hidden = true;
      return syncSubmit();
    }
    folderRow.close();
    once = null;
    if (nextVal !== selectedProjectId) everything.reset();
    selectedProjectId = nextVal;
    const p = findProject();
    const profile = p?.last_profile || {};
    modelTouched = Boolean(choice);
    fixedProgram = Boolean(setupAgent);
    selectedHarness = String(choice?.harness || profile.harness || setupAgent || defaultHarness()).toLowerCase();
    loadPresetValue(profile.harness === selectedHarness ? String(profile.preset || "")
      : choice ? "" : defaults(selectedHarness).preset);
    connection = choice?.model_connection ?? profile.model_connection ??
      (!profile.harness && !choice ? defaults(selectedHarness).model_connection : "");
    if (!choice) loadAgentModel((profile.harness ? profile : defaults(selectedHarness)).agent_model);
    inheritedConnection = choice ? null : connection;
    explicitDefault = false;
    nativeTools = profile.harness !== "eva" || profile.native_tools !== false;
    savedTrust = String(profile.trust_mode || "").toLowerCase();
    if (profile.harness && profile.harness !== selectedHarness && savedTrust !== "read_only") savedTrust = "strict";
    advisorCheck.checked = advisor = Boolean(profile.advisor);
    worktreeCheck.checked = worktree = hasGit(p) && (profile.worktree ?? Boolean(p?.active_sessions));
    trustTouched = false;
    selectedTrust = defaultTrust(savedTrust, selectedHarness);
    buildTrustOptions();
    syncHarnessButtons();
    syncPresets();
    syncTrust();
    syncProjectWarnings();
  }
  const projectSelectControl = customSelect({
    id: "work-launch-project",
    ariaLabel: pinnedProject && initProj ? "Project · " + initProj.name : "Project",
    disabled: pinnedProject,
    value: selectedProjectId,
    options: projectOptions(),
    onChange: chooseProject,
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
          : nativeInput.checked && selectedTrust === "read_only"
            ? "Read only. The model can list, search and read project files. Commands, edits, web and apps are off."
          : nativeInput.checked
            ? "Keep conversation history, edit files and run commands. The model may receive project contents."
            : "Messages only. Each question goes to the model on its own.";
    }
    accessDetails.hidden = nativeMessagesOnly() && state.presets?.native_work_tools === true && Boolean(selectedTrust) && selectedTrust !== "read_only";
    goalField.hidden = !usingNativeTools();
    modelButton.update({ persistent: usingNativeTools() ? goal.panel : null });
  }
  // A Chat account is a provider preset in Native and an account ID in OMP.
  // Carry the ID through unsupported agents too, so the picker blocks launch
  // until the user picks a compatible agent or explicitly changes accounts.
  function carryChatAccount(next) {
    if (!reviewedProfile || (selectedHarness === "eva" && reviewedProfile.lane?.preset === selectedPreset)) return;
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
  function switchHarness(next) {
    if (selectedHarness === next) return;
    everything.reset();
    if (once) {
      selectedTrust = once.previous;
      once = null;
    }
    // Smart and a program’s own settings can have the same ID but different powers.
    const own = agent => ["codex", "claude", "freehand"].includes(agent);
    if ((own(selectedHarness) || own(next)) && ["experienced_engineer", "edits"].includes(selectedTrust || savedTrust)) {
      selectedTrust = savedTrust = "strict";
    }
    selectedHarness = next;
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
          modelTouched = true;
          fixedProgram = true;
          program.open = true;
          if (selectedHarness === h.id) {
            syncModelButton();
            checkCliAgent();
            return;
          }
          const profile = findProject()?.last_profile;
          // A project's shared default belongs to its agent. Keep explicit
          // choices, account handoffs and unavailable pins visible for review.
          const current = connection && workConnectionInfo(connectionReport, selectedHarness, connection);
          const savedPin = profile?.harness === selectedHarness && profile.model_connection === connection;
          const inherited = connection === inheritedConnection && !current?.blocked && (!savedPin || current?.row?.shared === true);
          carryChatAccount(h.id);
          switchHarness(h.id);
          const preferred = defaults(selectedHarness);
          const saved = profile?.harness === selectedHarness;
          if (!choice && !explicitDefault && (!connection || inherited)) {
            connection = saved ? profile.model_connection || "" : preferred.model_connection;
            inheritedConnection = connection;
          }
          cliModel = { model: "", effort: "" };
          loadPresetValue(reviewedProfile && connection ? "default"
            : selectedHarness === "eva" && reviewedNative ? reviewedNative
            : reviewedProfile?.harness === selectedHarness ? reviewedProfile.preset
            : saved ? String(profile.preset || "") : connection ? "default" : preferred.preset);
          const usual = saved ? profile : preferred;
          if (!choice && (usual.model_connection || "") === connection && usual.preset === selectedPreset) loadAgentModel(usual.agent_model);
          if (selectedHarness === "eva" && reviewedProfile?.preset === selectedPreset) loadAgentModel(reviewedProfile.agent_model);
          buildTrustOptions();
          syncHarnessButtons();
          syncPresets();
          checkCliAgent();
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
      if (usesNativePreset(selectedPreset)) harnessHint.textContent = "Messages only.";
      else if (chatReview) harnessHint.textContent = selectedPreset.startsWith("lane:") ? NATIVE_DIRECT_ACCESS : NATIVE_AUTO_ACCESS;
      else harnessHint.append(
        NATIVE_DIRECT_ACCESS + " " + NATIVE_AUTO_ACCESS,
        el("br"),
        el("a", { class: "link", href: "#/", text: "Open Chat for Eva’s project tools →" }),
      );
    }
    harnessHint.hidden = !harnessHint.textContent || missingAgent(selectedHarness, connection);
    // Keep Native routing limits next to the model. File grants are explained
    // alongside the access choices they apply to.
    (selectedHarness === "eva" ? agentGuide : accessGuide).append(harnessHint);
    for (const btn of harnessBtns) {
      const id = btn.dataset.harness;
      btn.hidden = isAcp(id) && selectedHarness !== id && !state.presets?.agent_sign_in?.[id]?.installed;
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
  const presetField = el("div", { class: "field work-preset-field" }, presetLabel, presetSelect);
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
  // The levels a model on your own server takes. The preset names the model.
  const nativeLevels = () => selectedHarness === "eva" && !connection && selectedPreset.startsWith("lane:") &&
    presetsForHarness("eva").find(p => p.name === selectedPreset)?.thinking_levels || [];
  const choosesCliModel = () => hasOwnModels(selectedHarness) &&
    state.presets?.agent_model === true && !missingAgent(selectedHarness, connection);
  const cliModels = () => connection ? accountModels[connection] || []
    : hostSignIn(connectionReport, selectedHarness)?.models || [];
  // Runs only after the owner picks the agent or opens its model list, never when the page loads.
  async function checkCliAgent() {
    if (!choosesCliModel() || (connection && workConnectionInfo(connectionReport, selectedHarness, connection).blocked)) return;
    const agent = selectedHarness, account = connection;
    const key = account || agent;
    if (checkingAgents.has(key)) return;
    const known = hostSignIn(connectionReport, agent);
    if (account ? accountModels[account] : !known || (known.state === "signed_in" && known.models.length)) return;
    // The owner may have signed in since the last look.
    const recheck = known?.state === "signed_out";
    checkingAgents.add(key);
    const found = await checkAgentSignIn(account ? { action: "models", id: account } : { action: "host", agent, recheck }).catch(() => null);
    checkingAgents.delete(key);
    if (!found || state.openDialog !== dialog) return;
    if (isAcp(agent)) loadMenu({ force: true });
    if (account) accountModels = { ...accountModels, [account]: found.choices || [] };
    else if (connectionReport?.agent_sign_in) {
      connectionReport = { ...connectionReport, agent_sign_in: { ...connectionReport.agent_sign_in,
        [agent]: { ...connectionReport.agent_sign_in[agent], ...found } } };
    }
    syncThinkingField();
    syncPresetDetail();
  }
  const mainSelect = customSelect({
    id: "work-launch-model", ariaLabel: "Main model", searchable: true, searchThreshold: 1,
    filterGroups: true, wideMenu: true, onOpen: () => checkCliAgent(),
    onChange: value => {
      modelTouched = true;
      if (choosesCliModel()) {
        cliModel = { model: value, effort: cliEfforts(cliModels(), value).includes(cliModel.effort) ? cliModel.effort : "" };
        syncThinkingField();
        syncModelButton();
        return;
      }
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
    presetField.hidden = choosesCliModel();
    if (choosesCliModel()) {
      const rows = cliModels().map(m => ({ value: m.id, label: m.label, subtitle: m.id === m.label ? "" : m.id }));
      if (cliModel.model && !rows.some(row => row.value === cliModel.model)) rows.push({ value: cliModel.model, label: cliModel.model });
      mainModelField.hidden = false;
      primaryReset.hidden = true;
      mainSelect.setOptions([{ value: "", label: harnessLabel(selectedHarness) + " default", subtitle: "The model this agent is set to use" }, ...rows], cliModel.model);
      return;
    }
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
      if (choosesCliModel()) {
        cliModel = { ...cliModel, effort: nextVal };
        syncModelButton();
        return;
      }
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
  const initEverything = !saved && choice?.fromChat ? choice.allowEverything || null : null;
  const everything = everythingChoice(() => { syncTrust(); syncProjectWarnings(); }, initEverything, !saved && !choice?.fromChat);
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
  const launchScope = (withAccess = false) => JSON.stringify([selectedProjectId, selectedHarness, effectiveWorkPreset(),
    sessionPrimary(), connection, worktree, advisor, usingNativeTools(), withAccess && selectedTrust]);
  let everythingScope = "";
  const savesProfile = () => !once && !everything.chosen() && (!canKeepProfile || (rememberInput.checked && Boolean(rememberScope)));

  function syncRemember() {
    const temporary = once || everything.chosen();
    if (rememberInput.checked && (temporary || rememberScope !== launchScope(true))) {
      rememberInput.checked = false;
      rememberScope = "";
    }
    rememberRow.hidden = !canKeepProfile || !findProject();
    rememberInput.disabled = Boolean(temporary) || refreshing;
    rememberHint.textContent = temporary ? "This access is for this session only. Project settings stay unchanged."
      : rememberInput.checked ? "Start now will reuse these settings, including access. OMP model overrides and tool selections stay in this session."
      : "This session only. Select to reuse the agent, account, preset and access with Start now.";
    legacySave.hidden = refreshing || canKeepProfile || Boolean(once) || !findProject();
  }

  function syncSessionAccess() {
    if (everything.chosen() && everythingScope && everythingScope !== launchScope()) {
      everything.reset();
      paintTrust();
      syncProjectWarnings();
    }
    const native = usingNativeTools();
    everything.sync(canKeepProfile && Boolean(selectedTrust) && selectedTrust !== "read_only" &&
      (native || selectedHarness === "omp") && Boolean(findProject()), native);
    everythingScope = everything.chosen() ? launchScope() : "";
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
    syncRemember();
    onceBox.hidden = !show || everything.chosen();
    if (!show) return;
    onceBox.classList.toggle("is-selected", Boolean(once));
    const active = !once && selectedTrust === "experienced_engineer";
    onceButton.hidden = active && canKeepProfile;
    onceTitle.textContent = once ? "Hands-free this session"
      : active && !canKeepProfile ? "Keep project defaults" : "Hands-free edits and tests";
    onceHint.textContent = !allowed ? "Requires at least Balanced on the computer running Eva."
      : once ? "OMP still asks before pushes, installs and secrets. Project settings stay unchanged."
      : active && canKeepProfile ? "Pushes, installs and secrets still need approval."
      : active ? "Try these settings without changing what Start now uses."
      : "Let OMP make routine changes here without asking. Pushes, installs and secrets still need approval.";
    onceButton.disabled = !allowed || refreshing;
    onceButton.textContent = once ? "Undo" : "Use once";
    onceButton.setAttribute("aria-label", once ? "Undo hands-free access for this session"
      : active ? "Use these settings once" : "Use once for hands-free work in this session");
  }
  const optionsValue = el("span", { class: "work-setting-value" });
  const optionsPanel = el("details", { class: "work-advanced" });
  const pluginPicker = workPluginPicker({ onChange: () => syncSubmit() });
  if (saved) pluginPicker.restore(saved.plugins);
  const skillPicker = workSkillPicker({ onChange: () => syncSubmit() });
  if (saved?.skills) skillPicker.restore(saved.skills);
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
      (reviewingNativePreset() && (!connectionReport || !nativeChatPresetAvailable(state.presets, selectedPreset, reviewedProfile)));
  }

  function conflict() {
    return connection && connectionConflict(findProject(), {
      harness: selectedHarness, preset: selectedPreset, advisor, trust_mode: selectedTrust,
    });
  }

  // Everything the person chose here. "Use once" and "Allow everything" are confirmations, so a draft
  // keeps the access that was chosen before them.
  function draftValues() {
    return {
      projectId: selectedProjectId, prompt: promptInput.value, choice: passed,
      fullAccess: everything.chosen(),
      // Until the models arrive, the agent shown is only a guess.
      options: refreshing && !modelTouched ? null : {
        harness: selectedHarness, fixedProgram, preset: effectiveWorkPreset(), omp_primary: sessionPrimary(), cliModel, model_connection: connection,
        agent_model: selectedHarness === "eva" && !connection ? joinCliModel("", selectedThinking) : "",
        trust_mode: once?.previous ?? selectedTrust,
        advisor, worktree, reviewedNative, native_tools: nativeTools,
      },
      plugins: pluginPicker.draft(),
      skills: skillPicker.draft(),
      open: [optionsPanel, accessDetails].map((section) => section.open),
      scroll: dialog.querySelector(".dialog-body").scrollTop,
    };
  }

  function syncConnection() {
    syncNativeTools();
    syncSessionAccess();
    const picker = workConnectionPicker({
      report: connectionReport, harness: selectedHarness, value: connection, trust: selectedTrust, conflict: conflict(),
      onChange: (value) => {
        connection = value;
        cliModel = { model: "", effort: "" };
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
    const modes = trustModes(selectedHarness);
    accessValue.textContent = everything.chosen() ? ALLOW_ALL_LABEL : once ? "Smart · once" : selectedTrust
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
      copy.textContent = native && selectedHarness !== "omp" && !state.presets?.agent_access
        ? (selectedHarness === "freehand" && input.value !== "experienced_engineer"
          ? "This sign-in needs Smart." : signInTools(selectedHarness, input.value))
        : mode.description;
    }
    pluginPicker.sync({
      enabled: state.ctx.ompWorkPlugins && !absent, project: findProject(), agent: selectedHarness, account: connection,
      preset: effectiveWorkPreset(), target: presetToolTarget(), effort: selectedThinking,
      trust: selectedTrust, worktree, advisor, unavailable: refreshing || picker.blocked,
      full: state.presets?.omp_full_tools,
    });
    skillPicker.sync({ enabled: Boolean(state.presets?.omp_skills) && !absent && selectedHarness === "omp", projectId: selectedProjectId });
    launchBlocked = picker.blocked || absent;
    syncSubmit();
  }

  // Let people type as soon as the dialog opens. Wait for the model, access and
  // plugin checks before a click or Enter can submit an older selection.
  function syncSubmit() {
    submitBtn.disabled = submitting || voiceListens("work-launch-voice") || refreshing || everything.pending() || files.reading() || launchCheckFailed || !folderRow.box.hidden || !state.presets || launchBlocked ||
      !selectedTrust || (selectedTrust === "read_only" && !usingNativeTools()) || primaryUnavailable() || presetUnavailable() ||
      needsNativeModel(selectedHarness, selectedPreset) || Boolean(conflict()) || Boolean(pluginPicker.waiting()) ||
      skillPicker.waiting();
    syncLaunchLabel();
    syncModelButton();
  }

  // One menu sets the agent, the account, the model and the level together.
  const modelButton = modelMenu({ id: "work-launch-pick", place: "work", wide: true, label: "Model and effort", onPick: applyPick });
  const goal = persistence({ changed: () => modelButton.update({}) });
  const { button: goalButton, line: goalLine } = goal.panel();
  const goalField = el("div", { class: "work-launch-goal", hidden: true }, goalButton, goalLine);
  const programValue = el("span", { class: "work-setting-value" });
  const program = el("details", { class: "work-program" });
  function syncModelButton() {
    const view = workModelView({
      harness: selectedHarness, label: harnessLabel(selectedHarness), preset: selectedPreset, connection, primary: sessionPrimary(),
      effort: selectedThinking, cliModel, omp: ompDefaultPresetMeta(), base: selectedHarness === "omp" && basePrimary(),
      presets: presetsForHarness(selectedHarness).filter(p => p.ready !== false),
      native: state.presets?.active_native_preset, localUsesPreset: state.presets?.native_local_uses_preset,
      account: connection ? workConnectionInfo(connectionReport, selectedHarness, connection)?.row : null,
      onPreset: name => {
        modelTouched = true;
        connection = "";
        inheritedConnection = null;
        explicitDefault = true;
        loadPresetValue(name);
        syncPresets();
      },
    });
    const id = selectedHarness === "eva" ? "harness" : selectedHarness;
    modelButton.update({ ...view, disabled: submitting || !state.presets,
      program: fixedProgram ? { id, label: harnessLabel(selectedHarness) } : null,
      allow: fixedProgram ? (account, row) => row?.route
        ? routeIn(row, id).work.harness === selectedHarness : account.engine === id : null,
    });
    programValue.textContent = harnessLabel(selectedHarness);
    // What needs an answer is never folded away.
    if (state.presets && (launchBlocked || presetUnavailable() || primaryUnavailable() || conflict())) program.open = true;
  }
  async function applyPick({ work, fresh }) {
    modelTouched = true;
    // Eva saved this model for its account a moment ago.
    if (fresh) {
      const report = await workInventory(state.hubSlots, { fresh: true }).catch(() => null);
      if (state.openDialog !== dialog || !dialog.open) return;
      if (report) connectionReport = state.presets = report;
    }
    if (fixedProgram && work.harness !== selectedHarness) return;
    switchHarness(work.harness);
    connection = work.model_connection;
    inheritedConnection = null;
    explicitDefault = !connection;
    loadPresetValue(work.preset);
    loadAgentModel(work.agent_model);
    buildTrustOptions();
    syncHarnessButtons();
    syncPresets();
    syncTrust();
  }

  function syncPresetDetail() {
    syncNativeTools();
    syncProjectWarnings();
    const list = presetsForHarness(selectedHarness);
    const cur = list.find((p) => p.name === selectedPreset) || (selectedHarness === "omp" || selectedPreset.startsWith("lane:") ? null : list[0]);
    if (missingAgent(selectedHarness, connection)) {
      presetHint.hidden = false;
      presetHint.replaceChildren(harnessLabel(selectedHarness) + " is not installed. Choose another agent or ",
        el("a", { class: "link", href: "#/models?tab=agents", text: "open agent setup" }), ".");
      return;
    }
    if (needsNativeModel(selectedHarness, selectedPreset)) {
      const options = list.some(p => p.ready && p.name !== "local");
      presetHint.hidden = false;
      presetHint.replaceChildren(options ? "Choose a saved preset above or " : "",
        el("a", { class: "link", href: "#/models", text: options ? "connect a model" : "Connect a model" }),
        " to start. Your draft stays here.");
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
    const hostState = choosesCliModel() && !connection ? hostSignIn(connectionReport, selectedHarness)?.state : "";
    if (hostState) line = signInText(hostState);
    if ((!state.presets?.native_work_tools || (!usingNativeTools() && !nativeMessagesOnly())) && !connection && selectedHarness === "eva" && cur?.ready !== false) {
      const access = selectedPreset.startsWith("lane:") || usesNativePreset(selectedPreset)
        ? "Text replies only, one message at a time."
        : "Work trust modes don’t limit a command-line tool’s own access.";
      line = [line, access].filter(Boolean).join(" ");
    }
    presetHint.textContent = line;
    if (hostState === "signed_out") {
      presetHint.append(" · ", el("a", { class: "link", href: "#/terminal?preset=" + selectedHarness + "-login", text: "Sign in" }));
    }
    presetHint.hidden = !line;
  }

  function syncThinkingField() {
    syncPrimary();
    if (choosesCliModel()) {
      const levels = cliEfforts(cliModels(), cliModel.model);
      const usual = cliModels().find(m => m.id === cliModel.model)?.default_effort;
      thinkingField.hidden = !levels.length;
      thinkingSelectControl.setOptions([{ value: "", label: usual ? "Default (" + formatEffortLabel(usual) + ")" : "Model default" },
        ...levels.map(level => ({ value: level, label: formatEffortLabel(level) }))], cliModel.effort);
      return;
    }
    const own = nativeLevels();
    if (own.length) {
      if (!own.includes(selectedThinking)) selectedThinking = "";
      const usual = presetsForHarness("eva").find(p => p.name === selectedPreset).thinking_level;
      thinkingField.hidden = false;
      thinkingSelectControl.setOptions([{ value: "", label: usual ? "Default (" + formatEffortLabel(usual) + ")" : "Default" },
        ...own.map(level => ({ value: level, label: formatEffortLabel(level) }))], selectedThinking);
      return;
    }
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
    const modes = trustModes(selectedHarness);
    const locked = modes.filter((m) => !m.allowed);
    // Both Balanced-gated modes share the same requirement. Show it once and keep
    // their descriptions.
    const balancedLocked = locked.filter((m) => m.reason.includes("eva level balanced"));
    const sameLimit = balancedLocked.length > 1;
    trustHint.hidden = !locked.length || (!trialPage && !sameLimit);
    const lockedLabels = balancedLocked.map((m) => m.label);
    const unlock = lockedLabels.length > 1
      ? lockedLabels.slice(0, -1).join(", ") + " and " + lockedLabels.at(-1)
      : lockedLabels[0] || "these choices";
    trustHint.textContent = trustHint.hidden ? "" : trialPage
      ? "If your launcher offers Trial safety, choose Balanced there and reopen Work."
      : "To unlock " + unlock + ", run " + workLevelRaiseCommand(state.hub?.work_level, "balanced") + " once on the computer running Eva.";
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
            everything.reset();
            selectedTrust = savedTrust = m.id;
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
            class: "work-trust-option",
            htmlFor: inputId,
            attrs: { "data-allowed": m.allowed ? "true" : "false", "data-trust-option": m.id },
          },
          input,
          el(
            "span",
            { class: "work-trust-copy" },
            el("span", { class: "work-trust-head" },
              el("span", { class: "work-trust-title", text: m.label }),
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
    paintTrust();
  }

  // Nobody chose a mode for this project, so Eva uses the usual mode.
  const usesUsualTrust = () => ["eva", "omp"].includes(selectedHarness) && !once && !savedTrust &&
    !choice?.fromChat && selectedTrust === "experienced_engineer";

  function paintTrust() {
    const modes = trustModes(selectedHarness);
    if (!modes.some((m) => m.id === selectedTrust && m.allowed)) {
      selectedTrust = initialTrust();
    }
    if (!selectedTrust) accessDetails.open = true;
    for (const input of trustInputs) {
      input.checked = !everything.chosen() && input.value === selectedTrust;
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
    submitBtn.setAttribute("aria-busy", String(submitting || refreshing || files.reading()));
    submitBtn.textContent = submitting ? "Starting…" : refreshing ? "Checking setup…" : files.reading() ? "Reading files…"
      : voiceListens("work-launch-voice") ? "Finish dictation first"
      : everything.chosen() ? "Start with everything allowed" : savesProfile() ? "Start and save settings" : "Start session";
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
    projectBadgeSlot.textContent = p.sandbox_enabled ? "Sandboxed" : "No sandbox";
    projectBadgeSlot.classList.toggle("is-sandboxed", Boolean(p.sandbox_enabled));
    worktreeHint.textContent = !hasGit(p)
      ? "This folder has no Git, so sessions share it."
      : p.active_sessions > 0
        ? "Another session is already working in this folder."
        : "Work in a separate git worktree so your main checkout stays clean.";
    const direct = nativeMessagesOnly();
    const allOff = everything.chosen();
    submitBtn.classList.toggle("danger", allOff);
    submitBtn.classList.toggle("primary", !allOff);
    syncLaunchLabel();
    if (selectedTrust === "read_only" && !usingNativeTools()) {
      warningsSlot.append(notice("warn", "Read only needs Native project tools. Enable them or choose another access mode."));
    } else if (!selectedTrust && savedTrust === "read_only") {
      warningsSlot.append(notice("warn", "Read only is unavailable here. Choose another access mode to continue."));
    } else if (allOff) {
      warningsSlot.append(everything.warning());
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

  const launchMic = voiceButton({
    id: "work-launch-voice", input: promptInput, draft: () => promptInput,
    hints: () => [findProject()?.name, harnessLabel(selectedHarness)],
    changed: () => { if (dialog.open) syncSubmit(); },
    // Starting a session always needs an explicit press after transcription.
    send: () => {}, late: () => {},
  });
  dialog.addEventListener("close", () => releaseVoice("work-launch-voice", promptInput), { once: true });

  const files = workFiles({ id: "work-launch-files", changed: () => {
    addFiles.disabled = submitting;
    if (files.list().length) clear(errorSlot);
    syncSubmit();
  } });
  const addFiles = el("button", { class: "btn sm quiet", type: "button", id: "work-launch-add", on: { click: files.chooser.choose } },
    icon("attach"), "Add files, pictures or a video");
  // Only Eva Native with project tools takes files. The box says so before anything is sent.
  const noFiles = () => (usingNativeTools() ? "" : (selectedHarness === "eva" ? "This session takes only text." :
    harnessLabel(selectedHarness) + " takes no files with its first message.") + " To send files, choose Eva Native with project tools.");

  const promptSecrets = el("div", { id: "work-launch-secret-bar", class: "secret-paste-bar", hidden: true });
  attachPastedSecretGuard({ inputEl: promptInput, barEl: promptSecrets });

  const errorSlot = el("div", {
    class: "work-dialog-error",
    attrs: { role: "alert", "data-launcher-error": "true" },
  });
  function switchToChat() {
    if (submitting) return;
    const problem = voiceListens("work-launch-voice") ? "Finish dictation before changing views."
      : !folderRow.box.hidden || !findProject() ? "Choose a project first."
      : files.reading() || files.list().length ? "Remove attachments before moving this text to Chat."
      : choice?.fromChat ? choice.onChat?.(promptInput.value)
      : state.ctx.workChat(findProject().id, promptInput.value);
    if (problem !== true) {
      errorSlot.replaceChildren(notice("warn", problem || "The original chat is unavailable. Your draft is still here."));
      return;
    }
    if (choice?.fromChat) unfinished.done();
    else park();
    dialog.close();
  }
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
      el("span", { id: "work-launch-trust-label", text: "Access" }), accessValue, icon("chevron")),
    trustList, trustHint, accessGuide);

  const form = el(
    "form",
    {
      class: "work-dialog-form",
      on: {
        submit: async (ev) => {
          ev.preventDefault();
          if (voiceListens("work-launch-voice")) return;
          if (!submitting && handleTemplateCommand(promptInput, "Work")) return;
          if (submitting || submitBtn.disabled || !selectedTrust || presetUnavailable() || primaryUnavailable() || conflict() ||
              workConnectionInfo(connectionReport, selectedHarness, connection).blocked) return;
          const p = findProject();
          if (!p || (pinnedProject && p.id !== initialProjectId)) {
            clear(errorSlot);
            errorSlot.append(notice("danger", "Choose a project first."));
            return;
          }
          const sending = goodFiles(files.list());
          if (sending.length && noFiles()) {
            clear(errorSlot);
            errorSlot.append(notice("danger", noFiles()));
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
            // Nobody chose it, so Eva takes the one that goes with the model.
            const nativeReview = reviewedNativePreset(selectedHarness, payload.preset);
            if (usesUsualTrust()) delete payload.trust_mode;
            if (usingNativeTools()) payload.native_tools = true;
            const persistent = usingNativeTools() && goal.armed() ? goal.limits() : null;
            if (persistent && !promptInput.value.trim()) throw new Error("Write the goal first.");
            if (everything.chosen()) payload.allow_everything = everything.boxes();
            const tools = pluginPicker.accounts();
            if (canKeepProfile && !savesProfile()) payload.session_only = true;
            if (sessionPrimary()) payload.omp_primary = sessionPrimary();
            const agentModel = choosesCliModel() || (selectedHarness === "eva" && connection) ? joinCliModel(cliModel.model, cliModel.effort)
              : nativeLevels().includes(selectedThinking) && joinCliModel("", selectedThinking);
            if (agentModel) payload.agent_model = agentModel;
            const skills = skillPicker.names();
            if (skills.length) payload.omp_skills = skills;
            if (tools.length) {
              payload.omp_plugins = tools;
              if (pluginPicker.reach() === "full") payload.omp_tools = "full";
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
            const message = promptText ? await keepDraftSecrets(promptText) ?? promptText : "";
            // The files need the session first. Then the task goes out with them.
            if (message && !sending.length) {
              payload.prompt = message;
              if (persistent) payload.persistent = persistent;
            }
            if (connection || explicitDefault || reviewedProfile || supportsAccounts(connectionReport) || p.last_profile?.model_connection) {
              payload.model_connection = connection;
            }
            if (reviewingNativePreset()) {
              const latest = await fetchLocalPresets().catch(() => null);
              if (state.openDialog !== dialog || !dialog.open) return;
              if (!nativeChatPresetAvailable(latest, selectedPreset, reviewedProfile)) {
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
            const res = await unfinished.submit(() => createWorkSession(payload, nativeReview));
            if (sending.length && res?.session?.id) await firstMessage(res.session.id, message, promptText, sending, persistent);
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
      draftNote.childElementCount ? draftNote : null,
      chatReview,
      el("div", { class: "work-launch-main" },
        el("div", { class: "field work-dialog-project-bar" },
          el("label", { class: "field-label", htmlFor: "work-launch-project" }, icon("folder"), "Project"),
          projectSelect,
          el("div", { class: "work-launch-scope" }, levelBadge, projectBadgeSlot),
          folderRow.box,
          projectPath,
        ),
        el("div", { class: "field work-launch-task" },
          el("div", { class: "work-task-heading" },
            el("label", { class: "field-label", htmlFor: "work-launch-prompt" },
              "Task", el("span", { class: "work-task-optional", text: "Optional" })),
            state.ctx.workChat && el("button", { id: "work-launch-switch", type: "button", class: "btn sm quiet",
              text: choice?.fromChat ? "Return draft to chat" : "Use draft in new chat", on: { click: switchToChat } }),
          ),
          files.row,
          voiceLine("work-launch-voice"),
          withTemplates(promptInput, "Work"),
          promptSecrets,
          el("div", { class: "work-launch-tools" }, addFiles, files.chooser, launchMic),
        ),
        el("div", { class: "work-launch-settings" }, optionsPanel, pluginPicker.box, skillPicker.box, rememberRow, legacySave),
      ),
      el("div", { class: "work-launch-config" },
        el("div", { class: "field work-launch-agent" }, el("span", { class: "field-label", text: "Agent" }), harnessGroup),
        el("div", { class: "field work-pick-field" }, el("span", { class: "field-label", text: "Model" }), modelButton, presetHint, connectionHint, agentGuide, nativeRow, goalField),
        el("div", { class: "work-launch-settings" },
          program,
          accessDetails,
          everything.box,
          onceBox,
        ),
      ),
    ),
    el("div", { class: "work-launch-footer" },
      warningsSlot,
      errorSlot,
      el("div", { class: "work-dialog-actions" },
        choice?.fromChat
          ? el("a", { class: "btn quiet", href: "#/", text: "Back to Chat", on: { click: () => { park(); dialog.close(); } } })
          : el("button", { class: "btn quiet", type: "button", text: "Cancel",
            on: { click: () => { dialog.close(); unfinished.discard(); } } }),
        submitBtn,
      ),
    ),
  );

  program.append(
    el("summary", {}, el("span", { text: "Agent settings" }), programValue, icon("chevron")),
    el("div", { class: "work-model-fields" },
      el("div", { class: "work-model-pair" }, presetField, mainModelField), connectionField, thinkingField, quickSwitchBar));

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
        on: { click: () => { park(); dialog.close(); } },
      }, icon("close")),
    ),
    form,
  );

  syncHarnessButtons();
  syncPresets();
  buildTrustOptions();
  syncTrust();
  syncProjectWarnings();
  mountDialog(dialog, park);
  unfinished = openDraft("launcher", {
    key: draftKey, root: dialog, restored: Boolean(saved),
    label: choice?.fromSession ? "Review a new session" : "Start a Work session",
    snapshot: draftValues,
    // Models and access can change while they load. Only a choice made here counts.
    compare: () => { const { open, scroll, ...values } = draftValues(); return { ...values, files: files.list().map((file) => file.name) }; },
    held: () => ({ onStarted: choice?.onStarted, onChat: choice?.onChat, source: draftSource, files: files.list() }),
  });
  dialog.addEventListener("close", unfinished.end, { once: true });
  if (saved) {
    [optionsPanel.open, accessDetails.open] = saved.open;
    restoreScroll(dialog.querySelector(".dialog-body"), saved.scroll);
  }

  takeFiles("launcher", { area: dialog, input: promptInput, onFiles: files.add, why: noFiles,
    onRefused: (why) => { clear(errorSlot); errorSlot.append(notice("warn", why)); } });
  const brought = draft?.held?.files || choice?.files || [];
  if (brought.length) {
    // What Chat could not use is looked at again, because Work takes more.
    files.set(goodFiles(brought).filter((file) => file.blob).map((file) => ({ ...file, id: "" })));
    const again = brought.filter((file) => file.problem && file.source).map((file) => file.source);
    if (again.length) files.add(again);
  }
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
      const untouched = !unfinished.dirty();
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
        loadAgentModel(resolved.agent_model);
      }
      syncHarnessButtons();
      syncPresets();
      if (!trustTouched && (!connection || choice?.fromChat)) selectedTrust = initialTrust();
      buildTrustOptions();
      syncTrust();
      syncProjectWarnings();
      pendingConfig.replaceWith(config);
      if (untouched) unfinished.rebase();
    })
    .catch(() => {
      if (state.openDialog !== dialog || submitting) return;
      pendingConfig.textContent = "Models unavailable.";
      const untouched = !unfinished.dirty();
      refreshing = false;
      launchCheckFailed = true;
      connectionReport = null;
      syncPresets();
      if (untouched) unfinished.rebase();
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

wireWorkMenus({
  session: (id) => id ? getHubSessions().find((s) => s.id === id) : state.session,
  title: (s) => sessionTitle(s, state.session?.id === s.id ? sortedEvents() : null),
  agent: sessionAgentLabel,
  preview: (id) => {
    state.hubSlots.pinned = true;
    showPreview(state.hubSlots, id);
  },
  saved: (saved) => {
    if (state.sessionSlots && state.session?.id === saved.id) {
      state.session = { ...state.session, title: saved.title };
      renderSessionHeader();
    } else void loadHubData({ silent: true });
  },
  gone: () => state.hubSlots ? void loadHubData({ silent: true }) : navigateTo("#/work"),
  project: (id) => getHubProjects().find((p) => p.id === id),
  projectOptions: openProjectOptionsDialog,
});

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
          "With this project’s " + accessLabel(project.last_profile.harness, project.last_profile.trust_mode) +
            " setting, routine commands could reach files outside the project.",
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

  const manageSlot = el("div", { class: "work-session-manage studio" });
  const nowEl = el("p", { class: "work-session-now", attrs: { "data-work-now": "true" } });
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
    title: "Close this session for good. Its history stays readable.",
    attrs: { "data-session-end": "true" },
    on: { click: () => handleEndSession() },
  });
  const handoverBtn = el("button", {
    class: "btn sm quiet", type: "button", text: "Create handover",
    title: "Write down where this work stands so another agent can continue.",
    on: { click: () => handleHandover() },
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
    on: { click: handleArtifactClick },
  });
  const pendingSlot = el("div", { class: "work-pending-cards", attrs: { "data-work-pending": "true" } });

  // Composer stays mounted in place so text and focus are never lost on updates.
  const queueBar = el("div", {
    class: "work-queue-bar",
    hidden: true,
    attrs: { "aria-label": "Queued messages", "data-work-queue-bar": "true" },
  });
  let composing = false;
  const composerInput = el("textarea", {
    id: "work-composer-input",
    class: "work-composer-input",
    value: state.composerDraft,
    rows: 2,
    placeholder: "Message the agent…",
    attrs: { "aria-label": "Message to the agent", "aria-describedby": metaSlot.id },
    on: {
      compositionstart: () => { composing = true; },
      compositionend: () => { composing = false; },
      input: (ev) => {
        state.composerDraft = ev.target.value;
        keepMessage(state.sessionId, state.composerDraft);
        state.pendingSubmissionId = "";
        syncComposerButtons();
      },
      keydown: (ev) => {
        if (ev.defaultPrevented || composing || ev.isComposing || ev.keyCode === 229) return;
        if (ev.repeat && (ev.key === "Escape" || ev.key === "Enter")) {
          ev.preventDefault();
          return;
        }
        if (ev.key === "Escape") {
          if (state.session && isSessionBusyStatus(state.session.status, state.session) && isLiveSession(state.session)) {
            ev.preventDefault();
            handleInterruptSession();
          }
          return;
        }
        if (ev.key === "Enter" && !ev.shiftKey && !ev.ctrlKey && !ev.metaKey) {
          const pending = state.sessionSlots?.queueing;
          if (pending) {
            ev.preventDefault();
            if (!ev.altKey && !pending.stopped && queueShortcut(state.sessionSlots)) {
              pending.guide = true;
              composerInput.placeholder = "Sending guidance…";
            }
            return;
          }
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
          if (!ev.altKey && canSteerWorkQueue() && queueShortcut(state.sessionSlots)) {
            const first = state.queue.find(canSteerQueued);
            if (first) return handleSendHeld(first);
          }
          handleComposerSubmit(composerMode());
        }
      },
    },
  });
  const omp = ompSession({
    id: state.sessionId, input: composerInput, refresh: () => syncComposerButtons(),
    read: () => ({ session: state.session, events: sortedEvents(), busy: isSessionBusyStatus(state.session?.status, state.session) }),
    openSession: (id) => navigateTo("#/work/s/" + encodeURIComponent(id)),
    openDetails: () => { if (drawerBtn.getClientRects().length && !state.drawerOpen) drawerBtn.click(); else sidePane.focus(); },
  });
  const composerHint = el("div", { class: "work-composer-hint" });
  const files = workFiles({ key: state.sessionId, id: "work-files", changed: (edited) => {
    if (state.sessionSlots?.files !== files) return;
    if (edited) state.pendingSubmissionId = state.composerError = "";
    syncComposerButtons();
    // The box grew. Someone at the end of the conversation stays there.
    if (latestBtn.hidden) scrollToBottom();
  } });
  const copyDraft = state.ctx.workChat && (() => {
    const session = state.session;
    if (!session?.project_id || session.id !== state.sessionId || state.composerBusy || state.resumeBusy) return;
    const problem = voiceListens("work-voice") ? "Finish dictation before changing views."
      : files.reading() || files.list().length || omp.reading() || omp.images().length ? "Remove attachments before moving this text to Chat."
      : state.ctx.workChat(session.project_id, composerInput.value, session.id);
    if (problem !== true) { state.composerError = problem; syncComposerButtons(); }
  });
  const chatBtn = el("button", {
    id: "work-review-chat", class: "btn sm quiet", type: "button", text: "Chat",
    title: "Copy the unsent text to a new chat. This conversation stays here.",
    hidden: true, on: { click: () => copyDraft?.() },
  });
  const box = workBox({ input: composerInput, access, omp, copyDraft,
    files: () => ({ why: noFilesHere(), pick: noFilesHere() ? null : state.session?.harness === "omp" ? omp.addImages() : files.chooser.choose }),
    send: (mode) => handleComposerSubmit(mode || composerMode()), stop: () => handleInterruptSession(),
    voice: { draft: () => state.sessionId, late: keepSpoken, changed: () => syncComposerButtons(),
      send: (mode) => handleComposerSubmit(mode === "steer" ? mode : composerMode()),
      hints: () => [state.session?.project_name, harnessLabel(state.session?.harness), box.model.querySelector(".model-trigger-name")?.textContent,
        ...getHubProjects().map((project) => project.name)] } });
  const goal = persistence({
    act: (action, limits) => changeGoal(state.sessionSlots, action, limits),
    changed: () => { box.model.querySelector(".model-trigger")?.update({}); syncComposerButtons(); },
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
  const workSecretBar = el("div", { id: "work-secret-paste-bar", class: "secret-paste-bar", hidden: true });
  attachPastedSecretGuard({
    inputEl: composerInput,
    barEl: workSecretBar,
    onValueChange: (val) => {
      state.composerDraft = val;
      keepMessage(state.sessionId, val);
      state.pendingSubmissionId = "";
      syncComposerButtons();
    },
  });
  const monitor = el("div", { class: "work-monitor" }, stage, omp.meter, reviewBtn, retryBtn, latestBtn);
  const composer = el(
    "div",
    { class: "work-composer message-box", attrs: { "data-work-composer": "true" } },
    goal.bar,
    monitor,
    queueBar,
    workSecretBar,
    omp.menu,
    omp.row,
    files.row,
    files.chooser,
    voiceLine("work-voice"),
    templateCommand(composerInput, "Work"),
    box.row,
    composerHint,
    nextSlot,
    composerErrorEl,
  );

  // Side pane / drawer
  const leftSlot = el("div", { class: "work-side-section", hidden: true, attrs: { "data-side-section": "left" } });
  const tasksSlot = el("div", { class: "work-side-section", attrs: { "data-side-section": "tasks" } });
  const sideQueueSlot = el("div", { class: "work-side-section", attrs: { "data-side-section": "queue" } });
  const proofsSlot = el("div", { class: "work-side-section", attrs: { "data-side-section": "proofs" } });
  const infoSlot = el("div", { class: "work-side-section", attrs: { "data-side-section": "info" } });
  const folderSlot = el("div", { class: "work-side-section studio", hidden: true, attrs: { "data-side-section": "folder" } });
  const panels = sessionPanels(folderSlot, state.ctx.openTerminal);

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
    leftSlot,
    tasksSlot,
    omp.helperSide,
    omp.side,
    sideQueueSlot,
    proofsSlot,
    folderSlot,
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
        el("div", { class: "work-session-head-actions" }, drawerBtn, interruptBtn, chatBtn, handoverBtn, endBtn),
      ),
      el("div", { class: "work-session-title-line" }, titleEl, manageSlot),
      nowEl,
      metaSlot,
      headErrorSlot,
    ),
    layout,
  );

  host.append(root);
  state.root = root;
  state.hubSlots = null;
  // A picture takes its place late. Someone at the end of the conversation stays there.
  timelineSlot.addEventListener("load", () => { if (latestBtn.hidden) scrollToBottom(); }, true);
  takeFiles("work", { area: root, input: composerInput, why: noFilesHere,
    onFiles: (list) => (state.session?.harness === "omp" ? omp.take(list) : files.add(list)),
    onRefused: (why) => {
      if (state.session?.harness === "omp") return omp.refuse(why);
      state.composerError = why;
      syncComposerButtons();
    } });
  const scroller = scrollHost();
  const onScroll = () => {
    if (latestBtn.hidden === isNearBottom()) return;
    latestBtn.hidden = !latestBtn.hidden;
    syncMonitor();
  };
  scroller?.addEventListener("scroll", onScroll, { passive: true });
  state.sessionSlots = {
    removeScrollListener: () => scroller?.removeEventListener("scroll", onScroll),
    stage,
    reviewBtn,
    retryBtn,
    timelineRows: new Map(),
    titleEl,
    manageSlot,
    manageKey: "",
    nowEl,
    metaSlot,
    headErrorSlot,
    bannerSlot,
    nextSlot,
    interruptBtn,
    endBtn,
    handoverBtn,
    chatBtn,
    drawerBtn,
    left: leftCard(leftSlot, state.sessionId, () => fromTerminal(state.session) || ["starting", "running", "needs_you"].includes(state.session?.status) || state.pendingApprovals.length > 0 || state.pendingQuestions.length > 0),
    panels,
    links: fileLinks({ where: panels.where, open: (path) => {
      if (!state.drawerOpen && drawerBtn.getClientRects().length) drawerBtn.click();
      panels.open(path);
    } }),
    files,
    omp,
    layout,
    earlierSlot,
    timelineSlot,
    pendingSlot,
    queueBar,
    composerInput,
    box,
    goal,
    monitor,
    composerHint,
    composerErrorEl,
    tasksSlot,
    sideQueueSlot,
    proofsSlot,
    infoSlot,
  };
  files.draw();
}

/** Why nothing can be added to the message of this session, or nothing. */
function noFilesHere() {
  const s = state.session;
  if (!s) return "Wait until the session is here.";
  if (s.status === "ended") return "This session has ended.";
  if (state.composerBusy) return "Files can be added when this message is sent.";
  if (s.harness === "omp") return state.sessionSlots?.omp.noImages() || "";
  if (s.harness !== "eva") return harnessLabel(s.harness) + " takes only text here. To send files, choose Eva Native.";
  return s.native_tools ? "" : "This session takes only text. To send files, start a session with project tools.";
}

function composerMode() {
  return state.session && isLiveSession(state.session) && isSessionBusyStatus(state.session.status, state.session) ? "queue" : "send";
}

function syncDrawerState() {
  const slots = state.sessionSlots;
  if (!slots) return;
  slots.layout.setAttribute("data-drawer-open", state.drawerOpen ? "true" : "false");
  slots.drawerBtn.setAttribute("aria-expanded", state.drawerOpen ? "true" : "false");
  slots.drawerBtn.textContent = state.drawerOpen ? "Hide details" : "Details";
}

function sortedEvents() {
  return Array.from(state.eventsBySeq.values()).filter(ev => !ev.session_id || ev.session_id === state.sessionId)
    .sort((a, b) => (a.seq || 0) - (b.seq || 0));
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
  // An OMP edit starts with "[file#HASH]" or "@@:open file".
  const input = typeof a.input === "string" ? a.input : typeof args === "string" ? args : "";
  const m = /^\s*(?:\[([^\]#\n]+)#?[^\]\n]*\]|@@:open[ \t]+([^\n]+))/.exec(input);
  return m ? (m[1] || m[2]).trim() : "";
}

// Text to compare line by line. OMP works it out while it prepares an edit.
function editDiff(item) {
  if (!item.files) return editText(item.args);
  return item.files.map((f) => (item.files.length > 1 ? f.path + "\n" : "") + f.diff).join("\n");
}

// Files inside the session's folder are named from there.
function projectPath(path) {
  const clean = String(path || "");
  const root = String(state.session?.cwd || "").replace(/\/+$/, "");
  return root && clean.startsWith(root + "/") ? clean.slice(root.length + 1) : clean;
}

function shortPath(path) {
  const clean = projectPath(path);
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
  if (["edit", "edit_file", "str_replace", "str_replace_editor", "apply_patch", "patch", "multi_edit", "multiedit", "notebookedit"].includes(n)) return "edit";
  if (n === "file_change") return "files";
  if (["write", "write_file", "create", "create_file"].includes(n)) return "write";
  if (["grep", "search", "rg", "ripgrep", "search_files"].includes(n)) return "search";
  if (["find", "glob", "ls", "list", "list_dir", "list_files"].includes(n)) return "list";
  if (["fetch", "web_fetch", "webfetch", "browse", "open_url"].includes(n)) return "fetch";
  if (["web_search", "websearch", "search_web"].includes(n)) return "websearch";
  if (["todo", "todowrite", "todo_write", "todos", "update_plan", "update_todo"].includes(n)) return "todo";
  if (["eval", "python", "run_code", "notebook"].includes(n)) return "script";
  if (["commit", "git_commit"].includes(n)) return "commit";
  if (["task", "agent", "subagent", "spawn"].includes(n)) return "helper";
  if (["ask", "question", "ask_user"].includes(n)) return "ask";
  return "other";
}

function humanToolName(name) {
  const clean = String(name || "a tool").replace(/[_-]+/g, " ").replace(/([a-z])([A-Z])/g, "$1 $2").trim();
  return clean || "a tool";
}

// What Codex reports for a step that touches one or more files.
function changedFiles(args) {
  const list = argsObject(args).changes;
  return Array.isArray(list) ? list.filter((c) => c && typeof c.path === "string") : [];
}

// "Ran cargo test" reads as a sentence with the command in code type.
function titleParts(title) {
  const m = /^(Ran|Running|Command failed:|Stopped:|Stopped after \d+ seconds?:) (\S[\s\S]*)$/.exec(title);
  return m ? { lead: m[1], code: firstLine(m[2], 80) } : { lead: firstLine(title, 110) };
}

// Returns { lead, code, rest } so commands can be shown in code type: "Ran `npm test`".
function describeTool(item) {
  const a = argsObject(item.args);
  const done = item.done;
  const kind = toolKind(item.toolName);
  const path = toolPath(item.args) || item.files?.[0]?.path || "";
  const intent = typeof item.intent === "string" ? item.intent.trim() : "";
  // Eva Native sends its own line instead of the arguments.
  if (item.title && !Object.keys(a).length) {
    const own = titleParts(item.title);
    return item.outcome && own.lead === "Running" ? { ...own, lead: "Run" } : own;
  }
  const pluginTool = workPluginTool(state.session, item.toolName);
  const toolName = pluginTool || humanToolName(item.toolName);
  if (item.unconfirmed || item.isError) {
    const cmd = kind === "command" ? pickString(a, ["command", "cmd", "script"]) : "";
    const verb = kind === "command" ? "Run" : kind === "write" ? "Write" : kind === "edit" ? "Edit" : kind === "read" ? "Read" : "";
    if (verb && path) return { lead: verb + " " + shortPath(path) };
    return { lead: pluginTool || verb || toolName, code: firstLine(cmd || shortPath(path) || intent, 80) };
  }
  switch (kind) {
    case "files": {
      const files = changedFiles(item.args);
      const one = files.length === 1 ? files[0] : null;
      const word = one?.kind === "add" ? ["Wrote ", "Writing "] : one?.kind === "delete" ? ["Deleted ", "Deleting "] : ["Edited ", "Editing "];
      const what = one ? shortPath(one.path) : files.length ? plural(files.length, "file", "files") : "a file";
      return { lead: word[done ? 0 : 1] + what };
    }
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
      return { lead: (done ? "Used " : "Using ") + toolName };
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

// The edit a step asks for, as text.
function editText(args) {
  const a = argsObject(args);
  const patch = pickString(a, ["patch", "diff"]);
  if (typeof a.input === "string" && a.input) return a.input.replace(/^\s*\[[^\]\n]*\]\s*\n?/, "");
  if (patch) return patch;
  const marked = (text, sign) => text.split("\n").map((l) => sign + " " + l).join("\n");
  // Some tools take several edits of one file in a list.
  const edits = Array.isArray(a.edits) ? a.edits.map(argsObject) : [a];
  return edits.map((edit) => {
    const oldText = pickString(edit, ["old_text", "old_string", "oldText", "old"]);
    const newText = pickString(edit, ["new_text", "new_string", "newText", "new"]);
    return oldText || newText ? marked(oldText, "-") + "\n" + marked(newText, "+") : "";
  }).filter(Boolean).join("\n");
}

function toolBodyNodes(item) {
  const a = argsObject(item.args);
  const kind = toolKind(item.toolName);
  const nodes = [];
  if (kind === "command") {
    const cmd = pickString(a, ["command", "cmd", "script"]) || (typeof item.args === "string" ? item.args : "");
    if (cmd) nodes.push(el("pre", { class: "work-code-pre work-code-cmd", text: "$ " + cmd }));
  } else if (kind === "edit") {
    const diff = editDiff(item);
    if (diff.trim()) nodes.push(el("pre", { class: "work-code-pre work-code-diff" }, diffLines(diff)));
  } else if (kind === "write") {
    const content = pickString(a, ["content", "text", "data"]);
    if (content) {
      const lines = content.split("\n");
      const shown = lines.length > 40 ? lines.slice(0, 40).join("\n") + "\n…" : content;
      nodes.push(el("pre", { class: "work-code-pre", text: shown }));
    }
  } else if (kind === "files") {
    const list = el("ul", { class: "work-read-list" });
    for (const c of changedFiles(item.args)) list.append(el("li", { class: "mono", text: projectPath(c.path) }));
    if (list.childNodes.length > 1) nodes.push(list);
  } else if (!["read", "todo", "list", "search", "fetch", "websearch"].includes(kind)) {
    const list = argsListNode(item.args);
    if (list) nodes.push(list);
  }
  if (item.done) {
    const out = outputNode(item.result);
    if (out) nodes.push(out);
  } else {
    if (item.partial) nodes.push(outputNode(item.partial));
    if (!item.outcome && (item.unconfirmed || !item.partial)) {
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

const OUTCOMES = { stopped: "Stopped", denied: "Denied", no: "You said no", refused: "Not allowed in any mode", later: "Asked you and went on" };

function toolStateText(item) {
  return OUTCOMES[item.outcome] ?? (item.unconfirmed ? "No result" : !item.done ? "Running" : item.isError ? "Failed" : "Done");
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
          if (ev.target.open) {
            state.openDetails.add(key);
            ev.target.querySelector(".work-step-evidence")?.loadStep?.();
          }
          else state.openDetails.delete(key);
        },
      },
    },
    el("summary", { class: "work-tool-summary" }, summaryChildren, el("span", { class: "work-tool-chev", attrs: { "aria-hidden": "true" } })),
    el("div", { class: "work-tool-body" }, bodyNodes),
  );
}

// Pull the scrubbed detail only on demand. A late reply belongs to this disclosure
// alone, including when another session has reused the same call ID.
function savedStep(item) {
  const session = state.sessionId;
  const panel = el("div", { class: "work-step-evidence" });
  let loaded = false;
  panel.loadStep = async () => {
    if (loaded || state.sessionId !== session) return;
    loaded = true;
    panel.replaceChildren(el("p", { class: "work-tool-note", text: "Loading step…" }));
    try {
      const row = await request("/api/local/work-sessions/" + encodeURIComponent(session) + "/steps/" + encodeURIComponent(item.callId));
      if (!panel.isConnected || state.sessionId !== session) return;
      panel.replaceChildren();
      for (const [title, value] of [["Input", row.input], ["Output", row.output]]) {
        if (typeof value !== "string" || !value) continue;
        panel.append(el("strong", { text: title }), el("pre", { class: "work-code-pre", text: value }));
      }
      if (row.cut || row.more) panel.append(el("p", { class: "work-tool-note", text: "Only part of this output was kept." }));
      if (!panel.childNodes.length) panel.textContent = "No further details were saved.";
    } catch {
      loaded = false;
      panel.textContent = "Details unavailable. Open this step again to retry.";
    }
  };
  return panel;
}

function buildToolRow(item) {
  const stateKey = item.outcome || (item.unconfirmed ? "unknown" : !item.done ? "running" : item.isError ? "error" : "ok");
  const failed = stateKey === "error" && !saysRefused(item.title);
  const summaryChildren = [
    el("span", { class: "work-tool-dot", attrs: { "aria-hidden": "true", "data-state": stateKey } }),
    toolLineNode(describeTool(item)),
    stateKey === "error" && !failed ? null : el("span", { class: "sr-only", text: " (" + toolStateText(item) + ")" }),
    failed ? el("span", { class: "work-tool-failed", text: "Failed" }) : null,
    item.outcome || stateKey === "unknown" ? el("span", { class: "work-tool-note", text: toolStateText(item) }) : null,
    item.allowed ? allowedMark() : null,
    Number.isFinite(item.ms) ? el("span", { class: "work-tool-note", text: item.ms < 1000 ? item.ms + " ms" : (item.ms / 1000).toFixed(1) + " s" }) : null,
  ];
  const body = toolKind(item.toolName) === "todo" && item.done && !item.isError ? [] : toolBodyNodes(item);
  if (item.saved && !item.result) body.push(savedStep(item));
  return buildDisclosure(item.key, summaryChildren, body, {
    "data-tool-call-id": item.callId,
    "data-tool-error": stateKey === "error" ? "true" : "false",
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
    list.append(el("li", { class: "mono", text: projectPath(toolPath(it.args)) || it.title.replace(/^Read(ing)? /, "") || humanToolName(it.toolName) }));
  }
  return buildDisclosure(key, summaryChildren, [list], {
    "data-tool-call-id": items[0].callId,
    "data-tool-error": "false",
    "data-tool-state": "ok",
    "data-tool-kind": "read-group",
  });
}

function buildStepRows(items) {
  const rows = [];
  let readRun = [];
  const flushReads = () => {
    if (!readRun.length) return;
    rows.push(readRun.length === 1 ? buildToolRow(readRun[0]) : buildReadGroupRow(readRun));
    readRun = [];
  };
  for (const item of items) {
    if (toolKind(item.toolName) === "read" && item.done && !item.isError && !item.allowed) {
      readRun.push(item);
      continue;
    }
    flushReads();
    rows.push(buildToolRow(item));
  }
  flushReads();
  return rows;
}

// Several finished steps in one line. Each of them is one press away.
function buildStepGroup(items) {
  const time = groupTime(items);
  return buildDisclosure("steps-" + items[0].callId, [
    el("span", { class: "work-tool-dot", attrs: { "aria-hidden": "true", "data-state": "ok" } }),
    el("span", { class: "work-tool-line", text: groupWords(items, (item) => toolKind(item.toolName), (item) => toolPath(item.args) || item.title.replace(/^\S+ /, "")) }),
    time ? el("span", { class: "work-steps-time", text: time }) : null,
  ], buildStepRows(items), { "data-step-group": String(items.length) });
}

// Native Work emits one scrubbed summary per helper. Only its generated step IDs
// identify a group. A normal task call, tool argument or result cannot create one.
function helperSteps(steps) {
  const rows = [];
  for (const step of steps) {
    const id = step.toolName === "task" && /^helper_([0-9a-f]{32})_([1-9]\d?)$/.exec(step.callId);
    const label = id && /^Helper (\d+)([^:]*): (.*)$/s.exec(step.title);
    if (!label || label[1] !== id[2]) {
      rows.push(step);
      continue;
    }
    let group = rows.at(-1);
    if (group?.turn !== id[1]) {
      group = { turn: id[1], helpers: [] };
      rows.push(group);
    }
    const state = step.outcome === "stopped" ? "stopped" : step.unconfirmed ? "unknown"
      : step.isError ? "missing" : step.incomplete ? "incomplete" : step.done ? "done"
      : label[2].trim() === MODEL_WAIT ? "waiting" : "working";
    group.helpers.push({ number: Number(id[2]), state, task: label[3], callId: step.callId, ...step.helper });
  }
  // The launch line is redundant once each assignment has its own row. Keep
  // refusals, errors and partial histories where only some helpers are known.
  return rows.filter((item, index) => {
    const next = rows[index + 1]?.helpers;
    if (!next || item.toolName !== "task" || item.isError || item.allowed || item.unconfirmed) return true;
    const count = /^Starting (one|\d+) helpers?$/.exec(item.title) || /^\d+ of (\d+) helpers? (?:finished|reported \(\d+ incomplete\))$/.exec(item.title);
    return !count || next.length !== (count[1] === "one" ? 1 : Number(count[1]));
  });
}

function buildActivity(block) {
  const fine = (item) => item.done && !item.isError && !item.unconfirmed;
  // The line of Eva's own list says less than the list beside it.
  const steps = block.items.filter((item) => !fine(item) || !(item.toolName === "update_todo" || item.askedBefore));
  const shown = state.session?.harness === "eva" ? helperSteps(steps) : steps;
  const rows = foldSteps(shown, fine, block.more).flatMap((items) => {
    const helpers = items[0].helpers;
    if (helpers) {
      const key = "helpers-" + helpers[0].callId;
      const old = state.sessionSlots?.timelineRows.get(block.key)?.nodes[0];
      const held = old?.querySelector('[data-detail-key="' + key + '"]');
      const group = helperProgress(helpers, { held, open: held?.open });
      group.dataset.detailKey = key;
      return [group];
    }
    const plain = buildStepRows(items);
    return plain.length > 1 ? [buildStepGroup(items)] : plain;
  });
  return rows.length ? [el("div", { class: "work-activity", attrs: { "data-work-activity": "true" } }, rows)] : [];
}

// ---------------------------------------------------------------------------
// Timeline: blocks from events
// ---------------------------------------------------------------------------

const STOPPED_TURN = "You stopped this turn.";
/** The end of the line of a step whose question stays open while a goal goes on. */
const STAYS_OPEN = ": nobody answered (the question stays open)";
// How Eva's own agent ends the step of a question that stood already. The person was asked nothing.
const ASKED_BEFORE = ["Your answer to a question is still open", "Looked up your earlier answer"];

function buildTimelineBlocks(events, session) {
  const blocks = [];
  const toolByCallId = new Map();
  const finished = new Set();
  // How a step was answered, until the step itself names its end.
  const saidNo = new Set();
  const refused = new Set();
  const allowedNext = [];
  const approvalInfo = new Map();
  // Questions that stay open while a goal goes on, each with the step that asked.
  const stillAsked = new Map();
  const questionInfo = new Map();
  let activity = null;
  let prevStatus = "";
  // The row for a Stop in this turn, once the owner asked for it.
  let stop = null;
  // Some agents end the turn to change course. That is not a Stop.
  let steered = false;
  let resuming = false;
  let thinks = false;
  // What a model server nearby does before its first word.
  let server = "";
  let next = null;
  const changeTrack = workChangeTracker(events, session);

  const finishTools = (outcome = "") => {
    for (const [id, item] of toolByCallId) {
      item.unconfirmed = true;
      item.outcome = outcome;
      finished.add(id);
    }
    toolByCallId.clear();
    allowedNext.length = 0;
    closeActivity();
  };
  const stopped = (seq, text) => {
    if (stop) stop.text = text;
    // Pause and Stop of a goal say it themselves.
    else if (blocks.at(-1)?.note !== "goal") push((stop = { type: "milestone", key: "m-" + seq, note: "stopped", text }));
  };
  const closeActivity = () => {
    activity = null;
  };
  const ensureActivity = (seq) => {
    if (!activity) {
      activity = { type: "activity", key: "act-" + seq, items: [] };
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
      next = null;
      if ((p.mode || "send") === "send") stop = null;
      steered = p.mode === "steer";
      push({ type: "user", key: "user-" + seq, mode: p.mode || "send", message: p.message || "", images: p.images, files: p.files });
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
      // OMP can still send output for a step that has already ended.
      const helper = session?.harness === "eva" && p.tool_name === "task" && /^helper_[0-9a-f]{32}_[1-9]\d?$/.test(callId);
      if (!item && (kind !== "tool_start" || helper) && finished.has(callId)) continue;
      // The first event in a tail may already be a partial or final output.
      if (!item) {
        item = {
          key: "tool-" + callId,
          callId,
          toolName: p.tool_name || "tool",
          args: p.args,
          intent: p.intent || "",
          title: "",
          startedAt: ev.created_at,
        };
        finished.delete(callId);
        const allowed = allowedNext.indexOf(item.toolName);
        if (allowed >= 0) item.allowed = Boolean(allowedNext.splice(allowed, 1));
        toolByCallId.set(callId, item);
        ensureActivity(seq).items.push(item);
      } else if (kind === "tool_start") {
        // OMP can show a step before it says what the step gets.
        Object.assign(item, { args: p.args, intent: p.intent || "" });
      }
      item.version = seq;
      if (helper) item.helper = helperDetails(p);
      if (typeof p.summary === "string" && p.summary.trim()) item.title = p.summary.trim();
      if (kind === "tool_update") {
        // OMP sends snapshots. FreeHand sends ACP content blocks, including nested text.
        const value = p.partial_result;
        const files = Array.isArray(value?.files) ? value.files.filter((f) => typeof f?.diff === "string" && typeof f.path === "string") : [];
        if (files.length) item.files = files;
        const text = typeof value === "string" ? value : contentText(value?.content || value)
          || pickString(value || {}, ["text", "output", "stdout", "message", "delta"]);
        if (text) item.partial = text;
      } else if (kind === "tool_end") {
        item.result = p.result;
        if (session?.harness === "eva" && p.tool_call_id && !helper) {
          item.ms = p.ms;
          item.saved = ["use_plugin_tool", "load_tools", "run_command", "read_file", "read_page"].includes(item.toolName);
        }
        item.isError = Boolean(p.is_error);
        item.incomplete = p.incomplete === true;
        item.done = true;
        item.endedAt = ev.created_at;
        item.askedBefore = ASKED_BEFORE.includes(p.summary);
        if (item.isError) {
          item.outcome = saidNo.delete(item.toolName) ? "no" : refused.delete(item.toolName) ? "refused"
            : p.denied ? "denied" : stop ? "stopped" : "";
          // The mark beside the step says it already.
          if (item.outcome === "no") item.title = item.title.replace(/: The user declined this action$/, "");
          if (item.title?.endsWith(STAYS_OPEN)) {
            item.title = item.title.slice(0, -STAYS_OPEN.length);
            item.outcome = "later";
            const asked = [...approvalInfo].findLast(([id, info]) => info.tool_name === item.toolName && !stillAsked.has(id));
            if (asked) stillAsked.set(asked[0], item);
          }
        }
        toolByCallId.delete(callId);
        finished.add(callId);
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
      } else if (st === "refused") {
        refused.add(String(p.tool_name || ""));
      } else if (st === "approval_decided") {
        // The step itself carries the answer. All of them stay in Session activity.
        const info = approvalInfo.get(String(p.request_id || "")) || {};
        const tool = String(p.tool_name || info.tool_name || "");
        const no = String(p.decision || "").toLowerCase() === "deny", asked = stillAsked.get(String(p.request_id || ""));
        // A late answer belongs to the step that asked, not to what runs now.
        if (asked) {
          if (no) asked.outcome = "no";
          else if (!p.by_mode) asked.allowed = true;
        } else if (no) saidNo.add(tool);
        else if (!p.by_mode) {
          const waiting = [...toolByCallId.values()].filter((item) => item.toolName === tool && !item.allowed);
          const command = approvalCommand(info);
          const step = waiting.find((item) => command && pickString(item.args || {}, ["command", "cmd"]) === command) || waiting[0];
          if (step) step.allowed = true;
          else allowedNext.push(tool);
        }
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
      } else if (st === "learned") {
        push({ type: "milestone", key: "m-" + seq, note: st, text: p.text || "", learned: p.change });
      } else if (st === "work_copy") {
        push({ type: "milestone", key: "m-" + seq, note: st, text: p.text || "" });
      } else if (st === "handled_without_turn") {
        push({
          type: "milestone",
          key: "m-" + seq,
          note: st,
          text: p.text || "The agent handled this command without starting a turn.",
        });
      } else if (st === "interrupt_requested") {
        if (!stop && p.running !== false) stopped(seq, "Stop requested");
      } else if (st === "held_sent") {
        push({ type: "milestone", key: "m-" + seq, text: "Sent now: “" + firstLine(p.message, 90) + "”" });
      } else if (st === "model_named" || st === "level_unknown") {
        push({ type: "milestone", key: "m-" + seq, note: st, text: p.text || "", switchTo: p.switch_to });
      } else if (st === "next_steps") {
        next = { type: "next", key: "next-" + seq, steps: p.steps || [] };
      } else if (st === "goal" || st === "going_on") {
        // The newer line says it all.
        if (p.text && prev?.note === (st === "goal" ? "resumed" : st)) blocks.pop();
        if (p.text) push({ type: "milestone", key: "m-" + seq, note: st, text: p.text });
        if (p.goal?.report) {
          // The look at the end is over, and the report says how it went.
          if (blocks.at(-1)?.note === "going_on") blocks.pop();
          push({ type: "report", key: "report-" + seq, report: p.goal.report });
        }
      } else if (["thinking", "thought", "routing", "round", "server"].includes(st)) {
        thinks = st === "thinking";
        server = st === "server" || thinks ? p.text || "" : "";
      } else if (st === "adding_sources") {
        push({ type: "milestone", key: "m-" + seq, note: st, text: p.text || "" });
      } else if (st === "sources") {
        push({ type: "sources", key: "sources-" + seq, text: p.text || "Sources", pages: p.pages, rest: p.rest, unseen: p.unseen });
      } else if (st === "model_selected" || st === "model_changed" || st === "thinking_level_changed") {
        // The choice moved on, so the buttons of earlier lines would change something else.
        if (st === "model_selected") for (const block of blocks) block.undo = block.switchTo = null;
        if (p.as_written) {
          push({ type: "milestone", key: "m-" + seq, note: "as_written", text: p.text || "", undo: p.before });
          continue;
        }
        const name = typeof p.model === "string" ? p.model : p.model?.id || p.model?.name;
        const level = p.effort || p.thinking_level;
        if (!name && !level) continue;
        // A single selection may emit a model event and a thinking event in
        // addition to Eva's verified readback. Keep just the latest selection.
        if (prev?.note === "selection") blocks.pop();
        const text = [name, level && formatEffortLabel(level) + " thinking"].filter(Boolean).join(" · ");
        push({ type: "milestone", key: "m-" + seq, note: "selection", text });
      } else if ((["retrying", "compacting"].includes(st) && p.text) || st === "setstatus") {
        // The agent's own status line. Only its latest text is worth keeping, and none once it is cleared.
        const note = st + ":" + (p.key || "");
        const shown = st === "setstatus" ? blocks.findIndex((block) => block.note === note) : prev?.note === note ? blocks.length - 1 : -1;
        if (shown >= 0) blocks.splice(shown, 1);
        if (p.text) push({ type: "milestone", key: "m-" + seq, note, text: p.text, tone: st === "retrying" && !p.done ? "warn" : "" });
      } else if (["info", "warn", "warning", "error"].includes(st) && p.text) {
        const tone = st === "error" ? "danger" : st.startsWith("warn") ? "warn" : "";
        const fixed = String(p.text).startsWith("Compaction cannot create headroom");
        // An agent may repeat a warning about its own settings in every turn.
        if (tone === "warn" && blocks.some((b) => b.tone === tone && b.text === p.text)) continue;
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
      if (["idle", "ended", "interrupted", "failed"].includes(st)) finishTools(stop ? "stopped" : "");
      if (st === "running" && stop?.text === STOPPED_TURN) stop = null;
      if (st === "interrupted") {
        push({ type: "milestone", key: "m-" + seq, tone: "warn", text: "Eva restarted here, so the session stopped." });
      } else if (st === "failed" && p.last_error_code === OMP_PLUGIN_STOP) {
        if (prev?.type === "error" && prev.message === p.last_error) blocks.pop();
        push({ type: "milestone", key: "m-" + seq, tone: "warn", text: "Eva stopped this session because plugin access changed." });
      } else if (st === "failed" && p.last_error_code === OMP_MODEL_MISSING) {
        // The notice with the list of models gives the reason. Trying again adds no second line.
        if (prev?.type === "error" && prev.message === p.last_error) blocks.pop();
        if (blocks.at(-1)?.note !== OMP_MODEL_MISSING) {
          push({ type: "milestone", key: "m-" + seq, note: OMP_MODEL_MISSING, tone: "warn", text: "The session stopped because its model is not available in OMP." });
        }
      } else if (st === "failed") {
        push({ type: "milestone", key: "m-" + seq, tone: "danger", text: resuming ? "The agent could not start again." : "The agent stopped unexpectedly." });
      } else if (st === "ended") {
        push({ type: "milestone", key: "m-" + seq, text: "Session ended." });
      } else if (st === "starting" && (prevStatus === "interrupted" || prevStatus === "failed")) {
        resuming = true;
      } else if (st !== "starting" && resuming) {
        push({ type: "milestone", key: "m-" + seq, note: "resumed", text: "Resumed." });
      }
      if (st !== "starting") resuming = false;
      if (st) prevStatus = st;
    } else if (kind === "card") {
      // What a tool of Eva Native left under this answer: a card, or one sentence.
      if (hasCard(p)) push({ type: "card", key: "card-" + seq, notice: p });
      else if (p.text) push({ type: "milestone", key: "m-" + seq, note: p.kind, text: p.text });
    } else if (kind === "proof") {
      push({ type: "proof", key: "proof-" + seq, proof: { ...p, created_at: ev.created_at } });
    } else if (kind === "error") {
      push({ type: "error", key: "error-" + seq, message: p.message || "Something went wrong." });
    } else if (kind === "turn_end") {
      thinks = false;
      server = "";
      if (["aborted", "cancelled", "error"].includes(p.status)) finishTools(p.status === "error" && !stop ? "" : "stopped");
      else if (session?.harness === "eva" && [...toolByCallId.values()].some(item => item.toolName === "task")) finishTools();
      if (["aborted", "cancelled"].includes(p.status) && (stop || !steered)) stopped(seq, STOPPED_TURN);
      for (let i = blocks.length - 1; i >= 0; i -= 1) {
        const b = blocks[i];
        if (b.type === "user") break;
        if ((b.type === "assistant" || b.type === "thinking") && (b.streaming || b.live)) {
          b.streaming = false;
          b.live = false;
        }
      }
    }
    changeTrack?.onEvent(ev, blocks);
  }

  // The newest unfinished text is the message being typed while the agent works.
  const typing = Boolean(session && isLiveSession(session) && isSessionBusyStatus(session.status, session));
  if (!typing) finishTools();
  if (typing && activity) activity.more = true;
  changeTrack?.finish(blocks);
  if (next && !typing) blocks.push(next);
  for (let i = blocks.length - 1; i >= 0; i -= 1) {
    const b = blocks[i];
    if (b.type === "user") break;
    if (b.type === "assistant" && b.streaming) {
      b.typing = typing;
      break;
    }
  }
  const open = [...toolByCallId.values()];
  const active = open[open.length - 1];
  const current = active && describeTool(active);
  const model = !typing ? "" : server || (thinks ? "Thinking" : "");
  return { blocks, open, activeTool: current ? [current.lead, current.code].filter(Boolean).join(" ") : model, waits: !current && model.startsWith("Waiting for ") };
}

function buildUserBlock(block) {
  const modeText = block.mode === "steer" ? "Changed course" : block.mode === "guide" ? "Guidance" : block.mode === "queue" ? "Queued" : "";
  return el(
    "article",
    { class: "work-user-msg", attrs: { "data-event-kind": "user_message" } },
    modeText ? el("div", { class: "work-msg-head", text: modeText }) : null,
    keptImages(block.images),
    sentFiles(workPlace(state.sessionId), block.files),
    block.message ? el("div", { class: "work-user-text" }, ...withHiddenKeys(block.message)) : null,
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
  mdWrap.append(renderMarkdown(block.text, { breaks: true, charts: !block.typing }));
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

const isMoreBefore = () => state.hasMoreBefore || state.before?.first > 0;

// The first event of a session that goes on with one of another program says what was there.
function rememberBefore(events) {
  const before = events.find((ev) => ev.payload?.before?.turns)?.payload.before;
  if (before && !state.before) state.before = { id: before.id, first: before.turns, turns: [] };
}

// The history names each step of an agent in a line of its own. Here they are only counted.
const STEPS_BEFORE = /^\[tool(: .*)?\]$/gm;

function blocksBefore() {
  const { first, turns } = state.before || { turns: [] };
  const blocks = [];
  turns.forEach((turn, i) => {
    const key = "before-" + (first + i);
    if (turn.speaker === "user") return void blocks.push({ type: "user", key, message: turn.text });
    // What the program told its agent is nobody's message.
    if (turn.speaker !== "assistant") return;
    const text = turn.text.replace(STEPS_BEFORE, "").trim(), steps = turn.text.match(STEPS_BEFORE)?.length || 0;
    if (text) blocks.push({ type: "assistant", key, text });
    if (!steps) return;
    if (!blocks.at(-1)?.steps) blocks.push({ type: "milestone", key: key + "-steps", steps: 0 });
    const line = blocks.at(-1);
    line.steps += steps;
    line.text = line.steps + (line.steps === 1 ? " step" : " steps");
  });
  return blocks;
}

function renderEarlierControl() {
  const slots = state.sessionSlots;
  if (!slots) return;
  const key = [Boolean(state.session), isMoreBefore(), state.loadingEarlier, state.earlierError].join("/");
  if (slots.earlierKey === key) return;
  slots.earlierKey = key;
  clear(slots.earlierSlot);
  if (!state.session || !isMoreBefore()) return;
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

  const { blocks, open, activeTool, waits } = buildTimelineBlocks(sortedEvents(), state.session);
  slots.activeTool = activeTool;
  slots.waits = waits;
  slots.openSteps = open;
  const visible = [...blocksBefore(), ...blocks.filter((b) => b.type !== "activity" || b.items.length)];
  if (!visible.length) {
    slots.timelineRows.clear();
    slots.timelineSlot.replaceChildren();
    if (!isLiveSession(state.session) || sessionConnection().blocked) {
      slots.timelineSlot.append(empty("No messages yet."));
    }
    return;
  }

  const changeBlock = visible.find((b) => b.type === "change");
  if (changeBlock && state.session?.harness === "eva") {
    lastChange(workChangePlace(state.sessionId), {
      busy: Boolean(isLiveSession(state.session) && isSessionBusyStatus(state.session.status)),
      outcome: changeBlock.outcome || "",
    });
  }

  // Keep earlier Markdown, focus, selection and expanded tools mounted as tokens arrive.
  const held = document.activeElement;
  const groupKey = held?.closest(".helper-progress")?.dataset.detailKey;
  const helperNumber = held?.closest("[data-helper-number]")?.dataset.helperNumber;
  const next = new Map();
  for (const block of visible) {
    // Events are immutable by sequence, except merged text. Never serialise large tool bodies.
    const signature = block.type === "change"
      ? "change"
      : block.type === "activity"
      ? block.items.map((it) => it.version + (it.unconfirmed ? "?" : "") + (it.outcome || "") + (it.allowed ? "+" : "")).join(",") + (block.more ? "…" : "")
      : block.type === "assistant" || block.type === "thinking"
        ? (block.typing || block.live ? "+" : "-") + block.text
        : (block.text || "") + (block.undo || block.switchTo ? "+" : "");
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
  if (groupKey && !held.isConnected) {
    const group = slots.timelineSlot.querySelector('[data-detail-key="' + CSS.escape(groupKey) + '"]');
    const child = helperNumber && group?.querySelector('[data-helper-number="' + helperNumber + '"] summary');
    (child || group?.querySelector("summary"))?.focus({ preventScroll: true });
  }
  hydrateArtifactImages(slots.timelineSlot);
  linkFiles();
}

// Once a turn is over, the files that its answer names are there to be opened.
function linkFiles() {
  const slots = state.sessionSlots;
  if (!state.session || isSessionBusyStatus(state.session.status, state.session)) return;
  slots.timelineSlot.querySelectorAll('[data-event-kind="assistant"]').forEach((answer) => slots.links.mark(answer));
}

/** The agent wrote or ran something, so what the page knows about the folder may be old. */
function folderChanged() {
  state.sessionSlots?.links.changed();
  state.sessionSlots?.panels.changed();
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
  } else if (block.type === "card") {
    fragment.append(messageCard(block.notice, { key: state.sessionId + "/" + block.key, agent: "eva", name: "Eva", project: state.session?.project_id || "" }));
  } else if (block.type === "report") {
    fragment.append(goalReport(block.report));
  } else if (block.type === "next") {
    fragment.append(nextSteps(block.steps, sendNextStep));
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
      }, block.learned ? learnedLine(block.text, { change: block.learned }) : ownWords(block.text, choiceButtons(block))),
    );
  } else if (block.type === "sources") {
    fragment.append(sourceList(block, {
      open: state.openDetails.has(block.key),
      on: { toggle: ({ target }) => target.isConnected && state.openDetails[target.open ? "add" : "delete"](block.key) },
    }));
  } else if (block.type === "output") {
    // What a command such as /model printed: a quiet note, kept as it was written.
    fragment.append(el("pre", { class: "work-command-output", attrs: { "data-note": "command_output" }, text: block.text }));
  } else if (block.type === "change") {
    fragment.append(lastChange(workChangePlace(state.sessionId), {
      busy: Boolean(state.session && isLiveSession(state.session) && isSessionBusyStatus(state.session.status)),
      outcome: block.outcome || "",
    }));
  }
  return Array.from(fragment.childNodes);
}

// What the buttons of a line about the person's own words do, while the session can take a choice.
function choiceButtons({ undo, switchTo }) {
  const s = state.session, slots = state.sessionSlots;
  if (!s || !(isLiveSession(s) || isResumable(s))) return {};
  return {
    undo: undo && (() => pickSessionModel(slots, s, { harness: s.harness, model_connection: "", ...undo })),
    switchTo, onPick: ({ work, fresh }) => pickSessionModel(slots, s, work, fresh),
  };
}

// ---------------------------------------------------------------------------
// Header, banners, cards
// ---------------------------------------------------------------------------

// The model and thinking level in use now, in the names the launcher shows.
function sessionModelLabel(s) {
  const model = s?.current_model || s?.model_override || "";
  const effort = s?.current_effort || s?.model_effort || "";
  if (!model && !effort) return "";
  return [model && modelName(s, model), effort && formatEffortLabel(effort)].filter(Boolean).join(" · ");
}

function modelName(s, id) {
  if (s.harness === "omp") {
    const listed = ompAvailableModels().find((m) => m.selector === id)?.name;
    return listed || shortModelDisplay(id);
  }
  const lane = s.harness === "eva" && presetsForHarness("eva").find((p) => p.model === id);
  // Claude Code reports ids such as claude-haiku-5-5.
  const claude = s.harness === "claude" && /^claude-([a-z]+)-(\d+(?:-\d{1,2})*)(?:-\d{8})?(?:\[1m\])?$/.exec(id);
  if (claude) return claude[1][0].toUpperCase() + claude[1].slice(1) + " " + claude[2].replaceAll("-", ".");
  return lane ? shortLabel(lane) : shortModelDisplay(id);
}

// One line: what is happening, and what the person can do about it.
function renderSessionNow() {
  const slots = state.sessionSlots;
  const s = state.session;
  if (!slots) return;
  const waiting = state.pendingApprovals.length + state.pendingQuestions.length;
  // The question stands below. Only that the work goes on beside it is news.
  slots.nowEl.hidden = !s || (isLiveSession(s) && waiting > 0 && statusInfo(s.status).key !== "running");
  if (!s || slots.nowEl.hidden) return;
  const st = sessionStatus(s, slots.connections ?? state.presets);
  const text = nowText(s, statusInfo(s.status).key, slots.activeTool, slots.waits);
  const shown = [st.key, st.label, text].join("/");
  if (slots.nowShown === shown) return;
  slots.nowShown = shown;
  slots.nowEl.replaceChildren(
    el("span", { class: "work-status-pill", attrs: { "data-tone": st.chipKind || "idle", "data-status": st.key } },
      mark(st.markState), el("span", { text: st.label })),
    el("span", { attrs: { "data-work-now-text": "true" }, text }));
}

function nowText(s, key, step, waits) {
  const waiting = state.pendingApprovals.length + state.pendingQuestions.length;
  const held = state.queue.filter((item) => item.held).length;
  if (s.open_in_terminal) return "What is said there appears here.";
  if (key === "done" || (fromTerminal(s) && key !== "interrupted")) {
    return isResumable(s) ? "Send a message to go on here, or type eva -c in the folder." : "Type eva -c in the folder to go on.";
  }
  if (fromTerminal(s) && key === "interrupted") {
    return isResumable(s) ? "This run stopped before it finished. Send a message to go on here, or type eva -c in the folder." : "This run stopped before it finished. Type eva -c in the folder to go on.";
  }
  if (key === "ended") return "You can read, archive or delete this session.";
  if (!isLiveSession(s)) return isResumable(s) ? "Send a message to continue from here." : "This conversation cannot continue. Start a new session.";
  // Eva Native goes on beside a question.
  if (waiting && key === "running") return "The work goes on. " + plural(waiting, "request waits", "requests wait") + " for your answer.";
  if (waiting) return harnessLabel(s.harness) + " waits for your answer to " + plural(waiting, "request", "requests") + ".";
  if (key === "needs_you") {
    const note = sortedEvents().findLast((e) => e.kind === "session_status" && String(e.payload?.status || "").toLowerCase() === "needs_you")?.payload?.text;
    return String(note || "").trim() || "Look at what happened before sending the next message.";
  }
  if (key === "starting") return harnessLabel(s.harness) + " is starting.";
  if (key === "running") return waits ? step : step ? "Now: " + step : "You can leave this page. The work goes on.";
  if (held) return plural(held, "message waits", "messages wait") + " below. Send or remove " + (held === 1 ? "it." : "them.");
  return "Send the next message.";
}

// The model OMP moved to by itself after errors. A new choice or a new start ends that.
function movedToModel() {
  let model = "";
  for (const { kind, payload: p = {} } of sortedEvents()) {
    const st = String(p.state || "");
    if (kind === "session_status" ? p.status === "starting" : st === "model_selected") model = "";
    else if (typeof p.model === "string" && (p.fallback_model || (model && st === "model_changed"))) model = p.model;
  }
  return model;
}

// An older turn can retry after the person chose the next model or level.
function routingMatches(route, session) {
  return (route.preset == null || route.preset === session?.preset) &&
    (route.model_effort == null || route.model_effort === (session?.model_effort || ""));
}

/** The start of Eva Native's last answer. `context` is how much text the model gets, `thinking`
 * the level and who chose it. */
function lastRouting() {
  // A new choice ends the previous route, even on the same model. Parked sessions
  // have no live stream, so also check the model and level in the saved session.
  const route = sortedEvents().findLast(({ kind, payload: p }) =>
    kind === "status" && (p?.state === "routing" || p?.state === "model_selected"))?.payload;
  if (route?.state !== "routing") return {};
  const s = state.session;
  if (!routingMatches(route, s) || (s?.current_model && route.model && route.model !== s.current_model)) return {};
  // Older backends only sent a display string. Prefer the session's saved level on a mismatch.
  const level = s?.current_effort || s?.model_effort;
  if (route.model_effort == null && level && route.thinking && route.thinking.split(",")[0] !== formatEffortLabel(level)) return {};
  return route;
}

// An idle session has no more events to repaint the header after the agent list arrives.
export function refreshWorkAgents() {
  if (state.mode === "session" && state.sessionSlots?.manageSlot?.isConnected && state.session?.project_id) {
    renderSessionHeader();
  }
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
  if (s) {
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
    const listed = s.harness === "eva" && presetsForHarness("eva").find((p) => p.name === s.preset);
    const preset = listed ? shortLabel(listed) : s.preset && !(account && s.preset === "default") ? workPresetLabel(s) : "";
    const model = sessionModelLabel(s);
    // The account behind a sign-in is in the preset's name, so one of the two is enough.
    const bare = (name) => name.replace(/ \([^()]*\)$/, "");
    const known = [!model.startsWith(preset) && preset, preset && bare(model) === bare(preset) && model !== preset ? "" : model]
      .filter(Boolean).join(" · ");
    slots.metaSlot.append(
      el("span", { class: "work-session-agent", title: s.current_model || s.model_override || "" },
        el("strong", { text: agent }),
        known ? " · " + known : "",
        account ? [" · ", manageAccountsLink(account)] : null),
      s.sandbox_enabled ? el("span", { class: "work-session-scope", text: "Sandboxed" }) : "",
      watchLink(s),
    );
    if (state.reconnecting) slots.metaSlot.append(chip("Reconnecting…", "warn"));
  }

  access.follow(s, isLiveSession(s));
  renderSessionNow();
  const project = s?.project_id && !s.archived && !s.sandbox_enabled && state.ctx.quickAgent
    ? { id:s.project_id, name:s.project_name || "Project" } : null;
  const assistants = project ? state.ctx.projectAgents(project.id) : [];
  const manageKey = s ? JSON.stringify([s.id, s.live, s.archived, s.title, project, assistants.map(d=>[d.id,d.name])]) : "";
  if (slots.manageKey !== manageKey) {
    slots.manageKey = manageKey;
    const current = () => state.sessionSlots === slots && slots.manageKey === manageKey && slots.manageSlot.isConnected;
    const actions = [];
    if (project) {
      for (const dot of assistants) {
        const chat = el("button", { class:"studio-action", type:"button", text:"Chat with " + dot.name });
        chat.onclick = async () => {
          chat.disabled = true;
          try { await state.ctx.projectChat(dot, project.id, current); }
          catch { if (current()) chat.textContent = "Retry chat with " + dot.name; }
          finally { chat.disabled = false; }
        };
        actions.push(chat);
      }
      actions.push(el("button", { class:"studio-action", type:"button", text:"Create agent",
        on:{ click:() => state.ctx.quickAgent(project, current) } }));
    }
    slots.manageSlot.replaceChildren(...actions, ...(s ? [...sessionActions(s, sessionTitle(s, sortedEvents()), {
      onRename: (saved) => {
        if (state.sessionSlots !== slots) return;
        state.session = { ...state.session, title: saved.title };
        renderSessionHeader();
      },
      onGone: () => navigateTo("#/work"),
    }), sessionMenuButton(sessionTitle(s, sortedEvents()))] : []));
  }
  const live = isLiveSession(s);
  const ended = !s || s.status === "ended";
  const busy = Boolean(s && live && isSessionBusyStatus(s.status, s));
  const canInterrupt = Boolean(s && (!s.capabilities || s.capabilities.interrupt !== false) && busy);
  slots.interruptBtn.hidden = !canInterrupt && state.headerActionBusy !== "interrupt";
  slots.interruptBtn.disabled = Boolean(state.headerActionBusy);
  slots.interruptBtn.textContent = state.headerActionBusy === "interrupt" ? "Stopping…" : "Stop turn";
  slots.endBtn.hidden = ended;
  slots.handoverBtn.hidden = !s;
  slots.chatBtn.hidden = !s?.project_id || !state.ctx.workChat || Boolean(s.open_in_terminal);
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
    if (slots?.connections === undefined) return { blocked: true, checking: true, reason: "" };
    if (needsNativeModel(session.harness, session.preset, slots.connections ?? state.presets)) {
      return { blocked: true, needsModel: true, reason: "Connect a model to keep working in this session." };
    }
  }
  const info = workConnectionInfo(slots?.connections, session?.harness, session?.model_connection, session?.trust_mode);
  if (info.blocked && slots?.connections === undefined) {
    info.checking = true;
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
      advisor: s.advisor, worktree: s.worktree,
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
      state.session.model_override = state.session.current_model = target;
      state.session.model_effort = thinking?.effort || "";
      state.session.current_effort = typeof result.effort === "string" ? result.effort : state.session.model_effort;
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

// The model menu of a session. Eva Native, Codex and Claude Code take another model or level from
// the next message on. OMP changes between two turns. The agent and its account stay, because
// another one starts a separate conversation.
function syncSessionModel(slots, s) {
  const omp = s?.harness === "omp";
  const live = isLiveSession(s);
  const eligible = omp ? live && !s.model_connection
    : (s?.harness === "eva" || hasOwnModels(s?.harness)) && (live || isResumable(s)) && state.presets?.session_choice === true;
  // A message on hold does not keep the agent busy.
  const free = !omp || (s?.status === "idle" && state.queue.every((item) => item.held) &&
    !state.pendingQuestions.length && !state.pendingApprovals.length);
  const canStart = Boolean(s?.project_id);
  const disabled = Boolean(state.composerBusy || state.resumeBusy || slots.switching);
  const using = movedToModel() || s?.current_model || s?.model_override;
  // Without a choice, the start of the last answer says which level the model took by itself.
  const used = s?.model_effort ? "" : lastRouting().thinking || "";
  const key = JSON.stringify([s?.id, eligible, free, canStart, disabled, s?.preset, s?.model_override, s?.model_effort, s?.current_effort,
    using, used, slots.switching, live]);
  if (slots.modelKey === key) return;
  slots.modelKey = key;
  const slot = slots.box.model;
  clear(slot);
  slot.title = eligible && !free ? "Available when this turn ends" : "";
  if (!eligible) {
    if (canStart && live) slot.append(el("button", {
      class: "box-pick", type: "button", text: "New session…", disabled,
      title: "Choose an agent or preset in this project. Only your draft carries over.",
      on: { click: () => reviewNewSession(slots) },
    }));
    return;
  }
  const effort = omp ? s.current_effort || s.model_effort || "" : s.model_effort || "";
  const own = s.harness === "eva" && !s.model_connection;
  const button = modelMenu({
    id: "work-session-model", place: "work", label: "Model and effort of this session", disabled: disabled || !free,
    levels: true, late: omp,
    // Eva Native works on a goal by itself. The jobs of a Work plan have their own order.
    persistent: s.harness === "eva" && s.native_tools && !s.assignment_name ? slots.goal.panel : null,
    value: {
      harness: s.harness, model_connection: s.model_connection || "",
      preset: omp ? joinCliModel(using || "", effort) : s.preset || "",
      agent_model: omp ? "" : joinCliModel(own ? "" : s.model_override || "", effort),
    },
    fallback: { name: slots.switching ? "Switching…" : using ? modelName(s, using) : harnessLabel(s.harness) + " default", title: using, effort: s.current_effort || effort },
    used,
    program: { id: own ? "harness" : s.harness, label: harnessLabel(s.harness) },
    allow: (account, row) => row?.route
      ? routeIn(row, s.harness).work.harness === s.harness && routeIn(row, s.harness).work.model_connection === (s.model_connection || "")
      : account.engine === (own ? "harness" : s.harness) && (!s.model_connection || account.id === s.model_connection),
    note: omp ? row => presetsOfModel(row.id) : null,
    // OMP can have changed the model by itself, and names it only when asked.
    onOpen: omp ? async () => {
      const data = await fetchWorkSessionModels(s.id, true).catch(() => null);
      if (state.sessionSlots === slots && data?.current) {
        button.update({ value: { harness: "omp", model_connection: "", preset: joinCliModel(data.current, data.effort || ""), agent_model: "" } });
      }
    } : null,
    extra: canStart && live ? [{ name: "New session…", detail: "Another agent or account. Only your draft carries over.", onPick: () => reviewNewSession(slots) }] : [],
    onPick: ({ work, fresh }) => (omp ? pickOmpModel(slots, s, work.preset) : pickSessionModel(slots, s, work, fresh)),
  });
  slot.append(button);
}

// The presets that start with a model. A preset can set more roles, so the menu only names it. The
// launcher applies the whole preset.
function presetsOfModel(model) {
  const names = presetsForHarness("omp").filter(p => p.model && p.name && p.name !== "default" && p.ready !== false &&
    splitOmpModelSelector(p.model, [{ selector: model }]).base === model).map(p => p.name);
  return names.length ? "Main model for " + names.join(", ") : "";
}

// The answer of OMP counts, not what the page showed, so ask again before the change.
async function pickOmpModel(slots, s, preset) {
  try {
    const data = await fetchWorkSessionModels(s.id, true);
    if (state.sessionSlots !== slots) return;
    if (!data?.current) throw new Error("Could not check the current model.");
    const { base, thinking } = splitOmpModelSelector(preset, data.models.map(selector => ({ selector })));
    if (data.tools_pinned && base !== data.current) throw new Error("Project tools are pinned to this model. Start a new session to change it.");
    if (base === data.current && (!thinking || thinking === data.effort)) return;
    reviewModelSwitch(slots, data.current, base, thinking ? { expected_effort: data.effort || "", effort: thinking } : null);
  } catch (error) {
    if (state.sessionSlots !== slots) return;
    state.composerError = error?.message || "Could not check the current model.";
    syncComposerButtons();
  }
}

async function pickSessionModel(slots, s, work, fresh) {
  if (slots.switching) return;
  slots.switching = true;
  state.composerError = "";
  syncComposerButtons();
  try {
    const { session } = await chooseWorkSessionModel(s.id, work);
    if (fresh) await workInventory(state.hubSlots, { fresh: true }).then(report => { state.presets = report; }).catch(() => {});
    if (state.sessionSlots !== slots) return;
    for (const key of ["preset", "model_override", "model_effort", "current_model", "current_effort"]) state.session[key] = session[key];
    renderSessionHeader();
    renderSidePane();
    announce("Changed from the next message on: " + (sessionModelLabel(state.session) || harnessLabel(s.harness) + " default"));
  } catch (error) {
    if (state.sessionSlots === slots) state.composerError = error?.message || "Could not change the model.";
  } finally {
    if (state.sessionSlots === slots) {
      slots.switching = false;
      syncComposerButtons();
      if (!boxIsOpen("work-session-model")) slots.composerInput.focus({ preventScroll: true });
    }
  }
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
      attrs: { "data-session-resume": "true" }, on: { click: () => handleResumeSession() },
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
  if (fromTerminal(s) || s.open_in_terminal || key === "done") {
    const text = s.open_in_terminal
      ? "This chat is open in a terminal. To write here, close it there first."
      : isResumable(s) ? "" : "This folder is not a project yet. Add it as a project to go on here.";
    if (text) slots.bannerSlot.append(notice("info", text));
    return;
  }
  if (key !== "interrupted" && key !== "failed") return;
  const pluginStop = key === "failed" && s.last_error_code === OMP_PLUGIN_STOP;
  const resumable = isResumable(s);
  if (resumable && ompModelMissing(s)) {
    slots.bannerSlot.append(buildModelMissingNotice(s, key));
    return;
  }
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

function ompModelMissing(s) {
  return s.harness === "omp" && !s.model_connection &&
    (state.modelMissing || (s.status === "failed" && s.last_error_code === OMP_MODEL_MISSING));
}

// OMP no longer lists the session's model, so trying again needs another one.
function buildModelMissingNotice(s, key) {
  loadTrustNamesQuietly();
  const models = ompModelOptions(ompAvailableModels(), shortModelDisplay);
  const busy = Boolean(state.resumeBusy || state.composerBusy);
  const resume = el("button", {
    class: "btn sm primary", type: "button", disabled: busy || !state.resumeModel,
    text: busy ? "Resuming…" : "Resume with this model",
    attrs: { "data-session-resume": "true" }, on: { click: () => handleResumeSession(state.resumeModel) },
  });
  const picker = customSelect({
    id: "work-resume-model", ariaLabel: "Model to continue with", value: state.resumeModel, disabled: busy || !models.length,
    searchable: true, filterGroups: true, searchThreshold: 1, wideMenu: true,
    options: [{ value: "", label: models.length ? "Choose a model" : state.presets ? "OMP lists no models" : "Loading models…" }, ...models],
    onChange: (value) => {
      state.resumeModel = value;
      resume.disabled = !value;
    },
  });
  const text = state.resumeError || s.last_error || "OMP no longer lists this session's model.";
  const box = notice("warn", text, { title: "Choose another model", actions: [picker, resume] });
  box.setAttribute("data-banner-kind", key);
  box.append(el("p", { class: "work-banner-hint", text: "The conversation stays. Only the model that answers next changes." }));
  return box;
}

// Whether Eva asks in the session on screen, and how much it does alone.
let answered = false;
const access = sessionAsking(() => {
  if (!state.sessionSlots) return;
  // Eva answered the questions that the mode covers. They leave also when the live view is behind.
  const on = access.asking.isOff();
  if (on && !answered && state.pendingApprovals.some((item) => item.covered)) loadSessionData(state.sessionId, { quiet: true });
  answered = on;
  renderSessionHeader();
  renderPendingCards();
  syncComposerButtons();
});

// Several steps that wait at once. One that cannot be undone, or is always asked, stays.
async function allowWaiting(ids) {
  const slots = state.sessionSlots;
  for (const id of ids) {
    if (state.sessionSlots !== slots) return;
    if (state.pendingApprovals.some((a) => a.request_id === id)) await handleDecideApproval(id, "allow");
  }
}

function approvalCommand(a) {
  if (typeof a.command === "string" && a.command.trim()) return a.command;
  if (a.path) return "";
  const detail = String(a.detail || "");
  if (/^Command:\s*\n?/i.test(detail)) return detail.replace(/^Command:\s*\n?/i, "");
  return "";
}

// The command stands in full below, so the headline does not repeat it.
function approvalHeadline(a) {
  const said = String(a.summary || a.title || "The agent wants to continue");
  const command = approvalCommand(a).trim();
  if (!command) return said;
  const repeated = said.replace(/^run(ning)?:? +`?((ba|z)?sh -c +)?/i, "");
  if (repeated === said || !repeated.startsWith(command.slice(0, 20))) return said;
  const time = said.match(/,?\s*(for up to \d+ \w+)$/)?.[1] || "";
  return "Run a command" + (time && " " + time) + "?";
}

function buildCommandBlock(reqId, command, folder = "") {
  return el(
    "div",
    { class: "work-approval-cmd-wrap" },
    el("pre", {
      class: "work-approval-cmd",
      tabIndex: 0,
      text: command,
      attrs: { "data-approval-command": reqId, ...(folder ? { title: folder } : {}) },
    }),
  );
}

// The change that a step asks for. OMP names the file of an edit but leaves out the text. Eva adds
// it from the call, and the step that waits knows the lines that differ.
function changeNodes(approval) {
  const detail = String(approval.detail || "");
  const written = (!state.session?.native_tools || approval.tool_name === "write_file") && writtenFile(detail);
  // The path is already in the headline.
  if (written) return [...written.head.filter((line) => line !== "Path: " + approval.path).map((line) => el("p", { class: "ask-line", text: line })), changeReview(written.file)];
  if (state.session?.native_tools) return [changeReview(detail)];
  const steps = (state.sessionSlots?.openSteps || []).filter((step) => step.toolName === approval.tool_name &&
    (step.files ? step.files.some((f) => f.path === approval.path) : toolPath(step.args) === approval.path));
  const diff = steps.length === 1 && toolKind(approval.tool_name) === "edit" ? editDiff(steps[0]) : "";
  // Eva writes out every hidden sign in the detail. The step has the text as the agent sent it.
  if (!diff || writeOut(diff) !== diff) return detail ? [changeReview(detail)] : [];
  return [changeReview(diff, { diff: true }),
    el("details", { class: "work-change-review" }, el("summary", { text: "The exact call" }),
      el("pre", { class: "work-approval-cmd", tabIndex: 0, text: detail }))];
}

// The event of a step has only its first words. The question itself has all of it, and it can be
// allowed only then.
async function loadWholeStep(approval) {
  if (approval.loading) return;
  approval.loading = true;
  approval.failed = false;
  const { sessionId } = state;
  let whole = null;
  try {
    const now = await fetchWorkSession(sessionId, { after: state.lastSeq });
    whole = now.pending_approvals?.find((a) => a.request_id === approval.request_id);
  } catch { /* It says so below. */ }
  approval.loading = false;
  approval.failed = !whole;
  if (state.sessionId !== sessionId || !state.pendingApprovals.includes(approval)) return;
  if (whole) state.pendingApprovals = state.pendingApprovals.map((a) => (a === approval ? whole : a));
  renderPendingCards({ force: true });
}

/** Whether the card has all of the step, so that a person can say yes to it. */
const isShown = (approval) => !approval.partial && !approval.cut;

const WORK_SESSION_ALLOW_KEYS = new Set(["file", "app", "read_web", "new_packages", "read_outside", "tool"]);

function workSessionAllowKey(approval) {
  const key = typeof approval?.session_allow_key === "string" ? approval.session_allow_key.trim() : "";
  if (key === "plugin_reads" && approval?.app?.read_scope && !approval.partial) return key;
  return WORK_SESSION_ALLOW_KEYS.has(key) ? key : "";
}

function workSessionAllowTitle(key) {
  switch (key) {
    case "file":
      return "Allow reversible file changes in this same folder for this live session (clears if the session ends or the mode, safety level, or folder changes).";
    case "app":
      return "Allow opening only this app for this live session (other apps and commands still ask; clears if the session ends or the mode or safety level changes).";
    case "read_outside":
      return "Allow reading ordinary files directly in the same folder for this live session (subfolders and sensitive files still ask).";
    case "read_web":
      return "Allow opening web pages and searching the web for this live session. Files are not included.";
    case "new_packages":
      return "Allow fetching new packages for this live session.";
    default:
      return "Allow routine calls to this tool for this live session.";
  }
}

function buildApprovalCard(approval, { isPrimaryAction = false } = {}) {
  const reqId = approval.request_id;
  const busy = Boolean(state.approvalBusy.get(reqId));
  const errText = state.approvalError.get(reqId) || "";
  if (approval.trust) {
    return folderQuestion(approval.trust, {
      id: reqId, cls: "work-approval-card", error: errText, busy,
      answer: (pick) => handleDecideApproval(reqId, { yes: "allow", no: "deny" }[pick] || pick),
    });
  }
  const irreversible = Boolean(approval.irreversible);
  const allowKey = !irreversible && !approval.cut ? workSessionAllowKey(approval) : "";
  if (approval.app) {
    const all = approval.covered;
    return appQuestion(approval.app, {
      id: reqId, cls: "work-approval-card", why: approval.reason, error: errText, busy, kind: allowKey,
      everything: all && allowAllButton(access.asking, { disabled: busy || access.busy() }), notAll: all && whyNotAll(access.asking),
      answer: (pick) => handleDecideApproval(reqId, { once: "allow", kind: "allow_session", reads: "allow_reads" }[pick] || pick),
    });
  }
  const confirming = state.approvalConfirm.has(reqId);
  const headline = approvalHeadline(approval);
  const headId = "work-approval-" + safeId(reqId);
  const contextId = headId + "-context";
  const isOutsideFolder = Boolean(
    approval.outside_folder ||
      approval.reason === "read_outside" ||
      allowKey === "read_outside",
  );
  // Only offer a repeat choice when the daemon supplies a valid scoped/safe session_allow_key.
  const canRemember = Boolean(allowKey);

  const card = el("section", {
    class: "work-approval-card",
    tabIndex: -1,
    attrs: {
      "aria-labelledby": headId,
      ...(irreversible || isOutsideFolder ? { "aria-describedby": contextId } : {}),
      "aria-keyshortcuts": "Enter A S D Escape",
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
        const pick = answerKey(ev);
        if (pick && pick !== "deny" && !isShown(approval)) return;
        if (pick === "deny" || (pick === "kind" && canRemember && !confirming)) {
          ev.preventDefault();
          handleDecideApproval(reqId, pick === "deny" ? "deny" : "allow_session");
          return;
        }
        if (pick === "once") {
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

  const session = state.session;
  if (irreversible || isOutsideFolder) {
    card.append(
      el("p", {
        class: "work-card-eyebrow", id: contextId,
        attrs: { "data-tone": irreversible ? "danger" : "warn" },
      },
        el("span", { text: irreversible ? "Cannot be undone" : "Outside project folder" }),
      ),
    );
  }
  const folder = String(approval.folder || "").trim();
  card.append(el("h2", { class: "work-card-title", id: headId, text: headline, attrs: folder ? { title: folder } : {} }));

  const command = approvalCommand(approval);
  if (command) {
    card.append(buildCommandBlock(reqId, command, folder));
  } else if (approval.path && !/ and \d+ more( files?)?$/.test(headline)) {
    if (!headline.endsWith(" " + approval.path) && headline !== approval.path) {
      card.append(el("p", { class: "work-approval-path mono", text: approval.path }));
    }
    if (!approval.partial) card.append(...changeNodes(approval));
  } else if (session?.native_tools && approval.tool_name === "manage_skill") {
    if (!approval.partial) card.append(...changeNodes(approval));
  } else if (!approval.partial && approval.detail && approval.detail !== headline) {
    card.append(...(isLong(approval.detail) ? wholeText(approval.detail, { class: "work-approval-cmd" })
      : [el("p", { class: "work-approval-detail", tabIndex: 0, text: approval.detail })]));
  }
  if (approval.partial) {
    card.append(approval.failed
      ? el("p", { class: "ask-line" }, "Eva could not read all of this step. ",
        el("button", { class: "btn link sm", type: "button", text: "Try again", on: { click: () => { void loadWholeStep(approval); renderPendingCards({ force: true }); } } }))
      : el("p", { class: "ask-line", text: "Reading all of this step…" }));
    if (!approval.failed) void loadWholeStep(approval);
  }
  if (approval.cut) card.append(notice("warn", LEFT_OUT));
  if (command && approval.also) card.append(...wholeText(approval.also, { class: "work-approval-cmd" }));
  if (approval.reason) {
    card.append(el("p", { class: "work-approval-reason", text: approval.reason }));
  }
  if (errText) card.append(notice("danger", errText));

  if (irreversible && confirming) {
    card.append(
      el(
        "div",
        { class: "work-approval-confirm", attrs: { "data-approval-confirm-step": reqId } },
        el("p", { text: "This cannot be undone. Allow it once?" }),
        el(
          "div",
          { class: "work-approval-actions" },
          el("button", {
            class: "btn sm danger",
            type: "button",
            disabled: busy,
            text: busy ? "Sending…" : "Yes, allow once",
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

  const allowBtn = !approval.cut && el("button", {
    class: "btn sm" + (isPrimaryAction && !irreversible ? " primary" : ""),
    type: "button",
    disabled: busy || approval.partial,
    text: busy ? "Sending…" : irreversible ? "Allow…" : isQuestion(approval.tool_name) ? "Yes" : ALLOW_ONCE,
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
  const allowSessionBtn = canRemember
    ? el("button", {
        class: "btn sm quiet",
        type: "button",
        disabled: busy || approval.partial,
        text: allowKey === "read_web" ? "Allow web reads in this session" : ALLOW_KIND,
        title: workSessionAllowTitle(allowKey),
        attrs: { "data-approval-action": "allow_session", "data-approval-id": reqId },
        on: { click: () => handleDecideApproval(reqId, "allow_session") },
      })
    : null;
  const denyBtn = el("button", {
    class: "btn sm quiet",
    type: "button",
    disabled: busy,
    text: isQuestion(approval.tool_name) ? "No" : "Deny",
    attrs: { "data-approval-action": "deny", "data-approval-id": reqId },
    on: { click: () => handleDecideApproval(reqId, "deny") },
  });
  const everything = approval.covered && !approval.cut ? allowAllButton(access.asking, { disabled: busy || access.busy() }) : null;
  card.append(el("div", { class: "work-approval-actions" }, allowBtn, allowSessionBtn, everything, denyBtn, !approval.cut && keysHint(canRemember)));
  const notAll = approval.covered && !approval.cut ? whyNotAll(access.asking) : null;
  if (notAll) card.append(notAll);
  return card;
}

function questionText(q) {
  const text = String(q.text || q.message || "").trim();
  return text || "The agent has a question.";
}

const answerStore = (kind) => (kind === "password" ? state.secretAnswers : state.questionDrafts);

function fieldDraft(reqId, kind = "text") {
  const store = answerStore(kind);
  if (!store.has(reqId)) store.set(reqId, {});
  return store.get(reqId);
}

function fieldInitial(reqId, field, kind) {
  const draft = answerStore(kind).get(reqId);
  if (draft && Object.prototype.hasOwnProperty.call(draft, field.name)) return draft[field.name];
  return field.value === undefined ? null : field.value;
}

function fieldOptions(field) {
  return (Array.isArray(field.options) ? field.options : [])
    .map((o) => (o && typeof o === "object" ? { value: String(o.value ?? o.label ?? ""), label: writeOut(o.label ?? o.value ?? "") } : { value: String(o), label: writeOut(o) }))
    .filter((o) => o.label || o.value);
}

function buildFormField(reqId, field, busy, headingId = "") {
  const name = String(field.name || "");
  const kind = String(field.kind || "text").toLowerCase();
  const baseId = "wq-" + safeId(reqId) + "-" + safeId(name);
  const required = Boolean(field.required);
  const label = writeOut(field.label || name || "Answer");
  const initial = fieldInitial(reqId, field, kind);
  const setDraft = (val) => {
    fieldDraft(reqId, kind)[name] = val;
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
  if (q.plan && q.options?.length === 2) {
    return planCard(q, {
      sessionId: state.sessionId, busy, error: errText, draft: fieldDraft(reqId),
      answer: async (option) => {
        await handleAnswerQuestion(reqId, { answer: option });
        return !state.questionError.get(reqId);
      },
      unsent: (note, why) => {
        const box = state.sessionSlots?.composerInput;
        if (!box) return;
        box.value = [box.value, note].filter(Boolean).join("\n\n");
        box.dispatchEvent(new Event("input"));
        state.composerError = why;
        syncComposerButtons();
      },
    });
  }
  const fields = Array.isArray(q.fields) ? q.fields.filter((f) => f && f.name) : [];
  const method = String(q.method || "").toLowerCase();
  // OMP ask supplies the labels joined by newlines when it has no separate
  // message. Drop only the exact list, preserving any additional instructions.
  const fieldList = fields.map(f => writeOut(f.label || f.name).trim()).join("\n");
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
    const choices = method === "confirm" && !options.length ? [{ label: "Yes", answer: "yes" }, { label: "No", answer: "no" }] : options.map((o) => ({ label: writeOut(o), answer: method === "confirm" ? o.toLowerCase() : o }));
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
        workSessionAllowKey(a) +
        ":" +
        (state.approvalBusy.get(a.request_id) ? "1" : "0") +
        ":" +
        (state.approvalConfirm.has(a.request_id) ? "1" : "0") +
        ":" +
        ":" +
        (state.approvalError.get(a.request_id) || ""),
    )
    .join("|");
  const { state: asking } = access.asking;
  return [qPart, aPart, access.busy(), asking?.asking_off, asking?.offered, asking?.reason].join("##");
}

// Drawing the cards again keeps the focus on the same card or button.
function keepCardFocus(draw) {
  const active = document.activeElement;
  const id = state.sessionSlots.pendingSlot.contains(active) ? active.closest("[data-approval-id]")?.dataset.approvalId : "";
  const action = id ? active.dataset.approvalAction || active.dataset.action || "" : "";
  draw();
  if (!id || document.activeElement !== document.body) return;
  const card = [...state.sessionSlots.pendingSlot.querySelectorAll(".work-approval-card")].find((c) => c.dataset.approvalId === id);
  const button = action && card?.querySelector('[data-approval-action="' + action + '"], [data-action="' + action + '"]');
  (button || card)?.focus({ preventScroll: true });
}

function renderPendingCards({ force = false } = {}) {
  const slots = state.sessionSlots;
  if (!slots) return;
  const sig = pendingSignature();
  if (!force && sig === state.lastPendingSig) return;
  state.lastPendingSig = sig;
  keepCardFocus(drawPendingCards);
  renderQueueChips();
  syncComposerButtons();
}

function drawPendingCards() {
  const slots = state.sessionSlots;
  clear(slots.pendingSlot);
  const hasQuestions = state.pendingQuestions.length > 0;
  access.follow(state.session, isLiveSession(state.session));
  const plain = state.pendingApprovals.filter((a) => a.covered && !a.irreversible && isShown(a)).map((a) => a.request_id);
  if (plain.length > 1) {
    slots.pendingSlot.append(el("button", { class: "btn sm work-allow-waiting", type: "button", text: "Allow all " + plain.length,
      disabled: plain.some((id) => state.approvalBusy.get(id)), attrs: { "data-approval-action": "allow-waiting" }, on: { click: () => allowWaiting(plain) } }));
  }
  state.pendingApprovals.forEach((a, idx) => {
    slots.pendingSlot.append(buildApprovalCard(a, { isPrimaryAction: !hasQuestions && idx === 0 }));
  });
  for (const q of state.pendingQuestions) {
    slots.pendingSlot.append(buildQuestionCard(q));
  }
}

const nativeGuidance = session => session?.harness === "eva" && session.native_tools;

function canSteerWorkQueue(checking = false) {
  const session = state.session;
  return Boolean(session?.capabilities?.steer && composerMode() === "queue" &&
    (session.harness === "omp" || nativeGuidance(session)) &&
    !session.open_in_terminal && (checking || !sessionConnection().blocked) && !state.composerBusy &&
    !access.busy() && !state.resumeBusy && !state.headerActionBusy && !state.sessionSlots?.switching &&
    !state.pendingApprovals.length && !state.pendingQuestions.length &&
    !state.queue.some(item => item.mode === "next" && !item.held));
}

function queueShortcut(slots) {
  return !slots.composerInput.value && !voiceListens("work-voice") && !slots.files.list().length &&
    !slots.omp.images().length && !slots.files.reading() && !slots.omp.reading();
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
  slots.canSteerQueue = canSteerWorkQueue();
  const send = item => {
    if (state.sessionSlots === slots) return handleSendHeld(item);
  };
  slots.queueBar.append(...waitingMessages(state.queue, {
    folder: state.pendingApprovals.some((approval) => approval.trust),
    disabled: state.composerBusy,
    onSteer: slots.canSteerQueue ? send : null,
    shortcut: queueShortcut(slots),
    onSend: send,
    onRemove: (item, index) => handleRemoveQueueItem(index, item.id),
  }));
}

function syncMonitor() {
  const slots = state.sessionSlots;
  if (!slots) return;
  renderSessionNow();
  const s = state.session;
  const pending = state.pendingApprovals.length + state.pendingQuestions.length;
  const busy = s && isLiveSession(s) && isSessionBusyStatus(s.status, s);
  const active = state.todos.find((t) => todoStatusLabel(t.status).key === "in_progress");
  const completed = state.todos.filter((t) => todoStatusLabel(t.status).key === "completed").length;
  const progress = state.todos.length ? completed + "/" + state.todos.length + " done" : "";
  const task = active && [active.phase, active.title].filter(Boolean).join(" › ");
  const activity = busy && (slots.waits ? slots.activeTool : task || slots.activeTool);
  let status = "Unavailable";
  if (!s && state.sessionLoading) status = "Loading…";
  else if (s && !isLiveSession(s)) status = (fromTerminal(s) ? sessionStatus(s, state.presets) : statusInfo(s.status)).label;
  else if (state.streamError) status = state.streamError;
  else if (state.reconnecting) status = "Reconnecting…";
  else if (s && !state.connected) status = "Connecting…";
  else if (pending) status = "";
  else if (s) status = activity || sessionStatus(s, slots.connections ?? state.presets).label;
  const label = [status, status && progress].filter(Boolean).join(" · ");
  if (slots.stage.textContent !== label) {
    slots.stage.textContent = label;
    slots.stage.title = label;
  }
  slots.stage.dataset.tone = !pending && s?.status === "needs_you" || state.streamError || state.reconnecting ? "warn"
    : state.connected && isLiveSession(s) ? "live" : "idle";
  slots.reviewBtn.hidden = fromTerminal(s) || !slots.bannerSlot.childElementCount;
  const review = "See issue";
  if (slots.reviewBtn.textContent !== review) slots.reviewBtn.textContent = review;
  slots.retryBtn.hidden = !state.streamError;
  // Nothing runs or failed: the waiting card or heading says enough, so keep the box compact.
  const quiet = Boolean(s && isLiveSession(s) && state.connected && (!busy || pending)
    && !state.streamError && !state.reconnecting && [...slots.monitor.querySelectorAll("button")].every((button) => button.hidden));
  slots.monitor.hidden = quiet && !slots.omp.meter.textContent.trim();
  slots.monitor.classList.toggle("sr-only", quiet && Boolean(slots.omp.meter.textContent.trim()));
}

function syncComposerButtons() {
  const slots = state.sessionSlots;
  if (!slots) return;
  const s = state.session;
  const live = isLiveSession(s);
  const resumable = isResumable(s);
  const ended = !s || s.status === "ended";
  const closed = ended || (!live && !resumable) || Boolean(s?.open_in_terminal);
  const busy = Boolean(s && live && isSessionBusyStatus(s.status, s));
  const canSteer = Boolean(s && live && s.capabilities && s.capabilities.steer);
  syncMonitor();
  syncSessionModel(slots, s);
  const freehand = s?.harness === "freehand";
  const canQueue = s?.capabilities?.queue !== false;
  const canInterrupt = s?.capabilities?.interrupt !== false;
  // Files alone are a message too, and so is what somebody is saying now.
  const hasText = Boolean(slots.composerInput.value.trim()) || slots.files.ready() > 0 || voiceListens("work-voice");

  // Keep focus while the first queue request is in flight so a distinct second Enter is heard.
  slots.composerInput.readOnly = Boolean(slots.queueing);
  slots.composerInput.disabled = closed || (state.composerBusy && !slots.queueing) || state.resumeBusy;
  if (state.queue.length) {
    if (slots.canSteerQueue !== canSteerWorkQueue()) renderQueueChips();
    const shortcut = slots.queueBar.querySelector("[data-queue-shortcut]");
    if (shortcut) shortcut.hidden = !queueShortcut(slots);
  }
  slots.composerInput.hidden = ended && !hasText;
  slots.box.row.hidden = ended;
  slots.composerInput.placeholder = ended
    ? "This session has ended."
    : closed
      ? (s.open_in_terminal ? "This chat is open in a terminal." : fromTerminal(s) ? "Go on in the terminal with eva -c." : "This session stopped. Start a new one to keep working.")
      : resumable
        ? (fromTerminal(s) ? "Go on with this chat here…" : "Message the agent to resume where it left off…")
        : busy
          ? (canQueue ? "Queue a follow-up…" : "Draft your next message…")
          : slots.goal.armed()
            ? "Write the goal…"
            : slots.timelineRows.size
              ? "Message the agent…"
              : "What should the agent do in this project?";
  if (slots.queueing && !slots.queueing.stopped) {
    slots.composerInput.placeholder = slots.queueing.guide ? "Sending guidance…" : "Queuing… Enter to guide the next step";
  }

  const connection = sessionConnection();
  const blocked = connection.blocked && !connection.checking;
  slots.chatBtn.disabled = Boolean(state.composerBusy || state.resumeBusy || slots.switching);
  slots.box.sync({ session: s, live, level: currentWorkLevel(), own: s ? sessionAccess(s) : "", closed: closed || state.composerBusy || state.resumeBusy });
  slots.box.buttons({
    busy, hasText,
    sendWord: state.composerBusy ? (resumable ? "Resuming…" : "Sending…") : busy ? "Queue" : "",
    sendTitle: busy ? "Send this when the turn ends (Enter)" : "Send (Enter)",
    sendDisabled: access.busy() || blocked || closed || state.composerBusy || state.resumeBusy || slots.switching || !hasText || slots.omp.reading() || slots.files.reading() || (busy && !canQueue),
    steerWord: freehand ? "Interrupt & send" : "Steer",
    steerTitle: freehand ? "Cancel the current turn and send this next (Alt+Enter)"
      : !nativeGuidance(s) ? "Change direction during this turn (Alt+Enter)"
        : slots.files.ready() ? "Queue the message with its files for the next turn (Alt+Enter)"
          : "Guide the next step without stopping this one (Alt+Enter)",
    steerOff: s && !canSteer ? harnessLabel(s.harness) + " cannot change course in the middle of a turn." : "",
    steerDisabled: access.busy() || blocked || closed || state.composerBusy || !canSteer || !hasText,
    canStop: canInterrupt, stopping: state.headerActionBusy === "interrupt",
  });

  if (closed) {
    slots.composerHint.textContent = "";
  } else if (access.busy()) {
    slots.composerHint.textContent = "Saving access…";
  } else if (connection.checking) {
    slots.composerHint.textContent = "Checking the model connection before sending…";
  } else if (blocked && isSignIn(s.model_connection)) {
    slots.composerHint.textContent = "Check your sign-in in Models before sending.";
  } else if (blocked) {
    slots.composerHint.textContent = "Check the model connection before sending.";
  } else if (resumable) {
    slots.composerHint.textContent = fromTerminal(s) ? "" : "Sending a message resumes the session first.";
  } else if (slots.omp.images().length && !hasText) {
    slots.composerHint.textContent = "Write a few words about the image to send it.";
  } else {
    slots.composerHint.textContent = !busy && state.queue.some((item) => item.held) ? "The waiting messages go first, then this one." : "";
  }

  const problem = state.composerError || access.asking.error;
  slots.composerErrorEl.textContent = problem;
  slots.composerErrorEl.hidden = !problem;
}

function todoStatusLabel(raw) {
  const s = String(raw || "pending").toLowerCase();
  if (s === "completed" || s === "done") return { key: "completed", text: "Done" };
  if (s === "in_progress" || s === "active") return { key: "in_progress", text: "In progress" };
  if (s === "skipped") return { key: "skipped", text: "Skipped" };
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
  slots.omp.render();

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
            el("span", { class: "work-side-queue-mode", text: waitingWord(item) }),
            el("span", { class: "work-side-queue-text", text: item.message || "" }),
          ),
          el("button", {
            class: "work-queue-chip-remove",
            type: "button",
            text: "×",
            attrs: { "aria-label": "Remove queued message " + (index + 1), "data-side-queue-remove": String(index) },
            on: { click: () => handleRemoveQueueItem(index, item.id) },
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
  slots.panels.sync(s, s?.project_id ? { id: s.project_id, name: s.project_name || "Project" } : null);
  linkFiles();
  slots.infoSlot.hidden = !s && Boolean(state.sessionError);
  if (!s) {
    slots.infoSlot.append(el("p", { class: "work-side-empty", text: "Loading…" }));
  } else {
    const sandboxText = s.sandbox_enabled
      ? "On" + (s.sandbox_backend ? " (" + s.sandbox_backend + ")" : "")
      : "Off";
    const launch = workPluginLaunch(s);
    const connection = s.model_connection ? sessionConnection() : null;
    const route = lastRouting();
    const effort = s.current_effort || s.model_effort;
    slots.infoSlot.append(
      kv([
        ["Project", s.project_name || "—"],
        ["Folder", el("span", { class: "mono", text: s.cwd || "—" })],
        ["Agent", sessionAgentLabel(s)],
        ["Preset", workPresetLabel(s) || "Default"],
        ...(s.current_model || s.model_override ? [["Main model", modelName(s, s.current_model || s.model_override)]] : []),
        ...(movedToModel() && movedToModel() !== s.current_model ? [["Answers now", modelName(s, movedToModel())]] : []),
        ["Thinking", route.thinking || (effort && formatEffortLabel(effort))],
        ["Working context", route.context],
        ...(connection ? [["Model connection", connection.label],
          ["Tools", launch ? connection.detail : connection.tools]] : []),
        ["Access", sessionAccess(s, access.name())],
        ["Apps", sessionApps(s)],
        ["Sandbox", sandboxText],
        ["Advisor", s.advisor ? "On" : "Off"],
        ["Works in", s.worktree ? "Its own work copy" : "The project folder"],
        ...(s.chat ? [["Started from", el("a", { href: chatHref(s.chat.agent, s.chat.thread), text: "Chat" })]] : []),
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
  state.sessionSlots?.left.refresh();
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
  const pin = (dirty.has("timeline") || dirty.has("pending")) && isNearBottom();
  if (dirty.has("header")) renderSessionHeader();
  if (dirty.has("timeline")) renderTimeline();
  if (dirty.has("pending")) renderPendingCards();
  if (dirty.has("queue")) renderQueueChips();
  if (dirty.has("header") || dirty.has("pending") || dirty.has("composer")) syncComposerButtons();
  if (dirty.has("side")) renderSidePane();
  if (["header", "pending", "queue", "side"].some((part) => dirty.has(part))) state.sessionSlots.left.refresh();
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
  if (!ev || typeof ev !== "object" || (ev.session_id && ev.session_id !== state.sessionId)) return;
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
      const wasBusy = isSessionBusyStatus(state.session.status, state.session);
      state.session.status = next;
      state.session.live = ["starting", "running", "needs_you", "idle"].includes(next);
      if (Object.prototype.hasOwnProperty.call(p, "last_error")) state.session.last_error = p.last_error;
      state.session.last_error_code = p.last_error_code || "";
      const turnDone = next === "idle" || (next === "needs_you" && !isSessionBusyStatus(next, state.session));
      if (turnDone) folderChanged();
      parts.push("header", "composer", "side");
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
          readLateLesson();
        }
      } else if (turnDone) {
        // The turn ended. Eva merged its deltas into finished messages that are not sent over
        // the stream, so read the tail again instead of trusting the pieces held here.
        refreshTailQuietly();
      }
      if (wasBusy && !isSessionBusyStatus(next, state.session) && state.session.harness === "eva") {
        refreshWorkChange(state.sessionId);
      }
    }
  } else if (kind === "status") {
    const st = String(p.state || "").toLowerCase();
    access.heard(st);
    if (st === "access_changed" && state.session) {
      Object.assign(state.session, { trust_mode: p.trust_mode, access: p.access });
      parts.push("header", "side");
    } else if (st === "model_selected" && state.session && typeof p.model === "string") {
      state.session.current_model = p.model;
      state.session.model_override = state.session.harness === "eva" && !state.session.model_connection ? "" : p.model;
      state.session.model_effort = state.session.current_effort = typeof p.effort === "string" ? p.effort : "";
      if (typeof p.preset === "string") state.session.preset = p.preset;
      state.sessionSlots?.files.forget();
      parts.push("header", "side", "composer");
    } else if (st === "routing" && state.session?.harness === "eva" && routingMatches(p, state.session)) {
      if (typeof p.model === "string" && p.model) state.session.current_model = p.model;
      if (typeof p.effort === "string") state.session.current_effort = p.effort;
      parts.push("header", "side", "composer");
    } else if (/^(omp_|helper_|routing$)/.test(st)) {
      parts.push("side");
    } else if (st === "ui_cancelled" && p.target_id) {
      state.pendingQuestions = state.pendingQuestions.filter((q) => q.request_id !== p.target_id);
      state.pendingApprovals = state.pendingApprovals.filter((a) => a.request_id !== p.target_id);
      forgetAnswer(p.target_id);
      state.approvalConfirm.delete(p.target_id);
      parts.push("pending");
      needsYouChanged = true;
    } else if (st === "question_answered" && p.request_id) {
      const before = state.pendingQuestions.length;
      forgetAnswer(p.request_id);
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
    } else if (st === "goal") {
      state.sessionSlots?.goal.follow(p.goal);
      state.sessionSlots?.box.model.querySelector(".model-trigger")?.update({});
      parts.push("composer");
    } else if (st === "expired") {
      // Eva Native keeps its question when only an approval expired.
      const gone = (item) => !Array.isArray(p.request_ids) || p.request_ids.includes(item.request_id);
      state.pendingApprovals = state.pendingApprovals.filter((item) => !gone(item));
      state.pendingQuestions = state.pendingQuestions.filter((item) => !gone(item));
      parts.push("pending");
      needsYouChanged = true;
    } else if (st === "files" && state.session?.harness === "eva") {
      refreshWorkChange(state.sessionId);
    }
  } else if (kind === "tool_end") {
    if (!["read", "search", "list", "fetch", "websearch", "todo", "ask"].includes(toolKind(p.tool_name))) folderChanged();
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
  } else if (kind === "turn_end" && state.session?.harness === "eva") {
    refreshWorkChange(state.sessionId);
  }

  scheduleSessionRender(parts);
  if (needsYouChanged) refreshNeedsYouCountQuietly();
}

function applyDetail(detail, { replaceEvents = false } = {}) {
  if (!detail) return;
  if (detail.session) state.session = detail.session;
  if (Array.isArray(detail.pending_approvals)) state.pendingApprovals = detail.pending_approvals;
  if (Array.isArray(detail.pending_questions)) {
    state.pendingQuestions = detail.pending_questions;
    const waiting = new Set(state.pendingQuestions.map((q) => q.request_id));
    for (const id of [...state.questionDrafts.keys()]) if (!waiting.has(id)) forgetAnswer(id);
  }
  if (Array.isArray(detail.queue)) state.queue = detail.queue;
  if (Array.isArray(detail.todos)) state.todos = detail.todos;
  state.sessionSlots?.goal.follow(detail.goal);
  const events = Array.isArray(detail.events) ? detail.events : [];
  if (replaceEvents) {
    state.eventsBySeq = new Map();
    state.lastSeq = 0;
    state.hasMoreBefore = Boolean(detail.events_has_more_before);
    rememberBefore(events);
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
// Eva Native looks back once a session has ended. Its line comes after the stream has closed.
function readLateLesson() {
  const slots = state.sessionSlots;
  if (state.session?.harness !== "eva") return;
  for (const seconds of [15, 45, 120]) setTimeout(() => {
    if (state.sessionSlots === slots && !isLiveSession(state.session)) refreshTailQuietly();
  }, seconds * 1000);
}

// A terminal writes into its own file and sends nothing, so the page looks for what is new there.
function readAlong(slots) {
  clearTimeout(slots.readAlong);
  slots.readAlong = setTimeout(async () => {
    if (state.sessionSlots !== slots) return;
    const s = state.session;
    // A terminal can also take over a chat that rests here.
    if (!document.hidden && s?.harness === "eva" && !(isLiveSession(s) && isSessionBusyStatus(s.status))) await refreshTailQuietly();
    if (state.sessionSlots === slots) readAlong(slots);
  }, state.session?.open_in_terminal ? 2000 : 8000);
}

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
        renderSessionBanner();
        renderSidePane();
        syncComposerButtons();
      }
    })
    .catch(() => {
      state.trustNamesLoading = false;
    });
}

function refreshWorkChange(sessionId) {
  if (state.mode !== "session" || state.sessionId !== sessionId || state.session?.harness !== "eva") {
    void refreshLastChange(null);
    return;
  }
  const place = workChangePlace(sessionId);
  void refreshLastChange(place, {
    canRefresh: () => state.mode === "session" && state.sessionId === sessionId && state.session?.harness === "eva",
    onUpdate: () => {
      if (state.mode === "session" && state.sessionId === sessionId) renderTimeline();
    },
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
      requestAnimationFrame(() => {
        if (state.sessionSlots === slots) scrollToBottom();
      });
    }
    stopStreamOnly();
    if (isLiveSession(state.session)) startSessionStream(sessionId);
    readAlong(slots);
    refreshWorkChange(sessionId);
    refreshNeedsYouCountQuietly();
    loadTrustNamesQuietly();
  } catch (err) {
    if (state.sessionSlots !== slots) return;
    state.sessionLoading = false;
    state.sessionError = (err && err.message) || "Could not load this Work session.";
    renderSessionAll();
  }
}

// Eva's own events first. Before the first of them come the turns from before Work.
async function readBefore() {
  if (!state.hasMoreBefore) {
    const part = await fetchEarlierTurns(state.before.id, state.before.first);
    return () => {
      state.before = { ...state.before, first: part.first, turns: [...part.turns, ...state.before.turns] };
      return part.turns.length;
    };
  }
  const res = await fetchWorkSessionHistory(state.sessionId, { before: firstLoadedSeq(), limit: HISTORY_PAGE });
  const events = Array.isArray(res?.events) ? res.events : [];
  return () => {
    for (const ev of events) {
      const seq = Number(ev.seq) || 0;
      if (seq > 0 && !state.eventsBySeq.has(seq)) state.eventsBySeq.set(seq, ev);
    }
    state.hasMoreBefore = Boolean(res?.has_more_before) && events.length > 0;
    rememberBefore(events);
    return events.length;
  };
}

async function loadEarlier() {
  const slots = state.sessionSlots;
  if (state.loadingEarlier || !isMoreBefore() || !state.session) return;
  state.loadingEarlier = true;
  state.earlierError = "";
  renderEarlierControl();
  const host = scrollHost();
  const prevHeight = host ? host.scrollHeight : 0;
  const prevTop = host ? host.scrollTop : 0;
  try {
    const add = await readBefore();
    if (state.sessionSlots !== slots) return;
    const found = add();
    state.loadingEarlier = false;
    renderTimeline();
    renderSessionHeader();
    // Keep the reader's place: the new messages appear above what they were reading.
    if (host) host.scrollTop = prevTop + (host.scrollHeight - prevHeight);
    announce(found ? "Showing earlier messages" : "This is the start of the session");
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
  if (access.busy()) return;
  if (voiceSends("work-voice", mode)) return;
  const slots = state.sessionSlots;
  if (!slots || slots.switching || state.composerBusy || state.resumeBusy || !state.session) return;
  if (handleTemplateCommand(slots.composerInput, "Work")) return;
  const before = state.lastSeq;
  const text = protectedDraftText(slots.composerInput.value.trim());
  if ((!text && !slots.files.ready()) || slots.omp.reading() || slots.files.reading()) return;
  const s = state.session;
  const resuming = isResumable(s);
  // A first keystroke can beat the account lookup on a deep link. Let the
  // send-time check supersede that lookup, keeping the draft until delivery.
  const connection = sessionConnection();
  if (connection.blocked && !connection.checking) return;
  if (!isLiveSession(s) && !resuming) return;
  if (mode === "steer" && (!s.capabilities?.steer || !isSessionBusyStatus(s.status))) return;
  if (mode === "queue" && s.capabilities?.queue === false) {
    state.composerError = "This agent cannot queue messages. Send when the turn ends.";
    syncComposerButtons();
    return;
  }

  if (!state.pendingSubmissionId) state.pendingSubmissionId = freshSubmissionId();
  const submissionId = state.pendingSubmissionId;
  const sessionId = state.sessionId;
  const typed = state.composerDraft;
  // Keep the draft saved until the receipt. An attachment always needs its own turn.
  const queueing = mode === "queue" && nativeGuidance(s) && canSteerWorkQueue(connection.checking) && !state.queue.length &&
    text && !slots.files.list().length && !voiceListens("work-voice") ? { guide: false } : null;
  if (queueing) {
    slots.queueing = queueing;
    slots.composerInput.value = "";
  }
  state.composerBusy = true;
  state.composerError = "";
  syncComposerButtons();
  if (resuming) renderSessionBanner();

  try {
    if (s.model_connection || followsNativeOrder(s.harness, s.preset)) {
      if (!await refreshSessionConnection(slots)) throw new Error("The connection changed. Review it before sending.");
      if (sessionConnection().blocked || (connection.checking && !slots.connections)) {
        throw new Error("Check the model connection before sending.");
      }
    }
    const files = await slots.files.send();
    if (!text && !files.length) throw new Error("The files were taken out, so nothing was sent.");
    const guide = mode === "steer" && nativeGuidance(s);
    const message = await keepDraftSecrets(text) ?? text;
    if (queueing?.stopped) throw new Error("Stopped before queuing. Your message is still here.");
    const res = await sendWorkSessionInput(sessionId, {
      mode: resuming ? "send" : guide ? (files.length ? "queue" : "guide") : mode,
      message,
      submissionId,
      images: slots.omp.images(),
      files,
      persistent: slots.goal.armed() ? slots.goal.limits() : null,
    });
    slots.goal.sent();
    slots.files.sent(files);
    if (state.sessionSlots !== slots) return forgetSent(sessionId, typed);
    slots.omp.sent();
    slots.queueing = null;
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
    if (queueing?.guide && !queueing.stopped && canSteerWorkQueue()) {
      // The queue event and the POST may arrive in either order. Never pick a different row.
      const item = res?.queue?.find(row => row.submission_id === submissionId);
      if (item && canSteerQueued(item)) await handleSendHeld(item, true);
    }
  } catch (err) {
    const blocked = await refreshRejectedSignIn(slots, err);
    if (state.sessionSlots !== slots) return;
    if (slots.queueing) {
      slots.queueing = null;
      slots.composerInput.value = typed;
    }
    state.composerBusy = false;
    const pluginStop = err?.code === OMP_PLUGIN_STOP;
    const modelMissing = err?.code === OMP_MODEL_MISSING;
    state.modelMissing ||= modelMissing;
    if (modelMissing) state.resumeError = err.message || "";
    state.composerError = blocked ? "" : pluginStop || modelMissing ? "Your message wasn’t sent." : (err && err.message) || "Could not send the message.";
    syncComposerButtons();
    renderQueueChips();
    if (resuming || blocked || pluginStop) renderSessionBanner();
    if (pluginStop && isLiveSession(state.session)) refreshTailQuietly();
  }
}

// One of the steps under an answer. Its words go out as they stand on the button.
async function sendNextStep(message) {
  const slots = state.sessionSlots;
  if (state.composerBusy || state.resumeBusy) return;
  const resuming = isResumable(state.session);
  state.composerBusy = true;
  state.composerError = "";
  syncComposerButtons();
  try {
    await sendWorkSessionInput(state.sessionId, { mode: "next_step", message });
    if (state.sessionSlots === slots && resuming) await loadSessionData(state.sessionId, { quiet: true });
  } catch (err) {
    if (state.sessionSlots === slots) state.composerError = err?.message || "Could not send the message.";
  }
  if (state.sessionSlots !== slots) return;
  state.composerBusy = false;
  syncComposerButtons();
}

async function changeGoal(slots, action, limits) {
  if (action === "stop") return handleInterruptSession();
  try {
    const { goal } = await changeWorkGoal(state.sessionId, action, limits);
    if (state.sessionSlots !== slots) return;
    slots.goal.follow(goal);
    slots.box.model.querySelector(".model-trigger")?.update({});
    if (isResumable(state.session)) await loadSessionData(state.sessionId, { quiet: true });
  } catch (err) {
    if (state.sessionSlots === slots) slots.goal.failed(err?.message || "Could not change this.");
  }
}

// Words that were spoken in a session which is no longer on the screen. They wait in its message.
function keepSpoken(sessionId, words) {
  const text = joinWords(keptMessage(sessionId), words);
  keepMessage(sessionId, text);
  if (state.sessionId === sessionId) state.composerDraft = text;
}

// The person left while this message was sent. Do not offer the same words again.
function forgetSent(sessionId, typed) {
  if (!state.sessionSlots || state.sessionId !== sessionId) {
    if (keptMessage(sessionId) === typed) keepMessage(sessionId, "");
    return;
  }
  if (state.composerDraft !== typed) return;
  const { composerInput } = state.sessionSlots;
  composerInput.value = "";
  composerInput.dispatchEvent(new Event("input"));
}

async function handleResumeSession(model = "") {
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
    await resumeWorkSession(state.sessionId, model);
    if (state.sessionSlots !== slots) return;
    state.resumeBusy = false;
    state.resumeModel = "";
    state.modelMissing = false;
    state.composerError = "";
    announce("Session resumed");
    await loadSessionData(state.sessionId, { quiet: true });
    if (slots === state.sessionSlots) slots.composerInput.focus({ preventScroll: true });
  } catch (err) {
    const blocked = await refreshRejectedSignIn(slots, err);
    if (state.sessionSlots !== slots) return;
    state.resumeBusy = false;
    state.resumeError = blocked ? "" : (err && err.message) || "Could not resume the session.";
    state.modelMissing ||= err?.code === OMP_MODEL_MISSING;
    if (err && (err.code === "not_resumable" || err.code === "session_ended")) {
      await loadSessionData(state.sessionId, { quiet: true });
      if (slots !== state.sessionSlots) return;
    }
    renderSessionBanner();
    syncComposerButtons();
  }
}

async function handleSendHeld(shown, fromReceipt = false) {
  const slots = state.sessionSlots;
  const item = fromReceipt ? shown : currentQueueItem(state.queue, shown);
  if (!slots || !state.session || access.busy() || state.composerBusy || !item ||
      (!item.held && !canSteerWorkQueue())) return;
  const before = state.lastSeq;
  const resuming = !isLiveSession(state.session);
  state.composerError = "";
  state.composerBusy = true;
  renderQueueChips();
  syncComposerButtons();
  try {
    const res = await sendHeldMessage(state.sessionId, item.id, !item.held && nativeGuidance(state.session));
    if (state.sessionSlots !== slots) return;
    if (before === state.lastSeq && Array.isArray(res?.queue)) state.queue = res.queue;
    announce(item.held ? "Sent the waiting message" : "This message goes next.");
  } catch (err) {
    if (state.sessionSlots !== slots) return;
    state.composerError = (err && err.message) || "Could not send the waiting message.";
  }
  state.composerBusy = false;
  renderQueueChips();
  renderSidePane();
  syncComposerButtons();
  // Eva resumed the session first; load it fresh and follow it live again.
  if (resuming && !state.composerError) await loadSessionData(state.sessionId, { quiet: true });
  else refreshTailQuietly();
}

async function handleRemoveQueueItem(index, id = "") {
  const slots = state.sessionSlots;
  const before = state.lastSeq;
  if (!state.session) return;
  state.composerError = "";
  try {
    const res = await removeWorkSessionQueueItem(state.sessionId, id || index);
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
    const { questionDrafts, answerForm } = state;
    const res = await answerWorkSessionQuestion(state.sessionId, payload);
    forgetAnswer(requestId, questionDrafts, answerForm);
    if (state.sessionSlots !== slots) return;
    state.questionBusy.delete(requestId);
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
  const folder = state.pendingApprovals.some((a) => a.request_id === requestId && a.trust);
  state.approvalBusy.set(requestId, true);
  state.approvalError.delete(requestId);
  renderPendingCards();
  try {
    const res = await decideWorkSessionApproval(state.sessionId, { requestId, decision });
    if (state.sessionSlots !== slots) return;
    state.approvalBusy.delete(requestId);
    state.approvalConfirm.delete(requestId);
    state.pendingApprovals = state.pendingApprovals.filter((a) => a.request_id !== requestId);
    if (before === state.lastSeq && res?.session) state.session = { ...state.session, ...res.session };
    renderSessionHeader();
    renderPendingCards();
    syncComposerButtons();
    announce(folder ? (decision === "later" ? "Nothing was kept" : "Your answer is saved") : decision === "deny" ? "Denied" : "Approved");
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
  if (slots?.queueing) slots.queueing.stopped = true;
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

function handleHandover() {
  const s = state.session;
  if (!s) return;
  createHandover(s, {
    canAsk: isLiveSession(s),
    onAsk: (message) => sendWorkSessionInput(s.id, { mode: composerMode(), message }),
    onContinue: (prompt) => {
      prepareWorkLaunch(s.project_id, prompt);
      window.location.hash = "#/work/p/" + encodeURIComponent(s.project_id) + "?launch=1";
    },
  });
}

function handleEndSession() {
  if (!state.session || state.headerActionBusy || state.session.status === "ended") return;
  const slots = state.sessionSlots;
  const talked = sortedEvents().some((ev) => ev.kind === "user_message") || state.hasMoreBefore;
  if (!talked) return void endNow();
  endSession(async () => { if (state.sessionSlots === slots) await endNow(); });
}

async function endNow() {
  const slots = state.sessionSlots;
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
  const alreadyMounted = state.routeKey === nextRouteKey && state.launch === launch && !params.watch && Boolean(state.root) && host.contains(state.root);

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
    void refreshLastChange(null);
    state.sessionId = "";
    // A session just started in this tab may have changed a project's
    // saved account. Only mount launch controls from this visit's read.
    state.hub = null;
    state.presets = null;
    state.memoryScopes = null;
    state.hubBanner = null;
    mountHubShell(host);
    if (!preparedLaunch && draftHere("launcher")) {
      // loadHubData reopens the launcher the person left here.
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
    // "Session activity" opens the Watch tab on that session.
    state.hubSlots.watch = typeof params.watch === "string" ? params.watch : "";
    loadHubData();
    if (state.hubSlots.watch) state.root.querySelector('#work-mode-tabs [data-tab="watch"]')?.click();
  } else {
    resetSessionState(nextSessionId);
    mountSessionShell(host);
    loadSessionData(nextSessionId);
  }
  return host;
}

export function stopWork() {
  if (state.mode === "session") void refreshLastChange(null);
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
