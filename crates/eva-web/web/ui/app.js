// Shell bootstrap: routing, theme switch, mobile More sheet, sign-in flow, chat streaming, and polling.
import { startOn } from "./schedule-days.js";
import { pickKind } from "./schedule-when.js";
import { chosenBrowser } from "./routine-browser.js";
import { refreshSetups, setups } from "./setup-steps.js";
import { startsItself } from "./routine-start.js";
import { openNotebook, quiet as quietRecap } from "./chat-notebook.js";
import { assistantIntent, openSchedule, scheduleIntent } from "./chat-schedule.js";
import { reviewWorkPlan } from "./work-plan.js";
import { remoteSessions } from "./remote-watch.js";
import { askToOpen } from "./open-computer.js";
import { arrive, elsewhere, theWay, visitCard, visiting, shownComputer } from "./visit.js";
import { chatChangePlace, clearLastChanges, isNativeChat, mountChatChange, refresh as refreshLastChange } from "./last-change.js";

import {
  carryLocalSession,
  checkCustomRoutineCapabilities,
  checkLocalMachine,
  claimPairCode,
  clearArtifactCache,
  clearSessionAllows,
  newIdempotencyKey,
  request,
  clearToken,
  createCustomRoutine,
  chatPlace,
  createThread,
  decideApproval,
  deleteCustomRoutine,
  draftCustomRoutine,
  fetchActivity,
  fetchApproval,
  fetchApprovals,
  fetchSessionAllows,
  fetchCustomRoutineRuns,
  fetchCustomRoutines,
  fetchHealth,
  trialFileId,
  trialFileToken,
  trialPage,
  fetchLocalDoctor,
  runOfflineChecks,
  fetchLocalHardware,
  fetchLocalKits,
  fetchLocalLanes,
  fetchLocalMachines,
  fetchLocalModels,
  fetchLocalPackJob,
  fetchLocalPackPlan,
  fetchLocalPacks,
  fetchLocalPlugins,
  fetchLocalRecommendation,
  fetchLocalServers,
  fetchLocalSessions,
  fetchMessages,
  fetchOverview,
  fetchProjects,
  fetchRunDetail,
  fetchRuns,
  fetchReferences,
  fetchThreads,
  THREADS_LIMIT,
  fetchWorkbenchRoute,
  fetchModelOrder,
  updateWorkbenchFirstPick,
  hasToken,
  usesBrowserAccess,
  onConnectionChange,
  onUnauthorized,
  pairCodeFromText,
  deleteThread,
  patchThread,
  removeLocalPack,
  runCustomRoutine,
  setToken,
  startLocalPackSetup,
  stopChat,
  stopCustomRoutine,
  stopLocalPackJob,
  streamChat,
  followChat,
  updateCustomRoutine,
  updateWorkbenchRoute,
  confirmLocalFactory,
  deleteLocalFactory,
  fetchLocalFactories,
  fetchLocalFactory,
  importLocalFactory,
  fetchLocalFactoryGraph,
  fetchLocalLook,
  fetchModelRouter,
  planLocalFactory,
  prepareLocalFactory,
  runLocalFactory,
  updateLocalFactoryLevel,
  fetchLocalTemplate,
  fetchLocalTemplates,
  renderLocalTemplate,
  fetchLocalSessionDetail,
  endLocalSession,
  resumeLocalSession,
  fetchCustomMcpServers,
  createCustomMcpServer,
  editCustomMcpServer,
  setCustomMcpCommandApproval,
  setCustomMcpServerEnabled,
  validateCustomMcpServer,
  deleteCustomMcpServer,
  fetchLocalMakers,
  createMakerSkill,
  createMakerMcp,
  fetchUpdateStatus,
  fetchWorkLevel,
  updateWorkLevel,
  startPhonePair,
  fetchPhonePairStatus,
  cancelPhonePair,
  startRun,
  replyToRun,
  fetchQuestions,
  answerQuestionBatch,
  checkPlugin,
  createPluginAccount,
  updatePluginAccount,
  deletePluginAccount,
  testPluginAccount,
  installPluginAdapter,
  selectPluginBrowser,
  fetchHarnessSettings,
  saveHarnessSettings,
  installFreehandBatteries,
  fetchTerminalPresets,
  fetchTerminalSessions,
  createTerminalSession,
  closeTerminalSession,
  fetchLocalPresets,
  checkAgentSignIn,
  fetchModelConnections,
  currentSessionRevision,
  fetchLocalProofs,
  switchFreehandConnection,
  relayFreehandCallback,
} from "./api.js";
import { $, announce, clear, el, prefersReducedMotion, runWantsReply, shortRunTitle } from "./dom.js";
import { clearDrafts, dropDraft, openDraft, parkOpenDrafts, pendingReturn, resumeHere, setOpener, takeDraft, viewState } from "./drafts.js";
import { commandBox, notice, setMark, workLevelRaiseCommand, workLevelTitle } from "./components.js";
import {
  LEVEL_META,
  applyLevelVisibility,
  focusHeading,
  isThere,
  nextLevelFor,
  normalizeLevel,
  parseHash,
  syncNavCurrent,
  updatePageChrome,
} from "./router.js";
import {
  initQuestionDraft,
  patchChatAttentionStrip,
  patchChatStreaming,
  questionOutcome,
  quickRunFolderChoices,
  quickRunProfileChoices,
  quickRunWorkflowChoices,
  canUseChatEngine,
  renderBringChatPanel,
  renderChat,
} from "./view-chat.js";
import { DEFAULT_THREAD_ID, readPinnedChats, togglePinnedChat } from "./chat-pins.js";
import { createTrialChat } from "./trial-chat.js";
import { renderComputer } from "./view-computer.js";
import {
  openAddProjectDialog,
  chooseTaskProject,
  closeProjectDialog,
  openChatOptionsDialog,
  openProjectOptionsDialog,
} from "./view-projects.js";
import {
  factoryCheckCommands,
  factoryWizardLimits,
  matchesFactoryReview,
  parseLoopbackBrowserUrls,
  parseProtectedPaths,
  renderFactories,
} from "./view-factories.js";
import { evaluateFirstSteps, hasAnsweringLane, renderFirstSteps, selectedChatTool } from "./view-first-steps.js";
import { renderMachines } from "./view-machines.js";
import { placeThere, waitsForResult } from "./other-session.js";
import { waitingEverywhere } from "./hub.js";
import { can as peerCan, forgetMine, known as pairedComputers, mine, thereHref, view } from "./other-evas.js";
import { drawList, hrefOf, placeList, refreshMine, worksHere } from "./one-list.js";
import { forgetFind, wireFind } from "./find.js";
import { railDone, railSays, wireRail } from "./rail.js";
import { renderMarket, skillDrafts } from "./view-market.js";
import { renderUsage } from "./view-usage.js";
import { renderConnections } from "./view-connections.js";
import { renderLibrary } from "./view-library.js";
import { archiveAgent, localTaskAgent, pinAgent, renderAgents } from "./view-agents.js";
import { leaveAgentDock, openBrowser, showBeside, syncAgentDock } from "./agent-dock.js";
import { screensHere } from "./agent-screen.js";
import { browserMeans, waitsForBrowser } from "./browser-needed.js";
import { wireCodeCopy } from "./chat-actions.js";
import { wireChatMenus } from "./chat-menus.js";
import { namesComputers, withComputers } from "./computer-names.js";
import { chatHref, draftMention, forgetMentions, onRefer, withLinks, withNames, withoutLinks } from "./chat-references.js";
import { closeMenu, openMenuOf, wireMenus } from "./menu.js";
import { action as sheetAction, flash, note as sheetNote, sheet } from "./studio.js";
import { announceFiles, copiesOf, goodFiles, keepOut, prepareFiles, sameFiles, sendFiles, takeOut } from "./chat-attachments.js";
import { videoProblem } from "./video-watch.js";
import { pageCommand } from "./chat-commands.js";
import { ALLOW_ALL_LABEL, boxesFor, followAskingOff } from "./approval-session.js";
import { chatModes, modeLabel, usualMode } from "./box-mode.js";
import { createChatHistory } from "./chat-history.js";
import { createAnswer } from "./chat-streams.js";
import { chatModelName } from "./chat-model-name.js";
import { ACP_ENGINE_LABELS, activeRoutes, catalogChoices, localTaskModels, matchesModel, selectorOf } from "./agent-model.js";
import { CLI_MODEL_AGENTS, hostSignIn } from "./chat-model-picker.js";
import { findRow, loadMenu, menuView, nextName, ompChatDefault, othersAnswer, rowName, watchMenu } from "./model-store.js";
import { installCompanion, activity as petActivity, waiting as petWaiting, workNews as petNews } from "./pet.js";
import { renderModels, stopModels } from "./view-models.js";
import { stopConnectionAccounts } from "./connection-accounts.js";
import { keepDraftSecrets, protectedDraftText, withoutLocks } from "./secrets.js";
import { stopAgentProfiles } from "./agent-profiles.js";
import { chatSignIn, checkedSignIn, defaultChatAccount, directChatAccounts, modelConnectionInfo, nativeSignIn, signIns } from "./model-connections.js";
import { renderPacks } from "./view-packs.js";
import { chooseChatPlugins, dismissChatPlugins, hasTools, isVendorEngine, readTools, toolSwitches } from "./chat-plugins.js";
import { appsChanged, connectSheet } from "./plugin-connect.js";
import { inShort } from "./app-rules.js";
import { renderCustomMcpSection, renderPlugins } from "./view-plugins.js";
import { buildCapabilitiesNode, renderRoutines } from "./view-routines.js";
import {
  RUN_MODES,
  buildRunRepo,
  checkSubfolder,
  renderRunDetail,
  renderRunsList,
  replyStillOnItsWay,
  runAgentChoices,
  runFolderChoices,
} from "./view-runs.js";
import { clearSettingsSession, phoneCountdownText, renderSettings } from "./view-settings.js";
import { closeSettingsGuide, isSettingsCommand, showSettingsGuide } from "./settings-guide.js";
import { renderTemplates } from "./view-templates.js";
import { closeTemplateEditor } from "./template-editor.js";
import { voiceLeaves, voiceOff } from "./voice.js";
import { joinWords } from "./voice-line.js";
import { closeTemplatePicker, handleTemplateCommand, templateQuery } from "./template-picker.js";
import { closeDesktopReview, desktopStream, isDesktopCommand, openDesktopChat } from "./plugin-desktop.js";
import { renderSessions } from "./view-sessions.js";
import { renderWatch, stopWatch } from "./view-watch.js";
import { renderToday, stopToday, refreshToday } from "./view-today.js";
import { discardWorkLaunch, prepareWorkLaunch, refreshWorkActivity, refreshWorkAgents, renderWork, returnWorkDraft, routeFromChat, stopWork } from "./view-work.js";
import {
  AnsiScreenBuffer,
  detachTerminalObservers,
  patchTerminalScreen,
  renderTerminal,
  terminalWebSocketUrl,
} from "./view-terminal.js";

const CHAT_DOT_STORAGE_KEY = "eva.chat.dot";
const CHAT_THREAD_STORAGE_KEY = "eva.chat.thread";
const WELCOME_DISMISSED_STORAGE_KEY = "eva.welcome.dismissed";
const CHAT_MODES_STORAGE_KEY = "eva.chat.modes";
const PACK_JOB_STORAGE_KEY = "eva.packs.activeJob";
const FIRST_STEPS_SKIPPED_STORAGE_KEY = "eva.firstSteps.skipped";
const LEVEL_STORAGE_KEY = "eva.level";
const LEVEL_AUTO_STORAGE_KEY = "eva.level.auto";

function readSession(key) {
  try {
    return sessionStorage.getItem(key) || "";
  } catch (_err) {
    return "";
  }
}

function writeSession(key, value) {
  try {
    if (value) sessionStorage.setItem(key, value);
    else sessionStorage.removeItem(key);
  } catch (_err) {
    // Ignore storage errors in restricted environments.
  }
}

function readStorage(key) {
  try {
    return localStorage.getItem(key) || "";
  } catch (_err) {
    return "";
  }
}

// The modes chosen for saved chats, on this device.
function keptModes() {
  try {
    const rows = JSON.parse(readStorage(CHAT_MODES_STORAGE_KEY));
    return Array.isArray(rows) ? rows.filter((row) => Array.isArray(row) && row.length === 2) : [];
  } catch {
    return [];
  }
}

function writeStorage(key, value) {
  try {
    if (value) localStorage.setItem(key, value);
    else localStorage.removeItem(key);
  } catch (_err) {
    // Ignore storage errors in restricted environments.
  }
}

const THEME_CYCLE = ["system", "light", "dark"];
const THEME_LABELS = {
  system: "Appearance: System",
  light: "Appearance: Light",
  dark: "Appearance: Dark",
};

// Runs started and answered from this app act as Eva, the assistant this app talks to by default:
// the daemon checks her permission to start runs, the same check a run asked for in chat gets.
const RUNS_DOT_ID = "eva";

function newRunDefaults() {
  return {
    open: false,
    loading: false,
    loadError: "",
    route: null,
    folder: "",
    subfolder: "",
    task: "",
    mode: RUN_MODES[0].id,
    profile: "",
    busy: false,
    error: "",
    errorField: "",
    notice: "",
  };
}

function chatQuickRunDefaults() {
  return {
    open: false,
    loading: false,
    loadError: "",
    task: "",
    profile: "auto",
    workflow: "explain-loop",
    folder: "",
    busy: false,
    error: "",
    errorField: "",
    launched: null,
  };
}

function runReplyDefaults() {
  return {
    runId: "",
    text: "",
    busy: false,
    confirming: false,
    changed: false,
    receipt: "",
    error: "",
    errorField: "",
    sentRunId: "",
    sentUpdatedAt: "",
    sentAt: 0,
    sentExecute: false,
  };
}

// These settings, connection labels and pending actions belong to one sign-in.
function emptyHarnessSettings() {
  return {
    harnessLoading: false,
    harnessUnavailable: false,
    harnessError: "",
    harnessData: null,
    harnessDraft: null,
    harnessSaving: false,
    harnessSavedMessage: "",
    harnessSaveError: "",
    freehandInstallingBatteries: false,
    freehandBatteriesResult: null,
    freehandBatteriesError: "",
    presetsSandbox: null,
    freehandConnections: [],
    freehandActiveConnection: "",
    freehandActiveProvider: "",
    freehandChatgptSignedIn: null,
    freehandLimitSaving: false,
    freehandLimitError: "",
    freehandSwitchedInSession: false,
    freehandSwitchingId: "",
    freehandSwitchMessage: "",
    freehandSwitchError: "",
    freehandSwitchUnavailable: false,
    freehandCallbackBusy: false,
    freehandCallbackMessage: "",
    freehandCallbackError: "",
  };
}

const state = {
  route: { name: "chat", params: {} },
  // Runs
  runsFilter: "all",
  runsMachine: "local",
  runsData: null,
  runsError: "",
  runsLoading: false,
  detailRun: null,
  detailRequest: null,
  detailId: "",
  detailError: "",
  detailLoading: false,
  expandedRunTasks: {},
  // The "New run" form and the reply box of a waiting run
  newRun: newRunDefaults(),
  runReply: runReplyDefaults(),
  // Routines
  routinesLoading: false,
  routinesError: "",
  routinesUnavailable: false,
  routinesData: null,
  routinesComposerOpen: false,
  routinesPromptText: "",
  routinesDraftLoading: false,
  routinesDraftError: "",
  routinesEditor: null,
  routinesSaving: false,
  routinesSaveError: "",
  routinesSaveErrorField: "",
  expandedRoutineIds: new Set(),
  routineRunsById: {},
  routineTogglingIds: new Set(),
  routineStartingIds: new Set(),
  routineStoppingIds: new Set(),
  routineConfirmingDeleteId: "",
  routineDeletingId: "",
  routineActionErrorsById: {},
  // Templates gallery
  templatesLoading: false,
  templatesError: "",
  templatesData: null,
  templatesTab: "all",
  templateSelectedId: "",
  templateDetailLoading: false,
  templateDetailError: "",
  templateDetail: null,
  templateInputValues: {},
  templateRendering: false,
  templateRenderError: "",
  templateRendered: null,
  templateCopied: false,
  // Factories
  factoriesLoading: false,
  factoriesError: "",
  factoriesData: null,
  factoriesMachine: "local",
  factoriesImport: { open: false, folder: "", name: "", busy: false, error: "" },
  factoriesActionErrorsByName: {},
  proofsLoading: false,
  proofsUnavailable: false,
  proofsError: "",
  proofsData: null,
  // Makers (Skill Maker & MCP Maker)
  makersLoading: false,
  makersError: "",
  makersUnavailable: false,
  makersData: null,
  makerSkillForm: {
    name: "",
    description: "",
    instructions: "",
    submitting: false,
    error: "",
    result: null,
  },
  makerMcpForm: {
    id: "",
    name: "",
    toolName: "",
    toolDescription: "",
    commandApproved: false,
    submitting: false,
    error: "",
    result: null,
  },
  factoriesActiveTab: "factories",
  factoriesWatchName: "",
  factoriesWatchFolder: "",
  factoriesPlannerRoutes: [],
  factoriesWizard: {
    open: false,
    step: 1,
    folder: "",
    lookLoading: false,
    lookError: "",
    lookResult: null,
    purpose: "",
    plannerModel: "",
    planLoading: false,
    planError: "",
    planResult: null,
    name: "",
    checkCommand: "",
    rulesFile: "",
    worker: "auto",
    level: "guarded",
    proofRequireArtifacts: false,
    proofFreshVerifier: false,
    proofBrowserUrls: "",
    proofProtectedPaths: "",
    prepareLoading: false,
    prepareError: "",
    prepareErrorCommand: "",
    prepareResult: null,
    trustConfirmed: false,
    confirmLoading: false,
    confirmError: "",
    confirmErrorCode: "",
    confirmErrorCommand: "",
    confirmFailedCommand: "",
    confirmOutputTail: "",
    confirmResult: null,
  },
  factoryGraphName: "",
  factoryGraphLoading: false,
  factoryGraphError: "",
  factoryGraphData: null,
  factoryGraphZoom: 1,
  factorySelectedNodeId: "",
  factoryRunState: null,
  factoryLevelPanelName: "",
  factoryLevelState: {
    choice: "guarded",
    minutesPerRun: 20,
    runsAtOnce: 1,
    runsPerDay: 5,
    confirmDialogOpen: false,
    confirmName: "",
    saving: false,
    error: "",
    errorCommand: "",
  },
  factoryConfirmDeleteName: "",
  factoryDeletingName: "",
  // Chat & Approvals
  dots: [],
  agentSettings: {},
  // False until Eva said what the settings are. No settings and settings that were not read look alike.
  agentsKnown: false,
  chatDotId: readStorage(CHAT_DOT_STORAGE_KEY) || "eva",
  chatThreads: [],
  chatHasDefaultMessages: false,
  chatThreadId: readStorage(CHAT_THREAD_STORAGE_KEY) || "",
  chatNewDraft: false,
  chatLinkFailed: false,
  chatCreatingThread: false,
  // Projects: null while unknown or when the daemon has none; [] when there are no projects yet.
  projects: null,
  projectsChecked: false,
  projectSuggestions: [],
  chatNewProjectId: "",
  projectFocusId: null,
  chatMessages: [],
  chatHasEarlier: false,
  chatLoading: false,
  chatLoaded: false,
  chatReview: null,
  chatRetry: null,
  // Images and text files waiting in the message box.
  chatFiles: [],
  chatSendingFiles: false,
  // { question, priorDraft, priorFiles } while the last question is being changed.
  chatEdit: null,
  // Chats in which a switch to another vendor was accepted for good, in this tab.
  chatSwitchesAccepted: new Set(),
  chatError: "",
  chatDraft: "",
  chatConnection: "",
  chatTarget: null,
  pausedAgentRoutes: new Set(),
  chatPluginDraft: undefined,
  chatLegacyAgent: "",
  chatSendIssue: "",
  chatReviewProject: null,
  chatQueue: [],
  chatApprovalSeen: { id: "", clean: false },
  chatComposers: new Map(),
  chatAccounts: null,
  chatAccountsRequest: null,
  setupAccounts: null,
  setupAccountsFailed: false,
  firstProjectChat: null,
  connectFirstModel: false,
  modelsReturn: null,
  firstStepsProjectId: "",
  firstStepsProjects: null,
  // The answer being read for the chat on screen. Other chats may be answered at the same time.
  chatAnswer: null,
  get chatStreaming() {
    return this.chatAnswer ? this.chatAnswer.view : null;
  },
  // Chats that got an answer while another one was on screen.
  chatNews: new Set(),
  chatMode: "chat",
  chatModeOverride: "",
  chatPickerChanged: false,
  // Replies whose choice of model this page already used.
  chatPicks: new Set(),
  chatEngine: "",
  chatOmpModel: "",
  chatNativeModel: "",
  // Model and effort for Codex, Claude Code and Antigravity, by agent.
  chatCliModels: {},
  chatSignInChecking: false,
  checkedSignIns: {},
  failedSignIn: null,
  // What Eva refused before a model saw it: { issue, again }. `again` is a message that is not in the message box.
  unsentMessage: null,
  chatQuickRun: chatQuickRunDefaults(),
  chatPendingQuestions: [],
  chatQuestionDrafts: {},
  chatQuestionSubmittingId: "",
  chatQuestionErrors: {},
  chatTodosCollapsed: false,
  ...emptyHarnessSettings(),
  // Web Terminal
  terminalLoading: false,
  terminalEnabled: true,
  terminalError: "",
  terminalPresets: [],
  terminalSessions: [],
  terminalActiveSessionId: "",
  terminalLaunchingPreset: "",
  terminalLastAutoPresetKey: "",
  welcomeDismissed: readStorage(WELCOME_DISMISSED_STORAGE_KEY) === "1",
  approvals: [],
  activeTurnApprovalId: "",
  decidingApprovalId: "",
  decidingApprovalSession: false,
  confirmingApproval: null,
  approvalErrors: {},
  // The mode chosen for a chat, by composerKey(). Smart when nobody chose.
  chatAccess: new Map(keptModes()),
  chatSessionAllows: [],
  chatSessionAllowsResetting: false,
  chatSessionAllowsUnsupported: false,
  // A waiting Workbench run's card: the run route (folders and agents) and the person's choices.
  runCardRoute: null,
  runCardRouteAt: 0,
  runCardRouteLoading: false,
  runCardRouteFailedAt: 0,
  approvalRunChoices: {},
  // Bring a chat along
  bringChatFolder: "",
  bringChatLoading: false,
  bringChatError: "",
  bringChatReport: null,
  bringChatCarryingId: "",
  bringChatCarried: {},
  bringChatCarryErrors: {},
  bringChatCarryUnsupported: false,
  // This computer
  computerLoading: false,
  computerRefreshing: false,
  computerError: "",
  hardware: null,
  doctor: null,
  servers: null,
  // Models
  modelsLoading: false,
  modelsError: "",
  recommendation: null,
  models: null,
  // Packs
  packsLoading: false,
  packsError: "",
  packsData: null,
  expandedPackIds: new Set(),
  packPlansById: {},
  packPlanLoadingById: {},
  packPlanErrorsById: {},
  packWithoutLocalModelById: {},
  packActiveJobId: readSession(PACK_JOB_STORAGE_KEY) || "",
  packActiveJob: null,
  packJobPollTimer: null,
  packJobPollSeq: 0,
  packStoppingJob: false,
  packJobError: "",
  packStartingId: "",
  packConfirmingRemoveId: "",
  packRemovingId: "",
  packActionErrorsById: {},
  packRemoveResultsById: {},
  // Machines
  machinesLoading: false,
  machinesError: "",
  machinesData: null,
  checkingMachines: new Set(),
  machineCheckErrors: {},
  // Plugins & Starter kits
  pluginsLoading: false,
  pluginCatalogueRequest: null,
  kitsLoading: false,
  pluginsError: "",
  pluginsData: null,
  kitsData: null,
  pluginsTab: "plugins",
  pluginsSearch: "",
  transferredPlugins: null,
  expandedPluginIds: new Set(),
  expandedKitIds: new Set(),
  pluginFormOpenIds: new Set(),
  pluginEditAccountId: "",
  pluginFormDrafts: {},
  pluginFormSavingKey: "",
  pluginFormErrors: {},
  pluginAccountNotice: "",
  pluginTestResults: {},
  pluginConfirmDeleteId: "",
  pluginDeletingAccountId: "",
  pluginTogglingHarnessId: "",
  pluginAccountActionErrors: {},
  // Custom MCP servers
  ...emptyMcpSettings(),
  // Coding sessions
  sessionsLoading: false,
  sessionsError: "",
  sessionsData: null,
  sessionsFolder: "",
  sessionsSelectedId: "",
  sessionsDetailLoading: false,
  sessionsDetailError: "",
  sessionsDetailData: null,
  sessionsEndingId: "",
  sessionsResumingId: "",
  sessionsActionError: "",
  sessionsActionNotice: "",
  sessionsResumeById: {},
  // Settings
  routeLoading: false,
  routeSaving: false,
  routeError: "",
  routeSavedMessage: "",
  workbenchRoute: null,
  routePickSaving: "",
  // Model order (GET/PUT/DELETE /api/models/order; only when /api/health lists "model_order")
  modelOrder: null,
  modelOrderMissing: false,
  modelOrderLoading: false,
  modelOrderError: "",
  // The control to put the keyboard focus back on after Settings is drawn again.
  settingsFocus: null,
  lanesLoading: false,
  lanesError: "",
  lanesData: null,
  lanesUnavailable: false,
  expandedLaneIds: new Set(),
  updateStatusLoading: false,
  updateStatusData: null,
  updateStatusUnavailable: false,
  // Safety level (one setting for the whole computer; read from the daemon, never stored here)
  workLevel: null,
  workLevelMissing: false,
  workLevelLoading: false,
  workLevelError: "",
  workLevelSaving: false,
  workLevelConfirmId: "",
  workLevelNotice: "",
  workLevelActionError: "",
  workLevelActionCommand: "",
  // Phone (a one-time code the iPhone app scans; only while Settings is open)
  phonePair: null,
  phonePairStatus: null,
  phonePairStarting: false,
  phonePairCancelling: false,
  phonePairError: "",
  phonePairConnected: "",
  phonePairExpired: false,
  phonePairDeadline: 0,
  phonePairBaseline: "",
  phonePairPollTimer: 0,
  phonePairTickTimer: 0,
  pendingSettingsAnchor: "",
  // First steps
  offlineCheck: null,
  firstStepsLoading: false,
  firstStepsError: "",
  firstStepsSkipped: readStorage(FIRST_STEPS_SKIPPED_STORAGE_KEY) === "1",
  firstStepsChecked: false,
  setupChatFocus: null,
  firstStepsAllDone: false,
  firstStepsEvaluated: false,
  firstStepsLastAnnouncement: "",
  firstStepsComputerCheck: {
    running: false,
    checked: false,
    ok: false,
    summary: "",
    detail: "",
    error: "",
  },
  // Shell
  level: normalizeLevel(document.documentElement.dataset.level || "chat"),
  levelExplicit: document.documentElement.dataset.levelExplicit === "1",
  health: null,
  loadedVersion: "",
  newerVersionAvailable: false,
  needsSignIn: false,
  authEnforced: false,
  pollTimer: null,
  workNeedsYou: 0,
  workSessionsCache: [],
};

function applyTheme(choice, { alreadySaved = false } = {}) {
  const valid = THEME_CYCLE.includes(choice) ? choice : "system";
  let dark = false;
  try {
    dark = window.matchMedia("(prefers-color-scheme: dark)").matches;
  } catch (_err) {
    dark = false;
  }
  const root = document.documentElement;
  root.dataset.themeChoice = valid;
  root.dataset.theme = valid === "system" ? (dark ? "dark" : "light") : valid;
  if (!alreadySaved) writeStorage("eva.theme", valid);
  const text = THEME_LABELS[valid];
  const railLabel = $("theme-toggle-label");
  if (railLabel) {
    railLabel.textContent = text;
    $("theme-toggle").title = text;
    $("theme-toggle").setAttribute("aria-label", text);
  }
  if (state.route && state.route.name === "settings" && !state.needsSignIn) {
    renderCurrentRoute();
  }
}

function cycleTheme() {
  const current = document.documentElement.dataset.themeChoice || "system";
  const idx = THEME_CYCLE.indexOf(current);
  const next = THEME_CYCLE[(idx + 1) % THEME_CYCLE.length];
  applyTheme(next);
}

function openSettingsGuide(request = "") {
  const allowed = { theme: THEME_CYCLE, level: ["chat", "work"], start: ["today", "chat"] };
  showSettingsGuide(request, {
    read: (kind) => {
      let stored;
      try {
        stored = localStorage.getItem("eva." + kind);
      } catch {
        return null;
      }
      if (kind === "theme") return { current: document.documentElement.dataset.themeChoice || "system", stored };
      if (kind === "level") return { current: state.level, stored };
      return { current: stored === "today" ? "today" : "chat", stored };
    },
    save: (kind, value) => {
      if (!allowed[kind]?.includes(value)) return false;
      // The guide promises a saved change. Verify the one requested write
      // before changing the live theme or sidebar, even in a restricted tab.
      const key = "eva." + kind;
      const next = kind === "start" && value === "chat" ? null : value;
      try {
        if (next === null) localStorage.removeItem(key);
        else localStorage.setItem(key, next);
        if (localStorage.getItem(key) !== next) return false;
      } catch {
        return false;
      }
      if (kind === "theme") applyTheme(value, { alreadySaved: true });
      if (kind === "level") setLevel(value, { alreadySaved: true });
      return true;
    },
  });
}

// The side bar names three pages, and a few more once somebody has something there. Search finds all
// of them, and so do their old addresses.
function syncNavigation() {
  const used = mine()?.used || {}, here = state.route?.name;
  $("nav-first-steps").hidden = Boolean(state.firstStepsAllDone) || Boolean(mine()?.rows.length);
  $("nav-routines").hidden = !used.routines && here !== "routines";
  $("nav-agents").hidden = !used.agents && here !== "agents";
  $("nav-factories").hidden = !used.build && here !== "factories";
}

// What waits in Work (questions and approvals). The list says it, and so does Pip.
function setWorkNeedsYouCount(count) {
  const n = state.needsSignIn ? 0 : Math.max(0, Number(count) || 0);
  state.workNeedsYou = n;
  petWaiting("work", n);
}

let refreshingBadges = false;
async function refreshWorkNeedsYou() {
  if (state.needsSignIn || !healthHasFeature("work_sessions")) return;
  if (state.route.name === "today" || refreshingBadges) return;
  const compact = healthHasFeature("today");
  if (state.route.name === "work" && !compact) return;
  refreshingBadges = true;
  try {
    const data = await request(compact ? "/api/today" : "/api/local/work-sessions");
    if (state.needsSignIn || state.route.name === "today") return;
    if (compact && data) petNews(data);
    if (compact && state.route.name !== "chat" && Number.isSafeInteger(data?.pending)) {
      showChatBadge(data.pending);
    }
    if (state.route.name === "work") return;
    if (data && Array.isArray(data.sessions)) {
      state.workSessionsCache = data.sessions;
    }
    if (Array.isArray(data?.needs_you)) setWorkNeedsYouCount(data.needs_you.length);
  } catch (_err) {
    // Keep the last count; the Work view shows errors.
  } finally {
    refreshingBadges = false;
  }
}

function setLevel(nextLevel, { persist = true, rerender = true, alreadySaved = false } = {}) {
  const valid = normalizeLevel(nextLevel);
  const changed = state.level !== valid;
  state.level = valid;
  const root = document.documentElement;
  root.dataset.level = valid;
  if (persist) {
    state.levelExplicit = true;
    root.dataset.levelExplicit = "1";
    if (!alreadySaved) writeStorage(LEVEL_STORAGE_KEY, valid);
  }
  if (rerender && !state.needsSignIn) {
    renderCurrentRoute();
  }
  if (persist && changed) {
    const meta = LEVEL_META[valid];
    if (meta) announce("Now showing: " + meta.label + ".");
  }
}

// Once a model answers, show all options. This happens once in a
// browser and is remembered, so no page gains or loses sections as you move around.
function syncLevelDefaultFromSetup({ rerender = false } = {}) {
  if (state.levelExplicit || state.level !== "chat") return;
  const done = state.firstStepsEvaluated ? state.firstStepsAllDone
    : !state.lanesUnavailable && Boolean(state.lanesData) && hasAnsweringLane(state.lanesData);
  if (!done) return;
  writeStorage(LEVEL_AUTO_STORAGE_KEY, "work");
  setLevel("work", { persist: false, rerender });
}

function openShowMoreDialog(opener = null) {
  const next = nextLevelFor(state.level);
  if (!next) return;
  const dialog = $("show-more-dialog");
  if (!dialog) return;
  const curMeta = LEVEL_META[state.level];
  const nextMeta = LEVEL_META[next];
  const titleNode = $("show-more-title");
  const descNode = $("show-more-desc");
  const confirmBtn = $("show-more-confirm");
  if (titleNode) titleNode.textContent = (curMeta && curMeta.nextTitle) || "Show more";
  if (descNode) descNode.textContent = (curMeta && curMeta.nextExplanation) || "";
  if (confirmBtn) confirmBtn.textContent = "Show " + ((nextMeta && nextMeta.label) || "more").toLowerCase();
  openDialogWithReturn(dialog, opener);
}

function closeShowMoreDialog(opts) {
  closeDialog($("show-more-dialog"), opts);
}

function updateSignOutVisibility() {
  const show = state.authEnforced && hasToken();
  const railBtn = $("signout-btn");
  if (railBtn) railBtn.hidden = !show;
}

function isActionablePendingApproval(card) {
  if (!card || card.status !== "pending") return false;
  if (String(card.kind || "").toLowerCase() === "harness_tool") {
    const streamingId =
      state.chatStreaming && state.chatStreaming.approval ? state.chatStreaming.approval.id : "";
    return Boolean(
      card.id && (card.id === state.activeTurnApprovalId || card.id === streamingId),
    );
  }
  return true;
}

function updateChatBadge() {
  showChatBadge(state.approvals.filter(isActionablePendingApproval).length);
}

function showChatBadge(pending) {
  petWaiting("chat", state.needsSignIn ? 0 : pending);
}

// The list stands on every page, as long as somebody is signed in.
function placeSideList() {
  if ($("one-list").childNodes.length) return;
  placeList($("one-list"), listHost);
  // On the button that opens the list while it is away, and in the menu below it.
  const says = el("span", { hidden: true });
  $("one-list").append(view(says, () => {
    showChatComputer();
    railSays({ waits: waitingEverywhere(), works: worksHere().length });
    syncNavigation();
  }));
}

function isLoopbackHost(hostname = window.location.hostname) {
  const h = String(hostname || "").trim().toLowerCase();
  return h === "127.0.0.1" || h === "localhost" || h === "::1" || h === "[::1]";
}

// A hosted tab can reach the same daemon and see its feature list. Only
// desktop Chat can send a reviewed agent route with its backups and worker.
function desktopChatHere() {
  return isLoopbackHost() && askingOff.state?.chat_mode_here !== false;
}

function syncSignInRememberDefault() {
  const box = $("signin-remember");
  if (box) box.checked = !trialPage && isLoopbackHost();
}

// A one-time code from `eva connect`, taken from the address and waiting for one click on
// "Connect this browser". It lives in this variable only: never in the address, and never in
// the browser's storage.
let pendingPairCode = "";
// Set when the address held a connect link that could not be read.
let pairLinkProblem = "";
// Monotonic guard so a stale GET /session-allows never overwrites a newer Reset or thread switch.
let sessionAllowsSeq = 0;

const TRIAL_LINK_AGAIN = "Press Enter in the trial window for a new link.";

// What to say when a one-time link is cut short or unreadable.
export function pairLinkIncomplete(hostname = window.location.hostname) {
  if (isLoopbackHost(hostname)) {
    return "This link is not complete. Run eva open for a new one.";
  }
  return "This link is not complete. Copy the whole link from eva connect, or paste its code below.";
}

// Reads a connect link's code out of the address (`#pair=` and the code, with an optional
// `&go=#/...` page) and takes it out of the address at once, so it does not stay in the address
// bar, in this page's history entry or in a bookmark made later. Returns whether the address
// held such a link.
function takePairCodeFromHash() {
  const hash = String(window.location.hash || "");
  if (!hash.toLowerCase().startsWith("#pair=")) return false;
  const parts = hash.split("&");
  const hasGo = parts.length === 2 && parts[1].startsWith("go=");
  let go = "";
  if (hasGo) {
    const rawGo = new URLSearchParams(hash.slice(1)).get("go") || "";
    if (rawGo.startsWith("#/")) go = rawGo;
  }
  try {
    history.replaceState(null, "", window.location.pathname + window.location.search + go);
  } catch (_err) {
    // Without the history API the address keeps the code until the next page.
  }
  pendingPairCode = parts.length === 1 || hasGo ? pairCodeFromText(parts[0]) : "";
  pairLinkProblem = pendingPairCode ? "" : pairLinkIncomplete();
  return true;
}

// What to say when the server refuses a one-time code.
export function pairRefusalMessage(err, hostname = window.location.hostname) {
  const status = err && typeof err.status === "number" ? err.status : 0;
  if (trialPage) {
    return status === 0 ? "Eva did not answer. Check that the trial window is still open and try again."
      : "This link was used or has run out. " + TRIAL_LINK_AGAIN;
  }
  const local = isLoopbackHost(hostname);
  if (status === 410) {
    return local
      ? "This link was used or has run out. Run eva open for a new one."
      : "This link was used or has run out. On the server, run eva connect for a new one.";
  }
  if (status === 403) {
    return local
      ? "That code is not right. Run eva open for a new link."
      : "That code is not right. On the server, run eva connect for a new link.";
  }
  if (status === 429) {
    return local
      ? "Too many tries. Wait a few minutes, then run eva open again."
      : "Too many tries. Wait a few minutes, then run eva connect on the server again.";
  }
  if (status === 0) {
    return "Eva did not answer. Check that the server is running and try again.";
  }
  return local
    ? "This browser could not be connected. Run eva open for a new link."
    : "This browser could not be connected. On the server, run eva connect for a new link.";
}

// The sign-in page shows either the form for an access token, or, when a connect link was
// opened, one button that connects this browser.
function syncSignInMode() {
  const pairing = Boolean(pendingPairCode);
  const setHidden = (id, hidden) => {
    const node = $(id);
    if (node) node.hidden = hidden;
  };
  setHidden("signin-pair-card", !pairing);
  setHidden("signin-pair-connect", !pairing);
  setHidden("signin-pair-cancel", !pairing);
  setHidden("signin-lede", pairing);
  setHidden("signin-cmd-host", pairing || trialPage);
  setHidden("signin-remember-field", trialPage || elsewhere);
  visitCard(state.health?.bind);
  setHidden("signin-token-field", pairing);
  setHidden("signin-submit", pairing);
  const fileSignIn = Boolean(trialFileId(state.health));
  setHidden("signin-trial-file", pairing || !fileSignIn);
  if (trialPage) {
    $("signin-title").textContent = "Sign in to your Eva trial";
    $("signin-lede").replaceChildren("In the trial window, find “Trial sign-in file”. ",
      fileSignIn ? "Choose " : "Open ", el("code", { text: "secrets.env" }),
      fileSignIn ? " from that folder. No copying needed." : " privately.");
    $("signin-token-field").querySelector("label").textContent = fileSignIn ? "Or paste the trial token" : "Trial access token";
    $("signin-token-hint").textContent = "Use only the value after the equals sign on the first line.";
    $("signin-connect-hint").textContent = pairing ? "" : "Or press Enter in the trial window for a link that signs in. A reload needs it again.";
    $("signin-submit").classList.toggle("primary", !fileSignIn);
    $("signin-private-file").value = "";
    setHidden("signin-token-toggle", true);
    $("signin-pair-card").replaceChildren(el("p", { class: "signin-pair-text", text: "Connect this browser to sign in to your trial." }));
    $("signin-pair-cancel").textContent = "Use the trial file instead";
    clear($("signin-cmd-host"));
    const input = $("signin-token");
    input.removeAttribute("name");
    input.value = "";
    input.type = "password";
    $("signin-token-toggle").textContent = "Show";
    $("signin-token-toggle").setAttribute("aria-pressed", "false");
  } else if (pairing) {
    const local = isLoopbackHost();
    $("signin-pair-card")?.replaceChildren(
      el("p", { class: "signin-pair-text" },
        "You opened a one-time link from ",
        el("code", { text: local ? "eva open" : "eva connect" }),
        local ? ". Connect this browser to sign in to Eva on this computer."
          : ". Connect this browser to sign in to Eva on this server."),
      el("small", { class: "hint", text: "The link works once, for 10 minutes after it was made." }),
    );
  }
}

// Do not let a missed drop navigate the browser to the file itself. Accept
// a single, matching file only inside the visible, loopback-only trial card.
function bindTrialFilePicker() {
  const field = $("signin-private-file");
  const zone = $("signin-trial-file");
  $("signin-choose-file").addEventListener("click", () => {
    if (state.needsSignIn && trialFileId(state.health) && !$("signin-submit").disabled) field.click();
  });
  field.addEventListener("change", () => {
    const file = field.files?.length === 1 ? field.files[0] : null;
    field.value = "";
    if (file) signInFromTrialFile(file);
  });
  function dropping(event) {
    if (!trialPage || !state.needsSignIn || !event.dataTransfer?.types.includes("Files")) return;
    event.preventDefault();
    const inside = !zone.hidden && zone.contains(event.target) &&
      trialFileId(state.health) && !$("signin-submit").disabled;
    if (event.type === "dragover") {
      zone.classList.toggle("is-over", Boolean(inside));
      event.dataTransfer.dropEffect = inside ? "copy" : "none";
      return;
    }
    zone.classList.remove("is-over");
    if (!inside) return;
    const files = event.dataTransfer.files;
    if (files.length === 1) signInFromTrialFile(files[0]);
    else showSignIn("Choose just the sign-in file for this running trial.");
  }
  window.addEventListener("dragover", dropping);
  window.addEventListener("drop", dropping);
  zone.addEventListener("dragleave", event => {
    if (!zone.contains(event.relatedTarget)) zone.classList.remove("is-over");
  });
}

async function signInFromTrialFile(file) {
  const id = trialFileId(state.health);
  const submit = $("signin-submit");
  const choose = $("signin-choose-file");
  if (!file || !id || !state.needsSignIn || submit.disabled) return;
  const revision = currentSessionRevision();
  $("signin-token").value = "";
  submit.disabled = choose.disabled = true;
  try {
    let token;
    try {
      token = await trialFileToken(file, id);
    } catch (_err) {
      token = "";
    }
    if (!state.needsSignIn || revision !== currentSessionRevision()) return;
    if (!token || trialFileId(state.health) !== id) {
      showSignIn("Use the sign-in file from this running trial. Files from other trials or installations won’t work.");
      return;
    }
    try {
      await finishSignIn(token);
    } catch (err) {
      showSignIn(tokenRefusalMessage(err));
    }
  } finally {
    submit.disabled = choose.disabled = false;
  }
}

// Stores the token, loads the first data with it and leaves the sign-in page. Throws, with the
// token cleared again, when the server does not accept it.
async function finishSignIn(token) {
  const rememberBox = $("signin-remember");
  setToken(token, { remember: Boolean(rememberBox && rememberBox.checked) });
  try {
    const asked = askAgents();
    const overview = await fetchOverview({ suppressUnauthorized: true });
    applyOverviewRuns(overview, asked);
    const dots = Array.isArray(overview && overview.dots) ? overview.dots : [];
    if (dots.length) state.dots = dots;
  } catch (err) {
    clearToken();
    throw err;
  }
  const input = $("signin-token");
  if (input) input.value = "";
  hideSignIn();
  handleRouteChange({ moveFocus: true });
  loadSideNames();
  loadWorkLevel();
}

function tokenRefusalMessage(err) {
  if (trialPage) {
    if (err?.status === 401) return "That trial token was not accepted. Use the sign-in file from the trial window that is still open.";
    return "Could not sign in to this trial. Check that the trial window is still open and try again.";
  }
  if (err && err.status === 401) return "That token was not accepted. Check it and try again.";
  if (err && err.status === 0) {
    return "Eva did not answer. Check that the server is running and try again.";
  }
  return err && err.message ? err.message : "Could not sign in with that token.";
}

// Trades a one-time code for the sign-in token and signs in with it. Nothing is stored until
// the server has handed the token over. `fallbackToken` is the same text tried as an access
// token when the server refuses it as a code: a token someone set by hand can look like a code.
async function connectWithPairCode(code, { fallbackToken = "" } = {}) {
  let claimed = null;
  try {
    claimed = await claimPairCode(code);
  } catch (err) {
    const unreachable = !err || typeof err.status !== "number" || err.status === 0;
    if (fallbackToken && !unreachable) {
      try {
        await finishSignIn(fallbackToken);
        return;
      } catch (_tokenErr) {
        // Neither a code nor a token: say what is wrong with it as a code.
      }
    }
    const refusal = new Error(pairRefusalMessage(err));
    // The server never saw the code, so it still works and can be tried again.
    refusal.codeUnused = unreachable;
    throw refusal;
  }
  const token = claimed && typeof claimed.token === "string" ? claimed.token.trim() : "";
  if (!token) throw new Error(pairRefusalMessage({ status: 500 }));
  try {
    await finishSignIn(token);
  } catch (err) {
    throw new Error(tokenRefusalMessage(err));
  }
}

// One click on "Connect this browser": uses the code that came with the link.
async function connectPendingPairCode() {
  const code = pendingPairCode;
  if (!code) return;
  const button = $("signin-pair-connect");
  if (button) button.disabled = true;
  // The code works once, so it is dropped as soon as it is sent.
  pendingPairCode = "";
  try {
    await connectWithPairCode(code);
  } catch (err) {
    // Kept for another try only when Eva did not answer at all.
    if (err && err.codeUnused) pendingPairCode = code;
    showSignIn(err && err.message ? err.message : pairRefusalMessage(null));
  } finally {
    if (button) button.disabled = false;
  }
}

function showSignIn(message = "") {
  closeMenu();
  clearDrafts();
  leaveAgentDock();
  trialChat.clear();
  state.modelsReturn = null;
  closeSettingsGuide();
  stopAgentProfiles();
  stopConnectionAccounts();
  discardWorkLaunch();
  closeProjectDialog();
  stopWork();
  state.chatAccountsRequest?.abort();
  state.chatAccountsRequest = null;
  state.chatAccounts = null;
  state.chatConnection = "";
  state.chatTarget = null;
  state.chatPluginDraft = undefined;
  dismissChatPlugins();
  state.chatLegacyAgent = "";
  state.chatSendIssue = "";
  closeChatHandoff();
  state.chatReviewProject = null;
  state.chatRetry = null;
  leavePendingChat();
  chatLoadSeq++;
  state.chatDraft = "";
  state.chatFiles = [];
  state.chatEdit = null;
  state.chatQueue = [];
  state.chatApprovalSeen = { id: "", clean: false };
  state.chatComposers.clear();
  draftPlaces.clear();
  state.chatLinkFailed = false;
  state.chatSwitchesAccepted.clear();
  state.chatSwitchAgreed = "";
  chatHistory.reset();
  forgetMentions();
  showBeside(null);
  chatMoves.clear();
  askingOff.follow(null);
  historyVersion++;
  state.chatModeOverride = "";
  state.chatNewProjectId = "";
  state.projectFocusId = null;
  stopWatch();
  stopToday();
  clearTemplateSession();
  closeDesktopReview();
  state.offlineCheck = null;
  quietRecap.clear();
  state.needsSignIn = true;
  railDone();
  $("one-list").replaceChildren();
  forgetMine();
  railSays({});
  syncNavigation();
  $("main-content").hidden = true;
  $("signin-view").hidden = false;
  syncSignInRememberDefault();
  syncSignInMode();
  const errBox = $("signin-error");
  clear(errBox);
  if (message) {
    errBox.hidden = false;
    errBox.append(notice("danger", message));
  } else {
    errBox.hidden = true;
  }
  updatePageChrome("Sign in", "Sign in");
  updateSignOutVisibility();
  updateWorkLevelBanner();
  updateSettingsFileBanner();
  const focusTarget = $("visit-again") || (pendingPairCode ? $("signin-pair-connect") :
    trialFileId(state.health) ? $("signin-choose-file") : $("signin-token"));
  if (focusTarget) focusTarget.focus();
}

function hideSignIn() {
  state.needsSignIn = false;
  placeSideList();
  $("signin-view").hidden = true;
  $("main-content").hidden = false;
  const input = $("signin-token");
  const toggle = $("signin-token-toggle");
  if (input) input.type = "password";
  if (toggle) {
    toggle.textContent = "Show";
    toggle.setAttribute("aria-pressed", "false");
  }
  updateSignOutVisibility();
  updateSettingsFileBanner();
}

function dismissWelcome() {
  if (state.welcomeDismissed) return;
  state.welcomeDismissed = true;
  writeStorage(WELCOME_DISMISSED_STORAGE_KEY, "1");
  if (!state.needsSignIn && state.route.name === "chat") {
    renderCurrentRoute();
  }
}

// Reads of the agents can overlap. An answer that was asked for earlier never replaces a later one.
let agentsAsked = 0, agentsShown = 0, agentsReading = null;
const askAgents = () => ++agentsAsked;

function keepAgents(asked, settings, dots = null) {
  if (asked < agentsShown) return;
  agentsShown = asked;
  state.agentsKnown = true;
  if (settings) state.agentSettings = settings;
  if (dots) state.dots = dots;
  if (state.route.name === "work") queueMicrotask(refreshWorkAgents);
  if (!state.chatPickerChanged && !state.chatTarget && !state.chatMessages.length) {
    restoreAgentSelector(state.chatDotId);
  }
}

// The settings of an agent can change outside this page's own forms: from a setup card, or in
// another window. Sending checks them, so read them again. False when Eva did not say them.
// `own` is a change that the person just made on this page.
function refreshAgents(own = false) {
  const session = currentSessionRevision(), asked = askAgents();
  const read = request("/api/agents").catch((err) => (err?.status === 404 ? {} : null)).then((index) => {
    if (agentsReading?.read === read) agentsReading = null;
    if (state.needsSignIn || session !== currentSessionRevision()) return false;
    if (index) keepAgents(asked, index.agent_settings, index.dots);
    if (state.route.name === "chat" && !state.chatStreaming) renderKeepingFocus();
    else drawList();
    return Boolean(index);
  });
  agentsReading = { read, own };
  return read;
}

function applyOverviewRuns(overview, asked) {
  // Null: Eva could not read them just now.
  if (overview && overview.agent_settings !== null) keepAgents(asked, overview.agent_settings);
  const r = overview && overview.runs;
  if (!r || typeof r !== "object") return;
  const active = Array.isArray(r.active) ? r.active : [];
  const recent = Array.isArray(r.recent) ? r.recent : [];
  const seen = new Set();
  const combined = [];
  for (const item of [...active, ...recent]) {
    if (!item || typeof item !== "object") continue;
    const id = item.id || "";
    if (id && seen.has(id)) continue;
    if (id) seen.add(id);
    combined.push(item);
  }
  if (!state.runsData || state.runsData._fromOverview) {
    state.runsData = {
      available: r.available !== false,
      error: r.error || null,
      runs: combined,
      _fromOverview: true,
    };
    if (state.route.name === "chat") {
      patchChatAttentionStrip(state.runsData);
    }
  }
}

function scrollViewToBottom() {
  const viewHost = $("view-host");
  if (viewHost) {
    viewHost.scrollTop = viewHost.scrollHeight;
    handled = false;
    syncLatestReply();
  }
}

// A conversation opens at its newest message. After that the reader's own position stays.
let placedConversation = "";
function placeConversation(entering) {
  followCards();
  if (entering) placedConversation = "";
  const here = composerKey();
  if (placedConversation === here || !state.chatLoaded || !state.chatMessages.length) return stayAtEnd();
  placedConversation = here;
  scrollViewToBottom();
}

function followingReply() {
  const view = $("view-host");
  return !view || view.scrollHeight - view.clientHeight - view.scrollTop <= 2;
}

let atLatest = false, endAt = 0;
function syncLatestReply() {
  atLatest = followingReply();
  if (atLatest) endAt = $("view-host")?.scrollTop || 0;
  const button = $("chat-jump-latest");
  if (!button) return;
  // An inline decision already is the next step. Keep its controls clear of
  // the floating jump button, including when a folder field expands on a phone.
  const pending = !atLatest && conversation?.querySelector('.approval-card.is-inline[data-approval-status="pending"]');
  const card = pending && pending.getBoundingClientRect();
  button.hidden = atLatest || !!(card && card.bottom > $("view-host").getBoundingClientRect().top
    && card.top < button.closest(".chat-composer-wrap").getBoundingClientRect().top);
}
// Whoever reads the end of a conversation stays there when it grows, also when a card reads something
// first and fills itself later. A person who opens something in it keeps that where it is.
const growing = new ResizeObserver(stayAtEnd);
let conversation = null, handled = false;
function stayAtEnd() {
  if (state.route.name !== "chat") return;
  // Scrolling back is told a moment later than it happens, so the place itself counts too.
  if (atLatest && !handled && ($("view-host")?.scrollTop || 0) >= endAt) scrollViewToBottom();
  else syncLatestReply();
}
function followCards() {
  const now = $("view-host")?.querySelector(".chat-thread");
  if (!now || now === conversation) return;
  growing.disconnect();
  conversation = now;
  now.addEventListener("click", () => { handled = true; }, true);
  growing.observe(now);
}

// Measure before the new content grows. A reader who scrolled back should
// stay at that position, including when a partial reply becomes final.
function paintReply(full = false) {
  if (state.needsSignIn || state.route.name !== "chat") return;
  const follow = followingReply();
  if (full || !patchChatStreaming(state.chatStreaming)) renderCurrentRoute();
  if (follow) scrollViewToBottom();
  else syncLatestReply();
}

const dialogReturnFocus = new WeakMap();
const skipNextFocusReturn = new WeakSet();

function openDialogWithReturn(dialog, opener = null) {
  if (!dialog) return;
  const trigger =
    opener ||
    (document.activeElement && document.activeElement !== document.body
      ? document.activeElement
      : null);
  if (trigger) dialogReturnFocus.set(dialog, trigger);
  if (!dialog.open) dialog.showModal();
}

function closeDialog(dialog, { restoreFocus = true } = {}) {
  if (!dialog || !dialog.open) return;
  if (!restoreFocus) skipNextFocusReturn.add(dialog);
  dialog.close();
}

function closeBringChatDialog(opts) {
  closeDialog($("bring-chat-dialog"), opts);
}

function refreshCurrentView() {
  if (state.needsSignIn) return;
  if (state.route.name === "today") {
    refreshToday();
    loadWorkLevel();
    return;
  }
  if (state.route.name !== "settings" && state.route.name !== "factories") loadWorkLevel();
  if (state.route.name === "first-steps") {
    loadFirstSteps({ fresh: true });
  } else if (state.route.name === "run-detail") {
    loadRunDetail(state.route.params.id);
  } else if (state.route.name === "runs") {
    loadRuns();
  } else if (state.route.name === "routines") {
    loadRoutines();
  } else if (state.route.name === "factories") {
    loadFactories();
    loadWorkLevel();
    if (state.factoryGraphName) openFactoryGraph(state.factoryGraphName);
  } else if (state.route.name === "chat") {
    loadHarnessSettings({ silent: true });
    loadChatData({ refreshOverview: true, accounts: loadChatAccounts() });
  } else if (state.route.name === "work") {
    renderCurrentRoute({ moveFocus: false });
  } else if (state.route.name === "agents") {
    document.getElementById("refresh-agents")?.click();
  } else if (state.route.name === "usage") {
    document.getElementById("refresh-usage")?.click();
  } else if (state.route.name === "connections") {
    document.querySelector(".connections-page")?.dispatchEvent(new Event("eva:refresh-tools"));
  } else if (state.route.name === "templates") {
    loadTemplates();
    if (state.templateSelectedId && !state.templateDetail) openTemplateDetail(state.templateSelectedId);
  } else if (state.route.name === "sessions") {
    loadSessions({ folder: state.sessionsFolder });
  } else if (state.route.name === "computer") {
    loadComputer({ fresh: true });
  } else if (state.route.name === "models") {
    stopAgentProfiles();
    stopConnectionAccounts();
    loadModels({ fresh: true });
  } else if (state.route.name === "packs") {
    loadPacks();
    if (state.packActiveJobId) pollPackJob(state.packActiveJobId);
  } else if (state.route.name === "machines") {
    loadMachines({ fresh: true });
  } else if (state.route.name === "plugins") {
    if (state.pluginsTab === "kits") loadKits({ fresh: true });
    else loadPlugins({ fresh: true });
  } else if (state.route.name === "terminal") {
    loadTerminalView({ refresh: true });
  } else if (state.route.name === "settings") {
    loadSettings({ fresh: true });
  }
}

const PALETTE_ITEMS = [
  { id: "view-today", group: "Page", label: "Today", hint: "Decisions, work and checks", href: "#/today", keywords: "home daily attention dashboard approvals g t" },
  { id: "view-watch-factory", group: "Page", label: "Watch", hint: "See agents at work", href: "#/watch-factory", keywords: "factory monitor tmux projects live runs demo" },
  { id: "view-chat", group: "Page", label: "Chat", hint: "Quick questions and small jobs", href: "#/", keywords: "messages conversation mode smart full access allow everything no questions undo archived g c" },
  { id: "view-work", group: "Page", label: "Work", hint: "Coding sessions in your projects", href: "#/work", keywords: "sessions projects agents coding needs you mode smart full access allow everything no questions undo archived g w" },
  { id: "view-factories", group: "Page", label: "Build", hint: "Larger builds, planned and proved", href: "#/factories", keywords: "factories code pipelines makers proof g b" },
  { id: "view-agents", group: "Page", label: "Agents", hint: "Skills, screens and workspaces", href: "#/agents", keywords: "profile personality permissions instructions agents full access archived" },
  { id: "view-usage", group: "Page", label: "Usage", hint: "Messages, tokens and skills", href: "#/usage", keywords: "activity history model usage charts" },
  { id: "view-connections", group: "Page", label: "Tools", hint: "Web search, browser, voice and your apps", href: "#/connections", keywords: "connections accounts login sign in mcp internet duckduckgo" },
  { id: "view-connectors", group: "Page", label: "Connectors", hint: "Mail, Slack and other apps", href: "#/connectors", keywords: "gmail icloud outlook imap accounts plugins access google microsoft apple mcp tools extensions kits" },
  { id: "view-market", group: "Page", label: "Skills", hint: "Skills, plugins and hubs", href: "#/market", keywords: "market store marketplace undo" },
  { id: "view-library", group: "Page", label: "Library", hint: "Find chat messages and reuse answers", href: "#/library", keywords: "history search past agent skill" },
  { id: "view-first-steps", group: "Page", label: "First steps", hint: "Setup guide", href: "#/first-steps", keywords: "onboarding start setup" },
  { id: "view-templates", group: "Page", label: "Templates", hint: "Starter prompts", href: "#/templates", keywords: "prompts gallery" },
  { id: "view-models", group: "Page", label: "Models", hint: "Accounts, keys and servers of your own", href: "#/models", keywords: "ai llm providers local cloud model server address gemini gemini key api key vertex judge" },
  { id: "view-settings", group: "Page", label: "Settings", hint: "Preferences & updates", href: "#/settings", keywords: "theme maintenance version backup safety mode full access allow everything smart no questions judge second check phone iphone mobile pair qr telegram" },
  { id: "view-runs", group: "Page", label: "Runs", hint: "Jobs Eva started and their results", href: "#/runs", keywords: "workbench jobs tasks history" },
  { id: "view-sessions", group: "Page", label: "Session history", hint: "Past coding sessions", href: "#/sessions", keywords: "coding terminal history sessions archived" },
  { id: "view-routines", group: "Page", label: "Routines", hint: "What Eva does every day or week", href: "#/routines", keywords: "schedules automation cron morning evening night weekly monday reminder timer repeat" },
  { id: "view-packs", group: "Page", label: "Packs", hint: "Optional extras for this computer", href: "#/packs", keywords: "bundles install" },
  { id: "view-machines", group: "Page", label: "Computers", hint: "Other computers Eva can use", href: "#/machines", keywords: "machines remote nodes ssh nickname nicknames rename" },
  { id: "view-computer", group: "Page", label: "This computer", hint: "Hardware, servers and health checks", href: "#/computer", keywords: "hardware doctor servers local" },
  { id: "view-terminal", group: "Page", label: "Terminal", hint: "A command window on " + (visiting || "this computer"), href: "#/terminal", keywords: "shell bash pty login freehand cli judge" },
  { id: "action-new-chat", group: "Action", label: "New chat", hint: "Start a fresh thread", action: "new-chat", keywords: "compose thread clear" },
  { id: "action-bring-chat", group: "Action", label: "Bring a chat along", hint: "From Claude Code, Codex or another program", action: "bring-chat", keywords: "import continue session claude codex omp terminal" },
  { id: "action-refresh", group: "Action", label: "Refresh", hint: "Reload current view", action: "refresh", keywords: "reload sync" },
  { id: "action-theme-light", group: "Theme", label: "Switch theme: Light", hint: "Appearance", action: "theme-light", keywords: "bright day" },
  { id: "action-theme-dark", group: "Theme", label: "Switch theme: Dark", hint: "Appearance", action: "theme-dark", keywords: "night" },
  { id: "action-theme-system", group: "Theme", label: "Switch theme: System", hint: "Appearance", action: "theme-system", keywords: "auto os default" },
  { id: "action-mode-chat", group: "Detail", label: "Show less: Essentials", hint: "Short Models and Settings pages", action: "mode-chat", keywords: "level simple show less" },
  { id: "action-mode-work", group: "Detail", label: "Show more: All options", hint: "Default coding agent and the models in the settings file", action: "mode-work", keywords: "level show more" },
  { id: "action-mode-build", group: "Detail", label: "Show more: Everything", hint: "Plus full folder paths", action: "mode-build", keywords: "level advanced raw paths" },
  { id: "action-allow-everything", group: "Setting", label: "Allow everything", hint: "Safety level and approvals", action: "allow-everything", keywords: "full access yolo safety sandbox turbo balanced safe permissions mode" },
];

/** Pages, projects and builds for the box that finds everything. */
function pagesToFind() {
  const dynamic = [];
  if (healthHasFeature("chat_channels")) {
    dynamic.push({ id: "action-messaging", group: "Setting", label: "Messaging",
      hint: "Connect Telegram or WhatsApp Business", href: "#/settings?section=messaging",
      keywords: "telegram whatsapp business bot chat phone mobile agent connect" });
  }
  if (Array.isArray(state.projects)) {
    for (const p of state.projects) {
      if (!p || !p.id) continue;
      dynamic.push({
        id: "proj-" + p.id,
        group: "Project",
        label: p.name || p.folder || p.id,
        hint: p.sandbox_enabled ? "Sandboxed" : "Work project",
        href: "#/work/p/" + encodeURIComponent(p.id),
        keywords: "project work folder " + (p.folder || ""),
      });
    }
  }
  const factories =
    state.factoriesData && Array.isArray(state.factoriesData.factories)
      ? state.factoriesData.factories
      : [];
  for (const f of factories.slice(0, 12)) {
    if (!f?.name || f.machine) continue;
    dynamic.push({
      id: "fac-" + f.name,
      group: "Factory",
      label: f.name,
      hint: f.folder || "Build factory",
      href: "#/factories/" + encodeURIComponent(f.name),
      keywords: "factory build pipeline " + (f.folder || ""),
    });
  }
  return PALETTE_ITEMS.concat(dynamic);
}

function runPaletteItem(item) {
  railDone();
  if (item.href) {
    if (window.location.hash !== item.href) {
      window.location.hash = item.href;
    } else {
      handleRouteChange({ moveFocus: true });
    }
    return;
  }
  if (item.action === "new-chat") {
    openNewChat();
  } else if (item.action === "bring-chat") {
    openBringChatDialog();
  } else if (item.action === "refresh") {
    refreshCurrentView();
  } else if (item.action === "theme-light") {
    applyTheme("light");
  } else if (item.action === "theme-dark") {
    applyTheme("dark");
  } else if (item.action === "theme-system") {
    applyTheme("system");
  } else if (item.action === "mode-chat") {
    setLevel("chat", { persist: true });
  } else if (item.action === "mode-work") {
    setLevel("work", { persist: true });
  } else if (item.action === "mode-build") {
    setLevel("build", { persist: true });
  } else if (item.action === "allow-everything") {
    const btn = $("chat-composer-mode") || $("work-access");
    if (btn && !btn.disabled) btn.click();
    else openSettingsPanel(WORK_LEVEL_PANEL);
  }
}

function scrollToApprovals() {
  const section = $("chat-approvals");
  if (!section) return;
  if (section.tagName === "DETAILS") section.open = true;
  try {
    section.scrollIntoView({
      behavior: prefersReducedMotion() ? "auto" : "smooth",
      block: "start",
    });
  } catch (_err) {
    section.scrollIntoView();
  }
  section.focus({ preventScroll: true });
}

function updateVersionBanner() {
  const banner = $("version-banner");
  if (!banner) return;
  banner.hidden = !state.newerVersionAvailable;
}

function healthHasFeature(name) {
  const features = state.health && Array.isArray(state.health.features) ? state.health.features : [];
  return features.includes(name);
}

// Older daemons do not list "model_order"; then Settings shows what they say about each model.
function modelOrderSupported() {
  return healthHasFeature("model_order") && !state.modelOrderMissing;
}

// Older daemons do not list "work_level" in /api/health; then every work-level part stays hidden.
function workLevelSupported() {
  return healthHasFeature("work_level") && !state.workLevelMissing;
}

const WORK_LEVEL_PANEL = "settings-work-level-panel";
const HEALTH_CHECKS_PANEL = "settings-diagnostics-panel";

// The daemon runs with other settings than the ones in its file, and says so in /api/health.
function updateSettingsFileBanner() {
  const banner = $("settings-file-banner");
  if (!banner) return;
  const message = state.health?.settings?.message || "";
  banner.querySelector("span").textContent = message;
  banner.hidden = !message || state.needsSignIn;
}

const turboNoticeKey = "eva.hideTurbo." + (visiting || "home");
let turboNoticeClosed = false;
function updateWorkLevelBanner(level = state.workLevel?.level) {
  const banner = $("work-level-banner");
  if (!banner) return;
  const isTurbo = Boolean(
    workLevelSupported() && !state.needsSignIn && level === "turbo",
  );
  if (trialPage && isTurbo && banner.hidden) {
    banner.querySelector("span").textContent = "This trial is in Turbo. Workers can change or delete files without asking. Work sessions and agents may still ask.";
  }
  if (level && level !== "turbo") {
    turboNoticeClosed = false;
    if (readStorage(turboNoticeKey)) writeStorage(turboNoticeKey, "");
  }
  banner.hidden = !isTurbo || turboNoticeClosed || readStorage(turboNoticeKey) === "1";
}

function workLevelViewProps() {
  return {
    available: workLevelSupported(),
    loading: state.workLevelLoading,
    error: state.workLevelError,
    data: state.workLevel,
    saving: state.workLevelSaving,
    confirmId: state.workLevelConfirmId,
    notice: state.workLevelNotice,
    actionError: state.workLevelActionError,
    actionCommand: state.workLevelActionCommand,
  };
}

function rerenderForWorkLevel() {
  if (state.needsSignIn) return;
  const name = state.route.name;
  if (name === "settings" || name === "first-steps" || name === "factories") {
    renderKeepingFocus();
  } else if (name === "chat" && !state.workLevelLoading && !state.workLevelSaving) {
    $("chat-composer-form")?.updateAccess?.(chatDestination());
  }
}

async function loadWorkLevel() {
  if (state.needsSignIn || !workLevelSupported()) {
    updateWorkLevelBanner();
    return;
  }
  if (state.workLevelLoading) return;
  state.workLevelLoading = true;
  if (!state.workLevel) rerenderForWorkLevel();
  try {
    const data = await fetchWorkLevel();
    state.workLevel = data && typeof data === "object" ? data : null;
    state.workLevelError = "";
  } catch (err) {
    if (err && err.unauthorized) return;
    if (err && err.status === 404) {
      state.workLevelMissing = true;
      state.workLevel = null;
      state.workLevelError = "";
    } else {
      state.workLevelError = (err && err.message) || "Could not load the safety level.";
    }
  } finally {
    state.workLevelLoading = false;
    updateWorkLevelBanner();
    rerenderForWorkLevel();
  }
}

// Lowering only: the daemon refuses a higher level from the browser and names the command instead.
async function handleSetWorkLevel(id) {
  if (state.workLevelSaving || state.needsSignIn) return;
  state.workLevelSaving = true;
  state.workLevelNotice = "";
  state.workLevelActionError = "";
  state.workLevelActionCommand = "";
  rerenderForWorkLevel();
  let failed = false;
  try {
    const data = await updateWorkLevel(id);
    if (data && typeof data === "object") state.workLevel = data;
    state.workLevelConfirmId = "";
    const title = workLevelTitle(state.workLevel, (state.workLevel && state.workLevel.level) || id);
    state.workLevelNotice = (trialPage ? "This trial is now at " : "This computer is now at ") + title + ".";
    announce(state.workLevelNotice);
    // Factories run at a level capped by this setting, so their notes may have changed.
    state.factoriesData = null;
    state.factoryGraphData = null;
  } catch (err) {
    if (err && err.unauthorized) return;
    failed = true;
    state.workLevelConfirmId = "";
    state.workLevelActionError = (err && err.message) || "Could not change the safety level.";
    state.workLevelActionCommand = (err && err.command) || "";
  } finally {
    state.workLevelSaving = false;
    updateWorkLevelBanner();
    rerenderForWorkLevel();
  }
  if (failed) loadWorkLevel();
}

function scrollToSettingsPanel(id, { smooth = true } = {}) {
  const target = $(id);
  if (!target) return false;
  const cat = target.dataset.settingsCategory;
  if (cat) {
    const catBtn = $("settings-cat-" + cat);
    if (catBtn) catBtn.click();
  }
  try {
    target.scrollIntoView({
      behavior: smooth && !prefersReducedMotion() ? "smooth" : "auto",
      block: "start",
    });
  } catch (_err) {
    target.scrollIntoView();
  }
  return true;
}

function openSettingsPanel(id) {
  if (state.route.name === "settings" && scrollToSettingsPanel(id)) return;
  state.pendingSettingsAnchor = id;
  if (window.location.hash !== "#/settings") {
    window.location.hash = "#/settings";
  } else {
    handleRouteChange({ moveFocus: false });
  }
}

// A 409 "above_work_level" answer means the computer's level changed under us: show it and re-read.
function noteWorkLevelError(err) {
  if (err && err.code === "above_work_level") loadWorkLevel();
}

// --- Phone: show a one-time code for the iPhone app, then watch for the phone to connect ---

// Older daemons do not list "phone_pairing" in /api/health; then the Phone panel stays hidden.
function phonePairingSupported() {
  return !usesBrowserAccess() && healthHasFeature("phone_pairing");
}

function phonePairViewProps() {
  return {
    available: phonePairingSupported(),
    starting: state.phonePairStarting,
    cancelling: state.phonePairCancelling,
    error: state.phonePairError,
    data: state.phonePair,
    status: state.phonePairStatus,
    deadline: state.phonePairDeadline,
    connected: state.phonePairConnected,
    expired: state.phonePairExpired,
    onStart: () => handleShowPhoneCode(),
    onCancel: () => handleCancelPhoneCode(),
  };
}

function phoneClaimKey(status) {
  const claim = status && status.last_claim;
  if (!claim || typeof claim !== "object") return "";
  return String(claim.at || "") + "|" + String(claim.device_name || "");
}

function phonePairWaiting() {
  return Boolean(state.phonePair && state.phonePair.code);
}

function rerenderForPhonePair() {
  if (!state.needsSignIn && state.route.name === "settings") renderCurrentRoute();
}

function stopPhonePairTimers() {
  if (state.phonePairPollTimer) window.clearInterval(state.phonePairPollTimer);
  if (state.phonePairTickTimer) window.clearInterval(state.phonePairTickTimer);
  state.phonePairPollTimer = 0;
  state.phonePairTickTimer = 0;
}

// Polls only while a code is waiting and Settings is open; leaving Settings stops it.
function ensurePhonePairTimers() {
  if (!phonePairWaiting() || state.route.name !== "settings" || state.needsSignIn) {
    stopPhonePairTimers();
    return;
  }
  if (!state.phonePairPollTimer) state.phonePairPollTimer = window.setInterval(pollPhonePair, 2000);
  if (!state.phonePairTickTimer) state.phonePairTickTimer = window.setInterval(tickPhoneCountdown, 1000);
}

function phoneCodeRanOut() {
  state.phonePair = null;
  state.phonePairExpired = true;
  stopPhonePairTimers();
  announce("The code expired.");
  rerenderForPhonePair();
}

function tickPhoneCountdown() {
  if (!phonePairWaiting() || state.route.name !== "settings") {
    stopPhonePairTimers();
    return;
  }
  const text = phoneCountdownText(state.phonePairDeadline);
  if (!text) {
    phoneCodeRanOut();
    return;
  }
  const node = $("settings-phone-countdown");
  if (node) node.textContent = text;
}

async function pollPhonePair() {
  if (!phonePairWaiting() || state.route.name !== "settings" || state.needsSignIn) {
    stopPhonePairTimers();
    return;
  }
  let status;
  try {
    status = await fetchPhonePairStatus();
  } catch (_err) {
    return;
  }
  if (!phonePairWaiting()) return;
  state.phonePairStatus = status && typeof status === "object" ? status : null;
  const key = phoneClaimKey(state.phonePairStatus);
  if (key && key !== state.phonePairBaseline) {
    const device = String(state.phonePairStatus.last_claim.device_name || "").trim() || "A phone";
    state.phonePair = null;
    state.phonePairConnected = device;
    stopPhonePairTimers();
    announce(device + " is connected.");
    rerenderForPhonePair();
    return;
  }
  if (state.phonePairStatus && state.phonePairStatus.waiting === false) {
    // Ran out, or was cancelled at the computer.
    phoneCodeRanOut();
  }
}

async function loadPhonePairStatus() {
  if (state.needsSignIn || !phonePairingSupported()) return;
  try {
    const status = await fetchPhonePairStatus();
    const next = status && typeof status === "object" ? status : null;
    const changed = phoneClaimKey(next) !== phoneClaimKey(state.phonePairStatus);
    state.phonePairStatus = next;
    if (changed && !phonePairWaiting()) rerenderForPhonePair();
  } catch (_err) {
    // The panel still offers "Show a code"; a failure there is shown when it happens.
  }
}

async function handleShowPhoneCode() {
  if (state.phonePairStarting || state.needsSignIn) return;
  state.phonePairStarting = true;
  state.phonePairError = "";
  state.phonePairConnected = "";
  state.phonePairExpired = false;
  rerenderForPhonePair();
  try {
    const data = await startPhonePair();
    state.phonePair = data && typeof data === "object" ? data : null;
    if (phonePairWaiting()) {
      const ttl = Number(state.phonePair.ttl_seconds);
      const fromServer = Date.parse(String(state.phonePair.expires_at || ""));
      // Counted on this device's clock from the code's lifetime, so a clock that is off does not matter.
      state.phonePairDeadline =
        Date.now() + (ttl > 0 ? ttl * 1000 : Number.isFinite(fromServer) ? fromServer - Date.now() : 600000);
      try {
        const status = await fetchPhonePairStatus();
        state.phonePairStatus = status && typeof status === "object" ? status : state.phonePairStatus;
      } catch (_err) {
        // Keep the last known status as the starting point.
      }
      state.phonePairBaseline = phoneClaimKey(state.phonePairStatus);
      announce("Scan the code with the Eva app on your iPhone.");
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    state.phonePair = null;
    state.phonePairError = (err && err.message) || "Could not make a code.";
  } finally {
    state.phonePairStarting = false;
    rerenderForPhonePair();
    ensurePhonePairTimers();
  }
}

async function handleCancelPhoneCode() {
  if (state.phonePairCancelling || state.needsSignIn) return;
  state.phonePairCancelling = true;
  rerenderForPhonePair();
  try {
    await cancelPhonePair();
    state.phonePair = null;
    state.phonePairError = "";
    stopPhonePairTimers();
    announce("The code was cancelled.");
  } catch (err) {
    if (err && err.unauthorized) return;
    state.phonePairError = (err && err.message) || "Could not cancel the code.";
  } finally {
    state.phonePairCancelling = false;
    rerenderForPhonePair();
    ensurePhonePairTimers();
  }
}

async function checkHealthVersion() {
  try {
    const health = await fetchHealth();
    if (!health || typeof health !== "object") return;
    state.health = health;
    updateWorkLevelBanner();
    updateSettingsFileBanner();
    if (
      workLevelSupported() &&
      !state.needsSignIn &&
      !state.workLevel &&
      !state.workLevelLoading &&
      !state.workLevelError
    ) {
      loadWorkLevel();
    }
    const version = typeof health.version === "string" ? health.version.trim() : "";
    if (!version) return;
    if (!state.loadedVersion) {
      state.loadedVersion = version;
    } else if (version !== state.loadedVersion && !state.newerVersionAvailable) {
      state.newerVersionAvailable = true;
      updateVersionBanner();
    }
  } catch (_err) {
    // Ignore quiet background version check failures.
  }
}

function wireDialogBackdropClose(dialog) {
  if (!dialog) return;
  dialog.addEventListener("click", (event) => {
    if (event.target === dialog && dialog.open) {
      dialog.close();
    }
  });
  dialog.addEventListener("close", () => {
    if (skipNextFocusReturn.has(dialog)) {
      skipNextFocusReturn.delete(dialog);
      return;
    }
    const opener = dialogReturnFocus.get(dialog);
    if (opener && opener.isConnected && typeof opener.focus === "function") {
      opener.focus();
    }
  });
}

function updateKeyboardOffset() {
  const vv = window.visualViewport;
  if (!vv) return;
  const offset = Math.max(0, Math.round(window.innerHeight - vv.height - vv.offsetTop));
  document.body.classList.toggle("keyboard-open", offset > 120);
}

function renderBringChatDialogBody() {
  const body = $("bring-chat-body");
  if (!body) return;
  renderBringChatPanel(body, {
    folder: state.bringChatFolder,
    loading: state.bringChatLoading,
    error: state.bringChatError,
    report: state.bringChatReport,
    carryingId: state.bringChatCarryingId,
    carriedById: state.bringChatCarried,
    carryErrors: state.bringChatCarryErrors,
    carryUnsupported: state.bringChatCarryUnsupported,
    onFolderChange: (val) => {
      state.bringChatFolder = val;
    },
    onSubmit: (folder) => searchBringChatSessions(folder),
    onCarry: (session) => handleCarrySession(session),
  });
}

function openBringChatDialog(opener = null) {
  const returnTarget = opener || document.activeElement;
  const dlg = $("bring-chat-dialog");
  if (!dlg) return;
  const chat = state.chatThreads.find((t) => t && t.id === state.chatThreadId);
  const project = (state.projects || []).find((p) => p.id === chat?.project_id);
  if (!state.bringChatFolder && project) state.bringChatFolder = project.folder || "";
  renderBringChatDialogBody();
  openDialogWithReturn(dlg, returnTarget);
  const input = $("bring-chat-folder");
  if (input) input.focus();
}

async function searchBringChatSessions(rawFolder) {
  const folder = String(rawFolder || "").trim();
  state.bringChatFolder = folder;
  state.bringChatLoading = true;
  state.bringChatError = "";
  state.bringChatReport = null;
  state.bringChatCarryingId = "";
  state.bringChatCarried = {};
  state.bringChatCarryErrors = {};
  renderBringChatDialogBody();

  try {
    const report = await fetchLocalSessions(folder, 20);
    state.bringChatReport = report;
    state.bringChatError = "";
  } catch (err) {
    if (err && err.unauthorized) {
      closeBringChatDialog();
      return;
    }
    state.bringChatError = err && err.message ? err.message : "Could not check that folder.";
  } finally {
    state.bringChatLoading = false;
    renderBringChatDialogBody();
  }
}

async function handleCarrySession(session) {
  if (!session || !session.id || state.bringChatCarryingId || state.needsSignIn) return;
  const folder =
    (state.bringChatReport && state.bringChatReport.folder) || state.bringChatFolder;
  state.bringChatCarryingId = session.id;
  state.bringChatCarryErrors = { ...state.bringChatCarryErrors, [session.id]: "" };
  renderBringChatDialogBody();

  try {
    const agent = state.chatDotId;
    const carried = await carryLocalSession(folder, session.id, agent);
    if (carried?.thread && agent === state.chatDotId && $("bring-chat-dialog")?.open) {
      closeBringChatDialog({ restoreFocus: false });
      refreshMine();
      await openFoundChat({ agent, id: carried.thread.id });
      return;
    }
    state.bringChatCarried = {
      ...state.bringChatCarried,
      [session.id]: carried || { id: session.id },
    };
  } catch (err) {
    if (err && err.unauthorized) {
      closeBringChatDialog();
      return;
    }
    if (err && err.status === 404) {
      state.bringChatCarryUnsupported = true;
    } else {
      state.bringChatCarryErrors = {
        ...state.bringChatCarryErrors,
        [session.id]: err && err.message ? err.message : "Could not bring this chat along.",
      };
    }
  } finally {
    state.bringChatCarryingId = "";
    renderBringChatDialogBody();
  }
}

// --- Projects in Chat ---

// Only an Eva that says it has projects is asked for them. An older one keeps the plain list
// of chats, with no failed request. Before the health answer is in, the question is asked and
// a 404 means the same thing.
function fetchProjectsSettled(options) {
  if (state.health && !healthHasFeature("projects")) {
    return Promise.resolve({ ok: false, err: { status: 404 } });
  }
  return fetchProjects(options).then(
    (value) => ({ ok: true, value }),
    (err) => ({ ok: false, err }),
  );
}

function applyProjectsResult(settled) {
  if (!settled) return;
  if (settled.ok) {
    const value = settled.value || {};
    state.projects = Array.isArray(value.projects) ? value.projects : [];
    if (Array.isArray(value.suggestions)) state.projectSuggestions = value.suggestions;
    else findProjectSuggestions();
  } else if (settled.err && settled.err.status === 404) {
    // An older daemon without projects: keep the plain list of chats.
    state.projects = null;
    state.projectSuggestions = [];
  }
}

// Folders to offer in "Add project". No page waits for them.
let suggestionsAsked = 0;
function findProjectSuggestions() {
  if (Date.now() - suggestionsAsked < 60000) return;
  suggestionsAsked = Date.now();
  fetchProjects({ suggestions: true }).then((value) => {
    if (Array.isArray(value?.suggestions)) state.projectSuggestions = value.suggestions;
  }, () => { suggestionsAsked = 0; });
}

let projectsReading = null;
function ensureProjects() {
  if (Array.isArray(state.projects) || (state.health && !healthHasFeature("projects"))) return Promise.resolve(state.projects);
  const session = currentSessionRevision();
  if (projectsReading?.session === session) return projectsReading.read;
  const read = fetchProjectsSettled().then((settled) => {
    if (projectsReading?.read === read) projectsReading = null;
    if (session !== currentSessionRevision() || state.needsSignIn) return null;
    if (settled.ok && !Array.isArray(state.projects)) {
      const value = settled.value || {};
      state.projects = Array.isArray(value.projects) ? value.projects : [];
      drawList();
    } else if (settled.err?.status === 404) {
      state.projects = null;
    }
    return state.projects;
  });
  projectsReading = { session, read };
  return read;
}

// Names of agents and projects for the side list and Search when the page does not start on Chat.
function loadSideNames() {
  if (state.needsSignIn || state.route.name === "chat") return;
  if (!state.dots.length && !agentsReading) void refreshAgents();
  void ensureProjects();
}

// Keep a slow move attached to its own conversation, even after its
// options dialog closes. Other chats are free to send in the meantime.
const chatMoves = new Map();
let historyVersion = 0;
let historyRequest = 0;
function movingChat() {
  return chatMoves.get(composerKey()) || "";
}

async function saveChatChange(dot, id, changes) {
  const key = composerKey(dot, id, false);
  if (state.needsSignIn || chatMoves.has(key)) throw new Error("Wait for the current change to finish.");
  const revision = currentSessionRevision();
  const valid = () => revision === currentSessionRevision() && !state.needsSignIn;
  const moving = Object.hasOwn(changes, "project_id");
  const here = () => valid() && key === composerKey();
  if (moving) {
    if (!here() || state.chatStreaming || state.chatCreatingThread) throw new Error("Open this chat again before moving it.");
    const label = changes.project_id ? state.projects?.find(p => p.id === changes.project_id)?.name : "";
    chatMoves.set(key, label ? "Moving to " + label + "…" : "Moving chat…");
    state.chatSendIssue = "";
    if (state.route.name === "chat") renderKeepingFocus();
  }
  try {
    const result = await patchThread(dot, id, changes);
    const saved = result?.thread || result;
    if (saved?.id !== id || (moving && (saved.project_id || "") !== (changes.project_id || ""))) {
      throw new Error("Eva could not confirm the change. Refresh this chat to check.");
    }
    if (valid() && dot === state.chatDotId) {
      historyVersion++;
      if (moving && here()) {
        resetProjectPlugins(saved.project_id);
        state.projectFocusId = saved.project_id || "";
      }
      state.chatThreads = state.chatThreads.map(t => t.id === id ? { ...t, ...saved } : t);
    }
    return result;
  } catch (err) {
    if (moving && here()) state.chatSendIssue = err.message || "Could not move this chat. Check the project and try again.";
    throw err;
  } finally {
    if (moving && valid()) chatMoves.delete(key);
    // Eva asks again in a chat that moved.
    if (moving && here()) askingOff.refresh();
    if (valid() && dot === state.chatDotId && state.route.name === "chat") renderKeepingFocus();
  }
}

async function refreshProjectsAndThreads() {
  if (state.needsSignIn) return;
  const request = ++historyRequest;
  const dot = state.chatDotId, version = historyVersion;
  const current = () => dot === state.chatDotId && version === historyVersion && request === historyRequest && !state.needsSignIn;
  try {
    const [projectsSettled, threadsRes] = await Promise.all([
      fetchProjectsSettled(),
      fetchThreads(state.chatDotId, { limit: THREADS_LIMIT }),
    ]);
    if (!current()) return;
    applyProjectsResult(projectsSettled);
    if (threadsRes && Array.isArray(threadsRes.threads)) {
      const current = threadsRes.threads.find(t => t.id === state.chatThreadId);
      if (current) resetProjectPlugins(current.project_id);
      applyThreads(threadsRes);
    }
  } catch (err) {
    if (!current() || err?.unauthorized) return;
    state.chatError = err && err.message ? err.message : "Could not load your chats.";
  }
  if (state.route.name === "chat") renderKeepingFocus();
}

function openAddProject(openerId) {
  openAddProjectDialog({
    suggestions: state.projectSuggestions,
    projects: state.projects || [],
    openerId,
    fallbackId: "side-add-project",
    onAdded: (project) => {
      const blank = state.route.name === "chat" && !state.chatThreadId && !state.chatStreaming &&
        !state.chatMessages?.length && !$("chat-input")?.value && !state.chatReview;
      if (project?.id) {
        state.projectFocusId = project.id;
        // Set the destination before loading projects without erasing an open conversation.
        if (blank) {
          resetProjectPlugins(project.id);
          state.chatNewDraft = true;
          state.chatNewProjectId = project.id;
          setChatAddress();
        }
      }
      refreshProjectsAndThreads();
    },
  });
}

function openProjectOptions(project, openerId) {
  const chatCount = state.chatThreads.filter((t) => t && t.project_id === project.id).length;
  openProjectOptionsDialog({
    project,
    chatCount,
    sandboxInfo: state.presetsSandbox,
    openerId,
    fallbackId: "side-add-project",
    onChanged: () => refreshProjectsAndThreads(),
  });
}

function openChatOptions(thread, openerId) {
  const dot = state.chatDotId;
  openChatOptionsDialog({
    dotId: dot,
    thread,
    projects: state.projects || [],
    openerId,
    fallbackId: "chat-threads-btn",
    save: saveChatChange,
    canMove: Array.isArray(state.projects) && thread.id === state.chatThreadId && !state.chatStreaming,
    onRemove: (chat, how) => chatHistory.remove(dot, chat, how),
  });
}

const chatHistory = createChatHistory({
  dots: () => state.dots.map((d) => d.id),
  render: drawChatHistory,
  refresh: () => {
    historyVersion++;
    refreshMine();
    return refreshThreadList();
  },
  open: openFoundChat,
  // Beside a message box Undo stands above it. Elsewhere a short note has to do.
  noted: (text, run) => { if (state.route.name !== "chat") flash(text, { label: "Undo", run }); },
  left: (dot, threadId) => {
    historyVersion++;
    refreshMine();
    if (dot !== state.chatDotId) return drawChatHistory();
    state.chatThreads = state.chatThreads.filter((t) => t.id !== threadId);
    state.chatNews.delete(threadId);
    const open = !state.chatNewDraft && threadId === state.chatThreadId;
    if (open) startNewChat();
    state.chatComposers.delete(composerKey(dot, threadId, false));
    drawChatHistory();
  },
});

function drawChatHistory() {
  if (state.route.name === "chat") renderKeepingFocus();
  drawList();
}

// An older or archived chat may not be in the newest 500 rows, so keep it while it is open.
function keepOpenedThread(row, id) {
  if (!id || id === DEFAULT_THREAD_ID) return;
  const existing = state.chatThreads.find((t) => t.id === id);
  const archived = row.archived || row.archived_at;
  const projectId = row.project_id ?? existing?.project_id ??
    (row.project ? state.projects?.find((p) => p.name === row.project)?.id || null : null);
  const kept = {
    ...row, ...existing, id,
    ...(projectId ? { project_id: projectId } : {}),
    ...(archived ? { archived_at: existing?.archived_at || row.archived_at || row.at || new Date().toISOString() } : {}),
    _opened: true,
  };
  state.chatThreads = existing
    ? state.chatThreads.map((t) => t.id === id ? kept : t)
    : [...state.chatThreads, kept];
  if (kept.project_id) state.projectFocusId = kept.project_id;
}

// Open a chat from the list, a search result, the archive or Undo, and show the message that was found.
async function openFoundChat(row, messageId = 0) {
  const agent = row.agent || state.chatDotId, target = (row.thread_id ?? row.id) || DEFAULT_THREAD_ID;
  if (state.needsSignIn) return;
  railDone();
  if (agent !== state.chatDotId || state.route.name !== "chat") openChatThread(agent, target);
  else if (state.chatLinkFailed || state.chatNewDraft || state.chatCreatingThread || isThere() || target !== state.chatThreadId) void selectChatThread(target);
  if (agent === state.chatDotId) keepOpenedThread(row, target);
  if (!messageId) return;
  // The chat may still be on its way.
  for (let tries = 0; tries < 60; tries++) {
    await new Promise((done) => setTimeout(done, 100));
    if (state.needsSignIn || target !== state.chatThreadId || agent !== state.chatDotId) return;
    if (state.route.name !== "chat" || state.chatLoading || !state.chatLoaded) continue;
    const message = document.querySelector(`[data-message-id="${Number(messageId)}"]`);
    if (!message) continue;
    message.scrollIntoView({ block: "center" });
    message.classList.add("is-found");
    return;
  }
}

/** A line of the list: a chat, a Work session, a run, or a card that waits. */
function openRow(row, messageId) {
  if (row.kind === "chat") return void openFoundChat(row, messageId);
  railDone();
  const href = hrefOf(row);
  if (window.location.hash !== href) window.location.hash = href;
  else handleRouteChange({ moveFocus: true });
}

// What the list in the side bar can do on this page.
const listHost = {
  agent: (id) => state.dots.find((d) => d.id === id),
  dots: () => state.dots.map(d => {
    const prefs = state.agentSettings[d.id];
    return [d.id, d.name, d.enabled, prefs?.revision, prefs?.archived, prefs?.options?.pinned];
  }),
  bots: () => state.dots.filter(d => d.enabled && !state.agentSettings[d.id]?.archived)
    .map(dot => ({ dot, prefs: state.agentSettings[dot.id],
      active: state.route.name === "chat" && !isThere() && !state.chatLinkFailed && state.chatDotId === dot.id })),
  openBot: (id, { last, draft, fresh = false }) => {
    const bot = listHost.bots().find(b => b.dot.id === id);
    if (!bot || state.needsSignIn) return;
    if (state.chatCreatingThread || movingChat()) return flash("Wait for the chat to finish opening or moving.");
    railDone();
    if (!fresh && bot.active) return $("chat-input")?.focus();
    state.firstStepsChecked = true;
    if (!fresh && draft) return openNewChat(draft.project, id);
    if (!fresh && last) return openFoundChat(last);
    openNewChat(bot.prefs?.options?.project || "", id);
  },
  projects: () => state.projects || [],
  drafts: allDrafts,
  isOpen: ({ kind, agent, id }) => {
    const { name, params } = state.route;
    if (kind === "chat") return name === "chat" && !isThere() && !state.chatNewDraft && agent === state.chatDotId && (id || DEFAULT_THREAD_ID) === state.chatThreadId;
    return kind === "session" ? name === "work" && params.session === id : kind === "run" && name === "run-detail" && params.id === id;
  },
  // The address changes a moment before the page that it names.
  shown: () => [window.location.hash, state.route.name, state.route.params, state.chatDotId, state.chatThreadId, state.chatNewDraft, state.chatLinkFailed],
  open: openRow,
  newChat: (agent, project) => {
    railDone();
    openNewChat(project, agent);
  },
  addProject: (openerId) => openAddProject(openerId),
  projectMenu: (_project, opener) => openMenuOf($(opener)),
  focusProject: (id) => { state.projectFocusId = id || ""; },
  bringChat: () => openBringChatDialog(),
  archive: { open: () => chatHistory.archived().open, box: () => chatHistory.archiveBox(), mark: () => chatHistory.archived() },
};

// New chat stays on the computer being read. Local project and agent actions
// always name a local destination. Never fall back to another computer on error.
function openNewChat(project, agent = "") {
  const there = state.route.params?.there;
  if (there && project === undefined && !agent) {
    window.location.hash = thereHref(there);
    return;
  }
  startNewChat(project, agent);
  if (state.route.name !== "chat" || isThere()) window.location.hash = "#/";
}

function showChatComputer() {
  const there = state.route.params?.there;
  const peers = pairedComputers().filter(eva => peerCan(eva, "chat"));
  const button = $("new-chat-computer");
  button.hidden = !there && !peers.length;
  const target = there ? peers.find(eva => eva.id === there)?.name || "paired computer" : "";
  const label = target ? "New chat on " + target : "New chat";
  if ($("nav-new").title !== label) {
    $("nav-new").title = label;
    $("nav-new").querySelector(".nav-label").textContent = label;
  }
}

function chooseChatComputer() {
  const ui = sheet("New chat on…", { center: true });
  const choose = (name, id) => sheetAction(name, () => {
    ui.close();
    railDone();
    if (id) window.location.hash = thereHref(id);
    else openNewChat("", "eva");
  }, "", "computer");
  ui.body.append(sheetNote("The computer you choose keeps the conversation and runs its tools. For an existing chat, open its title in the sidebar."),
    choose(shownComputer, ""), ...pairedComputers().filter(eva => peerCan(eva, "chat")).map(eva => choose(eva.name, eva.id)));
}

function wireModeSwitcherAndRail() {
  const btn = $("mode-switcher-btn");
  const menu = $("mode-switcher-menu");
  const setOpen = (open) => {
    if (!btn || !menu) return;
    menu.hidden = !open;
    btn.setAttribute("aria-expanded", open ? "true" : "false");
  };
  if (btn && menu) {
    btn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      setOpen(menu.hidden);
    });
    $("signout-btn")?.addEventListener("click", () => setOpen(false));
    document.addEventListener("click", (ev) => {
      if (!menu.hidden && !menu.contains(ev.target) && !btn.contains(ev.target)) {
        setOpen(false);
      }
    });
    document.addEventListener("keydown", (ev) => {
      if (ev.key === "Escape" && !menu.hidden) {
        setOpen(false);
        btn.focus();
      }
    });
  }

  wireRail();
  $("new-chat-computer").addEventListener("click", chooseChatComputer);
  $("nav-new").addEventListener("click", () => {
    railDone();
    openNewChat();
  });
}

function renderCurrentRoute({ moveFocus = false } = {}) {
  if (state.needsSignIn) return;
  showChatComputer();
  const host = $("main-content");
  const viewHost = $("view-host");
  const prevHostScroll = viewHost ? viewHost.scrollTop : 0;

  const { name, params } = state.route;
  quietRecap.visit(name === "chat" ? composerKey() : null);
  if (name !== "chat") { trialChat.clear(); leaveAgentDock(); placeThere(viewHost); }
  if (name !== "terminal" && !terminalPanel) detachTerminalObservers();
  if (name !== "work") stopWork();
  if (name !== "models") {
    stopModels();
    stopAgentProfiles();
    stopConnectionAccounts();
  }
  if (name !== "today") stopToday();
  if (name !== "watch-factory" && name !== "work" && name !== "factories") stopWatch();
  const keptSettingsFocus = name === "settings" ? settingsFocusKey(host) : null;

  syncNavCurrent(name);
  if (document.body.dataset.page !== name) document.body.dataset.page = name;
  syncNavigation();
  drawList();

  if (name === "first-steps") {
    updatePageChrome("First steps", "First steps");
    const agentRevision = harnessRevision;
    renderFirstSteps(host, {
      deviceReadiness: healthHasFeature("device_readiness"),
      messagingAvailable: healthHasFeature("chat_channels"),
      firstSetup: healthHasFeature("first_plugin_setup"),
      modelConnectionsAvailable: healthHasFeature("model_connections"),
      checks: offlineCheckProps(),
      accounts: state.setupAccounts,
      accountsFailed: state.setupAccountsFailed,
      agentId: state.chatDotId,
      onRecheckAgents: (data) => {
        if (state.needsSignIn || state.route.name !== "first-steps" || state.harnessSaving || agentRevision !== harnessRevision) return;
        ++harnessRevision;
        applyHarnessSettingsResponse(data);
        updateFirstStepsNavVisibility();
        renderKeepingFocus();
      },
      folderChat: state.firstProjectChat,
      onReviewPlugins: () => {
        openPluginList();
      },
      onConnectModel: () => { state.connectFirstModel = true; },
      onUseModel: useModelInChat,
      onFolderMode: (chat) => {
        state.firstProjectChat = chat;
        renderKeepingFocus();
      },
      projects: state.firstStepsProjects,
      savedProjectId: state.firstStepsProjectId,
      onPickProject: id => { state.firstStepsProjectId = id; },
      onOpenFolder: openSetupProject,
      onAddFolder: (chat, engine) => {
        const revision = currentSessionRevision();
        openAddProjectDialog({
          projects: state.firstStepsProjects || state.projects || [], openerId: "setup-project",
          allowExisting: true,
          onAdded: (project) => {
            if (revision === currentSessionRevision()) openSetupProject(project, chat, engine);
          },
        });
      },
      onStartChat: (engine) => startSetupChat("", engine),
      onSettingsGuide: openSettingsGuide,
      loading: state.firstStepsLoading,
      error: state.firstStepsError || state.harnessSaveError,
      hardware: state.hardware,
      doctor: state.doctor,
      servers: state.servers,
      lanes: state.lanesData,
      lanesUnavailable: state.lanesUnavailable,
      packs: state.packsData,
      liveCheck: state.firstStepsComputerCheck,
      onCheckComputer: () => handleFirstStepsLiveCheck(),
      onCheckModel: () => handleFirstStepsLiveCheck(),
      onSkip: () => skipFirstSteps(),
      onAskFirstQuestion: (question) => askFirstQuestion(question),
      onRetry: () => loadFirstSteps({ fresh: true }),
      workLevel: workLevelViewProps(),
      onOpenWorkLevel: () => openSettingsPanel(WORK_LEVEL_PANEL),
      harnessSettings: state.harnessData,
      harnessSaving: state.harnessSaving,
      onSelectChatEngine: handleQuickSwitchChatEngine,
      plugins: state.pluginsData,
      onPickStarterFlow: (flow) => handlePickStarterFlow(flow, { fromFirstSteps: true }),
    });
  } else if (name === "chat") {
    if (state.chatLinkFailed && !params.there) {
      updatePageChrome("Chat unavailable", "Chat");
      leaveAgentDock();
      placeThere(viewHost);
      host.replaceChildren(el("h1", { text: "Chat unavailable" }),
        notice("danger", "Check the link and your access to this chat. It may have been deleted.", {
          actions: [
            el("button", { class: "btn sm", type: "button", text: "Try again",
              on: { click: () => handleRouteChange({ moveFocus: true }) } }),
            el("button", { class: "btn sm primary", type: "button", text: "New chat",
              on: { click: () => openNewChat("", "eva") } }),
          ],
        }));
      if (moveFocus) focusHeading(host);
      return;
    }
    updatePageChrome(params?.there ? "On " + params.there : "Chat", "Chat");
    ensureRunCardRoute();
    const destination = chatDestination();
    const showFirstRunWelcome =
      state.chatLoaded && !state.agentSettings[state.chatDotId] &&
      !state.welcomeDismissed &&
      state.chatThreads.length === 0 &&
      !state.chatHasDefaultMessages &&
      state.chatMessages.length === 0 &&
      !state.chatStreaming;
    renderChat(host, {
      loading: state.chatLoading && !state.chatLoaded,
      error: state.chatError,
      dots: state.dots,
      activeDotId: state.chatDotId,
      threads: state.chatThreads,
      hasDefaultMessages: state.chatHasDefaultMessages,
      activeThreadId: state.chatThreadId,
      newDraft: state.chatNewDraft,
      creatingThread: state.chatCreatingThread,
      messages: state.chatMessages,
      onEarlier: state.chatHasEarlier && !state.chatNewDraft && !state.chatLoading ? showEarlierMessages : null,
      approvals: state.approvals,
      activeTurnApprovalId: state.activeTurnApprovalId,
      runsData: state.runsData,
      lanesData: state.lanesData,
      lanesUnavailable: state.lanesUnavailable,
      showFirstRunWelcome,
      loadingSetup: pendingWelcome === chatLoadSeq,
      trialPractice: trialChat,
      recommendation: state.recommendation,
      machinesData: state.machinesData,
      packsData: state.packsData,
      serversData: state.servers,
      onDismissWelcome: () => dismissWelcome(),
      streaming: state.chatStreaming,
      draft: state.chatDraft,
      templateScope: () => JSON.stringify([composerKey(), activeChatProjectId(), state.chatConnection,
        state.chatTarget?.agent, state.chatTarget?.profile]),
      voice: { draft: () => composerKey(), late: keepSpoken },
      decidingApprovalId: state.decidingApprovalId,
      decidingApprovalSession: state.decidingApprovalSession,
      confirmingApproval: state.confirmingApproval,
      approvalErrors: state.approvalErrors,
      sessionAllows: state.chatSessionAllows,
      resettingSessionAllows: state.chatSessionAllowsResetting,
      onResetSessionAllows: (allowKey) => handleResetSessionAllows(allowKey),
      asking: chatAsking(),
      files: state.chatFiles,
      sendingFiles: state.chatSendingFiles,
      onAttach: attachFiles,
      onRemoveFile: (file) => {
        takeOut(chatPlace(state.chatDotId), file);
        state.chatFiles = state.chatFiles.filter((f) => f !== file);
        renderKeepingFocus();
        $("chat-input")?.focus();
      },
      editing: state.chatEdit,
      onEditQuestion: state.chatConnection ? null : editQuestion,
      onCancelEdit: cancelEdit,
      onAnswerAgain: state.chatConnection ? null
        : (question) => sendChatMessage(question.content, undefined, true, question),
      onStopToChoose: stopToChooseModel,
      // Said before it happens, also when nobody has to be asked.
      switchNote: (destination.outsideWorker || destination.standIn) && !destination.issue
        ? [workerNotice(destination), destination.standIn && "If this model does not answer, " + destination.standIn.name + " reads this chat and answers."].filter(Boolean).join(" ")
        : destination.review && !destination.issue && !destination.ask && !destination.local && !destination.sameModel
        ? "Your next message and this chat’s history go to " + chatRecipient(destination) + "." : "",
      chatQueue: state.chatQueue,
      onSteerQueue: steerChat,
      onSendHeldQueue: (item) => {
        if (state.chatStreaming || state.chatCreatingThread || state.needsSignIn || movingChat() || item.sending) return;
        state.chatQueue = state.chatQueue.filter((q) => q.id !== item.id);
        renderKeepingFocus();
        void sendQueuedChatItem(item);
      },
      onRemoveQueue: (item, index) => {
        if (item?.sending) return;
        state.chatQueue = state.chatQueue.filter((q, i) => (item?.id ? q.id !== item.id : i !== index));
        renderKeepingFocus();
        $("chat-input")?.focus();
      },
      onDraftChange: (val) => {
        state.chatDraft = val;
        syncChatApprovalSeen(val);
        // Once typing starts an empty, threadless composer belongs to the
        // new chat. A refresh must not attach it to a new incoming thread.
        if (val.trim() && !state.chatThreadId && !state.chatNewDraft) {
          state.chatNewDraft = true;
          setChatAddress();
        }
        if (val.trim() && !state.chatModeOverride) state.chatModeOverride = activeChatMode();
        // An inherited destination belongs to the draft too. A refresh or a
        // competing turn in another tab must not move it to a new account.
        // While Eva still checks the default, there is nothing to hold on to.
        if (val.trim() && !state.chatTarget && destination.guarded && !destination.checking) {
          selectChatTarget(destination.agent, destination.profile);
        }
        // A late first-run check must not replace a draft or the local
        // preview it opens. Keep First steps available on the next visit.
        if (val.trim() && destination.plugins && state.chatPluginDraft === undefined) {
          pinChatPlugins(destination.plugins, destination.project);
        }
        if (val.trim()) state.firstStepsChecked = true;
      },
      onNotebook: notebookAction(),
      onSchedule: canSchedule() ? (text, assistant = false) => planSchedule(text, activeChatProjectId(), true, assistant) : null,
      onSend: sendTypedMessage,
      onEarlySend: sendWhenKnown,
      onJumpLatest: scrollViewToBottom,
      onReviewSwitch: reviewChatSwitch,
      onOpenChatWork: (text, project) => openChatTask(text, project, destination),
      returnToWork: linkedWork() ? returnToWork : null,
      retryReview: state.chatRetry,
      onReviewRetry: reviewChatRetry,
      onCancelRetry: cancelChatRetry,
      onCheckReply: refreshChatReply,
      onStop: () => stopChatStream(),
      onContinue: state.chatConnection || state.chatRetry ? null : () => {
        if (!state.chatConnection) sendChatMessage("Please continue from where you left off.", undefined, true);
      },
      onNextStep: state.chatConnection || state.chatRetry ? null : (step) => sendChatMessage(step, undefined, true),
      browser: screensHere ? { open: openBrowser, means: chatPowers(destination).means } : null,
      onOpenApprovals: () => scrollToApprovals(),
      onRequestConfirmApproval: (id, decision) => {
        state.confirmingApproval = { id, decision };
        renderCurrentRoute();
      },
      onCancelConfirmApproval: () => {
        state.confirmingApproval = null;
        renderCurrentRoute();
      },
      onConfirmDecideApproval: (id, decision, note, overrides, opts) =>
        handleDecideApproval(id, decision, note, overrides, opts),
      runRoute: state.runCardRoute,
      approvalRunChoices: state.approvalRunChoices,
      // Kept for redraws; the card itself already shows the choice, so nothing is redrawn here.
      onRunChoice: (id, field, value) => {
        state.approvalRunChoices = {
          ...state.approvalRunChoices,
          [id]: { ...(state.approvalRunChoices[id] || {}), [field]: value },
        };
      },
      onRetry: () => loadChatData({ force: true }),
      projects: state.projects,
      projectsLoading: !state.projects && !state.projectsChecked,
      history: chatHistory,
      onAddProject: openAddProject,
      newChatProjectId: state.chatNewProjectId,
      onPickNewChatProject: (id) => {
        if (state.chatThreadId || state.chatStreaming || state.chatCreatingThread || state.needsSignIn) return;
        // Choosing the destination for a draft is an explicit move. Do not
        // replace a different unsent message already waiting in that folder.
        const target = composerKey(state.chatDotId, "", true, id);
        if (target !== composerKey() && state.chatComposers.get(target)?.draft?.trim()) {
          if (!state.chatDraft.trim() && !state.chatRetry && !state.chatConnection) return startNewChat(id);
          state.chatSendIssue = "There’s already a draft there. Open it from Chats to keep both.";
          renderKeepingFocus();
          return;
        }
        state.chatComposers.delete(target);
        // Keep this draft’s ordinary mode, not a choice left behind in the target folder.
        const from = chatModeKey();
        if (from !== target) {
          const mode = state.chatAccess.get(from);
          state.chatAccess.delete(from);
          if (mode) state.chatAccess.set(target, mode);
          else state.chatAccess.delete(target);
        }
        resetProjectPlugins(id);
        state.chatNewDraft = true;
        state.chatNewProjectId = id || "";
        setChatAddress();
        state.projectFocusId = state.chatNewProjectId;
        state.chatSendIssue = "";
        renderCurrentRoute();
        $("chat-composer-project")?.focus();
      },
      onPickThreadProject: (thread, projectId) => {
        if (!thread?.id || movingChat() || thread.id !== state.chatThreadId) return;
        // An unsuccessful move is shown in this chat, with the old selection.
        saveChatChange(state.chatDotId, thread.id, { project_id: projectId || null }).catch(() => {});
      },
      movingProject: movingChat(),
      onChatActions: movingChat() || state.chatStreaming || state.chatCreatingThread ? null : (thread, opener) => openMenuOf($(opener)),
      chatMode: activeChatMode(),
      chatEngine: destination.agent,
      chatProfile: destination.profile,
      chatNeedsReview: destination.ask,
      chatProfileIssue: destination.issue,
      chatProfileChecking: destination.checking || askingOff.busy,
      chatPluginIssue: destination.pluginIssue,
      chatModelIssue: destination.modelIssue,
      chatSendIssue: state.chatSendIssue,
      chatUnsent: Boolean(state.chatSendIssue) && state.chatSendIssue === state.unsentMessage?.issue,
      onAnswerWithDefault: state.chatConnection || state.agentSettings[state.chatDotId]?.options.model.engine ? null : answerWithDefault,
      chatAccounts: agentChatAccounts(),
      chatNativeTools: destination.agent === "harness" && healthHasFeature("native_tool_scope"),
      chatProjectTools: destination.projectTools,
      chatProjectPolicy: destination.projectPolicy,
      chatAccessOptions: destination.accessOptions,
      chatModeChosen: destination.modeChosen,
      onChangeAccess: chooseMode,
      onCloseApprovalError: (id) => {
        state.approvalErrors = { ...state.approvalErrors, [id]: "" };
        renderKeepingFocus();
      },
      chatRoutes: destination.routes,
      toggleAgentRoutes: () => {
        if (state.chatCreatingThread || state.chatStreaming || state.chatRetry) return;
        const id=state.chatDotId;
        if (!state.pausedAgentRoutes.delete(id)) state.pausedAgentRoutes.add(id);
        renderKeepingFocus();
      },
      chatProjectAccess: destination.nativeAccess,
      chatKeywords: destination.agent === "harness" && !state.chatConnection && healthHasFeature("native_task_keywords"),
      onChoosePlugins: healthHasFeature("chat_plugin_scope") ? () => openChatPlugins() : null,
      chatTools: chatTools(),
      chatConnection: state.chatConnection,
      chatCliModel: destination.selector,
      onCheckChatSignIn: checkChatSignIn,
      onPickChatModel: pickChatModel,
      failedSignIn: state.chatSendIssue && state.chatSendIssue === state.failedSignIn?.text ? state.failedSignIn : null,
      onSendAnyway: () => {
        const { again } = state.failedSignIn;
        state.failedSignIn = null;
        sendChatMessage(again ? again.text : state.chatDraft, undefined, Boolean(again), again?.question, false);
      },
      chatNativeModel: state.chatNativeModel,
      chatReviewProject: state.chatReviewProject,
      onChangeChatConnection: (value, project) => {
        if (state.chatCreatingThread || state.chatStreaming) return;
        const vendor = isChatProfile(value);
        const row = vendor && signIns(state.chatAccounts).find(p => p.id === value);
        if (vendor && !chatSignIn(row)) return;
        const agent = vendor ? row.agent : chatDestination().agent;
        state.chatSendIssue = "";
        const direct = directChatAccounts(state.chatAccounts, agent).some((item) => item.id === value);
        selectChatTarget(agent, vendor || direct ? value : "");
        state.chatConnection = vendor || direct ? "" : value;
        state.chatReviewProject = state.chatConnection ? project : null;
        renderKeepingFocus();
      },
      onChangeReviewProject: (id) => {
        state.chatReviewProject = id;
        renderKeepingFocus();
      },
      harnessSettings: state.harnessData,
      pluginsData: state.pluginsData,
      onChangeChatMode: (mode) => handleChangeChatMode(mode),
      onPickStarterFlow: (flow) => handlePickStarterFlow(flow),
      quickRun:
        healthHasFeature("run_start") ||
        Boolean(state.harnessData && state.harnessData.wb_options)
          ? quickRunForChat()
          : null,
      onToggleQuickRun: () => toggleChatQuickRun(),
      onChangeQuickRun: (field, value) => changeChatQuickRun(field, value),
      onSubmitQuickRun: () => submitChatQuickRun(),
      onCloseQuickRun: () => closeChatQuickRun(),
      onRetryQuickRun: () => loadChatQuickRunChoices(),
      onDismissQuickRunNotice: () => {
        state.chatQuickRun.launched = null;
        if (state.route.name === "chat") renderKeepingFocus();
      },
      pendingQuestions: state.chatPendingQuestions,
      questionDrafts: state.chatQuestionDrafts,
      submittingQuestionId: state.chatQuestionSubmittingId,
      questionErrors: state.chatQuestionErrors,
      onChangeQuestionDraft: (batchId, nextDraft) => {
        state.chatQuestionDrafts = { ...state.chatQuestionDrafts, [batchId]: nextDraft };
      },
      onSubmitQuestionBatch: (batchId, payload) => handleAnswerQuestionBatch(batchId, payload),
      todosCollapsed: state.chatTodosCollapsed,
      onToggleTodos: (collapsed) => {
        state.chatTodosCollapsed = Boolean(collapsed);
      },
    });
    mountChatWorkspace(viewHost, destination);
    placeThere(viewHost, params);
  } else if (name === "today") {
    updatePageChrome("Today", "Today");
    renderToday(host, {
      onOpenThread: (dot, thread, kind) => openChatThread(dot, thread || DEFAULT_THREAD_ID, kind),
      onRequests: setWorkNeedsYouCount,
      onPending: showChatBadge,
      onSessions: (sessions) => { state.workSessionsCache = sessions; },
      pinned: readStorage("eva.start") === "today",
      onPin: (pin) => {
        writeStorage("eva.start", pin ? "today" : "");
        return readStorage("eva.start") === "today";
      },
    });
  } else if (name === "watch-factory") {
    updatePageChrome("Watch factory", "Watch");
    renderWatch(host, params || {}, {
      onTerminal: (cwd, command = "") => {
        window.location.hash = "#/terminal";
        launchTerminalSession("shell", { cwd, command });
      },
    });
  } else if (name === "work") {
    updatePageChrome(params?.session ? "Session" : params?.project ? "Project" : "Work", "Work");
    renderWork(host, {
      workChat: openWorkChat,
      conversations: openProjectConversations,
      quickAgent: healthHasFeature("chat_schedule") ? quickAgent : null,
      projectAgents: project => state.dots.filter(d => d.enabled && !state.agentSettings[d.id]?.archived
        && state.agentSettings[d.id]?.options?.project === project),
      projectChat: async (dot, project, current) => {
        const session = currentSessionRevision();
        const { threads } = await fetchThreads(dot.id);
        if (!current() || session !== currentSessionRevision() || state.needsSignIn) return;
        const chat = threads.find(t => t.project_id === project && !t.archived_at);
        if (chat) openChatThread(dot.id, chat.id);
        else startAgentChat(dot, { options:{ project } });
      },
      ompWorkPlugins: healthHasFeature("omp_work_plugins"),
      onWorkLevel: (report) => {
        if (state.needsSignIn || state.workLevelSaving || state.route.name !== "work") return;
        // The hub reports only a summary. Keep the complete Settings data
        // separate and refresh it only when the observed level changed.
        if (Array.isArray(report.levels)) state.workLevel = report;
        else if (report.level !== state.workLevel?.level) loadWorkLevel();
        updateWorkLevelBanner(report.level);
      },
      route: { name, params: params || {} },
      onNeedsYouCount: (count) => setWorkNeedsYouCount(count),
      openTerminal: mountPanelTerminal,
      navigate: (hash) => {
        if (window.location.hash !== hash) window.location.hash = hash;
      },
    });
  } else if (name === "runs") {
    updatePageChrome("Runs", "Runs");
    renderRunsList(host, {
      loading: state.runsLoading,
      error: state.runsError,
      data: state.runsData,
      filter: state.runsFilter,
      machine: state.runsMachine,
      onFilter: (nextFilter) => {
        state.runsFilter = nextFilter;
        renderCurrentRoute();
      },
      onMachineChange: (nextMachine) => {
        state.runsMachine = nextMachine;
        loadRuns();
      },
      onRetry: () => loadRuns({ force: true }),
      // Older daemons do not list "run_start"; then there is no form.
      newRun: healthHasFeature("run_start") ? state.newRun : null,
      onOpenNewRun: () => openNewRun(),
      onCloseNewRun: () => closeNewRun(),
      onNewRunChange: (field, value) => changeNewRun(field, value),
      onStartRun: () => submitNewRun(),
      onRetryNewRun: () => loadNewRunChoices(),
    });
  } else if (name === "run-detail") {
    const title = state.detailRun && state.detailRun.title ? shortRunTitle(state.detailRun.title) : "Run";
    const runId = params.id || "";
    const requestKey = replyRequestKey(state.detailId === runId ? state.detailRun : null);
    updatePageChrome(title, "Runs");
    renderRunDetail(host, {
      loading: state.detailLoading,
      error: state.detailError,
      run: state.detailId === runId ? state.detailRun : null,
      taskExpanded: Boolean(state.expandedRunTasks[runId]),
      onToggleTask: () => {
        state.expandedRunTasks[runId] = !state.expandedRunTasks[runId];
        renderCurrentRoute();
      },
      onRetry: () => loadRunDetail(runId, { force: true }),
      // Older daemons do not list "run_reply"; then there is no reply box.
      reply: healthHasFeature("run_reply") ? runReplyFor(runId) : null,
      onReplyInput: (value) => {
        if (!canAnswerRun(runId, requestKey)) return;
        runReplyFor(runId).text = value;
      },
      onReply: (execute) => sendRunReply(runId, requestKey, execute),
      onAskReplyExecute: () => askRunReplyExecute(runId, requestKey),
      onCancelReplyExecute: () => {
        runReplyFor(runId).confirming = false;
        renderCurrentRoute();
        focusById("run-reply-do");
      },
      questionDrafts: state.chatQuestionDrafts,
      submittingQuestionId: state.chatQuestionSubmittingId,
      questionErrors: state.chatQuestionErrors,
      onChangeQuestionDraft: (batchId, nextDraft) => {
        state.chatQuestionDrafts = { ...state.chatQuestionDrafts, [batchId]: nextDraft };
      },
      onSubmitRunQuestions: (batchId, payload) => {
        if (canAnswerRun(runId, requestKey)) return handleAnswerQuestionBatch(batchId, payload);
      },
    });
  } else if (name === "routines") {
    updatePageChrome("Routines", "Routines");
    followRoutineEditor();
    renderRoutines(host, {
      loading: state.routinesLoading,
      error: state.routinesError,
      unavailable: state.routinesUnavailable,
      data: state.routinesData,
      dots: state.dots,
      agentSettings: state.agentSettings,
      preferredAgent: params.agent || state.chatDotId,
      onUseTemplate: ({name,prompt,schedule,agent,appsOnly}) => {
        if (state.needsSignIn || state.routinesSaving || state.routinesDraftLoading || state.route.name !== "routines") return;
        state.routinesEditor = {mode:"create", template:true, apps_only:!!appsOnly, id:"", draftKey:"template " + name, name, prompt, agent,
          schedule:normalizeScheduleForEditor(schedule), enabled:true, plugins:[], understood:"", unsure:false, capabilities:null};
        state.routinesComposerOpen=false;
        state.routinesSaveError="";
        state.routinesSaveErrorField="";
        renderCurrentRoute();
        ensureRoutineFormLookups();
        scheduleRoutineCapabilitiesRefresh(true);
        $("routine-field-name")?.focus();
      },
      pluginsData: state.pluginsData,
      composerOpen: state.routinesComposerOpen,
      promptText: state.routinesPromptText,
      draftLoading: state.routinesDraftLoading,
      draftError: state.routinesDraftError,
      editor: state.routinesEditor,
      saving: state.routinesSaving,
      saveError: state.routinesSaveError,
      saveErrorField: state.routinesSaveErrorField,
      expandedIds: state.expandedRoutineIds,
      runsById: state.routineRunsById,
      togglingIds: state.routineTogglingIds,
      startingIds: state.routineStartingIds,
      stoppingIds: state.routineStoppingIds,
      confirmingDeleteId: state.routineConfirmingDeleteId,
      deletingId: state.routineDeletingId,
      actionErrorsById: state.routineActionErrorsById,
      onOpenComposer: () => {
        state.routinesComposerOpen = true;
        state.routinesDraftError = "";
        state.routinesEditor = null;
        state.routinesSaveError = "";
        state.routinesSaveErrorField = "";
        renderCurrentRoute();
        const input = $("routine-draft-input");
        if (input) input.focus();
      },
      onCloseComposer: () => {
        state.routinesComposerOpen = false;
        state.routinesDraftError = "";
        renderCurrentRoute();
      },
      onPromptInput: (val) => {
        state.routinesPromptText = val;
      },
      onUseExample: (val) => {
        state.routinesPromptText = val;
        state.routinesDraftError = "";
      },
      onContinueDraft: (text) => handleDraftRoutine(text),
      onEditorFieldChange: (field, val) => handleRoutineEditorFieldChange(field, val),
      onEditorScheduleKindChange: (kind) => handleRoutineScheduleKindChange(kind),
      onEditorTogglePlugin: (accountId, checked) => handleRoutineTogglePlugin(accountId, checked),
      editorOutdated: Boolean(changedRoutine()),
      onUseSavedRoutine: () => {
        const saved = changedRoutine();
        routineForm?.done();
        state.routinesEditor = null;
        handleStartEditRoutine(saved);
      },
      onSaveEditor: (paused) => handleSaveRoutine(paused),
      onCancelEditor: () => {
        routineForm?.discard();
        state.routinesEditor = null;
        state.routinesSaveError = "";
        state.routinesSaveErrorField = "";
        renderCurrentRoute();
      },
      onToggleExpand: (id, isOpen) => handleToggleRoutineExpand(id, isOpen),
      onToggleEnabled: (routine, enabled) => handleToggleRoutineEnabled(routine, enabled),
      onRunNow: (routine) => handleRunRoutineNow(routine),
      onStop: (routine) => handleStopRoutine(routine),
      onEdit: (routine) => handleStartEditRoutine(routine),
      onRequestDelete: (id) => {
        state.routineConfirmingDeleteId = id;
        renderCurrentRoute();
      },
      onCancelDelete: () => {
        state.routineConfirmingDeleteId = "";
        renderCurrentRoute();
      },
      onConfirmDelete: (routine) => handleDeleteRoutine(routine),
      onOpenInChat: (agentId, threadId) => openChatThread(agentId, threadId),
      onRetry: () => loadRoutines(),
    });
  } else if (name === "templates") {
    updatePageChrome("Templates", "Templates");
    renderTemplates(host, {
      uiLevel: state.level,
      loading: state.templatesLoading,
      error: state.templatesError,
      data: state.templatesData,
      activeTab: state.templatesTab,
      selectedId: state.templateSelectedId,
      detailLoading: state.templateDetailLoading,
      detailError: state.templateDetailError,
      detail: state.templateDetail,
      inputValues: state.templateInputValues,
      rendering: state.templateRendering,
      renderError: state.templateRenderError,
      rendered: state.templateRendered,
      copied: state.templateCopied,
      chatBlock: templateChatBlock(),
      onTemplateChange: healthHasFeature("personal_templates") ? templateChanged : null,
      onSelectTab: (tab) => {
        state.templatesTab = tab;
        renderCurrentRoute();
      },
      onSelectTemplate: (id) => {
        window.location.hash = "#/templates/" + encodeURIComponent(id);
      },
      onCloseDetail: () => {
        window.location.hash = "#/templates";
      },
      onRetry: () => loadTemplates(),
      onRetryDetail: (id) => openTemplateDetail(id),
      onInputChange: (field, value) => {
        state.templateInputValues = { ...state.templateInputValues, [field]: value };
        state.templateRendered = null;
        state.templateRenderError = "";
        state.templateCopied = false;
      },
      onSubmitRender: (id) => handleRenderTemplate(id),
      onSendToChat: (text) => handleSendTemplateToChat(text),
      onCopyPrompt: (text) => handleCopyTemplatePrompt(text),
      onOpenInFactories: () => handleOpenTemplateInFactories(),
      onDraftRun: healthHasFeature("run_start") ? draftTemplateRun : null,
      onOpenShowMore: (opener) => openShowMoreDialog(opener),
    });
  } else if (name === "sessions") {
    updatePageChrome("Sessions", "Sessions");
    renderSessions(host, {
      loading: state.sessionsLoading,
      error: state.sessionsError,
      data: state.sessionsData,
      folderQuery: state.sessionsFolder,
      selectedId: state.sessionsSelectedId,
      detailLoading: state.sessionsDetailLoading,
      detailError: state.sessionsDetailError,
      detailData: state.sessionsDetailData,
      endingId: state.sessionsEndingId,
      resumingId: state.sessionsResumingId,
      actionError: state.sessionsActionError,
      actionNotice: state.sessionsActionNotice,
      resumeResultById: state.sessionsResumeById,
      onFolderChange: (val) => {
        state.sessionsFolder = val;
      },
      onFolderSubmit: (val) => {
        state.sessionsFolder = String(val || "").trim();
        state.sessionsSelectedId = "";
        state.sessionsDetailData = null;
        state.sessionsDetailError = "";
        state.sessionsActionError = "";
        state.sessionsActionNotice = "";
        loadSessions({ folder: state.sessionsFolder });
      },
      onRefresh: () => loadSessions({ folder: state.sessionsFolder }),
      onSelectSession: (id, folder) => selectSession(id, folder),
      onEndSession: (id, folder) => handleEndSession(id, folder),
      onResumeSession: (id, folder) => handleResumeSession(id, folder),
      onRetry: () => loadSessions({ folder: state.sessionsFolder }),
    });
  } else if (name === "factories") {
    updatePageChrome("Build", "Build");
    renderFactories(host, {
      uiLevel: state.level,
      workLevel: workLevelSupported() ? state.workLevel : null,
      loading: state.factoriesLoading,
      error: state.factoriesError,
      data: state.factoriesData,
      projects: state.projects || [],
      proofsLoading: state.proofsLoading,
      proofsUnavailable: state.proofsUnavailable,
      proofsError: state.proofsError,
      proofsData: state.proofsData,
      machine: state.factoriesMachine,
      activeTab: state.factoriesActiveTab,
      watchFactoryName: state.factoriesWatchName,
      watchFactoryFolder: state.factoriesWatchFolder,
      plannerRoutes: state.factoriesPlannerRoutes,
      importDrawer: state.factoriesImport,
      actionErrorsByName: state.factoriesActionErrorsByName,
      wizard: state.factoriesWizard,
      graphName: state.factoryGraphName,
      graphLoading: state.factoryGraphLoading,
      graphError: state.factoryGraphError,
      graphData: state.factoryGraphData,
      graphZoom: state.factoryGraphZoom,
      selectedNodeId: state.factorySelectedNodeId,
      runPanelName: params.batch ? undefined : state.factoryRunState?.name,
      runState: state.factoryRunState,
      levelPanelName: state.factoryLevelPanelName,
      levelState: state.factoryLevelState,
      confirmDeleteName: state.factoryConfirmDeleteName,
      deletingName: state.factoryDeletingName,
      onSelectTab: (tab) => {
        if (tab !== "watch") stopWatch();
        state.factoriesWatchName = state.factoriesWatchFolder = "";
        if (tab !== "factories") cancelFactoryWizardRead();
        state.factoriesActiveTab = tab;
        if (tab === "proofs") loadProofs({ silent: Boolean(state.proofsData) });
        renderCurrentRoute();
      },
      onWatchFactory: (factory) => {
        if (!factory?.name || factory.machine || !factory.folder) return;
        state.factoriesActiveTab = "watch";
        state.factoriesWatchName = factory.name;
        state.factoriesWatchFolder = factory.folder;
        cancelFactoryWizardRead();
        state.factoriesWizard.open = false;
        renderCurrentRoute();
      },
      onWatchTerminal: (cwd, command = "") => {
        window.location.hash = "#/terminal";
        launchTerminalSession("shell", { cwd, command });
      },
      onRetry: () => loadFactories(),
      onMachineChange: (nextMachine) => {
        if (nextMachine === state.factoriesMachine) return;
        state.factoriesWatchName = state.factoriesWatchFolder = "";
        state.factoriesMachine = nextMachine;
        state.factoriesData = { machines: state.factoriesData?.machines, factories: [] };
        state.factoryRunState = null;
        state.factoryLevelPanelName = "";
        state.factoryConfirmDeleteName = "";
        state.factoryGraphName = "";
        state.factoryGraphData = null;
        loadFactories();
      },
      onToggleImport: () => {
        state.factoriesActiveTab = "factories";
        state.factoriesImport.open = !state.factoriesImport.open;
        state.factoriesImport.error = "";
        renderCurrentRoute();
      },
      onImportField: (field, value) => {
        state.factoriesImport[field] = value;
        state.factoriesImport.error = "";
      },
      onPickImportFolder: (folder) => {
        state.factoriesImport.folder = folder;
        state.factoriesImport.error = "";
        renderCurrentRoute();
      },
      onSubmitImport: () => submitFactoryImport(),
      onRetryProofs: () => loadProofs(),
      onToggleWizard: () => {
        state.factoriesActiveTab = "factories";
        cancelFactoryWizardRead();
        state.factoriesWizard.open = !state.factoriesWizard.open;
        if (state.factoriesWizard.open && state.factoriesWizard.step >= 5) {
          resetFactoryWizard(true);
        }
        renderCurrentRoute();
      },
      onOpenWizard: () => {
        state.factoriesActiveTab = "factories";
        resetFactoryWizard(true);
        renderCurrentRoute();
      },
      onCloseWizard: () => {
        cancelFactoryWizardRead();
        state.factoriesWizard.open = false;
        renderCurrentRoute();
      },
      onWizardField: (field, value) => {
        const w = state.factoriesWizard;
        if (field === "folder" && value !== w.folder) {
          resetFactoryWizard(true);
          state.factoriesWizard.folder = value;
          if (w.lookResult || w.lookError || w.lookLoading) renderCurrentRoute();
          return;
        }
        const preparing = w.prepareLoading;
        if (preparing) cancelFactoryWizardRead();
        w[field] = value;
        if (
          preparing ||
          (field === "checkCommand" && w.step === 2) ||
          field === "trustConfirmed" ||
          field === "level" ||
          field === "plannerModel" ||
          field === "proofRequireArtifacts" ||
          field === "proofFreshVerifier"
        ) {
          renderCurrentRoute();
        }
      },
      onPrepareCreatedList: (recipe) => {
        const row = localFactory(recipe.name);
        if (state.factoriesWizard.confirmResult?.recipe !== recipe || !row?.batch_supported ||
            row.effective_level !== "autonomous" || factoryTarget(row) !== factoryTarget(recipe)) return;
        state.factoriesWizard.open = false;
        state.factoryGraphName = "";
        openFactoryTasks(recipe.name, "", true, true);
      },
      onPickWizardFolder: (folder) => {
        if (state.factoriesWizard.folder !== folder) resetFactoryWizard(true);
        state.factoriesWizard.folder = folder;
        state.factoriesWizard.lookError = "";
        renderCurrentRoute();
      },
      onWizardStep: (step) => {
        cancelFactoryWizardRead();
        if (step === 2 && !state.factoriesWizard.name && state.factoriesWizard.folder) {
          state.factoriesWizard.name = defaultFactoryNameFromFolder(state.factoriesWizard.folder);
        }
        state.factoriesWizard.step = step;
        renderCurrentRoute();
      },
      onWizardBack: () => {
        if (state.factoriesWizard.confirmLoading) return;
        state.factoriesWizard.prepareResult = null;
        state.factoriesWizard.trustConfirmed = false;
        state.factoriesWizard.confirmName = "";
        state.factoriesWizard.step = 3;
        state.factoriesWizard.confirmError = "";
        state.factoriesWizard.confirmErrorCode = "";
        state.factoriesWizard.confirmFailedCommand = "";
        state.factoriesWizard.confirmOutputTail = "";
        renderCurrentRoute();
      },
      onLook: (folder) => handleFactoryLook(folder),
      onPlan: () => handleFactoryPlan(),
      onPrepare: () => handleFactoryPrepare(),
      onConfirm: () => handleFactoryConfirm(),
      onOpenGraph: (factoryName) => openFactoryGraph(factoryName),
      onCloseGraph: () => {
        state.factoryGraphName = "";
        state.factoryGraphData = null;
        state.factoryGraphError = "";
        state.factorySelectedNodeId = "";
        renderCurrentRoute();
      },
      onZoomChange: (delta) => {
        const next = Math.max(0.6, Math.min(2.0, +(state.factoryGraphZoom + delta).toFixed(2)));
        state.factoryGraphZoom = next;
        renderCurrentRoute();
      },
      onZoomReset: () => {
        state.factoryGraphZoom = 1;
        renderCurrentRoute();
      },
      onSelectNode: (nodeId) => {
        state.factorySelectedNodeId = nodeId;
        renderCurrentRoute();
      },
      onToggleRunPanel: (name) => {
        if (state.factoryRunState?.name !== name) return openFactoryTasks(name);
        state.factoryRunState = null;
        renderCurrentRoute();
      },
      onRunField: (run, field, value) => {
        if (run !== state.factoryRunState || run.loading) return;
        // The daemon ignores only outer whitespace when matching a claim.
        const sameTask = field === "task" && run.task.trim() === value.trim();
        const redraw = !sameTask && (field === "dryRun" || run.result || run.error);
        run[field] = value;
        if (!sameTask && !run.changed) {
          run.result = null;
          run.error = run.conflict = "";
        }
        if (redraw) renderKeepingFocus();
      },
      onRefreshTasks: refreshFactoryTasks,
      onListPolicyChange: loadWorkLevel,
      onReviewChange: reviewFactoryChange,
      onSubmitRun: handleFactoryRun,
      onToggleLevelPanel: (factory) => {
        if (state.factoryLevelPanelName === factory.name) {
          state.factoryLevelPanelName = "";
        } else {
          const lim = factory.limits || {};
          state.factoryLevelPanelName = factory.name;
          state.factoryLevelState = {
            choice: factory.level || "guarded",
            minutesPerRun: lim.minutes_per_run || 20,
            runsAtOnce: lim.runs_at_once || 1,
            runsPerDay: lim.runs_per_day || 5,
            confirmDialogOpen: false,
            confirmName: "",
            saving: false,
            error: "",
            errorCommand: "",
          };
        }
        renderCurrentRoute();
      },
      onCloseLevelPanel: () => {
        state.factoryLevelPanelName = "";
        renderCurrentRoute();
      },
      onSelectLevelOption: (opt) => {
        state.factoryLevelState.choice = opt;
        state.factoryLevelState.confirmDialogOpen = false;
        state.factoryLevelState.confirmName = "";
        state.factoryLevelState.error = "";
        state.factoryLevelState.errorCommand = "";
        renderCurrentRoute();
      },
      onLevelField: (field, value) => {
        state.factoryLevelState[field] = value;
        if (field === "confirmName") {
          const btn = $("factory-autonomous-submit-btn");
          if (btn) {
            btn.disabled =
              String(value || "").trim() !== state.factoryLevelPanelName ||
              Boolean(state.factoryLevelState.saving);
          }
        }
      },
      onOpenAutonomousConfirm: () => {
        state.factoryLevelState.confirmDialogOpen = true;
        state.factoryLevelState.confirmName = "";
        state.factoryLevelState.error = "";
        renderCurrentRoute();
      },
      onSubmitLevel: (factory) => handleFactoryLevelSubmit(factory),
      onAskDelete: (factoryName) => {
        state.factoryConfirmDeleteName = factoryName;
        renderCurrentRoute();
      },
      onCancelDelete: () => {
        state.factoryConfirmDeleteName = "";
        renderCurrentRoute();
      },
      onDeleteFactory: (factoryName) => handleFactoryDelete(factoryName),
      makersLoading: state.makersLoading,
      makersError: state.makersError,
      makersUnavailable: state.makersUnavailable,
      makersData: state.makersData,
      makerSkillForm: state.makerSkillForm,
      makerMcpForm: state.makerMcpForm,
      onRetryMakers: () => loadMakers(),
      onMakerSkillField: (field, value) => {
        state.makerSkillForm[field] = value;
        if (state.makerSkillForm.error) {
          state.makerSkillForm.error = "";
          renderCurrentRoute();
        }
      },
      onSubmitMakerSkill: () => handleMakerSkillSubmit(),
      onMakerMcpField: (field, value) => {
        state.makerMcpForm[field] = value;
        if (field === "commandApproved" || state.makerMcpForm.error) {
          state.makerMcpForm.error = "";
          renderCurrentRoute();
        }
      },
      onSubmitMakerMcp: () => handleMakerMcpSubmit(),
    });
  } else if (name === "computer") {
    updatePageChrome("This computer", "This computer");
    renderComputer(host, {
      loading: state.computerLoading,
      refreshing: state.computerRefreshing,
      error: state.computerError,
      hardware: state.hardware,
      doctor: state.doctor,
      servers: state.servers,
      onCheckAgain: () => loadComputer({ fresh: true }),
    });
  } else if (name === "agents") {
    updatePageChrome("Agents", "Agents");
    renderAgents(host, {
      quickAgent: healthHasFeature("chat_schedule") ? quickAgent : null,
      desktop: desktopChatHere(),
      params: state.route.params,
      updated: ({dots,agent_settings}) => {
        keepAgents(askAgents(), agent_settings, dots);
        drawList();
      },
      onChat: startAgentChat,
    });
  } else if (name === "library") {
    updatePageChrome("Library", "Library");
    renderLibrary(host, { params:state.route.params, current:state.chatDotId, onOpen:openChatThread });
  } else if (name === "usage") {
    updatePageChrome("Usage", "Usage");
    renderUsage(host, { params:state.route.params });
  } else if (name === "connections") {
    updatePageChrome("Tools", "Tools");
    renderConnections(host);
  } else if (name === "market") {
    updatePageChrome("Skills", "Skills");
    renderMarket(host, {
      openPlugin: openPluginSettings,
      openKit: (id) => {
        state.pluginsTab = "kits";
        state.pluginsSearch = "";
        state.expandedKitIds.add(id);
        window.location.hash = "#/plugins?tab=kits";
      },
    });
  } else if (name === "models") {
    updatePageChrome("Models", "Models");
    renderModels(host, {
      fromSetup: params.from === "setup",
      back: pendingReturn() ? null : state.modelsReturn,
      onUseModel: useModelInChat,
      onPluginSetup: (ids, selected) => {
        state.pluginsTab = "plugins";
        state.pluginsSearch = "";
        state.transferredPlugins = { ids, selected };
        state.expandedPluginIds.add(selected);
        window.location.hash = "#/plugins";
      },
      onLibraryChange: (models) => { state.models = models; },
      loading: state.modelsLoading,
      error: state.modelsError,
      hardware: state.hardware,
      recommendation: state.recommendation,
      models: state.models,
      piSignIn: healthHasFeature("pi_chat_signin"),
      openRouterModels: healthHasFeature("openrouter_models"),
      providerPresets: state.health?.provider_presets,
      activeTab: params.tab || "routing",
      signIn: params.sign_in,
      onSignIn: () => {
        params.sign_in = "";
        history.replaceState(null, "", "#/models" + (params.from === "setup" ? "?from=setup" : ""));
      },
      repair: params.repair,
      onRepair: () => {
        params.repair = "";
        history.replaceState(null, "", "#/models");
      },
      onRetry: () => loadModels({ fresh: true }),
    });
  } else if (name === "packs") {
    updatePageChrome("Packs", "Packs");
    renderPacks(host, {
      loading: state.packsLoading,
      error: state.packsError,
      packsData: state.packsData,
      expandedPackIds: state.expandedPackIds,
      plansById: state.packPlansById,
      planLoadingById: state.packPlanLoadingById,
      planErrorsById: state.packPlanErrorsById,
      withoutLocalModelById: state.packWithoutLocalModelById,
      activeJob: state.packActiveJob,
      stoppingJob: state.packStoppingJob,
      jobError: state.packJobError,
      startingPackId: state.packStartingId,
      confirmingRemoveId: state.packConfirmingRemoveId,
      removingPackId: state.packRemovingId,
      actionErrorsById: state.packActionErrorsById,
      removeResultsById: state.packRemoveResultsById,
      onTogglePack: (packId, isOpen) => handleTogglePack(packId, isOpen),
      onToggleWithoutLocalModel: (packId, withoutLocal) =>
        handleTogglePackWithoutLocalModel(packId, withoutLocal),
      onStartSetup: (packId, opts) => handleStartPackSetup(packId, opts),
      onStopJob: (jobId) => handleStopPackJob(jobId),
      onDismissJob: () => handleDismissPackJob(),
      onRequestRemove: (packId) => {
        state.packConfirmingRemoveId = packId;
        state.packActionErrorsById = { ...state.packActionErrorsById, [packId]: "" };
        renderCurrentRoute();
      },
      onCancelRemove: () => {
        state.packConfirmingRemoveId = "";
        renderCurrentRoute();
      },
      onConfirmRemove: (packId) => handleRemovePack(packId),
      onDismissRemoveResult: (packId) => {
        const next = { ...state.packRemoveResultsById };
        delete next[packId];
        state.packRemoveResultsById = next;
        renderCurrentRoute();
      },
      onRetryPlan: (packId) => loadPackPlan(packId),
      onRetry: () => loadPacks(),
    });
  } else if (name === "machines") {
    updatePageChrome("Computers", "Computers");
    if (params.open) {
      state.route.params = {};
      history.replaceState(null, "", "#/machines");
      askToOpen(params.open);
    }
    renderMachines(host, {
      loading: state.machinesLoading,
      error: state.machinesError,
      data: state.machinesData,
      checkingNames: state.checkingMachines,
      checkErrors: state.machineCheckErrors,
      canAdd: healthHasFeature("computers"),
      onCheckMachine: (machineName) => handleCheckMachine(machineName),
      onRetry: () => loadMachines({ fresh: true }),
      onRedraw: () => renderCurrentRoute(),
    });
  } else if (name === "plugins") {
    updatePageChrome("Connectors", "Tools");
    // Remember ordinary browsing in this tab without filtering a direct setup link.
    const catalogFilters = params.section === "connectors" ? viewState("connectors") : null;
    renderPlugins(host, {
      catalogFilters,
      app: params.app || "",
      fromSetup: params.from === "setup",
      loading: state.pluginsLoading,
      kitsLoading: state.kitsLoading,
      error: state.pluginsError,
      pluginsData: state.pluginsData,
      kitsData: state.kitsData,
      activeTab: state.pluginsTab,
      searchQuery: catalogFilters?.query ?? state.pluginsSearch,
      openServers: params.from === "servers",
      transferredPlugins: state.transferredPlugins,
      canUseAccounts: healthHasFeature("account_hub"),
      canConnect: healthHasFeature("plugin_connect"),
      projectSharing: healthHasFeature("plugin_project_access"),
      desktopReview: healthHasFeature("desktop_review"),
      firstSetup: healthHasFeature("first_plugin_setup"),
      onProjectsChanged: () => loadPlugins({ fresh: true, silent: true }),
      onRedraw: () => renderCurrentRoute(),
      expandedPluginIds: state.expandedPluginIds,
      expandedKitIds: state.expandedKitIds,
      pluginFormOpenIds: state.pluginFormOpenIds,
      pluginEditAccountId: state.pluginEditAccountId,
      pluginFormDrafts: state.pluginFormDrafts,
      pluginFormSavingKey: state.pluginFormSavingKey,
      pluginFormErrors: state.pluginFormErrors,
      pluginAccountNotice: state.pluginAccountNotice,
      pluginTestResults: state.pluginTestResults,
      pluginConfirmDeleteId: state.pluginConfirmDeleteId,
      pluginDeletingAccountId: state.pluginDeletingAccountId,
      pluginTogglingHarnessId: state.pluginTogglingHarnessId,
      pluginAccountActionErrors: state.pluginAccountActionErrors,
      onTogglePlugin: (id, isOpen) => {
        const wasOpen = state.expandedPluginIds.has(id);
        if (wasOpen === isOpen) return;
        if (isOpen) state.expandedPluginIds.add(id);
        else state.expandedPluginIds.delete(id);
        renderCurrentRoute();
      },
      onOpenAddAccount: (plugin) => handleOpenAddPluginAccount(plugin),
      onCloseAccountForm: (formKey) => handleClosePluginAccountForm(formKey),
      onOpenEditAccount: (plugin, account) => handleOpenEditPluginAccount(plugin, account),
      onChangeAccountDraft: (formKey, draft) => {
        state.pluginFormDrafts = { ...state.pluginFormDrafts, [formKey]: draft };
      },
      onSubmitAccountForm: (formKey, payload) => handleSubmitPluginAccountForm(formKey, payload),
      onTestPluginAccount: handleTestPluginAccount,
      onInstallAdapter: handleInstallAdapter,
      onChooseBrowser: handleBrowserChoice,
      onToggleAccountHarness: (account, harnessId, enabled) =>
        handleTogglePluginAccountHarness(account, harnessId, enabled),
      onRequestDeleteAccount: (accountId) => {
        state.pluginConfirmDeleteId = accountId;
        state.pluginAccountActionErrors = { ...state.pluginAccountActionErrors, [accountId]: "" };
        renderCurrentRoute();
      },
      onCancelDeleteAccount: () => {
        state.pluginConfirmDeleteId = "";
        renderCurrentRoute();
      },
      onConfirmDeleteAccount: (accountId) => handleDeletePluginAccount(accountId),
      onToggleKit: (id, isOpen) => {
        if (isOpen) state.expandedKitIds.add(id);
        else state.expandedKitIds.delete(id);
      },
      onTabChange: (tab) => {
        state.pluginsTab = tab;
        renderCurrentRoute();
        if (tab === "kits" && !state.kitsData && !state.kitsLoading) {
          loadKits({ fresh: false });
        }
      },
      onSearchChange: (val) => {
        if (catalogFilters) catalogFilters.query = val;
        else state.pluginsSearch = val;
        renderCurrentRoute();
      },
      onRetry: () => {
        if (state.pluginsTab === "kits") return loadKits({ fresh: true });
        return loadPlugins({ fresh: true });
      },
      ...customMcpSectionProps(),
    });
    requestAnimationFrame(focusPluginSettings);
  } else if (name === "terminal") {
    updatePageChrome("Terminal", "Terminal");
    drawTerminal(host);
  } else if (name === "settings") {
    updatePageChrome("Settings", "Settings");
    renderSettings(host, {
      checks: offlineCheckProps(),
      onSettingsGuide: openSettingsGuide,
      level: state.level,
      themeChoice: document.documentElement.dataset.themeChoice || "system",
      authEnforced: state.authEnforced,
      signedIn: hasToken(),
      health: state.health,
      routeLoading: state.routeLoading,
      routeSaving: state.routeSaving,
      routeError: state.routeError,
      routeSavedMessage: state.routeSavedMessage,
      route: state.workbenchRoute,
      routePickSaving: state.routePickSaving,
      onChangeFirstPick: (id) => saveFirstPick(id),
      modelOrder: modelOrderViewProps(),
      lanesLoading: state.lanesLoading,
      lanesError: state.lanesError,
      lanesData: state.lanesData,
      lanesUnavailable: state.lanesUnavailable,
      expandedLaneIds: state.expandedLaneIds,
      updateStatusLoading: state.updateStatusLoading,
      updateStatusData: state.updateStatusData,
      updateStatusUnavailable: state.updateStatusUnavailable,
      onToggleLane: (id, isOpen) => {
        if (isOpen) state.expandedLaneIds.add(id);
        else state.expandedLaneIds.delete(id);
      },
      onLevelChange: (nextLevel) => setLevel(nextLevel, { persist: true }),
      onThemeChange: (choice) => applyTheme(choice),
      onSignOut: () => performSignOut(),
      onChangePolicy: (policy) => saveWorkbenchRoute(policy),
      onRetryRoute: () => loadSettings({ force: true }),
      workLevel: {
        ...workLevelViewProps(),
        onAskLower: (id) => {
          state.workLevelConfirmId = id;
          state.workLevelNotice = "";
          state.workLevelActionError = "";
          state.workLevelActionCommand = "";
          renderCurrentRoute();
        },
        onCancelLower: () => {
          state.workLevelConfirmId = "";
          renderCurrentRoute();
        },
        onConfirmLower: (id) => handleSetWorkLevel(id),
        onRetry: () => loadWorkLevel(),
      },
      phonePair: phonePairViewProps(),
      harnessSettings: harnessSettingsViewProps(),
      onRepaired: checkHealthVersion,
    });
    ensurePhonePairTimers();
    // Jump to the panel that was asked for once the page has settled, so later renders keep the position.
    const settingsSettled =
      !state.routeLoading && !state.lanesLoading && !state.workLevelLoading && !state.modelOrderLoading;
    const anchor = state.pendingSettingsAnchor;
    if ([WORK_LEVEL_PANEL, HEALTH_CHECKS_PANEL, "settings-messaging-panel"].includes(anchor) && settingsSettled) {
      state.pendingSettingsAnchor = "";
      window.requestAnimationFrame(() => scrollToSettingsPanel(anchor, { smooth: false }));
    }
  }

  applyLevelVisibility(host, state.level);
  if (name === "settings") restoreSettingsFocus(host, keptSettingsFocus);
  else state.settingsFocus = null;

  if (moveFocus) {
    focusHeading(host);
    if (viewHost) viewHost.scrollTop = 0;
  } else {
    if (viewHost) viewHost.scrollTop = prevHostScroll;
  }
  if (name === "chat") placeConversation(moveFocus);
  if (name === "models" && params.focus === "images") {
    const images = host.querySelector("#models-images");
    if (images) {
      // Inventory and account rows arrive asynchronously. Keep the requested
      // controls first so they stay visible while the rest of the page settles.
      images.parentElement.prepend(images);
      images.open = true;
      if (moveFocus) images.querySelector("summary").focus({ preventScroll: true });
    }
  }
  // Follow a Today link once, when its panel exists. Never steal focus again on refresh.
  if (name === "factories" && params.focus === "proofs" && !state.proofsLoading && !state.factoriesLoading) {
    const ledger = $("factory-proof-ledger");
    if (ledger && (state.proofsData || state.proofsUnavailable || state.proofsError)) {
      const card = params.proof && [...ledger.querySelectorAll("details[data-proof-id]")]
        .find(item => item.dataset.proofId === params.proof);
      if (card) {
        if (card.hidden) ledger.querySelector('[data-proof-filter="all"]')?.click();
        card.open = true;
      }
      const target = card ? card.querySelector("summary") : ledger;
      target.tabIndex = card ? 0 : -1;
      target.focus({ preventScroll: true });
      target.scrollIntoView({ block: "start" });
      delete params.focus;
    }
  }
  if (name === "routines" && params.routine && !state.routinesLoading && state.routinesData) {
    const card = [...host.querySelectorAll("[data-routine-id]")]
      .find(item => item.dataset.routineId === params.routine);
    if (card) {
      const button = card.querySelector(".routine-row-toggle");
      button?.focus({ preventScroll: true });
      card.scrollIntoView({ block: "center" });
      delete params.routine;
    }
  }
}

function focusById(id) {
  const node = id ? $(id) : null;
  if (node && typeof node.focus === "function") node.focus();
}

// True when focus is inside the element with this id: the person is using that form right now.
function focusIsInside(id) {
  const box = $(id);
  const active = document.activeElement;
  return Boolean(box && active && active !== document.body && box.contains(active));
}

// Renders the current view again and puts focus (and the caret) back on the control that had it.
function renderKeepingFocus() {
  const host = $("main-content");
  const setupOpen = $("chat-welcome")?.querySelector(".chat-setup-more")?.open;
  const active = document.activeElement;
  const selectId = active?.closest?.(".custom-select")?.querySelector("select")?.id;
  const activeId = selectId || active?.id || "";
  const onHeading = Boolean(active && active.tagName === "H1" && host && host.contains(active));
  const selStart = active && typeof active.selectionStart === "number" ? active.selectionStart : null;
  const selEnd = active && typeof active.selectionEnd === "number" ? active.selectionEnd : null;
  const innerScroll = active && typeof active.scrollTop === "number" ? active.scrollTop : 0;
  renderCurrentRoute();
  if (setupOpen) {
    const setup = $("chat-welcome")?.querySelector(".chat-setup-more");
    if (setup) setup.open = true;
  }
  if (onHeading) {
    focusHeading(host);
    return;
  }
  if (!activeId) return;
  const field = $(activeId);
  const next = selectId ? field?.closest(".custom-select")?.querySelector(".custom-select-trigger") : field;
  if (!next || next === document.activeElement || typeof next.focus !== "function") return;
  next.focus({ preventScroll: true });
  if (selStart !== null && selEnd !== null && typeof next.setSelectionRange === "function") {
    try {
      next.setSelectionRange(selStart, selEnd, active.selectionDirection);
    } catch (_err) {
      // Some controls have no caret to restore.
    }
  }
  if (innerScroll) next.scrollTop = innerScroll;
}

async function loadRuns({ silent = false } = {}) {
  if (state.needsSignIn) return;
  if (!silent) {
    state.runsLoading = true;
    state.runsError = "";
    if (state.route.name === "runs") renderCurrentRoute();
  }
  try {
    const data = await fetchRuns("all", 100, state.runsMachine);
    state.runsData = data;
    state.runsError = "";
  } catch (err) {
    if (err && err.unauthorized) return;
    state.runsError = err && err.message ? err.message : "Could not load runs.";
  } finally {
    state.runsLoading = false;
    if (!state.needsSignIn) {
      if (state.route.name === "runs") {
        // Fresh data in the background does not redraw the page under a form that is in use:
        // an open list of choices would close and a press could be lost. The next draw shows it.
        if (!$("template-picker") && !(silent && focusIsInside("new-run-panel"))) renderKeepingFocus();
      } else if (state.route.name === "chat") {
        patchChatAttentionStrip(state.runsData);
      }
    }
  }
}

// --- New run form (Runs view) ---

// Reads the folders a run may start in and the agents it can use, from the run route.
async function loadNewRunChoices() {
  const nr = state.newRun;
  if (state.needsSignIn || nr.loading) return;
  const before = nr.route ? JSON.stringify(nr.route) : "";
  nr.loading = true;
  nr.loadError = "";
  if (!before && state.route.name === "runs") renderKeepingFocus();
  try {
    nr.route = await fetchWorkbenchRoute();
  } catch (err) {
    if (err && err.unauthorized) {
      nr.loading = false;
      return;
    }
    nr.loadError = serverSentence(err, "Could not load the folders a run can start in.");
  } finally {
    nr.loading = false;
  }
  if (state.needsSignIn || state.route.name !== "runs" || !nr.open) return;
  // A form that is already showing is redrawn only when the choices changed.
  if (before && (nr.loadError || JSON.stringify(nr.route) === before)) return;
  renderKeepingFocus();
  // The form was not there yet when it was opened: now its first field takes focus.
  const active = document.activeElement;
  if (!active || active === document.body || active.id === "new-run-panel") {
    focusById($("new-run-folder") ? "new-run-folder" : "new-run-panel");
  }
}

function openNewRun() {
  const nr = state.newRun;
  nr.open = true;
  nr.error = "";
  nr.errorField = "";
  nr.notice = "";
  renderCurrentRoute();
  focusById($("new-run-folder") ? "new-run-folder" : "new-run-panel");
  // Read again each time the form opens: folders and the first pick can change while Eva runs.
  loadNewRunChoices();
}

function closeNewRun() {
  const nr = state.newRun;
  if (nr.busy) return;
  nr.open = false;
  nr.error = "";
  nr.errorField = "";
  renderCurrentRoute();
  focusById("new-run-open");
}

// Keeps what the person chose or typed. The form is not redrawn for it: the controls already show it.
function changeNewRun(field, value) {
  const nr = state.newRun;
  if (!["folder", "subfolder", "task", "mode", "profile"].includes(field)) return;
  nr[field] = value;
}

async function submitNewRun() {
  const nr = state.newRun;
  if (nr.busy || state.needsSignIn || !nr.route) return;
  const folders = runFolderChoices(nr.route).filter((f) => f.usable);
  const folder = folders.find((f) => f.path === nr.folder) || folders[0];
  const agents = runAgentChoices(nr.route);
  const agent = agents.find((a) => a.id === nr.profile) || agents.find((a) => a.isPick) || agents[0];
  if (!folder || !agent) return;
  const fail = (field, message, focusId) => {
    nr.error = message;
    nr.errorField = field;
    renderCurrentRoute();
    focusById(focusId);
    announce(message);
  };
  if (folder.kind === "new" && !String(nr.subfolder || "").trim()) {
    return fail("subfolder", "Name the new folder first.", "new-run-subfolder");
  }
  const subProblem = checkSubfolder(nr.subfolder);
  if (subProblem) return fail("subfolder", subProblem, "new-run-subfolder");
  const task = String(nr.task || "").trim();
  if (!task) return fail("task", "Say what you want done first.", "new-run-task");
  const workflow = RUN_MODES.some((m) => m.id === nr.mode) ? nr.mode : RUN_MODES[0].id;

  nr.busy = true;
  nr.error = "";
  nr.errorField = "";
  renderKeepingFocus();
  let started = false;
  try {
    await startRun({
      dotId: RUNS_DOT_ID,
      repo: buildRunRepo(folder, nr.subfolder),
      profile: agent.id,
      workflow,
      task,
    });
    started = true;
    nr.open = false;
    nr.task = "";
    nr.subfolder = "";
    nr.notice = "Eva started the run in " + folder.name + ". It shows up in the list below in a moment.";
  } catch (err) {
    if (err && err.unauthorized) {
      nr.busy = false;
      return;
    }
    nr.error = serverSentence(err, "Could not start the run.");
  } finally {
    nr.busy = false;
  }
  if (state.needsSignIn) return;
  if (state.route.name === "runs") {
    renderCurrentRoute();
    focusById(started ? "new-run-open" : "new-run-start");
  }
  announce(started ? nr.notice : nr.error);
  if (started) {
    // The run takes a moment to register with the Workbench: look now, and once more shortly after.
    loadRuns({ silent: true });
    window.setTimeout(() => {
      if (!state.needsSignIn && state.route.name === "runs") loadRuns({ silent: true });
    }, 3000);
  }
}

// --- Reply box (run detail) ---

// The reply being written for a run; a different run starts with an empty box.
function runReplyFor(runId) {
  if (state.runReply.runId !== runId) {
    const kept = state.runReply;
    state.runReply = {
      ...runReplyDefaults(),
      runId,
      sentRunId: kept.sentRunId,
      sentUpdatedAt: kept.sentUpdatedAt,
      sentAt: kept.sentAt,
      sentExecute: kept.sentExecute,
    };
  }
  return state.runReply;
}

function replyTextProblem(reply) {
  if (String(reply.text || "").trim()) return false;
  reply.error = "Write your reply first.";
  reply.errorField = "text";
  reply.confirming = false;
  renderCurrentRoute();
  focusById("run-reply-text");
  announce(reply.error);
  return true;
}

// Compare the visible prompt even on older hosts or two updates in the same clock tick.
function replyRequestKey(run) {
  if (!runWantsReply(run)) return "";
  return JSON.stringify([run.id, run.machine, run.reply_revision, run.status, run.stage?.id,
    run.updated_at, run.needs, run.plan, run.questions]);
}

function canAnswerRun(runId, requestKey) {
  const run = state.detailRun;
  return !state.needsSignIn && !state.detailError && !state.detailLoading &&
    !(state.runReply.runId === runId && state.runReply.receipt === "missing") &&
    state.route.name === "run-detail" && state.route.params.id === runId &&
    state.detailId === runId && run?.id === runId && !run.machine &&
    healthHasFeature("run_reply") && Boolean(requestKey) && requestKey === replyRequestKey(run) &&
    !replyStillOnItsWay(run, state.runReply);
}

function askRunReplyExecute(runId, requestKey) {
  if (!canAnswerRun(runId, requestKey)) return;
  const reply = runReplyFor(runId);
  if (reply.busy || replyTextProblem(reply)) return;
  reply.error = "";
  reply.errorField = "";
  reply.confirming = true;
  renderCurrentRoute();
  focusById("run-reply-confirm");
}

async function sendRunReply(runId, requestKey, execute) {
  if (!canAnswerRun(runId, requestKey)) return;
  const reply = runReplyFor(runId);
  if (reply.busy || reply.confirming !== Boolean(execute) || replyTextProblem(reply)) return;
  const run = state.detailId === runId ? state.detailRun : null;
  reply.busy = true;
  reply.error = "";
  reply.errorField = "";
  reply.receipt = "";
  renderKeepingFocus();
  let sent = false;
  let recheck = false;
  // Aborting only stops the browser's wait. The worker may have accepted the reply.
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 45000);
  try {
    const receipt = await replyToRun(runId, String(reply.text).trim(), {
      execute: Boolean(execute), dotId: RUNS_DOT_ID, revision: run?.reply_revision || undefined,
      signal: controller.signal,
    });
    if (receipt?.ok !== true || receipt.run_id !== runId || receipt.execute !== Boolean(execute)) {
      throw new Error("Missing reply receipt");
    }
    sent = true;
    reply.text = "";
    reply.changed = false;
    reply.sentRunId = runId;
    reply.sentUpdatedAt = (run && run.updated_at) || "";
    reply.sentAt = Date.now();
    reply.sentExecute = Boolean(execute);
  } catch (err) {
    if (err && err.unauthorized) {
      reply.busy = false;
      return;
    }
    const uncertain = !err?.status || err.status === 408 || err.code === "reply_unconfirmed" ||
      err.code === "wb_timeout" || (err.status >= 500 && !["wb_unavailable", "wb_failed"].includes(err.code));
    if (uncertain) reply.receipt = "missing";
    reply.error = uncertain
      ? "Your reply may have reached the worker. Check the latest activity before you decide whether to reply again."
      : serverSentence(err, "Could not send your reply.");
    recheck = err?.code === "request_changed" || err?.code === "not_waiting";
    if (recheck) reply.changed = true;
  } finally {
    clearTimeout(timeout);
    reply.busy = false;
    reply.confirming = false;
  }
  if (state.needsSignIn) return;
  const onPage = state.route.name === "run-detail" && state.route.params.id === runId;
  if (onPage) {
    renderCurrentRoute();
    if (sent) focusHeading($("main-content"));
    else if (reply.receipt === "missing") focusById("run-reply-check");
    else focusById(execute ? "run-reply-do" : "run-reply-send");
  }
  announce(
    sent
      ? execute
        ? "Reply sent. The agent was asked to make the changes."
        : "Reply sent. Check the run for progress."
      : reply.error,
  );
  if (onPage && (sent || recheck)) loadRunDetail(runId, { silent: true, force: true });
}

async function loadRunDetail(id, { silent = false, force = false } = {}) {
  if (state.needsSignIn || !id) return;
  if (silent && !force && state.detailRequest?.id === id) return;
  state.detailRequest?.controller.abort();
  const controller = new AbortController();
  const request = { id, controller };
  // Only a deliberate read started after a lost receipt can unlock the form.
  const checking = !silent && state.runReply.runId === id && state.runReply.receipt === "missing";
  state.detailRequest = request;
  if (!silent) {
    state.detailLoading = true;
    state.detailError = "";
    if (state.detailId !== id) {
      state.detailRun = null;
      state.detailId = id;
    }
    renderCurrentRoute();
  }
  const timeout = setTimeout(() => controller.abort(), 15000);
  let unchanged = false;
  try {
    const body = await fetchRunDetail(id, { signal: controller.signal });
    if (state.detailRequest !== request || state.needsSignIn) return;
    if (body?.run?.id !== id) throw new Error("Could not verify this run. Refresh to try again.");
    const previous = replyRequestKey(state.detailRun);
    unchanged = previous === replyRequestKey(body.run);
    const reply = state.runReply;
    if (checking && reply.runId === id) reply.receipt = "checked";
    if (!unchanged && reply.runId === id) {
      reply.confirming = false;
      if (reply.text) reply.changed = true;
      if (previous && runWantsReply(body.run)) reply.sentRunId = "";
    }
    state.detailRun = body.run;
    state.detailError = "";
  } catch (err) {
    if (state.detailRequest !== request || err?.unauthorized) return;
    if (state.runReply.runId === id) state.runReply.confirming = false;
    state.detailError = controller.signal.aborted
      ? "The run took too long to load. Refresh to try again."
      : err?.message || "Could not load that run.";
  } finally {
    clearTimeout(timeout);
    if (state.detailRequest === request) {
      state.detailRequest = null;
      state.detailLoading = false;
      if (!state.needsSignIn && state.route.name === "run-detail" && state.route.params.id === id) {
        // Keep typing uninterrupted only while this is still the same actionable run.
        if (!(silent && unchanged && canAnswerRun(id, replyRequestKey(state.detailRun)) &&
              focusIsInside("run-reply-panel"))) renderKeepingFocus();
      }
    }
  }
}

function reconcileApprovalCard(card) {
  if (!card || !card.id) return card;
  const latest = state.approvals.find((a) => a && a.id === card.id);
  if (!latest) return card;
  if (latest.status !== "pending" || card.status === "pending") {
    return latest;
  }
  return card;
}

// A Workbench run is waiting for approval somewhere in the chat (its card offers folder and agent).
function hasPendingRunCard() {
  const cards = [
    ...state.approvals,
    state.chatStreaming && state.chatStreaming.approval,
    ...state.chatMessages.map((m) => m && m.approval),
  ];
  return cards.some((card) => {
    if (!card || String(card.status || "").toLowerCase() !== "pending") return false;
    const payload = parseApprovalPayloadSafe(card);
    return Boolean(payload && payload.tool === "start_workbench_run" && payload.run);
  });
}

// Reads the run route for a waiting run's card, at most once a minute. The card works without it
// (Approve and Deny, as before); with it, the card offers the folders and agents.
function ensureRunCardRoute() {
  if (state.needsSignIn || state.runCardRouteLoading || !hasPendingRunCard()) return;
  const now = Date.now();
  if (state.runCardRoute && now - state.runCardRouteAt < 60000) return;
  if (state.runCardRouteFailedAt && now - state.runCardRouteFailedAt < 60000) return;
  const before = state.runCardRoute ? JSON.stringify(state.runCardRoute) : "";
  state.runCardRouteLoading = true;
  fetchWorkbenchRoute()
    .then((route) => {
      state.runCardRoute = route && typeof route === "object" ? route : null;
      state.runCardRouteAt = Date.now();
    })
    .catch(() => {
      state.runCardRouteFailedAt = Date.now();
    })
    .finally(() => {
      state.runCardRouteLoading = false;
      const after = state.runCardRoute ? JSON.stringify(state.runCardRoute) : "";
      if (after && after !== before && !state.needsSignIn && state.route.name === "chat") renderKeepingFocus();
    });
}

function parseApprovalPayloadSafe(card) {
  if (!card || !card.action_payload_json) return null;
  if (typeof card.action_payload_json === "object") return card.action_payload_json;
  try {
    const parsed = JSON.parse(String(card.action_payload_json));
    return parsed && typeof parsed === "object" ? parsed : null;
  } catch (_err) {
    return null;
  }
}

function mergeApprovals(incoming) {
  state.approvals = Array.isArray(incoming) ? incoming : [];
  if (state.chatStreaming && state.chatStreaming.approval) {
    state.chatStreaming.approval = reconcileApprovalCard(state.chatStreaming.approval);
  }
  if (state.chatMessages.length) {
    state.chatMessages = state.chatMessages.map((m) =>
      m && m.approval
        ? {
            ...m,
            approval: reconcileApprovalCard(m.approval),
            ...(Array.isArray(m.approvals) && { approvals: m.approvals.map(reconcileApprovalCard) }),
          }
        : m,
    );
  }
  updateChatBadge();
}

async function refreshApprovalsBadge() {
  if (state.needsSignIn) return;
  try {
    const aprRes = await fetchApprovals("all");
    if (state.needsSignIn || state.route.name === "today") return;
    const previous = JSON.stringify(state.approvals);
    mergeApprovals(aprRes && aprRes.approvals);
    // Keep an active editor and its undo history on ordinary background polls.
    if (state.route.name === "chat" && !state.chatStreaming && previous !== JSON.stringify(state.approvals)) {
      renderKeepingFocus();
    }
  } catch (_err) {
    // Ignore background badge refresh errors.
  }
}

function titleFromFirstWords(rawText, maxLen = 60) {
  const clean = String(rawText || "").replace(/\s+/g, " ").trim()
    .replace(/^(?:(?:orchestrate|swarm|ultrathink)(?:\s+|$))+/, "");
  if (!clean) return "New conversation";
  const words = clean.split(" ").slice(0, 8).join(" ");
  if (words.length <= maxLen) return words.replace(/[,;:\-–—]+$/, "").trim() || "New conversation";
  const slice = words.slice(0, maxLen - 1);
  const lastSpace = slice.lastIndexOf(" ");
  const cut = lastSpace >= 12 ? slice.slice(0, lastSpace) : slice;
  return cut.replace(/[,;:\-–—]+$/, "").trim() + "…";
}

function persistChatSelection() {
  writeStorage(CHAT_DOT_STORAGE_KEY, state.chatDotId);
  writeStorage(CHAT_THREAD_STORAGE_KEY, state.chatNewDraft ? "" : state.chatThreadId);
}

// Only the two saved IDs belong in a chat URL. Back can return to an unsent
// draft in this tab without putting its text or project in browser history.
const draftPlaces = new Map();
let nextPlace = Date.now();
function setChatAddress(push = false) {
  if (state.needsSignIn || state.route.name !== "chat" || isThere() || parseHash(location.hash).name !== "chat") return;
  const dot = state.chatDotId, thread = state.chatThreadId;
  const href = thread && thread !== DEFAULT_THREAD_ID && !state.chatNewDraft ? chatHref(dot, thread) : "#/";
  const { params } = parseHash(href);
  if (href !== "#/" && (params.agent !== dot || params.thread !== thread)) return;
  let mark = null;
  if (state.chatNewDraft) {
    const project = state.chatNewProjectId;
    const place = history.state?.evaDraft;
    const old = draftPlaces.get(place);
    if (old?.dot === dot && old.project === project && location.hash === href) return;
    draftPlaces.set(++nextPlace, { dot, project });
    mark = { evaDraft: nextPlace };
  }
  if (location.hash !== href || mark || history.state?.evaDraft) {
    if (push && location.hash !== href) history.pushState(mark, "", href);
    else history.replaceState(mark, "", href);
    state.route.params = params;
  }
}

// A draft and the Work destination it was written for travel together, only
// in this tab. Changing conversations must not retarget an unsent prompt.
function composerKey(dot = state.chatDotId, thread = state.chatThreadId, isNew = state.chatNewDraft,
    project = state.chatNewProjectId) {
  // A thread already has a stable identity. Before its first turn we
  // distinguish unsent chats by project (including the no-folder choice).
  return JSON.stringify([dot, thread, isNew, isNew ? project || "" : ""]);
}

/** What was begun and not sent, with every agent: chats, and new chats with their project. */
function allDrafts() {
  const threads = new Set(), fresh = [];
  const add = ({ dot, thread, isNew, newProject, draft }) => {
    if (!draft?.trim()) return;
    if (thread) threads.add(thread);
    else if (isNew && !fresh.some((one) => one.agent === dot && one.project === (newProject || ""))) fresh.push({ agent: dot, project: newProject || "" });
  };
  for (const saved of state.chatComposers.values()) add(saved);
  if (state.route.name !== "chat") add({ dot: state.chatDotId, thread: state.chatNewDraft ? "" : state.chatThreadId, isNew: state.chatNewDraft, newProject: state.chatNewProjectId, draft: state.chatDraft });
  return { threads, fresh };
}

// An answer about the account that was given for a draft stays with the chat that it becomes.
function keepChatChoices(before) {
  if (state.chatSwitchesAccepted.delete(before)) state.chatSwitchesAccepted.add(composerKey());
}

function activeChatMode() {
  return state.chatModeOverride || state.chatMode;
}

// A late title response can create an empty thread on the host. It must
// never commit the draft in the tab the operator has moved on to.
let threadCreateSeq = 0;
function leavePendingChat() {
  threadCreateSeq++;
  state.chatCreatingThread = false;
}

// What the agent may do in this chat, for the panel beside it and the card that offers the browser.
function chatPowers(destination) {
  const agent = state.dots.find(d => d.id === state.chatDotId && d.enabled !== false);
  const options = state.agentSettings[state.chatDotId]?.options || {};
  const readOnly = activeChatMode() === "plan" ||
    !["worktree_write", "orchestrator"].includes(agent?.capability);
  const full = !readOnly && destination.agent === "harness" && (chatAsking().isOff() || destination.projectPolicy === "full");
  return { readOnly, full, means: browserMeans({ name: agent?.name || "Eva", options, readOnly, full, mode: destination.projectPolicy }) };
}

function mountChatWorkspace(viewHost, destination) {
  const agent = state.dots.find(d => d.id === state.chatDotId && d.enabled !== false);
  const settings = state.agentSettings[state.chatDotId];
  const options = settings?.options || {};
  const thread = state.chatNewDraft || state.chatThreadId === DEFAULT_THREAD_ID ? "" : state.chatThreadId;
  const project = state.projects?.find(p => p.id === destination.project && p.shown !== false);
  const { readOnly, full, means } = chatPowers(destination);
  const asking = chatAsking();
  let reason = "";
  if (!state.chatNewDraft && state.chatThreadId === DEFAULT_THREAD_ID) reason = "Start a new chat to share this screen.";
  else if (state.chatConnection || destination.agent !== "harness") reason = "Select Eva Native to share control.";
  else if (destination.project && (!project || project.sandbox_enabled)) reason = "Choose a local project outside a sandbox.";
  else if (state.chatStreaming) reason = "Wait for the current turn to finish.";
  else if (state.chatLoading || !state.chatLoaded) reason = "Loading this conversation…";
  const modelName = chatModelName(state.chatAccounts, destination) ||
    (destination.checking ? "Checking model…" : destination.profile ? destination.label : "");
  const approval = readOnly ? "Read only" : destination.agent !== "harness" ? "Agent permissions" :
    full ? ALLOW_ALL_LABEL : project && !destination.projectTools ? "Read-only project" :
      destination.accessOptions?.find(option => option.id === destination.projectPolicy)?.label || modeLabel(destination.projectPolicy) || modeLabel("strict");
  const session=currentSessionRevision(), key=composerKey();
  syncAgentDock(viewHost,{
    agent,settings,options,project,destination,modelName,
    messages: state.chatNewDraft ? [] : state.chatMessages,
    goOn: !reason && !state.chatRetry && waitsForBrowser(state.chatNewDraft ? null : state.chatMessages.at(-1)) ? step => sendChatMessage(step, undefined, true) : null,
    openTerminal:openPanelTerminal,
    planWork:()=>planChatWork(state.chatDraft,destination.project),
    stagePreview:text=>stageRemoteExcerpt(text,key,session,""),
    all:state.agentSettings,dots:state.dots,onChoose:id=>startNewChat(undefined,id),openChat:openChatThread,
    busy:Boolean(state.chatCreatingThread || state.chatStreaming),
    chat:{thread,canGrant:!reason,reason,full,means,approval,
      asking,
      decide:(id,decision,forChat)=>handleDecideApproval(id,decision,"",null,{allowSession:forChat})},ensureThread:ensureScreenThread,
  });
}

// Granting control needs a real thread even if the draft has never been sent.
// Keep the text untouched. A late reply cannot follow a user into another chat.
async function ensureScreenThread() {
  const dot = state.chatDotId;
  let key = composerKey();
  const project = activeChatProjectId();
  const session = currentSessionRevision();
  if (state.chatLoading || state.chatStreaming || state.chatCreatingThread || state.needsSignIn ||
      state.route.name !== "chat" || (!state.chatNewDraft && state.chatThreadId)) {
    throw new Error("Wait for this chat to finish loading.");
  }
  const attempt = ++threadCreateSeq;
  const current = () => attempt === threadCreateSeq && state.route.name === "chat" &&
    session === currentSessionRevision() && !state.needsSignIn && key === composerKey();
  state.chatCreatingThread = true;
  try {
    const data = await createThread(dot, "", project);
    const created = data?.thread;
    if (!current() || !created?.id || (created.project_id || "") !== project ||
        activeChatProjectId() !== project || chatDestination().agent !== "harness" || state.chatConnection) {
      throw new Error("The agent or folder changed. Review the chat before sharing.");
    }
    const saved = enterCreatedThread(key, created);
    key = composerKey();
    if (!await saved || !current()) throw new Error("Check this chat and its permissions before sharing.");
    return created.id;
  } finally {
    if (attempt === threadCreateSeq) {
      state.chatCreatingThread = false;
      if (state.route.name === "chat" && !state.needsSignIn) renderKeepingFocus();
    }
  }
}

// An account list that was already on its way must not undo a newer check.
function withCheckedSignIns(report) {
  if (!report?.agent_sign_in) return report;
  const rows = { ...report.agent_sign_in };
  for (const [agent, found] of Object.entries(state.checkedSignIns)) {
    if ((rows[agent]?.checked_at || 0) <= found.checked_at) rows[agent] = { ...rows[agent], ...found };
  }
  return { ...report, agent_sign_in: rows };
}

// Ask the selected agent whether it is signed in and which models it has. Only the owner's own
// choice in the composer leads here. A page load or a restored chat never does.
async function checkChatSignIn(recheck = false) {
  const { agent, profile } = chatDestination();
  if (profile || ![...CLI_MODEL_AGENTS, "pi"].includes(agent) || state.chatConnection || state.chatSignInChecking) return;
  const known = hostSignIn(state.chatAccounts, agent);
  if (!known && state.chatAccounts) return;
  if (!recheck && known && (known.state === "signed_out" || (known.state !== "not_checked" && known.models.length))) return;
  state.chatSignInChecking = true;
  const found = await checkAgentSignIn({ action: "host", agent, recheck }).catch(() => null);
  state.chatSignInChecking = false;
  if (found) {
    state.checkedSignIns = { ...state.checkedSignIns, [agent]: found };
    state.chatAccounts = withCheckedSignIns(state.chatAccounts);
    loadMenu({ force: true });
  }
  if (state.route.name === "chat" && !state.needsSignIn) renderKeepingFocus();
}

// A choice made in Models or Connections applies to this tab and conversation.
// Retain only the selector and public route IDs until the server records a turn.
const TAB_MODEL_KEY = "eva.chat.pendingModel";
function keepTabModel() {
  const agent = state.chatTarget?.agent;
  if (!agent || state.chatConnection) return;
  const selector = agent === "harness" ? state.chatNativeModel : agent === "omp" ? state.chatOmpModel : state.chatCliModels[agent] || "";
  writeSession(TAB_MODEL_KEY, JSON.stringify({
    dot: state.chatDotId, thread: state.chatThreadId, fresh: state.chatNewDraft,
    project: state.chatNewDraft ? state.chatNewProjectId : "",
    agent, profile: state.chatTarget.profile, selector,
    revision: state.agentSettings[state.chatDotId]?.revision || 0,
  }));
}
function restoreTabModel() {
  const raw = readSession(TAB_MODEL_KEY);
  if (!raw || state.chatTarget || state.chatPickerChanged || state.chatDraft || state.chatConnection || state.chatReview) return;
  try {
    const p = JSON.parse(raw);
    if (p.dot !== state.chatDotId || p.thread !== state.chatThreadId ||
        p.revision !== (state.agentSettings[p.dot]?.revision || 0) ||
        typeof p.selector !== "string" || typeof p.profile !== "string" ||
        typeof p.agent !== "string" || !p.agent ||
        (p.fresh && (p.thread || typeof p.project !== "string" ||
          (p.project && !state.projects?.some(row => row.id === p.project && row.shown !== false))))) return;
    if (p.fresh) {
      state.chatNewDraft = true;
      state.chatNewProjectId = p.project;
    }
    state.chatTarget = {agent:p.agent, profile:p.profile, accounts:new Map()};
    if (p.agent === "harness") state.chatNativeModel = p.selector;
    if (p.agent === "omp") state.chatOmpModel = p.selector;
    if (CLI_MODEL_AGENTS.includes(p.agent)) state.chatCliModels = { ...state.chatCliModels, [p.agent]: p.selector };
    state.chatPickerChanged = true;
  } catch { writeSession(TAB_MODEL_KEY, ""); }
}

// The model or level that Eva switched this chat to because the person asked for it in the last message.
function pickedInChat(reply) {
  const kind = reply?.notices?.findLast((n) => n?.kind?.startsWith("chat_model:"))?.kind || "";
  return kind.slice("chat_model:".length);
}

// Saved models under one API sign-in have separate profile IDs but the same empty
// target. Use the profile the request will send, including for effort-only choices.
function chatRecipient({ agent, profile, target, label, profileModel }) {
  const engine = chatEngineLabel(agent);
  const account = profile && directChatAccounts(state.chatAccounts, agent).find(row => row.id === profile);
  const choice = !profile && target && catalogChoices(state.chatAccounts).find(c =>
    matchesModel(c.model, { engine: agent, profile, model: target }));
  const parts = account ? [engine, account.account_label || account.label, account.provider, profileModel]
    : choice ? [choice.label] : [engine, target || label];
  return [...new Set(parts.filter(Boolean).flatMap(part => part.split(" · ")))].join(" · ");
}

// Eva answers a message without a model, such as one from Telegram, with the model of its agent.
// The chat goes on with that one.
function namesNoModel(question, own) {
  return own?.engine === "harness" && (question.route_engine || "harness") === "harness" &&
    !question.route_profile && !question.route_model;
}

function restoreAgentSelector(dot, messages = []) {
  const prefs = state.agentSettings[dot];
  const previous = messages.findLast(m => m.sender === "user" || m.route_engine);
  if (!prefs?.options?.model && !previous?.route_engine) return;
  const engine = previous?.route_engine || prefs?.options?.model?.engine;
  const own = prefs?.options?.model;
  const value = previous && (pickedInChat(messages.at(-1)) || previous.route_model) ||
    (!previous || namesNoModel(previous, own) ? selectorOf(own) : "");
  state.chatOmpModel = engine === "omp" ? value : "";
  state.chatNativeModel = engine === "harness" ? value : "";
  if (CLI_MODEL_AGENTS.includes(engine)) state.chatCliModels = { ...state.chatCliModels, [engine]: value };
}

function switchComposer(dot, thread = "", isNew = false, project = "") {
  const previous = composerKey();
  const next = composerKey(dot, thread, isNew, project);
  if (previous === next) return;
  state.chatHasEarlier = false;
  void refreshLastChange(null);
  voiceLeaves();
  writeSession(TAB_MODEL_KEY, "");
  leavePendingChat();
  leaveAnswer();
  chatLoadSeq++;
  state.chatLoading = false;
  if (state.chatDraft || state.chatFiles.length || state.chatQueue.length || state.chatEdit || state.chatConnection || state.chatRetry || state.chatTarget ||
      state.chatModeOverride || state.chatPluginDraft !== undefined) {
    state.chatComposers.set(previous, {
      dot: state.chatDotId, thread: state.chatThreadId, isNew: state.chatNewDraft,
      mode: state.chatModeOverride || (state.chatDraft ? activeChatMode() : ""),
      draft: state.chatDraft, connection: state.chatConnection, project: state.chatReviewProject,
      files: state.chatFiles, queue: state.chatQueue, edit: state.chatEdit,
      retry: state.chatRetry, target: state.chatTarget, ompModel: state.chatOmpModel,
      nativeModel: state.chatNativeModel, cliModels: state.chatCliModels, pluginDraft: state.chatPluginDraft, pickerChanged: state.chatPickerChanged,
      newProject: state.chatNewProjectId,
    });
  }
  const saved = state.chatComposers.get(next);
  state.chatComposers.delete(next);
  state.chatDraft = saved?.draft || "";
  state.chatConnection = saved?.connection || "";
  state.chatTarget = saved?.target ?? null;
  state.chatOmpModel = saved?.ompModel || "";
  state.chatNativeModel = saved?.nativeModel || "";
  state.chatCliModels = saved?.cliModels || {};
  state.chatPickerChanged = Boolean(saved?.pickerChanged || saved?.draft || saved?.target);
  if (!state.chatPickerChanged) restoreAgentSelector(dot);
  state.chatPluginDraft = saved?.pluginDraft;
  state.chatModeOverride = saved?.mode || "";
  state.chatNewProjectId = isNew ? project : "";
  state.chatPendingQuestions = [];
  state.chatSendIssue = "";
  state.chatReviewProject = saved?.project ?? null;
  state.chatRetry = saved?.retry || null;
  state.chatFiles = saved?.files || [];
  state.chatQueue = saved?.queue || [];
  state.chatApprovalSeen = { id: "", clean: false };
  state.chatEdit = saved?.edit || null;
  returnToAnswer(next);
  syncChatApprovalSeen();
}

/** A chat of this Eva was chosen while one of another computer was open. */
function leaveThere() {
  if (!state.route.params?.there) return;
  history.pushState(null, "", "#/");
  state.route = parseHash("");
  renderCurrentRoute();
}

async function selectChatDot(dotId) {
  leaveThere();
  if (!dotId || dotId === state.chatDotId) return;
  state.chatLinkFailed = false;
  switchComposer(dotId);
  state.chatDotId = dotId;
  state.chatThreadId = "";
  state.chatNewDraft = false;
  state.chatHasDefaultMessages = false;
  state.chatMessages = [];
  state.chatThreads = [];
  sessionAllowsSeq += 1;
  state.chatSessionAllows = [];
  state.chatSessionAllowsResetting = false;
  persistChatSelection();
  setChatAddress(true);
  await loadChatData({ silent: false });
}

async function selectChatThread(threadId) {
  const there = isThere();
  leaveThere();
  if (!threadId || (!there && !state.chatLinkFailed && !state.chatNewDraft && threadId === state.chatThreadId)) return;
  state.chatLinkFailed = false;
  switchComposer(state.chatDotId, threadId);
  const picked = state.chatThreads.find((t) => t && t.id === threadId);
  state.projectFocusId = (picked && picked.project_id) || "";
  state.chatNewDraft = false;
  state.chatThreadId = threadId;
  state.chatNews.delete(threadId);
  state.chatMessages = [];
  sessionAllowsSeq += 1;
  state.chatSessionAllows = [];
  state.chatSessionAllowsResetting = false;
  setChatAddress(!there);
  await loadChatData({ silent: false });
  if (state.route.name === "chat" && state.chatThreadId === threadId && !state.chatNewDraft) {
    scrollViewToBottom();
  }
}

// The project a new chat starts in: the group last opened, or else the current chat's project.
function defaultNewChatProject(dot = state.chatDotId) {
  const settings = state.agentSettings[dot];
  if (settings) return settings.options.project || "";
  if (!Array.isArray(state.projects)) return "";
  let pid = state.projectFocusId;
  if (pid === null && dot === state.chatDotId) {
    const current = state.chatThreads.find((t) => t && t.id === state.chatThreadId);
    pid = (current && current.project_id) || "";
  }
  return state.projects.some((p) => p.id === pid && p.shown !== false) ? pid : "";
}

const NO_CHAT_PLUGINS = Object.freeze([]);

// A pending vendor choice belongs to the project in which it was reviewed.
// Keep the project with the draft when switching between chats and folders.
function pinChatPlugins(ids, project = activeChatProjectId()) {
  state.chatPluginDraft = { ids, project };
}

function resetProjectPlugins(nextId) {
  if ((nextId || "") === activeChatProjectId()) return;
  if (state.chatThreadId && !state.chatNewDraft) {
    sessionAllowsSeq += 1;
    state.chatSessionAllows = [];
    state.chatSessionAllowsResetting = false;
    refreshChatSessionAllows().then(() => {
      if (!state.needsSignIn && state.route.name === "chat") renderKeepingFocus();
    });
  }
  const target = chatDestination();
  if (isVendorEngine(target.agent) && target.plugins?.length) {
    pinChatPlugins(NO_CHAT_PLUGINS);
    announce("Plugins off. Choose accounts again in the new project.");
  }
}

// The apps and skills of this chat for the list behind "+". Read when the list opens, and kept for a minute.
let toolsRead = null;
window.addEventListener("eva:apps-changed", () => {
  toolsRead = null;
  // An app that was connected or taken away also changes the settings of its agents.
  if (state.agentsKnown && !state.needsSignIn) void refreshAgents(true);
});
function chatTools() {
  const target = chatDestination();
  const project = state.projects?.find(p => p.id === activeChatProjectId());
  const vendorTools = healthHasFeature("vendor_chat_plugins");
  if (!healthHasFeature("chat_plugin_scope") || state.chatConnection || !hasTools(target.agent, vendorTools)) return null;
  const ask = { agentId: state.chatDotId, engine: target.agent, profile: isChatProfile(target.profile), mode: activeChatMode(),
    sandboxed: project?.sandbox_enabled, project, vendorTools,
    nativeTools: target.agent === "harness" && healthHasFeature("native_tool_scope"), limit: target.plugins };
  const key = JSON.stringify([ask.agentId, ask.engine, project?.id]);
  const view = (found) => toolSwitches(ask, found, (limit) => {
    if (state.chatStreaming || state.chatCreatingThread || state.chatLoading || state.needsSignIn) return;
    pinChatPlugins(limit, activeChatProjectId());
    state.chatSendIssue = "";
    renderKeepingFocus();
  });
  return {
    skills: ask.nativeTools, limited: Boolean(target.plugins),
    now: () => (toolsRead?.key === key && toolsRead.found ? view(toolsRead.found) : null),
    read: () => {
      if (toolsRead?.key === key && Date.now() - toolsRead.at < 60_000) return toolsRead.reading;
      const mine = { key, at: Date.now(), found: null };
      mine.reading = readTools(ask, AbortSignal.timeout(9000)).then((found) => { mine.found = found; }, (error) => {
        if (toolsRead === mine) toolsRead = null;
        throw error;
      });
      toolsRead = mine;
      return mine.reading;
    },
    all: () => openChatPlugins(),
    add: () => connectSheet({ chat: { agent: state.chatDotId, name: state.dots.find(d => d.id === state.chatDotId)?.name || "Eva" },
      changed: appsChanged, openOwnForm: () => { window.location.hash = "#/plugins"; } }),
  };
}

function openChatPlugins(draft = null) {
  if (state.chatStreaming || state.chatCreatingThread || state.chatConnection || state.needsSignIn) {
    return "Tools can’t change while Chat is busy. Choose Resume when it’s ready.";
  }
  const target = chatDestination();
  const key = composerKey();
  const project = activeChatProjectId();
  const mode = activeChatMode();
  const belongs = JSON.stringify([key, project, mode, target.agent, target.profile || ""]);
  if (draft && draft.data.belongs !== belongs) return "Open the chat and agent these tools were picked for, then choose Resume.";
  let position = latestSavedMessage();
  const read = state.chatLoading && chatRead;
  chooseChatPlugins({
    belongs, draft,
    resolveScope: read && (async () => {
      // The pill may be clicked as soon as the composer appears. Wait for
      // this draft’s folder and saved choices before requesting its tools.
      await read;
      if (chatRead !== read || state.chatLoading || state.chatError || movingChat()) return null;
      const folder = state.projects?.find(p => p.id === project);
      if (project && !folder) return null;
      position = latestSavedMessage();
      return { project: folder, limit: chatDestination().plugins };
    }),
    agentId: state.chatDotId, engine: target.agent, profile: isChatProfile(target.profile), mode,
    sandboxed: state.projects?.find(p => p.id === project)?.sandbox_enabled,
    project: state.projects?.find(p => p.id === project),
    vendorTools: healthHasFeature("vendor_chat_plugins"),
    nativeTools: target.agent === "harness" && healthHasFeature("native_tool_scope"),
    limit: target.plugins,
    current: () => {
      const now = chatDestination();
      return !state.needsSignIn && !state.chatCreatingThread && !state.chatStreaming && !state.chatConnection &&
        state.route.name === "chat" && key === composerKey() && project === activeChatProjectId() &&
        mode === activeChatMode() && position === latestSavedMessage() &&
        target.agent === now.agent && target.profile === now.profile;
    },
    onChoose: (ids) => {
      pinChatPlugins(ids, project);
      state.chatSendIssue = "";
      renderKeepingFocus();
    },
    onManage: openPluginList,
  });
}

function openPluginList() {
  state.pluginsTab = "plugins";
  state.pluginsSearch = "";
}

function openSetupProject(project, chat, engine) {
  if (state.needsSignIn || state.route.name !== "first-steps" || !project?.id ||
      project.shown === false || project.folder_exists === false || state.harnessSaving) return;
  state.firstStepsChecked = true;
  if (chat || engine === "pi") {
    // Show the exact project confirmed in setup while Chat rechecks its list.
    // The route change already reloads projects and recent conversations.
    const projects = state.firstStepsProjects || state.projects || [];
    state.projects = projects.some(row => row.id === project.id)
      ? projects.map(row => row.id === project.id ? project : row)
      : [project, ...projects];
    startSetupChat(project.id, engine);
    return;
  }
  const harness = engine === "harness" || engine === "classic" ? "eva" : engine;
  // Only open the review. The launcher checks its fresh account and folder
  // list again before enabling a start.
  prepareWorkLaunch(project.id, "", { setup: true, harness });
  window.location.hash = "#/work";
}

// Use the current composer, including its folder and unsent prompt. Never send
// on selection or silently keep a pinned API account over a direct OMP choice.
function openPluginSettings(id) {
  // A connected app has its own page. Of several accounts the list shows them all.
  const accounts = state.pluginsData?.plugins?.find((plugin) => plugin.id === id)?.accounts || [];
  if (accounts.length === 1) {
    window.location.hash = "#/plugins?app=" + encodeURIComponent(accounts[0].id);
    return;
  }
  state.pluginsTab = "plugins";
  state.pluginsSearch = id;
  state.transferredPlugins = null;
  if (id) state.expandedPluginIds.add(id);
  window.location.hash = id ? "#/plugins?from=connections" : "#/plugins?from=servers";
}

function focusPluginSettings() {
  if (state.route.name !== "plugins" || state.pluginsTab !== "plugins") return;
  const from = state.route.params.from;
  if (from !== "servers" && from !== "connections") return;
  const target = from === "servers" ? $("mcp-server-id") || $("custom-mcp-servers-panel") :
    [...document.querySelectorAll("[data-plugin-id]")].find(node => node.dataset.pluginId === state.pluginsSearch)?.querySelector("summary") || $("plugin-catalog");
  if (!target || target.hidden || target.closest("[hidden]")) return;
  if (from === "servers" && state.mcpLoading) return;
  if (from === "connections" && state.pluginsLoading) return;
  if (target.tabIndex < 0) target.tabIndex = -1;
  target.focus({preventScroll:true});
  target.scrollIntoView({block:"start"});
  state.route.params.from = "";
}

// `model` null keeps the agent's last choice.
function applyChatRoute(agent, profile, model) {
  selectChatTarget(agent, profile);
  state.chatConnection = "";
  state.chatReviewProject = null;
  state.chatSendIssue = "";
  state.chatPickerChanged = true;
  if (!profile && model !== null && agent === "omp") state.chatOmpModel = model;
  if (model !== null && agent === "harness") state.chatNativeModel = model;
  if (model !== null && CLI_MODEL_AGENTS.includes(agent)) state.chatCliModels = { ...state.chatCliModels, [agent]: model };
  keepTabModel();
}

// A choice from the model menu. It names the agent, the account and the model at once, and counts for this chat.
async function pickChatModel({ chat, fresh }) {
  if (state.chatCreatingThread || state.chatStreaming) return;
  if (!isAllowedChatEngine(chat.engine)) {
    state.chatSendIssue = "This agent is unavailable in Chat. Choose another model or check the agent in Models.";
    return renderKeepingFocus();
  }
  // Eva saved this model for its account a moment ago.
  if (fresh) await loadChatAccounts();
  applyChatRoute(chat.engine, chat.profile, chat.model);
  renderKeepingFocus();
  checkChatSignIn();
}

// One press gives the question to the model that new chats start with. This chat then goes on with it.
function answerWithDefault({ engine, profile }, question = null) {
  if (state.chatCreatingThread || state.chatStreaming || !isAllowedChatEngine(engine)) return;
  const again = question ? { text: question.content, question } : state.chatSendIssue && state.unsentMessage?.again;
  applyChatRoute(engine, profile, "");
  // The button named the model, so nothing asks again before this chat goes there.
  state.chatSwitchAgreed = chatDestination().switchKey;
  renderKeepingFocus();
  if (again) sendChatMessage(again.text, undefined, true, again.question);
  else sendChatMessage(state.chatDraft);
}

function useModelInChat(agent, model, profile) {
  if (state.needsSignIn || !["models","connections","first-steps"].includes(state.route.name)) return "Open Models again.";
  if (state.chatCreatingThread || state.chatStreaming || state.chatRetry) {
    return "Finish or cancel the pending chat first.";
  }
  if (!isAllowedChatEngine(agent)) return "This agent is unavailable in Chat. Check Agents.";
  // An explicit choice from Models can use OMP without an Eva Native default.
  // Skip the automatic first-visit redirect. The composer still checks access.
  state.firstStepsChecked = true;
  applyChatRoute(agent, profile, model);
  state.setupChatFocus = composerKey();
  window.location.hash = "#/";
  return "";
}

function startSetupChat(projectId, engine) {
  if (state.chatCreatingThread || state.needsSignIn) {
    announce("Wait until the new chat is ready.");
    return;
  }
  state.firstStepsChecked = true;
  startNewChat(projectId);
  // A restored draft keeps its own destination. Only a blank composer gets
  // the account displayed in setup. Sending still checks live availability.
  if (!state.chatConnection && !state.chatDraft && !state.chatRetry) {
    const agent = engine === "classic" ? "harness" : engine || "harness";
    const account = signIns(state.setupAccounts).find(r => r.preferred && r.agent === agent) ||
      defaultChatAccount(state.setupAccounts, agent);
    state.chatTarget = { agent, profile: account?.id || "", accounts: new Map() };
  }
  // Only an explicit setup handoff should open a composer for typing.
  // Leave touch screens free of the software keyboard.
  if (matchMedia("(min-width: 760px) and (hover: hover)").matches) {
    state.setupChatFocus = composerKey();
  }
  window.location.hash = "#/";
}

function startAgentChat(dot, prefs, example = "") {
  if (state.chatCreatingThread || state.needsSignIn) {
    announce("Wait until the new chat is ready before changing agents.");
    return;
  }
  if (state.chatDotId !== dot.id) {
    switchComposer(dot.id);
    state.chatDotId = dot.id;
    state.chatNewDraft = false;
    state.chatThreadId = "";
    state.chatThreads = [];
    state.chatHasDefaultMessages = false;
    state.chatMessages = [];
  }
  state.firstStepsChecked = true;
  startNewChat(prefs?.options?.project || "");
  if (typeof example === "string" && example) {
    if (state.chatDraft || state.chatFiles.length || state.chatEdit || state.chatRetry || state.chatQueue.length) {
      announce("Kept your draft. Send it or clear it before trying the example.");
    } else {
      state.chatDraft = example;
    }
    state.setupChatFocus = composerKey();
  }
  window.location.hash = "#/";
}

function startNewChat(projectId, agentId = "", fromHistory = false) {
  if (state.chatCreatingThread || state.needsSignIn) return;
  leaveThere();
  state.chatLinkFailed = false;
  const dot = agentId || state.chatDotId;
  const changedDot = dot !== state.chatDotId;
  const target = typeof projectId === "string" ? projectId : defaultNewChatProject(dot);
  const reading = chatLoadSeq;
  switchComposer(dot, "", true, target);
  const wasCut = !state.chatLoaded && reading !== chatLoadSeq;
  if (changedDot) {
    state.chatDotId = dot;
    state.chatThreads = [];
    state.chatHasDefaultMessages = false;
    state.chatLoaded = false;
  }
  if (typeof projectId === "string") state.projectFocusId = projectId;
  state.chatNewDraft = true;
  state.chatThreadId = "";
  state.chatMessages = [];
  if (!state.chatDraft.trim()) state.chatAccess.delete(composerKey());
  askingOff.follow(null);
  // A question of the chat before stays with that chat. The list says that it waits.
  state.activeTurnApprovalId = "";
  state.chatPendingQuestions = [];
  if (!state.chatPickerChanged) restoreAgentSelector(state.chatDotId);
  if (state.chatPluginDraft?.ids?.length && state.chatPluginDraft.project !== activeChatProjectId() &&
      isVendorEngine(chatDestination().agent)) pinChatPlugins(NO_CHAT_PLUGINS);
  sessionAllowsSeq += 1;
  state.chatSessionAllows = [];
  state.chatSessionAllowsResetting = false;
  state.chatError = "";
  persistChatSelection();
  // The route change that restored a draft already reloads and draws Chat.
  if (fromHistory) return;
  setChatAddress(true);
  if (state.route.name === "chat") {
    // Pressed while the page still loads. Its chats, projects and models are read again behind the new chat.
    if (wasCut || changedDot) loadChatData({ silent: true, accounts: chatReadAccounts });
    renderCurrentRoute();
    const input = $("chat-input");
    if (input) input.focus();
  }
}

let surroundingsRead = 0;
// Projects and models are the same for every chat, so they apply whenever they arrive, also
// after the person has opened or started another chat.
function readChatSurroundings() {
  const read = ++surroundingsRead;
  const session = currentSessionRevision();
  const apply = (change) => (result) => {
    if (read !== surroundingsRead || session !== currentSessionRevision() || state.needsSignIn) return;
    change(result);
    if (state.route.name === "chat" && state.chatLoaded && !state.chatStreaming) renderKeepingFocus();
  };
  const projects = fetchProjectsSettled().then(apply((settled) => {
    state.projectsChecked = true;
    applyProjectsResult(settled);
  }));
  const lanes = fetchLocalLanes().then(apply((report) => {
    state.lanesUnavailable = false;
    state.lanesData = report;
    state.lanesError = "";
    syncLevelDefaultFromSetup({ rerender: false });
  }), apply((err) => {
    if (err?.status !== 404) return;
    state.lanesUnavailable = true;
    state.lanesData = null;
    state.lanesError = "";
  }));
  return { projects, lanes };
}

// The welcome panel can benefit from recommendations, but no chat, history or draft should
// wait for a local model process to answer.
function readWelcome(seq) {
  // Checked agents can start a conversation without a local model. Skip unrelated setup
  // requests when the account chooser will be shown.
  const showAccounts = !state.lanesUnavailable && state.lanesData && !hasAnsweringLane(state.lanesData) &&
    (signIns(state.chatAccounts).some(chatSignIn) ||
     directChatAccounts(state.chatAccounts, chatDestination().agent).some(row => row.ready));
  if (showAccounts || state.welcomeDismissed || state.agentSettings[state.chatDotId]) return;
  const session = currentSessionRevision();
  pendingWelcome = seq;
  void Promise.allSettled([
    state.recommendation ? Promise.resolve(state.recommendation) : fetchLocalRecommendation(),
    state.machinesData ? Promise.resolve(state.machinesData) : fetchLocalMachines(),
    state.packsData ? Promise.resolve(state.packsData) : fetchLocalPacks(),
    // Only a reachable lane can show which model a local server is running.
    state.servers || !hasAnsweringLane(state.lanesData) ? Promise.resolve(state.servers) : fetchLocalServers(),
  ]).then(([recSettled, machSettled, packsSettled, serversSettled]) => {
    if (pendingWelcome === seq) pendingWelcome = null;
    if (session !== currentSessionRevision() || state.route.name !== "chat" || state.needsSignIn ||
        state.welcomeDismissed || state.chatStreaming || seq !== chatLoadSeq) return;
    if (recSettled.status === "fulfilled" && recSettled.value) state.recommendation = recSettled.value;
    if (machSettled.status === "fulfilled" && machSettled.value) state.machinesData = machSettled.value;
    if (packsSettled.status === "fulfilled" && packsSettled.value) state.packsData = packsSettled.value;
    if (serversSettled.status === "fulfilled" && serversSettled.value) state.servers = serversSettled.value;
    if (!state.chatLoading) renderKeepingFocus();
  });
}

let chatLoadSeq = 0;
let pendingWelcome = null;
let chatRead, chatReading = false, chatReadAccounts = null;
function loadChatData(options) {
  chatReadAccounts = options?.accounts || null;
  chatReading = true;
  const read = chatRead = fetchChatData(options);
  read.finally(() => { if (chatRead === read) chatReading = false; });
  return read;
}
async function fetchChatData({ silent = false, refreshOverview = false, accounts = null } = {}) {
  if (state.needsSignIn) return;
  const entryHash = window.location.hash;
  const { agent, thread } = state.route.params;
  const linked = state.route.name === "chat" && thread && agent === state.chatDotId && thread === state.chatThreadId;
  let seq = ++chatLoadSeq;
  const review = state.chatReview;
  state.chatReview = null;
  if (!silent) {
    state.chatLoading = true;
    state.chatError = "";
    if (state.route.name === "chat") renderCurrentRoute();
  }
  try {
    if (!state.dots.length || refreshOverview) {
      try {
        const asked = askAgents();
        const overview = await fetchOverview();
        if (seq !== chatLoadSeq) return;
        applyOverviewRuns(overview, asked);
        const dots = Array.isArray(overview && overview.dots) ? overview.dots : [];
        if (dots.length) {
          state.dots = dots;
          const enabled = dots.filter((d) => d && d.enabled !== false);
          if (!review && !linked && enabled.length && !enabled.some((d) => d.id === state.chatDotId)) {
            switchComposer(enabled[0].id);
            seq = chatLoadSeq;
            state.chatDotId = enabled[0].id;
            state.chatThreadId = "";
            state.chatNewDraft = false;
          }
        }
      } catch (err) {
        if (err && err.unauthorized) return;
        // Overview is optional if only the default agent is present.
      }
    } else if (state.agentsKnown) {
      // They may have changed while another page was open.
      void refreshAgents();
    }
    if (!state.agentsKnown) await refreshAgents();

    if (seq !== chatLoadSeq) return;
    if (linked && (state.agentSettings[agent]?.archived ||
        (state.dots.length && !state.dots.some(d => d.id === agent && d.enabled !== false)))) {
      throw new Error("This assistant is no longer available.");
    }
    // The agent editor can refresh the roster while Chat is off screen.
    // Preserve the draft on its original owner when that agent is archived.
    if (!review && state.agentSettings[state.chatDotId]?.archived) {
      const active=state.dots.find(d=>d.enabled!==false && !state.agentSettings[d.id]?.archived);
      if (active) {
        switchComposer(active.id);
        seq=chatLoadSeq;
        state.chatDotId=active.id;
        state.chatThreadId="";
        state.chatNewDraft=false;
        state.chatMessages=[];
        state.chatThreads=[];
        state.chatLoading=true;
        persistChatSelection();
      }
    }
    if (review && state.dots.length && !state.dots.some(d => d.id === review.dot && d.enabled !== false)) {
      throw new Error("This assistant is no longer available.");
    }
    const historyRead = historyVersion;
    // Slow checks of models and folders never hold back the chats themselves.
    const { projects, lanes } = readChatSurroundings();
    const [threadsRes, defaultMsgRes, aprRes] = await Promise.all([
      fetchThreads(state.chatDotId, { limit: THREADS_LIMIT }),
      fetchMessages(state.chatDotId, ""),
      fetchApprovals("all"),
    ]);
    if (seq !== chatLoadSeq) return;
    if (!review && !state.firstStepsChecked && readSession(TAB_MODEL_KEY)) {
      await projects;
      if (seq !== chatLoadSeq) return;
      restoreTabModel();
    }
    // Only a computer without a single chat may be sent to setup. Anyone else sees the chats at once.
    const noChats = !threadsRes?.threads?.length && !defaultMsgRes?.messages?.length;
    if (!state.firstStepsChecked && noChats) {
      await lanes;
      if (seq !== chatLoadSeq || state.needsSignIn) return;
    }
    if (!state.firstStepsChecked && !state.needsSignIn) {
      if (
        noChats && state.route.name === "chat" && !review && state.route.params.focus !== "approvals" &&
        !state.firstStepsSkipped && !state.chatTarget && !state.chatThreadId &&
        !state.agentSettings[state.chatDotId]?.options?.model?.engine &&
        !state.lanesUnavailable &&
        state.lanesData &&
        !hasAnsweringLane(state.lanesData) &&
        !selectedChatTool(state.harnessData)?.ready
      ) {
        // A named sign-in works without a default model. This request is
        // already in flight. Do not send a user back to setup on a slow reply.
        if (accounts) await accounts;
        if (seq !== chatLoadSeq || state.needsSignIn || state.route.name !== "chat") return;
        // A link changes the address before hashchange updates state.route.
        // Let that navigation win over an automatic trip to setup.
        if (window.location.hash === entryHash && !state.firstStepsChecked &&
            !selectedChatTool(state.harnessData)?.ready &&
            !signIns(state.chatAccounts).some(chatSignIn) &&
            !state.chatAccounts?.catalog?.some(c=>c.kind==="lane" && c.can_use_in_chat && c.ready &&
              state.chatNativeModel?.startsWith(c.selector)) &&
            !directChatAccounts(state.chatAccounts, "harness").some((row) => row.ready)) {
          state.firstStepsChecked = true;
          state.chatLoading = false;
          window.location.hash = "#/first-steps";
          return;
        }
      }
      state.firstStepsChecked = true;
    }

    const threads = historyRead !== historyVersion ? state.chatThreads :
      (Array.isArray(threadsRes && threadsRes.threads) ? threadsRes.threads : []);
    const defaultMsgs = Array.isArray(defaultMsgRes && defaultMsgRes.messages)
      ? defaultMsgRes.messages
      : [];
    applyThreads({ threads, has_more: threadsRes?.has_more });
    state.chatHasDefaultMessages = defaultMsgs.length > 0;
    mergeApprovals(aprRes && aprRes.approvals);

    if (seq !== chatLoadSeq) return;
    let serverMsgs = [], hasEarlier = false;
    if (!state.chatNewDraft) {
      let hasSelectedThread =
        // A live request from the daemon can be older than the first page of history.
        (review && review.dot === state.chatDotId && review.thread === state.chatThreadId) ||
        (state.chatThreadId === DEFAULT_THREAD_ID && (!linked || state.chatHasDefaultMessages)) ||
        threads.some((t) => t.id === state.chatThreadId && (!t.dot_id || t.dot_id === state.chatDotId));
      if (!hasSelectedThread && state.chatThreadId && (threadsRes?.has_more || linked)) {
        const found = (await fetchReferences(state.chatThreadId).catch(() => null))?.chats;
        if (seq !== chatLoadSeq) return;
        const chat = found?.find((c) => c.id === state.chatThreadId && c.agent === state.chatDotId);
        if (chat) {
          keepOpenedThread(chat, state.chatThreadId);
          hasSelectedThread = true;
        }
      }
      if (!hasSelectedThread) {
        if (linked) throw new Error("This chat is unavailable.");
        // The chat of a routine that never ran is empty and would look like a new one.
        const next = threads.find((t) => !t.unused)?.id || (state.chatHasDefaultMessages ? DEFAULT_THREAD_ID : "");
        if (state.chatThreadId || state.chatConnection || state.chatComposers.has(composerKey(state.chatDotId, next))) {
          switchComposer(state.chatDotId, next);
          seq = chatLoadSeq;
        }
        state.chatThreadId = next;
      }
      if (state.chatTarget && readSession(TAB_MODEL_KEY)) keepTabModel();

      if (state.chatThreadId === DEFAULT_THREAD_ID) {
        serverMsgs = defaultMsgs;
        hasEarlier = defaultMsgRes?.has_more;
      } else if (state.chatThreadId) {
        const msgRes = await fetchMessages(state.chatDotId, state.chatThreadId);
        if (seq !== chatLoadSeq) return;
        serverMsgs = Array.isArray(msgRes && msgRes.messages) ? msgRes.messages : [];
        hasEarlier = msgRes?.has_more;
        if (linked && (!Array.isArray(msgRes?.messages) ||
            (msgRes.dot_id != null && msgRes.dot_id !== agent) || (msgRes.thread_id != null && msgRes.thread_id !== thread))) {
          throw new Error("Could not verify the conversation.");
        }
      }
      persistChatSelection();
    }

    if (!threads.length && !defaultMsgs.length) {
      await lanes;
      if (seq !== chatLoadSeq) return;
      readWelcome(seq);
    }

    const apiThreadId = state.chatThreadId === DEFAULT_THREAD_ID ? "" : state.chatThreadId;
    if (!state.harnessData && !state.harnessUnavailable && !state.harnessLoading) {
      loadHarnessSettings({ silent: true });
    }
    try {
      const qRes = await fetchQuestions(state.chatDotId, apiThreadId);
      if (seq !== chatLoadSeq) return;
      const qBatches = Array.isArray(qRes && qRes.batches) ? qRes.batches : [];
      state.chatPendingQuestions = qBatches;
      for (const batch of qBatches) {
        if (batch && batch.id && !state.chatQuestionDrafts[batch.id]) {
          state.chatQuestionDrafts[batch.id] = initQuestionDraft(batch);
        }
      }
    } catch (_err) {
      // Older daemons do not serve /api/questions; leave pending questions empty.
      if (seq !== chatLoadSeq) return;
      state.chatPendingQuestions = [];
    }
    if (
      !state.chatNewDraft &&
      state.chatThreadId &&
      serverMsgs.length > 0 &&
      !state.chatSessionAllowsUnsupported &&
      (!state.health || healthHasFeature("session_tool_allows"))
    ) {
      const seq = ++sessionAllowsSeq;
      try {
        const allowRes = await fetchSessionAllows(state.chatDotId, apiThreadId);
        if (seq !== sessionAllowsSeq) {
          // A newer reset or thread switch superseded this fetch.
        } else if (allowRes && allowRes.unsupported) {
          state.chatSessionAllowsUnsupported = true;
          state.chatSessionAllows = [];
        } else {
          state.chatSessionAllows = Array.isArray(allowRes && allowRes.allows)
            ? allowRes.allows
            : [];
        }
      } catch (_err) {
        if (seq === sessionAllowsSeq) state.chatSessionAllows = [];
      }
    } else if (state.chatNewDraft || !state.chatThreadId) {
      sessionAllowsSeq += 1;
      state.chatSessionAllows = [];
    }
    if (seq !== chatLoadSeq) return;
    const hasPendingHarness = state.approvals.some(
      (a) => a && a.status === "pending" && String(a.kind || "").toLowerCase() === "harness_tool",
    );
    if (hasPendingHarness) {
      try {
        const actRes = await fetchActivity(state.chatDotId, apiThreadId);
        if (seq !== chatLoadSeq) return;
        const snap = actRes && actRes.running ? actRes.activity || actRes : null;
        state.activeTurnApprovalId =
          snap &&
          String(snap.state || "").toLowerCase() === "approval" &&
          typeof snap.approval_id === "string"
            ? snap.approval_id.trim()
            : "";
      } catch (_err) {
        state.activeTurnApprovalId = "";
      }
    } else {
      state.activeTurnApprovalId = "";
    }
    updateChatBadge();

    const metaById = new Map();
    for (const m of state.chatMessages) {
      if (
        m &&
        m.id &&
        (m.steps ||
          m.tools_used ||
          m.approval ||
          (Array.isArray(m.approvals) && m.approvals.length) ||
          (Array.isArray(m.questions) && m.questions.length) ||
          m.stopped ||
          m.cutOff)
      ) {
        metaById.set(m.id, {
          steps: m.steps || null,
          tools_used: m.tools_used || null,
          tools_used_omitted: m.tools_used_omitted || 0,
          approval: m.approval || null,
          approvals: Array.isArray(m.approvals) ? m.approvals : null,
          questions: Array.isArray(m.questions) ? m.questions : null,
          stopped: Boolean(m.stopped),
          cutOff: Boolean(m.cutOff),
        });
      }
    }
    const nextMessages = serverMsgs.map((m) => {
      const saved = metaById.get(m.id);
      const rawApproval = (saved && saved.approval) || m.approval || null;
      const reconciledApproval = rawApproval ? reconcileApprovalCard(rawApproval) : null;
      const rawApprovals = (saved && saved.approvals) || m.approvals || null;
      const reconciledApprovals = Array.isArray(rawApprovals)
        ? rawApprovals.map((c) => reconcileApprovalCard(c))
        : null;
      const mergedQuestions = (saved && saved.questions) || m.questions || null;
      if (!saved) {
        return reconciledApproval && reconciledApproval !== m.approval
          ? { ...m, approval: reconciledApproval }
          : m;
      }
      return {
        ...m,
        steps: saved.steps || m.steps,
        tools_used: (Array.isArray(m.tools_used) && m.tools_used.length ? m.tools_used : saved.tools_used) || null,
        tools_used_omitted:
          typeof m.tools_used_omitted === "number" && m.tools_used_omitted > 0
            ? m.tools_used_omitted
            : saved.tools_used_omitted,
        approval: reconciledApproval,
        approvals: reconciledApprovals,
        questions: mergedQuestions,
        stopped: saved.stopped || Boolean(m.stopped),
        cutOff: saved.cutOff || Boolean(m.cutOff),
      };
    });

    // Re-attach decided harness_tool cards belonging to this dot + thread (e.g. after a page reload)
    // so the card remains inline at its turn showing the recorded decision with no buttons.
    const alreadyAttached = new Set(
      nextMessages.filter((m) => m && m.approval && m.approval.id).map((m) => m.approval.id),
    );
    const threadHarnessCards = state.approvals.filter((card) => {
      if (!card || !card.id || alreadyAttached.has(card.id)) return false;
      if (String(card.kind || "").toLowerCase() !== "harness_tool") return false;
      if (card.status === "pending") return false;
      const payload = parseApprovalPayloadSafe(card);
      if (!payload) return false;
      const cardDot = String(payload.dot_id || card.source_dot || "").trim();
      const cardThread = typeof payload.thread_id === "string" ? payload.thread_id : null;
      return cardDot === state.chatDotId && cardThread === apiThreadId;
    });
    for (const card of threadHarnessCards) {
      const cardTs = Date.parse(card.created_at || "");
      let targetIdx = -1;
      for (let i = 0; i < nextMessages.length; i += 1) {
        const msg = nextMessages[i];
        if (!msg || msg.sender !== "assistant" || msg.approval) continue;
        const msgTs = Date.parse(msg.created_at || "");
        if (Number.isFinite(cardTs) && Number.isFinite(msgTs)) {
          if (msgTs >= cardTs) {
            targetIdx = i;
            break;
          }
        } else {
          targetIdx = i;
        }
      }
      if (targetIdx === -1) {
        for (let i = nextMessages.length - 1; i >= 0; i -= 1) {
          if (nextMessages[i] && nextMessages[i].sender === "assistant" && !nextMessages[i].approval) {
            targetIdx = i;
            break;
          }
        }
      }
      if (targetIdx !== -1) {
        nextMessages[targetIdx] = { ...nextMessages[targetIdx], approval: card };
        alreadyAttached.add(card.id);
      }
    }

    if (seq !== chatLoadSeq) return;
    const answer = state.chatAnswer;
    // The message being answered is already on screen; its row would replace what the reader updates.
    if (!answer || !state.chatMessages.includes(answer.question)) {
      if (answer && !savedQuestion(nextMessages, answer.question)) nextMessages.push(answer.question);
      showSavedPage({ messages: nextMessages, has_more: hasEarlier });
    }
    const open = nextMessages.findLast((m) => m.sender === "user");
    if (!answer && open?.turn_outcome === "running") void followAnswer(open);
    if (!state.chatPickerChanged) restoreAgentSelector(state.chatDotId, nextMessages);
    else if (!answer) usePickedModel(nextMessages.at(-1));
    const space = state.agentSettings[state.chatDotId];
    if (space?.options.project && !state.chatThreadId && !state.chatNewDraft && !state.chatDraft) {
      state.chatNewDraft = true;
      state.chatNewProjectId = space.options.project;
      state.projectFocusId = state.chatNewProjectId;
    }
    state.chatLoaded = true;
    state.chatError = "";
    if (location.hash === entryHash && !state.route.params.focus && !state.chatLinkFailed &&
        (state.chatThreadId || state.chatNewDraft)) setChatAddress();
  } catch (err) {
    if (seq !== chatLoadSeq || (err && err.unauthorized)) return;
    if (linked && location.hash === entryHash) state.chatLinkFailed = true;
    state.chatError = err && err.message ? err.message : "Could not load conversation.";
    // Nothing of this chat is known. The next look or message reads it again.
    if (!silent || state.chatLinkFailed) state.chatLoaded = false;
  } finally {
    if (seq !== chatLoadSeq) return;
    state.chatLoading = false;
    if (!state.needsSignIn && state.route.name === "chat") {
      renderCurrentRoute();
      if (!state.chatError) refreshChatChange();
      if (review?.kind === "tool" && review.dot === state.chatDotId && review.thread === state.chatThreadId) {
        const card = document.querySelector('.chat-thread .approval-card[data-approval-status="pending"]');
        if (card) card.scrollIntoView({ block: "nearest" });
        else if (!state.chatError) {
          const message = "No active tool request was found in this chat. Refresh Today to check again.";
          document.querySelector(".chat-thread")?.append(notice("info", message));
          announce(message);
        }
      } else if (state.route.params.focus === "approvals") {
        if ($("chat-approvals")) scrollToApprovals();
        else document.querySelector(".chat-thread .approval-card")?.scrollIntoView({ block: "nearest" });
      }
    }
  }
}

function stopChatStream({ notify = true } = {}) {
  const dotId = state.chatDotId || "eva";
  const threadId = activeApiThreadId();
  if (state.chatQueue.length) {
    state.chatQueue = state.chatQueue.map((item) => ({ ...item, held: true }));
  }
  if (notify && state.chatStreaming && healthHasFeature("chat_stop")) {
    stopChat(dotId, threadId).catch(() => {});
  }
  state.chatAnswer?.controller.abort();
}

// Resolve on every agent switch, even when the accounts report is cached.
function agentChatAccounts() {
  const report = state.chatAccounts;
  const pin = report?.agent_native_presets?.[state.chatDotId];
  return pin?.primary && !state.agentSettings[state.chatDotId]?.options?.model?.engine
    ? { ...report, active_native_preset: pin } : report;
}

async function loadChatAccounts() {
  state.chatAccountsRequest?.abort();
  const request = new AbortController();
  state.chatAccountsRequest = request;
  const timeout = setTimeout(() => request.abort(), 8000);
  const report = await fetchModelConnections({ signal: request.signal, composer: true }).catch(() => null)
    .finally(() => clearTimeout(timeout));
  // Only the current request can finish the check, including on timeout.
  if (state.chatAccountsRequest !== request || state.needsSignIn || state.route.name !== "chat") return;
  state.chatAccounts = request.signal.aborted ? null : withCheckedSignIns(report);
  if (state.chatAccounts?.omp_pending) {
    // All other accounts can be used now. The optional CLI lookup has
    // its own deadline, and cannot replace a later selection or session.
    request.ompOnly = true;
    const finish = setTimeout(() => request.abort(), 12000);
    fetchModelConnections({ signal: request.signal }).catch(() => null)
      .then(full => {
        if (state.chatAccountsRequest !== request || state.needsSignIn || state.route.name !== "chat") return;
        state.chatAccountsRequest = null;
        state.chatAccounts = full && !request.signal.aborted && !full.omp_pending
          ? withCheckedSignIns(full) : { ...state.chatAccounts, omp_pending: false, omp_failed: true };
        renderKeepingFocus();
      }).finally(() => clearTimeout(finish));
  } else {
    state.chatAccountsRequest = null;
  }
  renderKeepingFocus();
}

// A dropped stream does not stop the daemon. Reconcile only the selected
// conversation, and never replay a POST to discover whether it succeeded.
async function savedChatPage(dot, thread, before = null) {
  const result = await fetchMessages(dot, thread, before);
  if (!Array.isArray(result?.messages) || (result.dot_id != null && result.dot_id !== dot) ||
      (result.thread_id != null && result.thread_id !== thread) ||
      result.messages.some(m => !m || (m.dot_id != null && m.dot_id !== dot) ||
        (m.thread_id != null && m.thread_id !== thread))) {
    throw new Error("Could not verify this conversation.");
  }
  return result;
}

async function savedChatMessages(dot, thread) {
  return (await savedChatPage(dot, thread)).messages;
}

// Keep the part the reader unfolded. Only join pages at a shared saved ID:
// an edit or a long absence can leave a gap between the two histories.
function showSavedPage({ messages, has_more }) {
  const overlap = has_more && messages.length ? state.chatMessages.findIndex(m => m.id === messages[0].id) : -1;
  if (overlap > 0) {
    state.chatMessages = [...state.chatMessages.slice(0, overlap), ...messages];
  } else {
    state.chatMessages = messages;
    state.chatHasEarlier = Boolean(has_more);
  }
}

async function showEarlierMessages(event) {
  const button = event.currentTarget, key = composerKey(), seq = chatLoadSeq;
  const before = state.chatMessages[0]?.id, revision = currentSessionRevision();
  if (button.disabled || !Number.isSafeInteger(before)) return;
  const here = () => seq === chatLoadSeq && key === composerKey() && revision === currentSessionRevision() &&
    state.route.name === "chat" && !isThere() && !state.needsSignIn && state.chatMessages[0]?.id === before;
  button.disabled = true;
  button.textContent = "Loading earlier messages…";
  try {
    const page = await savedChatPage(state.chatDotId, activeApiThreadId(), before);
    if (!here()) return;
    if (page.messages.some(m => !Number.isSafeInteger(m.id) || m.id >= before)) throw new Error();
    const anchor = () => document.querySelector(`.chat-thread [data-message-id="${before}"]`)?.getBoundingClientRect().top;
    const top = anchor();
    state.chatMessages = [...page.messages, ...state.chatMessages];
    state.chatHasEarlier = Boolean(page.has_more && page.messages.length);
    renderKeepingFocus();
    const now = anchor();
    if (top != null && now != null) $("view-host").scrollTop += now - top;
    syncLatestReply();
  } catch {
    if (!here()) return;
    button.disabled = false;
    button.textContent = "Try loading earlier messages again";
    announce("Could not load earlier messages.");
  }
}

function savedQuestion(rows, source) {
  return rows.find(m => m.sender === "user" &&
    (source.turn_id ? m.turn_id === source.turn_id : m.id === source.id));
}

let replyCheck = 0;
let lookBack = 0;
async function refreshChatReply(question, stopping = false) {
  if (state.chatStreaming || state.needsSignIn || state.route.name !== "chat" || isThere() ||
      !state.chatMessages.includes(question)) return;
  const key = composerKey();
  const seq = ++replyCheck;
  const current = () => seq === replyCheck && key === composerKey() && !state.needsSignIn &&
    !state.chatStreaming && state.route.name === "chat" && !isThere() && state.chatMessages.includes(question);
  try {
    // Aborting the stream can beat the daemon's Stop handler. Check the
    // saved question again briefly before falling back to normal polling.
    // Only read history. Never repeat a Stop or send the question again.
    let page, rows, found, newQuestions, appended;
    for (const delay of stopping ? [0, 120, 350, 800] : [0]) {
      if (delay) await new Promise(resolve => setTimeout(resolve, delay));
      if (!current()) return;
      page = await savedChatPage(state.chatDotId, activeApiThreadId());
      rows = page.messages;
      if (!current()) return;
      found = savedQuestion(rows, question);
      newQuestions = rows.filter(m => m.sender === "user" && m.id > question.after);
      appended = !question.turn_id && question.local && newQuestions.length === 1 &&
        newQuestions[0].content === question.content;
      const saved = found || (appended && newQuestions[0]);
      if (saved ? saved.turn_outcome !== "running" : newQuestions.length) break;
    }
    // Without even a first activity frame, only an unambiguous new row
    // can replace the provisional question. Never pick an older duplicate.
    if (!found && !appended) {
      question.turn_outcome = question.local && !newQuestions.length ? "unsaved" : "unverified";
    } else {
      showSavedPage(page);
      state.chatError = "";
      // Eva still writes: show the answer as it grows. A reader that just ended waits for the next check.
      const open = rows.at(-1);
      if (open?.turn_outcome === "running" && !stopping && !question.followed) {
        open.followed = true;
        void followAnswer(open);
      }
    }
  } catch (_err) {
    if (!current()) return;
    question.turn_outcome = "unverified";
    // Eva starts again or the computer woke up: look again by itself, soon and then less often.
    question.misses = (question.misses || 0) + 1;
    clearTimeout(lookBack);
    lookBack = setTimeout(() => refreshChatReply(question), Math.min(10000, 500 * 2 ** question.misses));
  }
  const follow = followingReply();
  renderKeepingFocus();
  if (follow) scrollViewToBottom();
  refreshChatChange();
  const settled = savedQuestion(state.chatMessages, question);
  if (settled && ["stopped", "failed", "interrupted"].includes(settled.turn_outcome)) {
    holdChatQueue();
  } else if (!stopping && !state.chatStreaming && settled && settled.turn_outcome !== "running") {
    flushChatQueue(key);
  }
}

function refreshChatChange() {
  if (state.needsSignIn || state.route.name !== "chat" || state.chatNewDraft || !isNativeChat(state.chatMessages)) {
    void refreshLastChange(null);
    return;
  }
  const place = chatChangePlace(state.chatDotId, activeApiThreadId());
  void refreshLastChange(place, {
    canRefresh: () => !state.needsSignIn && state.route.name === "chat" && !state.chatNewDraft &&
      chatChangePlace(state.chatDotId, activeApiThreadId()).key === place.key && isNativeChat(state.chatMessages),
    onUpdate: (moved) => {
      if (!moved || state.needsSignIn || state.route.name !== "chat") return;
      if (!mountChatChange(state.chatMessages, place, { busy: Boolean(state.chatStreaming) })) renderKeepingFocus();
    },
  });
}

// A look back can leave a note under an answer minutes after it. Look for one
// while the chat is open, and leave everything else on the screen alone.
let lateNote = { answer: null, checks: 0 };

// A routine writes its answers in its own chat, also while that chat is open.
async function readRoutineAnswers() {
  if (!waitsForResult(state.chatMessages)) {
    if (!setups()) await refreshSetups();
    if (!Object.values(setups()?.routines || {}).some(r => r.thread && r.thread === state.chatThreadId)) return;
  }
  const shown = state.chatMessages, key = composerKey();
  const page = await savedChatPage(state.chatDotId, activeApiThreadId()).catch(() => null);
  if (!page || page.messages.every(row => shown.some(m => m.id === row.id)) || key !== composerKey() || state.chatMessages !== shown ||
      state.route.name !== "chat" || isThere() || state.chatStreaming || state.needsSignIn) return;
  const atEnd = followingReply();
  showSavedPage(page);
  renderKeepingFocus();
  if (atEnd) scrollViewToBottom();
  refreshChatChange();
}

// Check the open conversation independently of the newest titles. A busy computer
// can move it off the first page before the next check.
let lookedAt = "", looking = null;
function canReadElsewhere() {
  return !document.hidden && state.route.name === "chat" && !isThere() && !state.needsSignIn &&
    !state.chatLinkFailed && !state.chatStreaming && !state.chatLoading && !state.chatCreatingThread &&
    !state.chatRetry && !state.chatEdit && !movingChat() && !chatReading;
}

async function readFromElsewhere() {
  if (!canReadElsewhere()) return;
  const dot = state.chatDotId, key = composerKey(), shown = state.chatMessages, seq = chatLoadSeq;
  const thread = !state.chatNewDraft && state.chatThreadId ? activeApiThreadId() : null;
  const revision = currentSessionRevision(), version = historyVersion;
  if (looking?.key === key && looking.seq === seq) return;
  const request = looking = { key, seq };
  const same = () => looking === request && canReadElsewhere() && key === composerKey() &&
    seq === chatLoadSeq && revision === currentSessionRevision() && version === historyVersion && state.chatMessages === shown;
  try {
    const result = await fetchThreads(dot, { limit: 3, watch: thread }).catch(() => null);
    if (!same() || !Array.isArray(result?.threads)) return;
    const { threads, watch } = result;
    const listed = t => state.chatThreads.find(old => old.id === t.id);
    // Attaching a folder elsewhere changes neither the last message nor its
    // timestamp. Refresh the open thread even when it is below the recent list.
    const open = watch?.id === thread ? watch : threads.find(t => t.id === thread);
    const saved = open && listed(open);
    if (saved && Object.hasOwn(open, "project_id") && (saved.project_id || "") !== (open.project_id || "")) {
      resetProjectPlugins(open.project_id);
      state.projectFocusId = open.project_id || "";
      saved.project_id = open.project_id;
      state.chatSendIssue = "The folder changed on another device. Check the folder and access before sending.";
      void askingOff.refresh();
      renderKeepingFocus();
    }
    if (threads.some(t => !listed(t) || listed(t).updated_at !== t.updated_at ||
        Boolean(listed(t).running) !== Boolean(t.running))) await refreshThreadList();
    if (!same() || thread == null || shown.some(m => m.local && m.turn_outcome === "unsaved")) return;
    // Older daemons only return the list. An absent row must not hide a new message.
    const mark = open && JSON.stringify([revision, key, seq, open.updated_at, open.last_message_id, open.project_id, Boolean(open.running)]);
    if (mark && mark === lookedAt) return;
    const page = await savedChatPage(dot, thread).catch(() => null);
    if (!page || !same()) return;
    lookedAt = mark;
    const tail = page.has_more ? shown.slice(-page.messages.length) : shown;
    if (page.messages.length === tail.length && page.messages.every((row, i) =>
        row.id === tail[i].id && row.turn_outcome === tail[i].turn_outcome && row.content === tail[i].content &&
        row.route_plugins_reset === tail[i].route_plugins_reset && JSON.stringify(row.notices) === JSON.stringify(tail[i].notices))) return;
    const atEnd = followingReply();
    showSavedPage(page);
    const last = page.messages.at(-1);
    if (last?.sender === "user" && last.turn_outcome === "running") void followAnswer(last);
    renderKeepingFocus();
    if (atEnd) scrollViewToBottom();
    refreshChatChange();
  } finally {
    if (looking === request) looking = null;
  }
}

async function readLateNote() {
  const answer = state.chatMessages.at(-1);
  const late = notices => (notices || []).filter(n => ["agent_suggestions", "skill_learned"].includes(n?.kind));
  if (!Number.isInteger(answer?.id) || answer.sender === "user" ||
      Date.now() - Date.parse(answer.created_at) > 3600000) return;
  if (lateNote.answer !== answer.id) lateNote = { answer: answer.id, checks: 0 };
  if (++lateNote.checks > 18) return;
  const key = composerKey();
  const rows = await savedChatMessages(state.chatDotId, activeApiThreadId()).catch(() => []);
  const found = late(rows.find(m => m.id === answer.id)?.notices).filter(n => !late(answer.notices).some(old => old.kind === n.kind));
  if (!found.length || key !== composerKey() || state.route.name !== "chat" || state.chatStreaming ||
      state.chatMessages.at(-1) !== answer) return;
  answer.notices = [...(answer.notices || []), ...found];
  const atEnd = followingReply();
  renderKeepingFocus();
  if (atEnd) scrollViewToBottom();
  announce(found[0].text);
}

function reviewChatRetry(question) {
  if (state.chatRetry || state.chatEdit || state.chatLoading || state.needsSignIn || state.chatStreaming || !state.chatThreadId ||
      !state.chatMessages.includes(question) || !questionOutcome(state.chatMessages, question)) return;
  // A silent refresh from opening this chat may still have the older rows.
  // It must not replace the result of the retry's newer history check.
  chatLoadSeq++;
  replyCheck++;
  state.chatRetry = {
    question, key: composerKey(), priorDraft: state.chatDraft, priorFiles: state.chatFiles,
    lastId: state.chatMessages.at(-1)?.id,
  };
  state.chatDraft = withNames(question.content);
  // A question that was never saved still has its files to itself.
  state.chatFiles = question.local ? (question.files || []).map((file) => ({ ...file })) : copiesOf(question.files);
  renderCurrentRoute();
  $("chat-input")?.focus();
}

function editQuestion(question) {
  if (state.chatEdit || state.chatRetry || state.chatStreaming || state.chatCreatingThread || state.needsSignIn) return;
  state.chatEdit = { question, priorDraft: state.chatDraft, priorFiles: state.chatFiles };
  state.chatDraft = withNames(question.content);
  // Taking one out must not change the message above.
  state.chatFiles = (question.files || []).map((file) => ({ ...file }));
  renderCurrentRoute();
  const input = $("chat-input");
  input?.focus();
  input?.setSelectionRange(input.value.length, input.value.length);
}

function cancelEdit() {
  if (!state.chatEdit) return;
  state.chatDraft = state.chatEdit.priorDraft;
  state.chatFiles = state.chatEdit.priorFiles;
  state.chatEdit = null;
  renderCurrentRoute();
  $("chat-input")?.focus();
}

async function attachFiles(list) {
  const key = composerKey();
  const files = await prepareFiles(list, state.chatFiles);
  const noVideo = await videoProblem(files, chatDestination().agent);
  keepOut(files, "video", noVideo);
  if (key !== composerKey() || state.needsSignIn || state.chatCreatingThread) return;
  // A file starts a new chat's draft, just as typing does.
  if (!state.chatThreadId && !state.chatNewDraft) {
    state.chatNewDraft = true;
    setChatAddress();
  }
  state.chatFiles = [...state.chatFiles, ...files];
  announceFiles(files);
  if (state.route.name !== "chat") return;
  renderKeepingFocus();
  $("chat-input")?.focus();
}

function chooseModel() {
  const trigger = $("chat-model-picker");
  if (trigger && !trigger.disabled) return trigger.openMenu();
  window.location.hash = "#/models";
}

// Stop the answer that went over to another model, and let the person pick one.
function stopToChooseModel() {
  const key = composerKey();
  const answer = state.chatAnswer;
  stopChatStream();
  const open = () => {
    if (key !== composerKey() || state.route.name !== "chat") return;
    if (state.chatAnswer === answer) return void window.setTimeout(open, 100);
    chooseModel();
  };
  open();
}

// Commands of the message box that this page answers itself.
function runPageCommand(command) {
  state.chatDraft = command === "/help" ? "/" : "";
  if (command === "/new") return startNewChat();
  renderCurrentRoute();
  if (command === "/model") return chooseModel();
  $("chat-input")?.focus();
}

function cancelChatRetry() {
  if (!state.chatRetry) return;
  state.chatDraft = state.chatRetry.priorDraft;
  state.chatFiles = state.chatRetry.priorFiles;
  state.chatRetry = null;
  renderCurrentRoute();
  $("chat-input")?.focus();
}

async function checkChatRetry(text) {
  const retry = state.chatRetry;
  if (retry.checking || retry.key !== composerKey() || state.chatConnection || state.chatNewDraft) return false;
  const dot = state.chatDotId;
  const thread = activeApiThreadId();
  const before = chatDestination();
  const mode = activeChatMode();
  const seq = chatLoadSeq;
  const current = () => {
    if (retry !== state.chatRetry || retry.key !== composerKey() || state.needsSignIn || seq !== chatLoadSeq ||
        state.route.name !== "chat" || state.chatStreaming || state.chatConnection) return false;
    const dest = chatDestination();
    return dest.agent === before.agent && dest.profile === before.profile &&
      dest.selector === before.selector && dest.agentRouting === before.agentRouting &&
      dest.projectPolicy === before.projectPolicy && dest.project === before.project &&
      activeChatMode() === mode && state.chatDraft.trim() === text;
  };
  retry.checking = true;
  retry.warning = "";
  renderKeepingFocus();
  try {
    const [page, activity] = await Promise.all([savedChatPage(dot, thread), fetchActivity(dot, thread)]);
    if (!current()) return false;
    const rows = page.messages;
    const original = savedQuestion(rows, retry.question);
    if (activity?.running !== false || (activity.dot_id != null && activity.dot_id !== dot) ||
        (activity.thread_id != null && activity.thread_id !== thread) || rows.some(m => m.turn_outcome === "running")) {
      retry.warning = "Eva may still be working. Check the conversation before sending again.";
      return false;
    }
    const unsaved = retry.question.local && retry.question.turn_outcome === "unsaved" &&
      !original && !rows.some(m => m.id > retry.question.after);
    if ((!unsaved && (!original || original.content !== retry.question.content || !questionOutcome(rows, original))) ||
        (typeof retry.lastId === "number" && rows.at(-1)?.id !== retry.lastId)) {
      showSavedPage(page);
      retry.blocked = true;
      retry.warning = "The conversation changed. Cancel this retry and check the latest reply.";
      return false;
    }
    retry.latestId = rows.length ? rows.at(-1).id : 0;
    if (!Number.isSafeInteger(retry.latestId) || retry.latestId < 0) {
      retry.warning = "Couldn’t verify the latest saved message. Refresh the chat first.";
      return false;
    }
    return true;
  } catch (_err) {
    if (current()) retry.warning = "Couldn’t check for a late reply. Reconnect and try again.";
    return false;
  } finally {
    retry.checking = false;
    if (state.chatRetry === retry && state.route.name === "chat" && !state.needsSignIn) renderKeepingFocus();
  }
}

// Something was pressed while the page still loads. The message box says what Eva checks, and the press
// goes on when the agent and its account are known. False when the person did something else meanwhile.
let chatPress = null;
async function destinationKnown() {
  const press = chatPress = {};
  const draft = state.chatDraft, source = composerKey(), revision = currentSessionRevision();
  renderKeepingFocus();
  const waits = () => press === chatPress && state.route.name === "chat" && source === composerKey() &&
    draft === state.chatDraft && revision === currentSessionRevision() && !state.needsSignIn;
  while (waits() && chatDestination().checking) await new Promise(resolve => setTimeout(resolve, 50));
  const goesOn = waits();
  if (press === chatPress) {
    chatPress = null;
    if (state.route.name === "chat" && !state.needsSignIn) renderKeepingFocus();
  }
  return goesOn;
}

// The box cannot show yet what the agent may do, because the level of this computer is still being read.
const accessReading = () => state.workLevelLoading && !state.workLevel;

// Reads that can change what a message names: the settings of the agent, the access, the open chat,
// and what became of a stopped answer.
const unsettled = () => Boolean(agentsReading) || accessReading() || (chatReading && !state.chatNewDraft) ||
  state.chatMessages.some((m) => m.turn_outcome === "checking");

// Enter before the message can go. It goes by itself as soon as the page knows where to, and
// otherwise the reason at the box is read out.
async function sendWhenKnown(text) {
  if (state.chatStreaming || state.chatCreatingThread || state.chatRetry || state.chatConnection) return;
  if (chatDestination().checking && !(await readsDone())) return;
  // Typing can already have made this a new chat that waits for nothing, so the button is drawn again.
  renderKeepingFocus();
  const { issue } = chatDestination();
  // The button has the last word. It also knows when no model is set up.
  if (issue || $("chat-send-btn")?.disabled) announce(issue || $("chat-model-hint")?.textContent || "");
  else await sendTypedMessage(text);
}

function sayUnsent(issue) {
  state.chatSendIssue = issue;
  announce(issue);
  if (state.route.name === "chat") renderKeepingFocus();
}

const CHAT_MOVED = "The conversation changed. Review the latest messages before sending again.";
const AGENT_MOVED = "This agent’s settings changed. Check the model and access, then send again.";

function waitingApprovalCard() {
  const streaming = state.chatStreaming;
  if (!streaming) return null;
  const list = Array.isArray(streaming.approvals) ? streaming.approvals : streaming.approval ? [streaming.approval] : [];
  return list.find((card) => {
    if (!card || String(card.status || "").toLowerCase() !== "pending") return false;
    if (String(card.kind || "").toLowerCase() !== "harness_tool") return false;
    const payload = parseApprovalPayloadSafe(card);
    return typeof payload?.screen?.robot !== "string";
  }) || null;
}

// Track whether the input box was empty when the current waiting card appeared.
// Words already typed or queued before the card appeared never count as an answer.
function syncChatApprovalSeen(draft = state.chatDraft) {
  const card = waitingApprovalCard();
  if (!card) {
    state.chatApprovalSeen = { id: "", clean: false };
    return;
  }
  const empty = !String(draft ?? "").trim() && !String($("chat-input")?.value ?? "").trim() && !goodFiles(state.chatFiles).length;
  if (state.chatApprovalSeen.id !== card.id) {
    state.chatApprovalSeen = { id: card.id, clean: empty };
  } else if (empty) {
    state.chatApprovalSeen.clean = true;
  }
}

function clearChatDraftBox() {
  state.chatDraft = "";
  state.chatFiles = [];
  state.chatSendIssue = "";
  const input = $("chat-input");
  if (input) {
    input.value = "";
    input.rows = 1;
  }
  syncChatApprovalSeen("");
}

function holdChatQueue() {
  if (!state.chatQueue.some((item) => !item.held)) return;
  state.chatQueue = state.chatQueue.map((item) => ({ ...item, held: true }));
  if (state.route.name === "chat" && !state.needsSignIn) renderKeepingFocus();
}

// The stream and the POST can arrive in either order. Only a receipt for this turn
// removes its queue entry, even if the person opened a different conversation.
const queueFor = key => composerKey() === key ? state.chatQueue : state.chatComposers.get(key)?.queue || [];
function receivedChatMessage(answer, receipt) {
  if (!receipt?.accepted || receipt.turn_id !== answer.question.turn_id || typeof receipt.content !== "string") return;
  const queue = queueFor(answer.key);
  const at = queue.findIndex(item => item.id === receipt.submission_id);
  if (at >= 0) queue.splice(at, 1);
  if (state.needsSignIn || answer.key !== composerKey()) return;
  const question = state.chatMessages.find(m => m.sender === "user" && m.turn_id === receipt.turn_id);
  if (question && (at >= 0 || question.content.length < receipt.content.length)) question.content = receipt.content;
  else if (at < 0) return;
  if (at >= 0) announce("Added to this turn.");
  if (state.route.name === "chat") renderKeepingFocus();
}

async function steerChat(item) {
  const answer = state.chatAnswer;
  if (!answer?.view.canSteer || !answer.question.turn_id || !state.chatQueue.includes(item) ||
      item.held || item.files?.length || state.chatQueue.some(q => q.sending) || movingChat() || state.needsSignIn) return;
  const key = answer.key;
  item.sending = true;
  state.chatSendIssue = "";
  renderKeepingFocus();
  let declined = false;
  try {
    const receipt = await request("/api/dots/" + encodeURIComponent(answer.dot) + "/chat/steer", {
      method: "POST", redirect: "error", headers: { "X-Eva-Agent": "active" },
      body: { thread_id: answer.thread, turn_id: answer.question.turn_id, submission_id: item.id, message: item.message },
    });
    declined = receipt?.accepted === false;
    if (receipt?.submission_id === item.id) receivedChatMessage(answer, receipt);
  } catch (err) {
    // A response from Eva can confirm a refusal. A broken connection cannot.
    declined = err.status === 403 && err.code === "not_the_owner_here";
  }
  const waiting = queueFor(key).find(q => q.id === item.id);
  if (waiting) {
    waiting.sending = false;
    // An uncertain delivery must never be repeated automatically. A later receipt can still remove it.
    waiting.deliveryUnknown = !declined;
    if (!declined || answer.left) waiting.held = true;
    if (key === composerKey() && state.route.name === "chat" && !state.needsSignIn) {
      if (declined) state.chatSendIssue = "Eva couldn’t take that message during this turn. It stays in the queue.";
      renderKeepingFocus();
    }
  }
  if (!answer.left && answer.question.turn_outcome === "done") flushChatQueue(key);
}

function flushChatQueue(expectedKey) {
  if (state.needsSignIn || state.route.name !== "chat" || state.chatStreaming || state.chatCreatingThread || movingChat() ||
      state.chatQueue.some(item => item.sending)) return;
  if (expectedKey && expectedKey !== composerKey()) return;
  const at = state.chatQueue.findIndex((item) => !item.held);
  if (at === -1) return;
  const [next] = state.chatQueue.splice(at, 1);
  renderKeepingFocus();
  void sendQueuedChatItem(next);
}

// A message that did not go, for whatever reason, waits again until the person sends it.
async function sendQueuedChatItem(item) {
  const key = composerKey(), place = { dot: state.chatDotId, thread: state.chatThreadId, isNew: false };
  const queued = { files: item.files || [], went: false };
  try {
    await sendChatMessage(item.message, item.project, true, null, true, queued);
  } finally {
    const back = { ...item, held: true };
    if (!queued.went && key === composerKey()) {
      state.chatQueue = [back, ...state.chatQueue];
      if (state.route.name === "chat" && !state.needsSignIn) renderKeepingFocus();
    } else if (!queued.went) {
      const kept = state.chatComposers.get(key) || place;
      state.chatComposers.set(key, { ...kept, queue: [back, ...(kept.queue || [])] });
    }
  }
}

async function answerWaitingCard(card, text, files, project) {
  const trimmed = String(text || "").trim();
  const word = trimmed.toLowerCase();
  clearChatDraftBox();
  if (!files.length && /^(yes|y|ja|ok)$/.test(word)) {
    return handleDecideApproval(card.id, "approve", "");
  }
  if (!files.length && /^(no|n|nej)$/.test(word)) {
    return handleDecideApproval(card.id, "decline", "");
  }
  // Other words mean "do this instead": pass them with the denial when the daemon can carry them.
  if (!files.length && trimmed.length <= 2000) {
    return handleDecideApproval(card.id, "decline", trimmed);
  }
  state.chatQueue = [...state.chatQueue, { id: newIdempotencyKey(), message: trimmed, files, project, mode: "next", held: false }];
  renderKeepingFocus();
  // All of it goes as the next message, so the no carries none of it.
  return handleDecideApproval(card.id, "decline", "");
}

// How an agent looks and writes may change in another window without a word. Everything else in its
// settings says where a message goes or what the agent may do, so a change of it is shown first.
const LOOKS = new Set(["color", "avatar", "portrait", "pinned", "style"]);
// An agent without saved settings has these.
const USUAL = { workers: 4, internet: true, shared_memory: true };
const isUsual = (name, value) => name in USUAL ? value === USUAL[name]
  : !value || value === "off" || (Array.isArray(value) ? !value.length : value.engine === "");

function agentTerms() {
  const { archived = false, options = {} } = state.agentSettings[state.chatDotId] || {};
  // Whether it may change files stands with the agent, not in its settings.
  const { capability = "" } = state.dots.find((dot) => dot.id === state.chatDotId) || {};
  return JSON.stringify([archived, capability,
    Object.entries(options).filter(([name, value]) => !LOOKS.has(name) && !isUsual(name, value)).sort()]);
}

const agentRevisionNow = () => state.agentSettings[state.chatDotId]?.revision || 0;

const REVIEWED = ["agent", "profile", "profileModel", "selector", "project", "mode", "projectTools", "projectPolicy", "agentRouting", "nativeReview"];
const sameChoice = (a, b) => REVIEWED.every((name) => a[name] === b[name]);

const unread = () => !state.chatLoaded && !state.chatNewDraft;

// A message waits for the reads that still run and then goes by itself. When they bring something the
// person has not seen, it stays in the box and the page says so.
async function readsDone() {
  if (unread() && !state.chatLoading) void loadChatData();
  if (!state.agentsKnown && !agentsReading) void refreshAgents();
  const before = chatDestination(), position = latestSavedMessage();
  const incomplete = before.checking || accessReading() || state.chatLoading;
  // Null: the person has not seen any yet, or changes them on this page.
  const terms = state.agentsKnown && !agentsReading?.own ? agentTerms() : null;
  const shown = !state.chatLoading || state.chatMessages.length > 0;
  const stopped = state.chatMessages.findLast((m) => m.turn_outcome === "checking");
  if (!(await destinationKnown())) return false;
  if (unread()) {
    sayUnsent(state.chatError || "Could not load conversation.");
    return false;
  }
  const news = shown ? state.chatMessages.filter((m) => Number.isSafeInteger(m.id) && m.id > position) : [];
  const asked = news.filter((m) => m.sender === "user");
  // The stopped question and its answer are the person's own.
  if (stopped ? asked.length > 1 || asked.some((m) => m.content !== stopped.content) : news.length) sayUnsent(CHAT_MOVED);
  else if ((terms && terms !== agentTerms()) || (!incomplete && !sameChoice(before, chatDestination()))) sayUnsent(AGENT_MOVED);
  else return true;
  return false;
}

// Two discussions can use the same folder. Pick the actual thread, never
// concatenate transcripts or reuse an approval from another conversation.
async function openProjectConversations(project) {
  const revision = currentSessionRevision();
  const ui = sheet("Eva chats in " + project.name, { center: true });
  const current = () => ui.dialog.open && !state.needsSignIn && revision === currentSessionRevision();
  const open = id => {
    if (!current()) return;
    ui.close();
    if (id) openChatThread("eva", id);
    else openNewChat(project.id, "eva");
  };
  ui.foot.append(sheetAction("New chat", () => open(""), "primary", "plus"));
  ui.body.append(sheetNote("Looking for chats…"));
  try {
    const { threads } = await fetchThreads("eva");
    if (!current()) return;
    const matches = threads.filter(t => t.project_id === project.id && !t.archived_at);
    ui.body.replaceChildren(sheetNote(matches.length
      ? "Pick up where you left off. Ask a question or make a change in the same chat."
      : "Ask questions and work on files in one chat. Choose access beside the folder."),
      ...matches.map(t => sheetAction(t.title || "Conversation", () => open(t.id), "", "chat")));
  } catch {
    if (current()) ui.body.replaceChildren(sheetNote("Couldn’t load your chats. Close this window and try again.", "error"));
  }
}

// Only the unsent text crosses views. Keep a way back to the same Work session in this tab.
let workLink = null;
function linkedWork() {
  return workLink && currentSessionRevision() === workLink.revision && composerKey() === workLink.key &&
    activeChatProjectId() === workLink.project;
}

function openWorkChat(project, raw, session = "") {
  if (state.needsSignIn || state.chatCreatingThread || state.route.name !== "work") return "Wait for Chat to finish opening.";
  const key = composerKey("eva", "", true, project);
  const saved = state.chatComposers.get(key);
  const text = protectedDraftText(raw);
  const inUse = composerKey() === key
    ? state.chatFiles.length || state.chatEdit || state.chatRetry || state.chatQueue.length || state.chatDraft && state.chatDraft !== text
    : saved && (saved.files?.length || saved.edit || saved.retry || saved.queue?.length || saved.draft && saved.draft !== text);
  if (text && inUse) return "There’s already a Chat draft for this project. Finish it first. Your Work draft is still here.";
  state.firstStepsChecked = true;
  startNewChat(project, "eva");
  if (text) state.chatDraft = text;
  workLink = session && !inUse ? { key, session, project, before: text, revision: currentSessionRevision() } : null;
  state.setupChatFocus = key;
  window.location.hash = "#/";
  return true;
}

function returnToWork(text) {
  if (!linkedWork() || state.needsSignIn || state.chatCreatingThread || state.chatStreaming || state.chatRetry) return;
  if (state.chatFiles.length || !returnWorkDraft(workLink.session, workLink.before, protectedDraftText(text))) {
    state.chatSendIssue = state.chatFiles.length ? "Remove attachments before changing views."
      : "Couldn’t move this text safely. Check the draft in your Work session.";
    renderKeepingFocus();
    return;
  }
  state.chatDraft = "";
  workLink = null;
}

// This is an explicit handoff of the editor contents, never of the previous
// turns, tool permissions or a saved Work profile. No session starts here.
async function openChatTask(rawText, project, rendered) {
  const draft = state.chatDraft;
  const files = state.chatFiles;
  const source = composerKey();
  const revision = currentSessionRevision();
  if (chatAsking().busy || movingChat() || draft !== rawText || state.chatConnection || state.chatStreaming || state.chatCreatingThread ||
      state.needsSignIn || state.chatRetry || state.route.name !== "chat") return;
  const explain = message => {
    state.chatSendIssue = message;
    renderKeepingFocus();
  };
  if (isDesktopCommand(rawText)) {
    explain("Choose Computer Use to review a local desktop request.");
    return;
  }
  if (isSettingsCommand(rawText.trim()) || ["/today", "/watch-factory"].includes(rawText.trim())) {
    explain("Use Send for an Eva shortcut. To start a task, describe the work instead.");
    return;
  }
  const current = () => {
    const now = chatDestination();
    return revision === currentSessionRevision() && source === composerKey() && draft === state.chatDraft &&
      !state.needsSignIn && !state.chatRetry && !state.chatConnection && !state.chatStreaming &&
      !state.chatCreatingThread && !movingChat() && project === now.project && rendered.agent === now.agent && rendered.profile === now.profile &&
      !chatAsking().busy && (rendered.checking || (rendered.selector === now.selector && rendered.mode === now.mode));
  };
  const stillHere = () => state.route.name === "chat" && current();
  if (!stillHere()) return;
  if (chatDestination().checking) {
    if (!(await destinationKnown())) return;
    rendered = chatDestination();
    if (!stillHere()) return;
  }
  const dest = chatDestination();
  const agent = rendered.agent;
  const profile = rendered.profile;
  const planning = agent === "harness" && dest.mode === "plan";
  const route = (d = dest) => routeFromChat(agent, profile, state.chatAccounts,
    planning ? "read_only" : d.projectPolicy === "full" ? "smart" : d.projectPolicy, d.selector);
  if (dest.issue && !dest.pluginIssue) {
    explain(dest.issue);
    return;
  }
  if (!route()) {
    explain(["pi", "agy", "antigravity", "classic"].includes(agent)
      ? chatEngineLabel(agent) + " is available in Chat only. Choose a Work agent such as OMP to take this draft into Work."
      : "This account cannot start a Work session. Choose another account here first.");
    return;
  }
  const review = folder => {
    if (!folder?.id || !stillHere()) return;
    const refreshed = chatDestination();
    const match = route(refreshed);
    if (!match || refreshed.checking || refreshed.issue && !refreshed.pluginIssue) {
      explain("The selected account changed. Check it before opening Work.");
      return;
    }
    const text = protectedDraftText(draft.trim());
    state.chatSendIssue = "";
    if (match.harness === "omp" && !match.model_connection && state.chatOmpModel) {
      match.sourceProfile.preset = state.chatOmpModel;
    } else if (CLI_MODEL_AGENTS.includes(match.harness) && refreshed.selector) {
      match.sourceProfile.agent_model = refreshed.selector;
    }
    const allowEverything = planning ? null : refreshed.accessOptions && chatAsking().isOff()
      ? boxesFor(chatAsking().state)
      : refreshed.accessOptions && refreshed.projectPolicy === "full"
        ? { in_my_name: false, deletes: false }
        : null;
    prepareWorkLaunch(folder.id, text, {
      ...match, fromChat: true, allowEverything, chatPlugins: Boolean(refreshed.plugins?.length), files,
      onChat: edited => {
        if (!current()) return "The original chat changed. Your Work draft is still here.";
        state.chatDraft = protectedDraftText(edited);
        window.location.hash = "#/";
        return true;
      },
      onStarted: sent => {
        if (sent !== text || draft.trim() !== text || !current()) return;
        state.chatDraft = "";
        state.chatFiles = [];
      },
    });
    window.location.hash = "#/work?launch=review";
  };
  if (project) return review({ id: project });
  // Initial discovery can lag behind the provider list. A missing result
  // is different from an empty list. Never decide to add a folder on error.
  let folders = state.projects, suggestions = state.projectSuggestions;
  if (!Array.isArray(folders) || !folders.length) {
    const result = await fetchProjectsSettled({ suggestions: true });
    if (!stillHere() || $("project-dialog")?.open) return;
    if (!result.ok || !Array.isArray(result.value?.projects)) {
      explain("Couldn’t load projects. Refresh and try again. Your draft is still here.");
      return;
    }
    folders = result.value.projects;
    suggestions = result.value.suggestions;
  }
  chooseTaskProject({ projects: folders, suggestions, onPick: review });
}

function stageRemoteExcerpt(text,key,session,original) {
  if(!text || session!==currentSessionRevision() || key!==composerKey() || templateChatBlock() ||
    state.needsSignIn || state.route.name!=="chat" || movingChat() || $("chat-input")?.value!==original)return false;
  state.chatDraft=protectedDraftText(text);
  renderKeepingFocus();
  announce("Terminal excerpt added to your draft. Check it before sending.");
  return true;
}

function planChatWork(rawText, project) {
  if (state.needsSignIn || state.chatRetry || state.route.name!=="chat" || movingChat()) return;
  const source=composerKey(), revision=currentSessionRevision();
  const task=protectedDraftText(rawText.trim().replace(/^\/team(?:\s+|$)/i,""));
  const agent=state.dots.find(d=>d.id===state.chatDotId);
  reviewWorkPlan({agent,task,project,onStarted:()=>{
    if(state.route.name==="chat" && state.chatDraft===rawText && revision===currentSessionRevision() && source===composerKey()){
      state.chatDraft="";
      renderKeepingFocus();
    }
  }});
}

// The local schedule editor has its own Native model choice, independent
// of the main chat's selected model. Never turn a queued reply,
// a request for a plan or the contents of an attachment into a recurring task.
function quickAgent(project, active, saved) {
  const session = currentSessionRevision();
  const current = () => session === currentSessionRevision() && !state.needsSignIn && active();
  if (!current()) return;
  openSchedule({
    project, assistant:true, text:"", thread:"", source:"eva", current,
    agents:state.dots.filter(d => d.enabled && !state.agentSettings[d.id]?.archived),
    created:id => {
      if (current() && saved) saved(id);
      else if (session === currentSessionRevision()) refreshAgents(true);
    },
  });
}

function canSchedule() {
  return healthHasFeature("chat_schedule") && (desktopChatHere() || askingOff.state?.chat_schedule_here === true) && !state.needsSignIn && !isThere() && state.route.name === "chat"
    && !state.chatEdit && !state.chatRetry && !state.chatReview
    && !state.chatStreaming && !state.chatCreatingThread && !state.chatQueue.length
    && ["chat", "freeform", "build"].includes(activeChatMode()) && !movingChat();
}

function planSchedule(raw, project, manual = false, assistant = false) {
  if (!canSchedule() || state.chatFiles.length || $("chat-input")?.value !== raw) return false;
  const text = protectedDraftText(raw).trim();
  if (!manual) assistant = assistantIntent(text);
  if (!manual && !assistant && !scheduleIntent(text)) return false;
  const key = composerKey(), revision = currentSessionRevision();
  const here = () => state.route.name === "chat" && !state.needsSignIn && revision === currentSessionRevision()
    && key === composerKey() && $("chat-input")?.value === raw;
  openSchedule({
    paired: assistant ? [] : pairedComputers().flatMap(eva =>
      (eva.overview?.routines || []).filter(r => r.on && r.name)
        .map(r => ({computer:eva.name, title:r.name, schedule:r.schedule}))).slice(0, 12),
    assistant, useAgent: id => { if (here()) selectChatDot(id); },
    localAdvice: healthHasFeature("local_schedule_advice"),
    text, source: state.chatDotId, thread: state.chatNewDraft ? "" : state.chatThreadId || "",
    agents: state.dots.filter(d => d.enabled !== false && !state.agentSettings[d.id]?.archived),
    current: here,
    sendOnce: manual ? null : () => {
      if (here()) sendTypedMessage(raw, project, true);
    },
    created: () => {
      if (here()) clearChatDraftBox();
      if (revision === currentSessionRevision()) refreshAgents(true);
    },
  });
  return true;
}

// The host holds a key from the message before the message goes, so the card that connects an app can use it.
async function sendTypedMessage(text, project, skipSchedule = false) {
  let kept = text;
  const keeping = keepDraftSecrets(protectedDraftText(text));
  if (keeping) {
    if (state.chatKeepsKey) return;
    state.chatKeepsKey = true;
    const source = composerKey(), revision = currentSessionRevision();
    kept = await keeping.finally(() => { state.chatKeepsKey = false; });
    if (state.route.name !== "chat" || source !== composerKey() || revision !== currentSessionRevision()) return;
    if (state.chatDraft === text) state.chatDraft = kept;
    if ($("chat-input")?.value === text) $("chat-input").value = kept;
  }
  if (state.chatStreaming || state.chatQueue.some(item => item.sending)) {
    const clean = protectedDraftText(String(kept || "")).trim();
    const files = goodFiles(state.chatFiles);
    if (!clean && !files.length) return;
    const card = waitingApprovalCard();
    if (card && state.chatApprovalSeen.id === card.id && state.chatApprovalSeen.clean) {
      return answerWaitingCard(card, clean, files, project);
    }
    state.chatQueue = [...state.chatQueue, { id: newIdempotencyKey(), message: clean, files, project, mode: "next", held: false }];
    clearChatDraftBox();
    return renderKeepingFocus();
  }
  if (state.chatQueue.some((item) => item.held)) {
    const clean = protectedDraftText(String(kept || "")).trim();
    const files = goodFiles(state.chatFiles);
    if (!clean && !files.length) return;
    const list = state.chatQueue.filter(item => !item.deliveryUnknown).map(item => ({ ...item, held: false }));
    list.push({ id: newIdempotencyKey(), message: clean, files, project, mode: "next", held: false });
    const [first, ...rest] = list;
    state.chatQueue = [...state.chatQueue.filter(item => item.deliveryUnknown), ...rest];
    clearChatDraftBox();
    renderKeepingFocus();
    return sendQueuedChatItem(first);
  }
  if (!skipSchedule && !keeping && planSchedule(kept, project)) return;
  return sendChatMessage(kept, project);
}

// `continuing` sends a message that is not in the message box, so the draft there stays.
// `again` is the saved question that Regenerate answers a second time.
async function sendChatMessage(rawText, project = state.chatReviewProject ?? activeChatProjectId(), continuing = false, again = null, checkSignIn = true, queued = null) {
  const first = state.chatNewDraft || !state.chatThreadId ? threadCreateSeq : null;
  const rawDraft = protectedDraftText(String(rawText || ""));
  const original = rawDraft.trim();
  let text = original;
  let files = again ? again.files || [] : queued ? queued.files : continuing ? [] : goodFiles(state.chatFiles);
  if ((!text && !files.length) || state.chatStreaming || state.chatCreatingThread || state.needsSignIn || movingChat()) return;
  const retry = state.chatRetry;
  const edit = continuing ? null : state.chatEdit;
  const replaced = again || edit?.question || null;
  if (pageCommand(original) && !continuing && !retry) return runPageCommand(pageCommand(original));
  if(/^\/remote(?:\s|$)/i.test(original)){
    if(!continuing && !retry && $("chat-input")?.value===rawText){
      const o=state.agentSettings[state.chatDotId]?.options;
      const brief=original.slice(7).trim();
      const session=currentSessionRevision(), key=composerKey();
      remoteSessions({target:o?.remote_computer,folder:o?.remote_folder,brief,
        onDraft:brief ? null : text=>stageRemoteExcerpt(text,key,session,rawText)});
    }
    return;
  }
  if(/^\/team(?:\s|$)/i.test(original)){
    if(!continuing && !retry && $("chat-input")?.value===rawText)planChatWork(rawText,project);
    return;
  }
  let desktop;
  if (isDesktopCommand(rawText)) {
    // A user can request a desktop review while the conversation is loading.
    // Wait for that read, and only open the review for the original selection.
    if (state.chatLoading && activeChatMode() !== "plan" && /^\/desktop +ask +/i.test(rawText.trim())) {
      const initial = chatDestination();
      const seq = chatLoadSeq;
      const route = state.route;
      const session = currentSessionRevision();
      await chatRead;
      if (seq !== chatLoadSeq || session !== currentSessionRevision() || state.route !== route ||
          state.chatLoading || state.chatError || state.needsSignIn || state.chatStreaming || state.chatRetry ||
          state.chatCreatingThread || movingChat() || activeChatMode() === "plan" || state.chatDraft !== rawText ||
          document.querySelector("dialog[open]")) return;
      const current = chatDestination();
      if (initial.agent !== current.agent || initial.profile !== current.profile ||
          initial.project !== current.project) {
        state.chatSendIssue = "The destination changed while Chat loaded. Check it and open Computer Use again.";
        renderKeepingFocus();
        return;
      }
    }
    const input = $("chat-input");
    if (continuing || retry || state.route.name !== "chat" || input?.value !== rawText) return;
    const target = chatDestination();
    const available = () => state.chatDotId === "eva" && !state.chatConnection && activeChatMode() !== "plan" &&
      target.guarded && target.agent === "harness" && target.profile && !target.issue &&
      !state.projects?.some(p => p.id === target.project && p.sandbox_enabled);
    desktop = await openDesktopChat(healthHasFeature("desktop_review"), input, available() ? target : null);
    if (!desktop || !available() || state.route.name !== "chat" || state.chatDraft !== rawText ||
        state.chatRetry || state.needsSignIn || state.chatStreaming || state.chatCreatingThread || movingChat()) return;
    const after = chatDestination();
    if (after.agent !== target.agent || after.profile !== target.profile || after.project !== target.project ||
        after.plugins !== target.plugins || after.label !== target.label || after.issue) return;
    text = protectedDraftText(desktop.question);
  }
  if (templateQuery(text) !== null) {
    if (!continuing && !retry) handleTemplateCommand($("chat-input"), "Chat");
    return;
  }
  if (retry && (retry.blocked || continuing || isSettingsCommand(text) || !(await checkChatRetry(text)))) return;
  if (retry && (retry !== state.chatRetry || retry.key !== composerKey() || state.chatConnection || state.needsSignIn)) return;
  // Handle local commands before any Chat activity or Work handoff.
  if (isSettingsCommand(text)) {
    state.chatDraft = "";
    const input = $("chat-input");
    if (input) {
      input.value = "";
      input.dispatchEvent(new Event("input"));
    }
    openSettingsGuide(text);
    return;
  }
  // Only a Work-only connection gets here. Direct accounts use guarded Chat
  // routing below, including review of any change to an existing conversation.
  if (state.chatConnection) {
    const harness = chatDestination().agent;
    if (continuing || !project || modelConnectionInfo(state.chatAccounts, harness, state.chatConnection).blocked) return;
    const draft = state.chatDraft;
    const source = composerKey();
    const account = state.chatConnection;
    prepareWorkLaunch(project, text, {
      harness,
      model_connection: account,
      onStarted: (sent) => {
        if (sent !== text || draft.trim() !== text || source !== composerKey() ||
            state.chatDraft !== draft || state.chatConnection !== account) return;
        // A Work account is only for the reviewed draft. Restore this agent's
        // Chat sign-in even if the user chose a different account in Work.
        const profile = state.chatTarget?.accounts.get(harness);
        if (profile) selectChatTarget(harness, profile);
        state.chatDraft = "";
        state.chatConnection = "";
        state.chatReviewProject = null;
      },
    });
    window.location.hash = "#/work?launch=review";
    return;
  }
  if (text === "/watch-factory" || text === "/today") {
    state.chatDraft = "";
    window.location.hash = "#" + text;
    return;
  }

  if ((unread() || !state.agentsKnown || unsettled() || chatDestination().checking) && !(await readsDone())) return;
  // Another window may have let an outside model take over since this page read the menu.
  const before = chatDestination();
  if (before.local) {
    const place = composerKey(), revision = currentSessionRevision();
    await Promise.all([loadMenu({ force: true }), before.localPin && loadChatAccounts()]);
    if (state.route.name !== "chat" || place !== composerKey() || revision !== currentSessionRevision() ||
        (!continuing && state.chatDraft.trim() !== original)) return sayUnsent("The draft or destination changed. Review it before sending.");
    const now = chatDestination();
    if (!now.local || (before.localPin && !now.localPin)) {
      renderKeepingFocus();
      if (now.issue) return announce(now.issue);
      // A regular chat can still show its existing confirmation below.
      if (before.localPin || !now.ask) return sayUnsent("The model destination changed. Review it before sending.");
    }
  }
  if (!continuing && (!sameFiles(files, goodFiles(state.chatFiles)) || edit !== state.chatEdit || retry !== state.chatRetry)) {
    return sayUnsent("The draft or destination changed. Review it before sending.");
  }
  if (state.chatNaming) return;
  text = withLinks(text);
  if (namesComputers(text)) {
    state.chatNaming = true;
    const [written, writtenIn] = [state.chatDraft, composerKey()];
    text = await withComputers(text, { agent: state.chatDotId, native: chatDestination().agent === "harness" });
    state.chatNaming = false;
    if (state.route.name !== "chat" || writtenIn !== composerKey()) return;
    if (!continuing && state.chatDraft !== written) return sayUnsent("The draft or destination changed. Review it before sending.");
  }
  const destination = chatDestination();
  if (state.chatCreatingThread || state.chatStreaming || state.needsSignIn || movingChat()) return;
  // The line at the box already shows it.
  if (destination.issue) return announce(destination.issue);
  if (destination.agent === "omp" && !destination.profile && !state.chatConnection && state.chatOmpModel) {
    const preset = state.chatAccounts?.omp_presets?.find(p => p.name === state.chatOmpModel);
    if (preset?.ready === false) {
      state.chatSendIssue = (preset.detail || "This preset is unavailable.") + " Choose another model to send.";
      announce(state.chatSendIssue);
      renderKeepingFocus();
      return;
    }
  }
  state.chatSendIssue = "";
  const position = latestSavedMessage();
  let targetKey = composerKey();
  const revision = currentSessionRevision();
  const modeAtSend = destination.mode;
  const terms = agentTerms(), agentRevision = agentRevisionNow();
  const modelAtSend = destination.selector;
  const routeChanged = after => !sameChoice(after, destination) || terms !== agentTerms();
  if (destination.ask) {
    if (!(await confirmChatHandoff(destination))) return;
    const after = chatDestination();
    if (state.needsSignIn || state.route.name !== "chat" || targetKey !== composerKey() ||
        revision !== currentSessionRevision() || state.chatStreaming || state.chatCreatingThread || movingChat()) return;
    if (after.issue || routeChanged(after) || state.chatConnection ||
        after.plugins !== destination.plugins || position !== latestSavedMessage() ||
        (!continuing && (state.chatDraft.trim() !== original || !sameFiles(files, state.chatFiles))) || retry !== state.chatRetry) {
      return sayUnsent(position !== latestSavedMessage() ? CHAT_MOVED : "The draft or destination changed. Review it before sending.");
    }
  }
  const guarded = destination.guarded;
  const route = guarded ? {
    ...(destination.limitChange ? { plugins: destination.limitChange } : {}),
    ...(destination.projectTools ? { project_tools: true } : {}),
    expected_project_id: destination.project,
    agent: destination.agent, profile_id: destination.profile || "default", confirm_history: destination.review,
  } : null;

  if (!state.welcomeDismissed) {
    state.welcomeDismissed = true;
    writeStorage(WELCOME_DISMISSED_STORAGE_KEY, "1");
  }

  // Another press may have made this draft into a chat while we checked the model.
  if (first !== null && first !== threadCreateSeq) return;
  chatLoadSeq++;
  state.chatLoading = false;
  state.chatError = "";

  // A chat that this message starts. It goes again when nothing was sent.
  let started = null;
  // If starting a new chat (or no thread exists yet), create a titled thread first so it appears immediately and persists.
  if (state.chatNewDraft || !state.chatThreadId) {
    const attempt = ++threadCreateSeq;
    const draft = state.chatDraft;
    const selectedProject = activeChatProjectId();
    const selectedFiles = [...state.chatFiles];
    const current = () => attempt === threadCreateSeq && state.route.name === "chat" &&
      targetKey === composerKey() && !state.needsSignIn && revision === currentSessionRevision();
    const unchanged = () => {
      if (!current()) return false;
      const after = chatDestination();
      if (draft !== state.chatDraft || selectedProject !== activeChatProjectId() ||
          selectedFiles.length !== state.chatFiles.length || selectedFiles.some((f, i) => f !== state.chatFiles[i]) ||
          after.plugins !== destination.plugins || after.issue || routeChanged(after) ||
          state.chatConnection || state.chatStreaming || retry !== state.chatRetry) {
        throw new Error("The draft or destination changed. Review it before sending.");
      }
      return true;
    };
    state.chatCreatingThread = true;
    renderCurrentRoute();
    try {
      if (selectedProject && !state.projects?.some(p => p.id === selectedProject && p.shown !== false)) {
        throw new Error("That project is unavailable. Choose a folder again before sending.");
      }
      const createdRes = await createThread(state.chatDotId, titleFromFirstWords(withoutLocks(withoutLinks(text)) || files[0].name), selectedProject);
      const created = createdRes && createdRes.thread ? createdRes.thread : null;
      if (!unchanged()) return;
      if (!created?.id || (created.project_id || "") !== selectedProject) {
        throw new Error("Could not verify the new chat and folder. Refresh before sending.");
      }
      const saved = enterCreatedThread(targetKey, created);
      targetKey = composerKey();
      if (!await saved) throw new Error(askingOff.error || "Could not confirm Allow everything. Check the mode before sending.");
      if (!unchanged()) return;
      started = { id: created.id, project: selectedProject };
    } catch (err) {
      if (!current() || err?.unauthorized) return;
      state.chatCreatingThread = false;
      if (state.chatThreadId) {
        return sayUnsent(err?.message || "Check this chat’s permissions before sending.");
      }
      state.chatError = err && err.message ? err.message : "Could not start a new chat.";
      renderCurrentRoute();
      return;
    } finally {
      if (attempt === threadCreateSeq) state.chatCreatingThread = false;
    }
  }

  const apiThreadId = state.chatThreadId === DEFAULT_THREAD_ID ? "" : state.chatThreadId;
  if (files.some((f) => !f.id)) {
    const key = composerKey();
    const waiting = () => state.route.name === "chat" && key === composerKey() && !state.needsSignIn &&
      revision === currentSessionRevision();
    state.chatCreatingThread = true;
    state.chatSendingFiles = true;
    renderCurrentRoute();
    let problem = "";
    try {
      problem = await videoProblem(files, destination.agent);
      // A file that was taken out on the way does not go along.
      if (!problem) files = await sendFiles(chatPlace(state.chatDotId, apiThreadId), files);
      if (!problem && !text && !files.length) problem = "The files were taken out, so nothing was sent.";
    } catch (err) {
      problem = err?.message || "Could not send the files. Try again.";
    }
    state.chatCreatingThread = false;
    state.chatSendingFiles = false;
    if (!waiting()) return;
    const after = chatDestination();
    if (!problem && ((!continuing && (!sameFiles(files, state.chatFiles) || state.chatDraft.trim() !== original)) || after.issue || routeChanged(after) ||
        after.agent !== destination.agent || after.profile !== destination.profile || after.project !== destination.project)) {
      problem = "The draft or destination changed. Review it before sending.";
    }
    if (problem) {
      state.chatSendIssue = problem;
      announce(problem);
      renderCurrentRoute();
      return;
    }
  }

  writeSession(TAB_MODEL_KEY, "");
  if (queued) queued.went = true;
  if (!continuing) {
    state.chatDraft = (retry || edit)?.priorDraft || "";
    state.chatFiles = (retry || edit)?.priorFiles || [];
    state.chatEdit = null;
  }
  state.chatRetry = null;

  const userMsg = {
    id: "local-user-" + Date.now(),
    sender: "user",
    content: text,
    files,
    local: true,
    route_engine: destination.agent, route_profile: destination.profile || null,
    route_model: modelAtSend || null,
    route_plugins: destination.limitChange?.native?.accounts ?? destination.plugins,
    route_native: destination.limitChange?.native,
    after: Math.max(0, ...state.chatMessages.map(m => Number(m.id) || 0)),
  };
  // Remember this choice on the scoped question, even when a reply fails.
  // Never send an explicit reset on a later message by accident.
  state.chatPluginDraft = undefined;
  if (!state.chatMessages.length) {
    // A chat made by sharing a screen has no name until its first message.
    state.chatThreads = state.chatThreads.map((t) =>
      t.id === state.chatThreadId && t.title === "New Chat" ? { ...t, title: titleFromFirstWords(withoutLocks(text) || files[0]?.name || "") } : t);
  }
  const from = replaced ? state.chatMessages.findIndex((m) => m.id === replaced.id) : -1;
  state.chatMessages = [...(from < 0 ? state.chatMessages : state.chatMessages.slice(0, from)), userMsg];

  const answer = readAnswer(userMsg, destination.agentRouting);
  const signal = answer.controller.signal;
  const here = () => state.chatAnswer === answer;
  const review = desktop && desktopStream(desktop, signal, () => {
    const now = chatDestination();
    return state.route.name === "chat" && here() && currentSessionRevision() === revision &&
      !state.needsSignIn && !state.chatConnection && !movingChat() &&
      now.agent === "harness" && now.profile === desktop.profile && now.project === destination.project &&
      !now.issue && activeChatMode() !== "plan";
  });
  renderCurrentRoute();
  scrollViewToBottom();

  // Nothing was saved yet, and only settings that do not matter for this message moved: send it once more.
  const reviewed = chatDestination(), lastSeen = retry?.latestId ?? position;
  const onlySettingsMoved = async (err, sent) => {
    if (err?.code !== "chat_changed" || !here() || answer.saved || desktop || !guarded) return false;
    if (!(await refreshAgents()) || agentRevisionNow() === sent) return false;
    const rows = await savedChatMessages(state.chatDotId, apiThreadId).catch(() => null);
    return Boolean(rows) && here() && !signal.aborted && !answer.saved && !state.needsSignIn &&
      revision === currentSessionRevision() && (rows.at(-1)?.id ?? 0) === lastSeen &&
      terms === agentTerms() && sameChoice(reviewed, chatDestination());
  };

  let reconcile = false;
  let mood = "";
  let signInFailed = false;
  try {
    const activeEngine = destination.agent;
    const chatModel = modelAtSend;
    const send = (revision) => streamChat(
      state.chatDotId,
      {
        message: text,
        thread_id: apiThreadId,
        files: files.map((f) => f.id),
        replace_from: replaced?.id ?? null,
        latest_message_id: retry?.latestId ?? position,
        route,
        chat_mode: modeAtSend,
        chat_engine: activeEngine,
        chat_model: chatModel,
        agentRevision: revision, projectPolicy: !destination.modeChosen && ["smart", "edits"].includes(destination.projectPolicy) ? "usual" : destination.projectPolicy, agentRouting: destination.agentRouting, nativeReview: destination.nativeReview,
        checkSignIn: checkSignIn && !destination.profile && CLI_MODEL_AGENTS.includes(activeEngine),
      },
      { ...answer.handlers, onDesktopRequest: review?.receive },
    );
    // A real change since the press keeps the old number, so Eva refuses the message.
    const sent = terms === agentTerms() ? agentRevisionNow() : agentRevision;
    const result = await send(sent).catch(async (err) => {
      if (await onlySettingsMoved(err, sent)) return send(agentRevisionNow());
      throw err;
    });
    const done = await answer.finish(result);
    if (!here() || state.needsSignIn) return;
    reconcile = done.missing;
    mood = moodAfter(answer, done.message);
    showReply(done.message);
  } catch (err) {
    if (state.needsSignIn) return;
    if (!here()) {
      if (!answer.saved && !continuing) keepDraft(answer, rawDraft);
      if (!answer.saved && queued) queued.went = false;
      return;
    }
    const conflict = ["chat_changed", "chat_busy"].includes(err?.code);
    // Nothing was saved when Eva stopped the message before the agent started.
    const unsent = err?.code === "sign_in_required" && err.status === 409;
    const refused = unsent || ["chat_route", "chat_file"].includes(err?.code) || (err?.code === "disk_full" && !answer.saved);
    if (refused || (!retry && conflict) || (desktop && err?.code === "local_desktop")) {
      if (queued) queued.went = false;
      state.chatMessages = state.chatMessages.filter(m => m !== userMsg);
      if (destination.plugins) {
        const stale = conflict && isVendorEngine(destination.agent);
        pinChatPlugins(stale ? NO_CHAT_PLUGINS : destination.plugins, destination.project);
      }
      if (!continuing && (!state.chatDraft || state.chatDraft === (retry || edit)?.priorDraft)) {
        state.chatDraft = rawDraft;
        state.chatFiles = files;
        state.chatEdit = edit;
      } else if (!continuing && !retry && !edit) {
        // Something new was typed since. The message waits before it.
        state.chatDraft = rawDraft + "\n\n" + state.chatDraft;
        state.chatFiles = [...files, ...state.chatFiles];
      }
      if (retry) state.chatRetry = retry;
      if (started && !conflict) leaveUnsentChat(started, files);
      let moved = false;
      if (conflict || replaced) {
        try {
          const page = await savedChatPage(state.chatDotId, apiThreadId);
          moved = (page.messages.at(-1)?.id ?? 0) !== lastSeen;
          if (here() && !state.needsSignIn) showSavedPage(page);
        } catch { /* Keep the last reviewed messages until a refresh works. */ }
        // Another window can also have moved the chat to another folder or changed the agent.
        if (conflict) await Promise.all([refreshAgents(), refreshThreadList()]);
      }
      if (!conflict) loadChatAccounts();
      if (here() && !state.needsSignIn) {
        state.chatSendIssue = conflict && !moved && terms !== agentTerms() ? AGENT_MOVED
          : err.message || "Review this chat and the selected account.";
        const outside = continuing ? { text: original, question: again } : null;
        if (!queued && (unsent || err.code === "chat_route")) state.unsentMessage = { issue: state.chatSendIssue, again: outside };
        if (err.signIn && !queued) {
          // Regenerate and Continue leave the draft alone, so Send anyway needs their own text.
          state.failedSignIn = { ...err.signIn, text: state.chatSendIssue, unsent,
            again: outside };
        }
        announce(state.chatSendIssue);
      }
      return;
    }
    if (retry && conflict) {
      // Another tab won the guarded insert. This provisional turn never ran.
      state.chatMessages = state.chatMessages.filter(m => m !== userMsg);
      if (destination.plugins) {
        const stale = isVendorEngine(destination.agent);
        pinChatPlugins(stale ? NO_CHAT_PLUGINS : destination.plugins, destination.project);
      }
      if (state.chatDraft === retry.priorDraft) {
        state.chatDraft = withNames(text);
        state.chatFiles = files;
        state.chatRetry = retry;
        retry.blocked = true;
        retry.warning = "Another message arrived. Cancel this retry and review the chat.";
      }
      try {
        const page = await savedChatPage(state.chatDotId, apiThreadId);
        if (here() && !state.needsSignIn) showSavedPage(page);
        if (await refreshAgents() && (page.messages.at(-1)?.id ?? 0) === lastSeen && terms !== agentTerms()) {
          retry.blocked = false;
          retry.warning = AGENT_MOVED;
        }
      } catch (_err) {
        if (here() && !state.needsSignIn) state.chatError = "Refresh to see the latest messages.";
      }
      return;
    }
    reconcile = true;
    if (err?.name !== "AbortError") mood = "worry";
    if (err?.signIn) {
      signInFailed = true;
      state.chatSendIssue = err.message;
      state.failedSignIn = { ...err.signIn, text: err.message, unsent: false };
      loadChatAccounts();
    }
    const partial = err?.name === "AbortError" && answer.partial();
    if (partial) state.chatMessages = [...state.chatMessages, partial];
  } finally {
    review?.finish();
    const checked = closeAnswer(answer, reconcile, mood);
    // The question is saved. Put it back as a retry, unless something new was typed.
    if (signInFailed) checked?.then(() => {
      const question = answer.key === composerKey() && !state.chatDraft && state.chatMessages.findLast((m) => m.sender === "user");
      if (question?.content === text) reviewChatRetry(question);
    });
  }
}

// Nothing was sent, so the chat that the message would have started goes, and its draft is a new one
// again. A file that exists only in that chat keeps it.
function leaveUnsentChat({ id, project }, files) {
  if (files.some((file) => !file.blob)) return;
  const thread = composerKey();
  const access = state.chatAccess.get(thread);
  for (const file of files) delete file.id;
  state.chatThreads = state.chatThreads.filter((t) => t.id !== id);
  Object.assign(state, { chatThreadId: "", chatNewDraft: true, chatNewProjectId: project });
  state.chatAccess.delete(thread);
  if (access) state.chatAccess.set(composerKey(), access);
  keepChatChoices(thread);
  persistChatSelection();
  setChatAddress();
  deleteThread(state.chatDotId, id).catch(() => {});
}

// --- Answers of the chat on screen, and of chats that go on without it ---

// A question whose saving was not confirmed yet when the person moved to another chat.
const unsavedAnswers = new Map();

const answerHost = {
  steered: receivedChatMessage,
  paint: (answer, full) => {
    if (state.chatAnswer !== answer) return;
    syncChatApprovalSeen();
    paintReply(full);
    askingOffMoved();
  },
  mood: (answer, mood) => {
    if (state.chatAnswer === answer) petActivity(mood);
  },
  started: (answer) => {
    setThreadRunning(answer, true);
    if (state.chatAnswer === answer) return paintReply(true);
    unsavedAnswers.delete(answer.key);
    letAnswerGoOn(answer);
  },
  reconcile: reconcileApprovalCard,
  loadApproval: async (id, again) => {
    const res = await fetchApproval(id);
    const fetched = res?.approval || res?.card;
    if (!fetched) return null;
    const card = reconcileApprovalCard(fetched);
    if (!state.approvals.some((a) => a && a.id === card.id)) {
      state.approvals = [...state.approvals, card];
    } else if (again) {
      state.approvals = state.approvals.map((a) => (a.id === card.id ? card : a));
    }
    updateChatBadge();
    return card;
  },
  onQuestion: (batch) => {
    if (state.chatQuestionDrafts[batch.id]) return;
    state.chatQuestionDrafts = { ...state.chatQuestionDrafts, [batch.id]: initQuestionDraft(batch) };
  },
};

function readAnswer(question, backups = false) {
  const answer = createAnswer(
    { dot: state.chatDotId, thread: activeApiThreadId(), key: composerKey() },
    question,
    { ...answerHost, backups },
  );
  state.chatAnswer = answer;
  petActivity("think");
  return answer;
}

// Close this page's reader. The daemon finishes and saves the answer on its own.
function letAnswerGoOn(answer) {
  answer.left = true;
  answer.controller.abort();
}

function leaveAnswer() {
  const answer = state.chatAnswer;
  if (!answer) return;
  state.chatAnswer = null;
  petActivity("");
  if (answer.saved) letAnswerGoOn(answer);
  else unsavedAnswers.set(answer.key, answer);
}

function returnToAnswer(key) {
  const answer = unsavedAnswers.get(key);
  if (!answer) return;
  unsavedAnswers.delete(key);
  state.chatAnswer = answer;
  petActivity("think");
}

// The question was refused after the person had moved on. It waits in that chat, before what they
// typed there since.
function keepDraft(answer, text) {
  const saved = state.chatComposers.get(answer.key) || { dot: answer.dot, thread: answer.thread, isNew: false };
  state.chatComposers.set(answer.key, {
    ...saved, draft: [text, saved.draft].filter(Boolean).join("\n\n"),
    files: [...(answer.question.files || []), ...(saved.files || [])],
  });
}

// Words that were spoken in a chat which is no longer on the screen. They wait in its draft.
function keepSpoken(key, words) {
  if (key === composerKey()) {
    state.chatDraft = joinWords(state.chatDraft, words);
    return;
  }
  const [dot, thread, isNew, newProject] = JSON.parse(key);
  const saved = state.chatComposers.get(key) || { dot, thread, isNew, newProject };
  state.chatComposers.set(key, { ...saved, draft: joinWords(saved.draft || "", words) });
}

function setThreadRunning({ dot, thread }, running) {
  if (dot !== state.chatDotId) return;
  state.chatThreads = state.chatThreads.map((t) => (t.id === thread ? { ...t, running } : t));
}

function showReply(message) {
  if (!message) return;
  state.chatMessages = [...state.chatMessages, message];
  usePickedModel(message);
  // Eva changed the default in this answer, and this chat may follow it.
  if (message.notices?.some(n => n?.kind === "default_model")) loadMenu({ force: true }).then(loadChatAccounts);
}

// A model the agent chose for the next question, on the reply that says so. It is taken once, so
// a later choice of the person stays.
function usePickedModel(reply) {
  const picked = pickedInChat(reply);
  if (!picked || state.chatPicks.has(reply.id)) return;
  state.chatPicks.add(reply.id);
  state.chatNativeModel = picked;
  state.chatPickerChanged = true;
}

// How the companion takes the end of an answer.
function moodAfter(answer, message) {
  if (["failed", "interrupted"].includes(answer.question.turn_outcome)) return "worry";
  return message?.content.trim() && !message.stopped && !message.cutOff ? "done" : "";
}

// Returns the check of the saved chat when the answer did not arrive whole.
function closeAnswer(answer, reconcile, mood = "") {
  answer.close();
  if (unsavedAnswers.get(answer.key) === answer) unsavedAnswers.delete(answer.key);
  if (state.chatAnswer !== answer) {
    if (!answer.left && !state.needsSignIn && state.route.name === "chat") renderKeepingFocus();
    return;
  }
  state.chatAnswer = null;
  petActivity(mood);
  setThreadRunning(answer, false);
  if (reconcile) answer.question.turn_outcome = "checking";
  updateChatBadge();
  if (state.needsSignIn || state.route.name !== "chat") return;
  paintReply(true);
  const checked = reconcile ? refreshChatReply(answer.question, answer.controller.signal.aborted) : null;
  syncChatApprovalSeen();
  if (mood === "worry") {
    holdChatQueue();
  }
  if (!reconcile) {
    void readRoutineAnswers();
    refreshChatChange();
    if (mood !== "worry") queueMicrotask(() => flushChatQueue(answer.key));
  }
  refreshThreadList();
  return checked;
}

// Pick up the answer this chat is writing, after a reload or a look at another chat.
async function followAnswer(question) {
  const answer = readAnswer(question, question.route_engine === "harness" && !question.route_profile);
  answer.saved = true;
  answer.view.activityText = "Reading the answer so far…";
  const here = () => state.chatAnswer === answer && !state.needsSignIn;
  let missing = true;
  let mood = "";
  try {
    const done = await answer.finish(await followChat(answer.dot, answer.thread, answer.handlers));
    if (!here()) return;
    missing = done.missing;
    mood = moodAfter(answer, done.message);
    showReply(done.message);
  } catch (err) {
    if (!here() || err?.unauthorized) return;
    const partial = err?.name === "AbortError" && answer.partial();
    if (partial) state.chatMessages = [...state.chatMessages, partial];
  } finally {
    closeAnswer(answer, missing, mood);
  }
}

// Which chats are being answered, and which got an answer meanwhile.
async function refreshThreadList() {
  const dot = state.chatDotId, version = historyVersion;
  let res;
  try {
    res = await fetchThreads(dot, { limit: THREADS_LIMIT });
  } catch {
    return; // The next check asks again.
  }
  if (version !== historyVersion || dot !== state.chatDotId || state.needsSignIn || !Array.isArray(res?.threads)) return;
  applyThreads(res);
  if (state.route.name === "chat") renderKeepingFocus();
}

function applyThreads(res) {
  const threads = Array.isArray(res?.threads) ? res.threads : [];
  const before = new Set(state.chatThreads.filter((t) => t.running).map((t) => t.id));
  for (const t of threads) {
    if (t.running || t.id === state.chatThreadId) state.chatNews.delete(t.id);
    else if (before.has(t.id)) state.chatNews.add(t.id);
  }
  // Older or archived chats are not in the newest list, but the open chat never disappears from it.
  const open = state.chatThreads.find((t) => (t._opened || t.archived_at) && t.id === state.chatThreadId);
  state.chatThreads = open && !threads.some((t) => t.id === open.id) ? [...threads, open] : threads;
}

function activeApiThreadId() {
  return state.chatThreadId === DEFAULT_THREAD_ID ? "" : state.chatThreadId || "";
}

async function refreshChatSessionAllows({ dotId = state.chatDotId, threadId = activeApiThreadId() } = {}) {
  if (state.needsSignIn || state.chatSessionAllowsUnsupported) return;
  if (state.health && !healthHasFeature("session_tool_allows")) return;
  if (state.chatNewDraft || !state.chatThreadId) {
    sessionAllowsSeq += 1;
    state.chatSessionAllows = [];
    return;
  }
  const seq = ++sessionAllowsSeq;
  try {
    const res = await fetchSessionAllows(dotId, threadId);
    if (seq !== sessionAllowsSeq) return;
    if (res && res.unsupported) {
      state.chatSessionAllowsUnsupported = true;
      state.chatSessionAllows = [];
    } else if (dotId === state.chatDotId && threadId === activeApiThreadId()) {
      state.chatSessionAllows = Array.isArray(res && res.allows) ? res.allows : [];
    }
  } catch (_err) {
    // Ignore quiet session-allows refresh errors.
  }
}

async function handleResetSessionAllows(allowKey = "") {
  if (state.needsSignIn || state.chatSessionAllowsResetting || state.chatNewDraft || !state.chatThreadId) return;
  const dotId = state.chatDotId;
  const threadId = activeApiThreadId();
  const revision = currentSessionRevision();
  const problem = "Couldn’t confirm the tool approval reset. Refresh this chat to check.";
  if (state.chatSendIssue === problem) state.chatSendIssue = "";
  // A second chat can start its own reset while this one is still waiting.
  const reset = ++sessionAllowsSeq;
  state.chatSessionAllowsResetting = reset;
  const current = () => state.chatSessionAllowsResetting === reset && revision === currentSessionRevision() &&
    dotId === state.chatDotId && threadId === activeApiThreadId() && !state.needsSignIn;
  if (state.route.name === "chat") renderCurrentRoute();
  try {
    const result = await clearSessionAllows(dotId, threadId, allowKey);
    if (!current()) return;
    if (!result?.ok || result.unsupported || result.dot_id !== dotId || result.thread_id !== threadId ||
        !Array.isArray(result.allows)) {
      throw new Error(problem);
    }
    sessionAllowsSeq += 1;
    state.chatSessionAllows = result.allows;
    if (result.allows.some(a => !allowKey || a.allow_key === allowKey)) state.chatSendIssue = problem;
    else announce(allowKey ? "Reset this tool’s chat approval." : "Reset this chat’s tool approvals.");
  } catch (err) {
    if (!current() || err?.unauthorized) return;
    state.chatSendIssue = problem;
  } finally {
    if (current()) {
      state.chatSessionAllowsResetting = false;
      if (state.route.name === "chat") renderKeepingFocus();
    }
  }
}

// "Allow everything for this session" in the open chat.
let askingWasOff = false;
const askingOff = followAskingOff(() => {
  const off = askingOff.isOff();
  const changed = off || askingWasOff || askingOff.busy || askingOff.state?.chat_mode_here === false;
  askingWasOff = off;
  if (!state.needsSignIn && state.route.name === "chat" && (!state.chatStreaming || changed)) renderKeepingFocus();
});
const chatAskingWatch = Object.assign(Object.create(askingOff), {
  // A grant made at the computer does not cover messages sent through a hosted page.
  isOff: () => (askingOff.state?.hosted_full || askingOff.state?.chat_mode_here !== false) && askingOff.isOff(),
  start: async (boxes) => {
    if (!await askingOff.start(boxes)) return false;
    void refreshWaitingCards();
    return true;
  },
});
let askingRefresh = 0;

// On first use there is no thread. Typing sets chatNewDraft, but the mode
// chosen in the empty box already belongs to this agent and folder.
function chatModeKey() {
  return state.chatThreadId ? composerKey() : composerKey(state.chatDotId, "", true, activeChatProjectId());
}

function chatAsking() {
  const open = healthHasFeature("asking_off") && !state.needsSignIn;
  const chat = !state.chatNewDraft && state.chatThreadId;
  askingOff.follow(!open ? null : chat ? { dot_id: state.chatDotId, thread_id: activeApiThreadId() } : { draft: chatModeKey() });
  return chatAskingWatch;
}

// The list of what ran without a question grows while the agent works. Read it at most every two seconds.
function askingOffMoved() {
  if (askingRefresh || !askingOff.isOff()) return;
  askingRefresh = setTimeout(() => { askingRefresh = 0; askingOff.refresh(); }, 2000);
}

function keepMode(key, id) {
  state.chatAccess.delete(key);
  state.chatAccess.set(key, id);
  const row = state.chatThreads.find((chat) => chat?.id === JSON.parse(key)[1]);
  if (row) row.asks = id;
  const saved = [...state.chatAccess].filter(([chat]) => JSON.parse(chat)[1]);
  writeStorage(CHAT_MODES_STORAGE_KEY, JSON.stringify(saved.slice(-200)));
}

// Another mode in the open chat. Eva hears it at once, because an answer may be running.
async function chooseMode(id) {
  const key = chatModeKey(), revision = currentSessionRevision();
  const draft = state.chatNewDraft || !state.chatThreadId;
  const live = !draft && healthHasFeature("asking_off");
  if (live) {
    const saved = await chatAsking().chooseMode(id);
    if (key !== composerKey() || revision !== currentSessionRevision() || state.needsSignIn || state.route.name !== "chat") return false;
    if (!saved) {
      renderKeepingFocus();
      void askingOff.refresh();
      return false;
    }
  }
  // Drafts and older servers still send the choice with the first message.
  keepMode(key, id);
  renderKeepingFocus();
  if (draft && askingOff.isOff()) void askingOff.end();
  if (live) {
    void askingOff.refresh();
    void refreshWaitingCards();
  }
  return true;
}

// Give the draft its permanent address before saving its permissions. Even a failed
// or delayed grant belongs to this one empty chat, including on a later retry.
function enterCreatedThread(from, created) {
  if (created.id === DEFAULT_THREAD_ID || (created.dot_id && created.dot_id !== state.chatDotId)) {
    throw new Error("Could not verify the new chat.");
  }
  const key = chatModeKey();
  const mode = state.chatAccess.get(key);
  const followsWork = linkedWork();
  state.chatThreadId = created.id;
  state.chatNewDraft = false;
  if (followsWork && created.project_id === workLink.project) workLink.key = composerKey();
  state.chatThreads = [created, ...state.chatThreads.filter((t) => t.id !== created.id)];
  keepChatChoices(from);
  persistChatSelection();
  setChatAddress();
  if (mode) {
    state.chatAccess.delete(key);
    keepMode(composerKey(), mode);
  }
  return askingOff.settle(key, { dot_id: state.chatDotId, thread_id: created.id });
}

// Eva answered the cards that waited. They leave the page.
async function refreshWaitingCards() {
  const view = state.chatStreaming;
  const waiting = (view?.approvals || []).filter((card) => card.status === "pending");
  await Promise.all(waiting.map((card) => answerHost.loadApproval(card.id, true).catch(() => null)));
  if (view && state.chatStreaming === view) {
    view.approvals = view.approvals.map(reconcileApprovalCard);
    view.approval = view.approvals.at(-1) || null;
  }
  if (state.route.name === "chat") renderKeepingFocus();
}

async function handleDecideApproval(id, decision, note = "", overrides = null, opts = null) {
  if (!id || state.decidingApprovalId) return false;
  const allowSession = Boolean(opts && opts.allowSession && decision === "approve");
  state.decidingApprovalId = id;
  state.decidingApprovalSession = allowSession;
  state.confirmingApproval = null;
  state.approvalErrors = { ...state.approvalErrors, [id]: "" };
  renderCurrentRoute();

  try {
    // Overrides (a run's changed folder or agent) go only with an approval.
    const res = await decideApproval(
      id,
      decision,
      note,
      decision === "approve" ? overrides : null,
      opts,
    );
    const updatedCard = res && (res.card || res.approval) ? res.card || res.approval : null;
    const sessionAllowed = res?.session_allowed === true;
    const applyUpdate = (card) => {
      if (!card || card.id !== id) return card;
      return updatedCard || { ...card, status: { approve: "approved", later: "expired" }[decision] || "declined" };
    };
    state.approvals = state.approvals.map(applyUpdate);
    if (state.approvalRunChoices[id]) {
      const { [id]: _done, ...rest } = state.approvalRunChoices;
      state.approvalRunChoices = rest;
    }
    if (state.chatStreaming) {
      if (state.chatStreaming.approval && state.chatStreaming.approval.id === id) {
        state.chatStreaming.approval = applyUpdate(state.chatStreaming.approval);
      }
      if (Array.isArray(state.chatStreaming.approvals)) {
        state.chatStreaming.approvals = state.chatStreaming.approvals.map(applyUpdate);
      }
    }
    state.chatMessages = state.chatMessages.map((m) => {
      if (!m) return m;
      const hasSingle = Boolean(m.approval && m.approval.id === id);
      const hasArr = Array.isArray(m.approvals) && m.approvals.some((a) => a && a.id === id);
      if (!hasSingle && !hasArr) return m;
      return {
        ...m,
        approval: hasSingle ? applyUpdate(m.approval) : m.approval,
        approvals: hasArr ? m.approvals.map(applyUpdate) : m.approvals,
      };
    });
    if (sessionAllowed) {
      // The person may already be viewing a different chat. Read its own grants.
      refreshChatSessionAllows().then(() => {
        if (!state.needsSignIn && state.route.name === "chat") {
          renderCurrentRoute();
        }
      });
    }
    updateChatBadge();
  } catch (err) {
    if (err && err.unauthorized) return;
    if (err?.code === "already_decided") {
      // Answered in another window or on the phone.
      announce(err.message);
      await refreshApprovalsBadge();
      await refreshWaitingCards();
      return;
    }
    state.approvalErrors = {
      ...state.approvalErrors,
      [id]: err && err.message ? err.message : "Could not save your decision.",
    };
    return false;
  } finally {
    state.decidingApprovalId = "";
    state.decidingApprovalSession = false;
    if (!state.needsSignIn && state.route.name === "chat") {
      renderCurrentRoute();
    }
  }
}

function prepareChatThread(agentId, threadId, reviewKind = "", draft = "") {
  const targetDot = String(agentId || "eva").trim() || "eva";
  const targetThread = String(threadId || "").trim();
  switchComposer(targetDot, targetThread);
  if (targetDot !== state.chatDotId) state.chatThreads = [];
  state.chatDotId = targetDot;
  state.chatThreadId = targetThread;
  state.projectFocusId = state.chatThreads.find(t => t.id === targetThread)?.project_id ?? null;
  state.chatReview = reviewKind ? { kind: reviewKind, dot: targetDot, thread: targetThread } : null;
  state.chatNewDraft = false;
  if (!state.chatRetry && !state.chatEdit) state.chatDraft ||= draft;
  state.chatNews.delete(targetThread);
  state.chatLoaded = false;
  state.activeTurnApprovalId = "";
  state.chatPendingQuestions = [];
  if (!state.chatAnswer) state.chatMessages = [];
  sessionAllowsSeq += 1;
  state.chatSessionAllows = [];
  state.chatSessionAllowsResetting = false;
  state.chatError = "";
}

function openChatThread(agentId, threadId, reviewKind = "", draft = "") {
  prepareChatThread(agentId, threadId, reviewKind, draft);
  const href = threadId && threadId !== DEFAULT_THREAD_ID ? chatHref(state.chatDotId, state.chatThreadId) : "#/";
  if (location.hash !== href) location.hash = href;
  else handleRouteChange({ moveFocus: true });
}

// "Change in chat": the chat that made an agent or a routine, with the start of the request ready.
function discussSetup({ agent, thread, name }) {
  const here = window.location.hash === chatHref(agent, thread);
  openChatThread(agent, thread, "", "Change “" + name + "”: ");
  const write = () => {
    const input = $("chat-input");
    input?.focus({ preventScroll: true });
    input?.setSelectionRange(input.value.length, input.value.length);
  };
  if (here) write();
  else window.addEventListener("hashchange", write, { once: true });
}

/** Put a mention or a quote into the open draft or a new one. What is already typed stays. */
function addToDraft(text, { fresh = false, apart = false } = {}) {
  if (state.needsSignIn || state.chatCreatingThread) return;
  railDone();
  if (fresh) startNewChat();
  const typed = state.chatDraft.trimEnd();
  state.chatDraft = protectedDraftText((typed ? typed + (apart ? "\n\n" : " ") : "") + text);
  if (state.route.name !== "chat") window.location.hash = "#/";
  else renderKeepingFocus();
  requestAnimationFrame(() => {
    const input = $("chat-input");
    input?.focus();
    input?.setSelectionRange(input.value.length, input.value.length);
  });
}

// A menu can stay open across an update. Bind the action to the conversation
// and reject a message that was edited or replaced while the menu was open.
function notebookAction(message = null) {
  if (!canSchedule() || state.chatLinkFailed) return null;
  const key = composerKey(), revision = currentSessionRevision(), agent = state.chatDotId;
  const current = () => canSchedule() && key === composerKey() && revision === currentSessionRevision();
  const source = () => !message || state.chatMessages.some(m => m.id === message.id &&
    m.sender === "user" && !m.local && m.content === message.content);
  if (!source()) return null;
  return () => {
    if (!current() || !source()) return;
    const name = state.dots.find(d => d.id === agent)?.name || agent;
    openNotebook({
      agent, name, current, thread: state.chatNewDraft ? "" : activeApiThreadId(),
      quote: message?.content?.trim(), local: healthHasFeature("local_schedule_advice"),
      quietChat: {
        key,
        idle: () => {
          if (document.hidden || !current() || state.chatDraft || state.chatFiles.length || $("chat-input")?.value) return null;
          const last = state.chatMessages.at(-1);
          if (last?.sender !== "assistant" || !Number.isInteger(last.id) || last.local) return null;
          return Date.parse(last.created_at) <= Date.now() - 60000 ? last.id : null;
        }
      },
      saved: () => {
        flash("Memory saved for " + name + ".");
        refreshAgents(true);
      }
    });
  };
}

const chatMenuHost = {
  notebook: notebookAction,
  inChat: () => state.route.name === "chat" && !isThere(),
  dot: () => state.chatDotId,
  thread: () => state.chatNewDraft ? "" : activeApiThreadId(),
  threads: () => state.chatThreads,
  busy: () => Boolean(movingChat() || state.chatStreaming || state.chatCreatingThread),
  agent: (id) => state.dots.find((d) => d.id === id),
  project: (id) => state.projects?.find((p) => p.id === id),
  open: (agent, thread) => thread ? openChatThread(agent, thread) : selectChatDot(agent),
  beside: (chat) => {
    railDone();
    showBeside(chat);
  },
  newChat: listHost.newChat,
  localTask: isLoopbackHost() && !elsewhere && (ref => localTaskAgent(ref, async (id, model, include, active) => {
    await Promise.all([refreshAgents(true), loadChatAccounts()]);
    if (!active() || !chatMenuHost.inChat() || chatMenuHost.busy() ||
        !localTaskModels(state.chatAccounts).some(c => matchesModel(c.model, model))) return false;
    const prefs = state.agentSettings[id], o = prefs?.options;
    const dot = state.dots.find(d => d.id === id);
    // Never seed a draft under the current chat default if the new pin failed to load.
    if (!dot?.enabled || dot.capability !== "read_only" || prefs?.archived || prefs?.revision !== 1 ||
        !o?.local_model_only || !matchesModel(o?.model, model) || o.fallbacks?.length || o.worker_model?.engine ||
        state.needsSignIn) return false;
    startNewChat("", id);
    if (include) {
      const target = chatDestination();
      if (state.chatDotId !== id || !state.chatNewDraft || state.chatDraft || !target.local ||
          target.agent !== model.engine || target.profile !== model.profile ||
          (!model.profile && target.selector !== model.model)) return false;
      addToDraft("Apply your instructions to " + draftMention(ref));
    }
    return true;
  })),
  pinned: (id) => readPinnedChats().has(id),
  pin: (id) => {
    togglePinnedChat(readPinnedChats(), id);
    drawChatHistory();
  },
  options: async (thread, part) => {
    const dot = state.chatDotId;
    if (part === "project" && !Array.isArray(state.projects)) await ensureProjects();
    if (state.needsSignIn || dot !== state.chatDotId) return;
    if (part === "project" && thread.id !== state.chatThreadId) return;
    openChatOptions(thread, document.activeElement?.id || "list-menu-" + thread.id);
    if (part === "project") $("chat-move")?.focus();
  },
  remove: (agent, thread, how) => chatHistory.remove(agent, thread, how),
  changed: () => {
    refreshMine();
    drawChatHistory();
  },
  quote: (text) => addToDraft(withNames(text.trim()).split("\n").map((line) => "> " + line).join("\n") + "\n\n", { apart: true }),
  projectOptions: (project) => openProjectOptions(project, document.activeElement?.id || "side-acts-" + project.id),
  agentPinned: (id) => state.agentSettings[id] ? Boolean(state.agentSettings[id].options.pinned) : null,
  pinAgent: async (id) => {
    await pinAgent(state.dots.find((d) => d.id === id), state.agentSettings[id]);
    await refreshAgents();
  },
  archiveAgent: (id) => archiveAgent(state.dots.find((d) => d.id === id), state.agentSettings[id], async (_id, done) => {
    await refreshAgents();
    flash(done);
  }),
};

function normalizeScheduleForEditor(schedule) {
  const kind = String((schedule && schedule.kind) || "manual").toLowerCase();
  const whenRaw = String((schedule && schedule.when) || "any").toLowerCase();
  return {
    kind: ["manual", "daily", "weekdays", "weekly", "monthly", "once", "every_hours", "after_run", "after_routine", "page_changes", "new_files"].includes(kind)
      ? kind
      : "manual",
    time:
      schedule && typeof schedule.time === "string" && schedule.time.trim()
        ? schedule.time.trim()
        : "08:00",
    hours:
      schedule && Number.isFinite(Number(schedule.hours)) && Number(schedule.hours) >= 1
        ? Math.round(Number(schedule.hours))
        : kind === "page_changes" ? 3 : 6,
    when: ["any", "failed", "done"].includes(whenRaw) ? whenRaw : "any",
    on: startsItself(kind) ? schedule.on || "" : startOn(kind, schedule && schedule.on),
  };
}

function buildSchedulePayload(schedule) {
  const kind = String((schedule && schedule.kind) || "manual").toLowerCase();
  if (kind === "daily" || kind === "weekdays") {
    return { kind, time: String((schedule && schedule.time) || "").trim() };
  }
  if (kind === "weekly" || kind === "monthly" || kind === "once") {
    return { kind, time: String(schedule.time || "").trim(), on: String(schedule.on || "") };
  }
  if (startsItself(kind)) {
    return { kind, on: String(schedule.on || "").trim(), ...(kind === "page_changes" ? { hours: Number(schedule.hours) || 3 } : {}) };
  }
  if (kind === "every_hours") {
    const raw = Number(schedule && schedule.hours);
    return { kind, hours: Number.isFinite(raw) ? raw : 0 };
  }
  if (kind === "after_run") {
    const whenRaw = String((schedule && schedule.when) || "any").toLowerCase();
    return { kind, when: ["any", "failed", "done"].includes(whenRaw) ? whenRaw : "any" };
  }
  return { kind: "manual" };
}

async function ensureRoutineFormLookups() {
  const tasks = [];
  if (!state.dots.length) {
    const asked = askAgents();
    tasks.push(
      fetchOverview()
        .then((overview) => {
          applyOverviewRuns(overview, asked);
          const dots = Array.isArray(overview && overview.dots) ? overview.dots : [];
          if (dots.length) state.dots = dots;
        })
        .catch(() => {}),
    );
  }
  if (!state.pluginsData) {
    tasks.push(loadPlugins({ silent: true }));
  }
  if (!tasks.length) return;
  await Promise.all(tasks);
  if (!state.needsSignIn && state.route.name === "routines") {
    const active = document.activeElement;
    const activeId = active && active.id ? active.id : "";
    const selStart =
      active && typeof active.selectionStart === "number" ? active.selectionStart : null;
    const selEnd =
      active && typeof active.selectionEnd === "number" ? active.selectionEnd : null;
    renderCurrentRoute();
    if (activeId) {
      const next = $(activeId);
      if (next && typeof next.focus === "function") {
        next.focus();
        if (selStart !== null && selEnd !== null && typeof next.setSelectionRange === "function") {
          try {
            next.setSelectionRange(selStart, selEnd, active.selectionDirection);
          } catch (_err) {}
        }
      }
    }
  }
}

async function loadRoutines({ silent = false } = {}) {
  if (state.needsSignIn) return;
  if (!silent) {
    state.routinesLoading = true;
    state.routinesError = "";
    if (state.route.name === "routines") renderCurrentRoute();
  }
  try {
    const res = await fetchCustomRoutines();
    state.routinesUnavailable = false;
    state.routinesData = res || { routines: [] };
    state.routinesError = "";
    for (const id of state.expandedRoutineIds) {
      loadRoutineRuns(id, { silent: true });
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    if (err && err.status === 404) {
      state.routinesUnavailable = true;
      state.routinesData = null;
      state.routinesError = "";
    } else if (!silent) {
      state.routinesError = err && err.message ? err.message : "Could not load routines.";
    }
  } finally {
    state.routinesLoading = false;
    if (!state.needsSignIn && state.route.name === "routines") {
      renderCurrentRoute();
    }
  }
}

async function loadRoutineRuns(id, { silent = false } = {}) {
  if (!id || state.needsSignIn) return;
  const existing = state.routineRunsById[id];
  if (!silent) {
    state.routineRunsById = {
      ...state.routineRunsById,
      [id]: { loading: true, error: "", runs: existing ? existing.runs : [] },
    };
    if (state.route.name === "routines") renderCurrentRoute();
  }
  try {
    const res = await fetchCustomRoutineRuns(id, 20);
    const runs = Array.isArray(res && res.runs) ? res.runs : [];
    state.routineRunsById = {
      ...state.routineRunsById,
      [id]: { loading: false, error: "", runs },
    };
  } catch (err) {
    if (err && err.unauthorized) return;
    state.routineRunsById = {
      ...state.routineRunsById,
      [id]: {
        loading: false,
        error: err && err.message ? err.message : "Could not load recent runs.",
        runs: existing ? existing.runs : [],
      },
    };
  } finally {
    if (!state.needsSignIn && state.route.name === "routines") {
      renderCurrentRoute();
    }
  }
}

async function handleDraftRoutine(rawText) {
  const text = String(rawText || "").trim();
  state.routinesPromptText = text;
  if (!text) {
    state.routinesDraftError = "Tell Eva what to do and when.";
    renderCurrentRoute();
    return;
  }
  state.routinesDraftLoading = true;
  state.routinesDraftError = "";
  renderCurrentRoute();

  let drafted = false;
  try {
    const res = await draftCustomRoutine(text);
    const draft = (res && res.routine) || {};
    state.routinesEditor = {
      mode: "create",
      id: "",
      draftKey: "new " + Date.now().toString(36),
      name: typeof draft.name === "string" ? draft.name : "",
      prompt: typeof draft.prompt === "string" && draft.prompt ? draft.prompt : text,
      agent: typeof draft.agent === "string" && draft.agent ? draft.agent : "eva",
      schedule: normalizeScheduleForEditor(draft.schedule),
      enabled: draft.enabled !== false,
      plugins: Array.isArray(draft.plugins) ? [...draft.plugins] : [],
      sites: (draft.sites || []).join(", "),
      understood: typeof (res && res.understood) === "string" ? res.understood : "",
      unsure: Boolean(res && res.unsure),
      cannot: (res && res.cannot) || "",
      capabilities: res && res.capabilities && typeof res.capabilities.note === "string" ? res.capabilities : null,
    };
    state.routinesSaveError = "";
    state.routinesSaveErrorField = "";
    state.routinesComposerOpen = false;
    drafted = true;
    ensureRoutineFormLookups();
  } catch (err) {
    if (err && err.unauthorized) return;
    if (err && err.status === 404) {
      state.routinesUnavailable = true;
      state.routinesData = null;
      state.routinesError = "";
    } else {
      state.routinesDraftError =
        err && err.message ? err.message : "Could not read that routine request.";
    }
  } finally {
    state.routinesDraftLoading = false;
    if (!state.needsSignIn && state.route.name === "routines") {
      renderCurrentRoute();
      if (drafted) {
        const nameInput = $("routine-field-name");
        if (nameInput) {
          nameInput.focus();
          nameInput.select();
        }
      }
    }
  }
}

// The routine editor lives in the page and its values live in state. This follows the editor in
// and out, so replacing it with another routine or leaving the page keeps what was changed.
let routineForm = null;
function followRoutineEditor() {
  const editor = state.routinesEditor;
  if (routineForm?.editor === editor && routineForm.live()) return;
  routineForm?.park();
  routineForm = null;
  if (!editor) return;
  const key = editor.id || editor.draftKey;
  const label = editor.id ? "Edit routine · " + editor.name : "New routine";
  routineForm = openDraft("routine", {
    key, label, root: $("main-content"), snapshot: () => editor,
    // Eva or a template filled a new routine in. That is already worth keeping.
    restored: !editor.id || Boolean(takeDraft("routine", key)),
  });
  routineForm.editor = editor;
}

// After parkOpenDrafts() the draft holds everything worth keeping.
function leaveRoutineEditor() {
  if (!routineForm || routineForm.live()) return;
  routineForm = null;
  state.routinesEditor = null;
}

let routineCapTimer = null;
let routineCapSeq = 0;

function scheduleRoutineCapabilitiesRefresh(immediate = false) {
  if (routineCapTimer) {
    clearTimeout(routineCapTimer);
    routineCapTimer = null;
  }
  const run = async () => {
    const ed = state.routinesEditor;
    if (!ed || state.needsSignIn) return;
    const seq = ++routineCapSeq;
    const sites = typeof ed.sites === "string"
      ? ed.sites.split(/[\s,]+/).filter(Boolean)
      : [];
    const payload = {
      agent: String(ed.agent || "eva").trim() || "eva",
      prompt: String(ed.prompt || ""),
      schedule: buildSchedulePayload(ed.schedule),
      plugins: Array.isArray(ed.plugins) ? ed.plugins : [],
      ...(ed.apps_only ? { apps_only:true } : {}),
      sites,
      browser: ed.browser || "own",
    };
    try {
      const caps = await checkCustomRoutineCapabilities(payload);
      if (seq !== routineCapSeq || state.routinesEditor !== ed) return;
      ed.capabilities = caps && typeof caps.note === "string" ? caps : null;
      const box = $("routine-capabilities-box");
      if (box) box.replaceChildren(buildCapabilitiesNode(ed.capabilities));
    } catch (_err) {
      // Older daemons do not have /capabilities; keep the current note.
    }
  };
  if (immediate) void run();
  else routineCapTimer = setTimeout(() => { routineCapTimer = null; void run(); }, 180);
}

function resumeRoutine(draft) {
  if (state.route.name !== "routines" || state.routinesSaving) return "Wait for the routine to finish saving, then choose Resume.";
  state.routinesEditor = structuredClone(draft.data);
  state.routinesComposerOpen = false;
  state.routinesSaveError = "";
  state.routinesSaveErrorField = "";
  renderCurrentRoute();
  ensureRoutineFormLookups();
  scheduleRoutineCapabilitiesRefresh(true);
}

// What the editor shows of a saved routine. Whether it is on or off belongs to the switch in the list.
const routineFields = (routine) => ({
  name: routine.name || "",
  prompt: routine.prompt || "",
  agent: routine.agent || "eva",
  schedule: normalizeScheduleForEditor(routine.schedule),
  plugins: Array.isArray(routine.plugins) ? [...routine.plugins] : [],
  sites: (routine.sites || []).join(", "),
  model: routine.model || "",
  browser: routine.sites?.length ? routine.browser || "own" : "",
  send_result: Boolean(routine.send_result),
  free_search: Boolean(routine.free_search),
  apps_only: Boolean(routine.apps_only),
});

// The saved routine, when it is no longer the one this edit started from. The list loads after an
// edit has come back, so this is asked at every draw.
function changedRoutine() {
  const { id, startedFrom } = state.routinesEditor || {};
  const saved = id && startedFrom && state.routinesData?.routines?.find((r) => r?.id === id);
  return saved && saved.updated_at !== startedFrom.at && JSON.stringify(routineFields(saved)) !== startedFrom.fields ? saved : null;
}

function handleStartEditRoutine(routine) {
  if (!routine || !routine.id) return;
  const kept = takeDraft("routine", routine.id);
  if (kept) return resumeRoutine(kept);
  state.routinesComposerOpen = false;
  state.routinesDraftError = "";
  state.routinesSaveError = "";
  state.routinesSaveErrorField = "";
  state.routinesEditor = {
    mode: "edit",
    id: routine.id,
    ...routineFields(routine),
    startedFrom: { at: routine.updated_at, fields: JSON.stringify(routineFields(routine)) },
    understood: "",
    unsure: false,
    capabilities: routine.capabilities || null,
  };
  renderCurrentRoute();
  ensureRoutineFormLookups();
  scheduleRoutineCapabilitiesRefresh(true);
}

function handleRoutineEditorFieldChange(field, val) {
  if (!state.routinesEditor) return;
  if (field === "schedule_time") {
    state.routinesEditor.schedule = { ...state.routinesEditor.schedule, time: val };
  } else if (field === "schedule_hours") {
    state.routinesEditor.schedule = { ...state.routinesEditor.schedule, hours: val };
  } else if (field === "schedule_on") {
    state.routinesEditor.schedule = { ...state.routinesEditor.schedule, on: val };
    scheduleRoutineCapabilitiesRefresh(false);
  } else if (field === "schedule_when") {
    state.routinesEditor.schedule = { ...state.routinesEditor.schedule, when: val };
  } else {
    state.routinesEditor[field] = val;
    if (field === "agent") {
      renderKeepingFocus();
      scheduleRoutineCapabilitiesRefresh(true);
    } else if (field === "browser") {
      scheduleRoutineCapabilitiesRefresh(true);
    } else if (field === "prompt" || field === "sites") {
      scheduleRoutineCapabilitiesRefresh(false);
    }
  }
}

function handleRoutineScheduleKindChange(shown) {
  if (!state.routinesEditor) return;
  const { on: before, hours } = state.routinesEditor.schedule;
  const { kind, on } = pickKind(shown, before);
  state.routinesEditor.schedule = { ...state.routinesEditor.schedule, kind, on,
    hours: kind === "page_changes" ? 3 : hours };
  if (kind !== "manual") {
    state.routinesEditor.unsure = false;
  }
  renderCurrentRoute();
  scheduleRoutineCapabilitiesRefresh(true);
}

function handleRoutineTogglePlugin(accountId, checked) {
  if (!state.routinesEditor || !accountId) return;
  const set = new Set(Array.isArray(state.routinesEditor.plugins) ? state.routinesEditor.plugins : []);
  if (checked) set.add(accountId);
  else set.delete(accountId);
  state.routinesEditor.plugins = Array.from(set);
  scheduleRoutineCapabilitiesRefresh(true);
}

async function handleSaveRoutine(paused = false) {
  const ed = state.routinesEditor;
  if (!ed || state.routinesSaving || state.needsSignIn) return;
  if (ed.apps_only && !ed.plugins?.length && !paused && ed.mode === "create") {
    state.routinesSaveError = "Choose an account for this briefing or save it paused.";
    renderCurrentRoute();
    return;
  }
  state.routinesSaving = true;
  state.routinesSaveError = "";
  state.routinesSaveErrorField = "";
  renderCurrentRoute();

  const payload = {
    name: String(ed.name || "").trim(),
    prompt: String(ed.prompt || "").trim(),
    agent: String(ed.agent || "eva").trim() || "eva",
    schedule: buildSchedulePayload(ed.schedule),
    // An edit leaves the routine on or off, also when that changed while the draft waited.
    ...(ed.mode === "edit" ? {} : { enabled: !paused && ed.enabled !== false }),
    plugins: Array.isArray(ed.plugins) ? ed.plugins : [],
    ...(ed.apps_only ? { apps_only:true } : {}),
    // An older Eva does not know this field, so send it only when used.
    ...(typeof ed.sites === "string" && (ed.sites.trim() || ed.mode === "edit")
      ? { sites: ed.sites.split(/[\s,]+/).filter(Boolean) } : {}),
    ...(ed.model || ed.mode === "edit" ? { model: ed.model || "" } : {}),
    ...chosenBrowser(ed),
    // An older draft does not name it, and then the saved choice stays.
    ...(typeof ed.send_result === "boolean" ? { send_result: ed.send_result } : {}),
  };

  try {
    const saved = await routineForm.submit(() => ed.mode === "edit" && ed.id
      ? updateCustomRoutine(ed.id, payload) : createCustomRoutine(payload));
    const routine = saved && saved.routine ? saved.routine : saved;
    const prevList = Array.isArray(state.routinesData && state.routinesData.routines)
      ? state.routinesData.routines
      : [];
    let nextList;
    if (ed.mode === "edit" && ed.id) {
      nextList = prevList.map((r) => (r && r.id === ed.id ? routine : r));
    } else {
      nextList = [routine, ...prevList];
    }
    state.routinesData = {
      ...(state.routinesData || { routines: [] }),
      routines: nextList,
    };
    void refreshSetups(true);
    if (state.routinesEditor === ed) state.routinesEditor = null;
    state.routinesPromptText = "";
    state.routinesComposerOpen = false;
    state.routinesSaveError = "";
    state.routinesSaveErrorField = "";
  } catch (err) {
    if (err && err.unauthorized) return;
    state.routinesSaveError = err && err.message ? err.message : "Could not save routine.";
    state.routinesSaveErrorField = err && err.field ? err.field : "";
  } finally {
    state.routinesSaving = false;
    if (!state.needsSignIn && state.route.name === "routines") {
      renderCurrentRoute();
    }
  }
}

function handleToggleRoutineExpand(id, isOpen) {
  if (!id) return;
  if (isOpen) {
    state.expandedRoutineIds.add(id);
    renderCurrentRoute();
    loadRoutineRuns(id);
  } else {
    state.expandedRoutineIds.delete(id);
    if (state.routineConfirmingDeleteId === id) {
      state.routineConfirmingDeleteId = "";
    }
    renderCurrentRoute();
  }
}

async function handleToggleRoutineEnabled(routine, enabled) {
  if (!routine || !routine.id || state.routineTogglingIds.has(routine.id) || state.needsSignIn) return;
  const id = routine.id;
  state.routineTogglingIds.add(id);
  state.routineActionErrorsById = { ...state.routineActionErrorsById, [id]: "" };
  renderCurrentRoute();

  try {
    const payload = {
      name: routine.name,
      prompt: routine.prompt,
      agent: routine.agent || "eva",
      schedule: routine.schedule || { kind: "manual" },
      enabled: Boolean(enabled),
      plugins: Array.isArray(routine.plugins) ? routine.plugins : [],
    };
    const res = await updateCustomRoutine(id, payload);
    const updated = res && res.routine ? res.routine : res;
    if (updated && state.routinesData && Array.isArray(state.routinesData.routines)) {
      state.routinesData = {
        ...state.routinesData,
        routines: state.routinesData.routines.map((r) => (r && r.id === id ? updated : r)),
      };
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    state.routineActionErrorsById = {
      ...state.routineActionErrorsById,
      [id]: err && err.message ? err.message : "Could not update routine.",
    };
  } finally {
    state.routineTogglingIds.delete(id);
    if (!state.needsSignIn && state.route.name === "routines") {
      renderCurrentRoute();
    }
  }
}

async function handleRunRoutineNow(routine) {
  if (!routine || !routine.id || state.routineStartingIds.has(routine.id) || state.needsSignIn) return;
  const id = routine.id;
  state.routineStartingIds.add(id);
  state.routineActionErrorsById = { ...state.routineActionErrorsById, [id]: "" };
  renderCurrentRoute();

  try {
    const res = await runCustomRoutine(id);
    const run = res && res.run ? res.run : null;
    if (run && state.routinesData && Array.isArray(state.routinesData.routines)) {
      state.routinesData = {
        ...state.routinesData,
        routines: state.routinesData.routines.map((r) =>
          r && r.id === id ? { ...r, last_run: run } : r,
        ),
      };
      const existing = state.routineRunsById[id];
      if (existing && Array.isArray(existing.runs)) {
        state.routineRunsById = {
          ...state.routineRunsById,
          [id]: {
            ...existing,
            runs: [run, ...existing.runs.filter((item) => item && item.id !== run.id)].slice(0, 20),
          },
        };
      }
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    state.routineActionErrorsById = {
      ...state.routineActionErrorsById,
      [id]: err && err.message ? err.message : "Could not start routine.",
    };
  } finally {
    state.routineStartingIds.delete(id);
    if (!state.needsSignIn && state.route.name === "routines") {
      renderCurrentRoute();
    }
  }
}

async function handleStopRoutine(routine) {
  if (!routine || !routine.id || state.routineStoppingIds.has(routine.id) || state.needsSignIn) return;
  const id = routine.id;
  state.routineStoppingIds.add(id);
  state.routineActionErrorsById = { ...state.routineActionErrorsById, [id]: "" };
  renderCurrentRoute();

  try {
    const res = await stopCustomRoutine(id);
    const run = res && res.run ? res.run : null;
    if (state.routinesData && Array.isArray(state.routinesData.routines)) {
      state.routinesData = {
        ...state.routinesData,
        routines: state.routinesData.routines.map((r) => {
          if (!r || r.id !== id) return r;
          const nextLast = run || (r.last_run ? { ...r.last_run, outcome: "stopped" } : null);
          return { ...r, last_run: nextLast };
        }),
      };
    }
    if (state.expandedRoutineIds.has(id)) {
      loadRoutineRuns(id, { silent: true });
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    state.routineActionErrorsById = {
      ...state.routineActionErrorsById,
      [id]: err && err.message ? err.message : "Could not stop routine.",
    };
  } finally {
    state.routineStoppingIds.delete(id);
    if (!state.needsSignIn && state.route.name === "routines") {
      renderCurrentRoute();
    }
  }
}

async function handleDeleteRoutine(routine) {
  if (!routine || !routine.id || state.routineDeletingId || state.needsSignIn) return;
  const id = routine.id;
  state.routineDeletingId = id;
  state.routineActionErrorsById = { ...state.routineActionErrorsById, [id]: "" };
  renderCurrentRoute();

  try {
    await deleteCustomRoutine(id);
    if (state.routinesEditor?.id === id) {
      routineForm?.done();
      state.routinesEditor = null;
    }
    dropDraft("routine", id);
    state.expandedRoutineIds.delete(id);
    state.routineConfirmingDeleteId = "";
    if (state.routinesData && Array.isArray(state.routinesData.routines)) {
      state.routinesData = {
        ...state.routinesData,
        routines: state.routinesData.routines.filter((r) => r && r.id !== id),
      };
    }
    const nextRuns = { ...state.routineRunsById };
    delete nextRuns[id];
    state.routineRunsById = nextRuns;
  } catch (err) {
    if (err && err.unauthorized) return;
    state.routineActionErrorsById = {
      ...state.routineActionErrorsById,
      [id]: err && err.message ? err.message : "Could not delete routine.",
    };
  } finally {
    state.routineDeletingId = "";
    if (!state.needsSignIn && state.route.name === "routines") {
      renderCurrentRoute();
    }
  }
}

// --- Templates gallery ---

let templateListRevision = 0;
function clearTemplateSession() {
  closeTemplateEditor();
  closeTemplatePicker();
  templateListRevision++;
  state.templatesLoading = false;
  state.templatesError = "";
  state.templatesData = null;
  state.templatesTab = "all";
  clearTemplateDetail();
}

function templateChanged(id) {
  if (state.needsSignIn || state.route.name !== "templates") return;
  const answers = id && id === state.templateSelectedId ? state.templateInputValues : null;
  clearTemplateSession();
  if (answers) {
    openTemplateDetail(id, answers);
    loadTemplates();
  } else {
    window.location.hash = id ? "#/templates/" + encodeURIComponent(id) : "#/templates";
  }
}

async function loadTemplates({ silent = false } = {}) {
  if (state.templatesLoading || state.needsSignIn) return;
  const listRevision = ++templateListRevision;
  state.templatesLoading = true;
  if (!silent) {
    state.templatesError = "";
    if (state.route.name === "templates") renderCurrentRoute();
  }
  try {
    const data = await fetchLocalTemplates();
    if (listRevision !== templateListRevision) return;
    state.templatesData = data || { templates: [] };
    state.templatesError = "";
  } catch (err) {
    if (listRevision !== templateListRevision || err?.unauthorized) return;
    state.templatesError = (err && err.message) || "Could not load templates.";
  } finally {
    if (listRevision === templateListRevision) {
      state.templatesLoading = false;
      if (!state.needsSignIn && state.route.name === "templates") renderCurrentRoute();
    }
  }
}

let templateRevision = 0;
function clearTemplateDetail() {
  templateRevision += 1;
  state.templateSelectedId = "";
  state.templateDetailLoading = false;
  state.templateRendering = false;
  state.templateDetailError = "";
  state.templateDetail = null;
  state.templateInputValues = {};
  state.templateRenderError = "";
  state.templateRendered = null;
  state.templateCopied = false;
}

async function openTemplateDetail(id, answers = null) {
  const cleanId = String(id || "").trim();
  if (!cleanId || state.needsSignIn) return;
  clearTemplateDetail();
  const revision = templateRevision;
  state.templateSelectedId = cleanId;
  state.templateDetailLoading = true;
  if (state.route.name === "templates") renderCurrentRoute();
  try {
    const detail = await fetchLocalTemplate(cleanId);
    if (revision !== templateRevision) return;
    state.templateDetail = detail;
    state.templateInputValues = Object.fromEntries((detail.inputs || []).map(field => [
      field.name, answers && Object.hasOwn(answers, field.name) ? answers[field.name] : field.default ?? "",
    ]));
    state.templateDetailError = "";
  } catch (err) {
    if (err && err.unauthorized) return;
    if (revision !== templateRevision) return;
    state.templateDetailError = (err && err.message) || "Could not load template details.";
  } finally {
    if (revision === templateRevision) {
      state.templateDetailLoading = false;
      if (!state.needsSignIn && state.route.name === "templates") {
        renderCurrentRoute();
      }
    }
  }
}

async function handleRenderTemplate(id) {
  const cleanId = String(id || state.templateSelectedId || "").trim();
  if (!cleanId || cleanId !== state.templateSelectedId || state.templateRendering || state.needsSignIn) return;
  const inputs = state.templateInputValues;
  const revision = templateRevision;
  state.templateRendering = true;
  state.templateRenderError = "";
  state.templateCopied = false;
  if (state.route.name === "templates") renderCurrentRoute();
  try {
    const res = await renderLocalTemplate(cleanId, inputs, state.templateDetail?.revision);
    if (revision !== templateRevision || state.templateInputValues !== inputs) return;
    state.templateRendered = res;
    state.templateRenderError = "";
    announce("Prompt ready.");
  } catch (err) {
    if (err && err.unauthorized) return;
    if (revision !== templateRevision || state.templateInputValues !== inputs) return;
    state.templateRendered = null;
    state.templateRenderError = (err && err.message) || "Could not render this template.";
  } finally {
    if (revision === templateRevision) {
      state.templateRendering = false;
      if (!state.needsSignIn && state.route.name === "templates") renderCurrentRoute();
    }
  }
}

function templateChatBlock() {
  if (state.chatRetry || state.chatEdit || state.chatDraft) return "Chat already has a draft. Copy this prompt or finish that message first.";
  if (state.chatCreatingThread || state.chatStreaming) return "Chat is busy. Copy this prompt or wait for the reply.";
  return "";
}

function handleSendTemplateToChat(text) {
  if (!text || text !== state.templateRendered?.rendered || state.needsSignIn || state.route.name !== "templates") return;
  if (templateChatBlock()) {
    renderCurrentRoute();
    return;
  }
  state.chatDraft = text;
  state.firstStepsChecked = true;
  announce("Opening a draft in Chat.");
  window.location.hash = "#/chat";
}

async function handleCopyTemplatePrompt(renderedText) {
  const preview = state.templateRendered;
  const current = () => preview && preview === state.templateRendered && !state.needsSignIn && state.route.name === "templates";
  if (!current() || renderedText !== preview.rendered) return;
  const text = String(renderedText || "");
  let copied = false;
  if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
    try {
      await navigator.clipboard.writeText(text);
      copied = true;
    } catch (_err) {
      copied = false;
    }
  }
  if (!current()) return;
  if (!copied) {
    try {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.setAttribute("readonly", "");
      ta.className = "sr-only";
      document.body.append(ta);
      ta.select();
      copied = Boolean(document.execCommand("copy"));
      ta.remove();
    } catch (_err) {
      copied = false;
    }
  }
  state.templateCopied = copied;
  announce(copied ? "Prompt copied to clipboard." : "Could not copy prompt.");
  if (state.route.name === "templates") renderCurrentRoute();
}

function handleOpenTemplateInFactories() {
  announce("Opening Factories.");
  window.location.hash = "#/factories";
}

// Keep the prompt in memory. Start with a new folder choice and the review-first mode.
function draftTemplateRun(text) {
  if (!text || text !== state.templateRendered?.rendered || state.needsSignIn) return;
  if (state.newRun.busy || state.newRun.task.trim()) {
    state.templateRenderError = "There’s already a draft in Runs. Finish or clear it first, or copy this prompt.";
    renderCurrentRoute();
    return;
  }
  state.newRun = { ...newRunDefaults(), task: text, open: true };
  window.location.hash = "#/runs";
}

// --- Code factories ---

function resetFactoryWizard(open = false) {
  state.factoriesWizard = {
    open,
    step: 1,
    folder: "",
    lookLoading: false,
    lookError: "",
    lookResult: null,
    purpose: "",
    plannerModel: "",
    planLoading: false,
    planError: "",
    planResult: null,
    name: "",
    checkCommand: "",
    rulesFile: "",
    worker: "auto",
    level: "guarded",
    proofRequireArtifacts: false,
    proofFreshVerifier: false,
    proofBrowserUrls: "",
    proofProtectedPaths: "",
    prepareLoading: false,
    prepareError: "",
    prepareErrorCommand: "",
    prepareResult: null,
    trustConfirmed: false,
    confirmLoading: false,
    confirmError: "",
    confirmErrorCode: "",
    confirmErrorCommand: "",
    confirmFailedCommand: "",
    confirmOutputTail: "",
    confirmResult: null,
  };
}

function defaultFactoryNameFromFolder(folder) {
  const trimmed = String(folder || "").replace(/[\\/]+$/, "");
  const seg = trimmed.split(/[\\/]/).filter(Boolean).pop() || "my-factory";
  return seg.toLowerCase().replace(/[^a-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "") || "my-factory";
}

let proofsSeq = 0;
async function loadProofs({ silent = false } = {}) {
  if (state.needsSignIn) return;
  const seq = ++proofsSeq;
  state.proofsLoading = true;
  if (!silent) {
    state.proofsError = "";
    if (state.route.name === "factories") renderKeepingFocus();
  }
  try {
    const data = await fetchLocalProofs();
    if (seq !== proofsSeq) return;
    state.proofsUnavailable = false;
    state.proofsData = data || { proofs: [] };
    state.proofsError = "";
  } catch (err) {
    if (seq !== proofsSeq || err?.unauthorized) return;
    if (err && err.status === 404) {
      state.proofsUnavailable = true;
      state.proofsData = null;
      state.proofsError = "";
    } else {
      state.proofsError = (err && err.message) || "Could not load proof records.";
    }
  } finally {
    if (seq === proofsSeq) {
      state.proofsLoading = false;
      if (!state.needsSignIn && state.route.name === "factories") renderKeepingFocus();
    }
  }
}

let factoriesSeq = 0;
let factoryGraphSeq = 0;
async function loadFactories({ silent = false } = {}) {
  const seq = ++factoriesSeq;
  const route = state.route;
  const visit = route.name === "factories" && route.params?.batch;
  const prior = state.factoryRunState;
  if (visit) {
    state.factoriesActiveTab = "factories";
    state.factoriesMachine = "local";
  }
  loadProofs({ silent: Boolean(state.proofsData) });
  if (typeof fetchModelRouter === "function") {
    fetchModelRouter().then((router) => {
      if (router && Array.isArray(router.routes)) {
        state.factoriesPlannerRoutes = router.routes.filter((r) => r && r.available !== false && !r.chat_only);
        if (state.route.name === "factories" && state.factoriesWizard.open) renderKeepingFocus();
      }
    }).catch(() => {});
  }
  if (!state.projects || !state.projects.length) {
    fetchProjectsSettled().then((settled) => {
      applyProjectsResult(settled);
      if (!state.needsSignIn && state.route.name === "factories") renderKeepingFocus();
    });
  }
  if (!silent) {
    state.factoriesLoading = true;
    state.factoriesError = "";
    if (state.route.name === "factories") renderKeepingFocus();
  }
  try {
    const data = await fetchLocalFactories(state.factoriesMachine);
    if (seq !== factoriesSeq) return;
    state.factoriesData = data || { factories: [] };
    state.factoriesError = "";
    const run = state.factoryRunState;
    if (visit && state.route === route && !state.needsSignIn) {
      // Only a fresh local catalog can open a Watch link. Consume the visit
      // once, so a later refresh never opens a panel the owner just closed.
      delete route.params.batch;
      if (run === prior && state.factoriesActiveTab === "factories") {
        openWatchedList(route.params.factory, visit);
      }
    } else if (run && !localFactory(run.name)) state.factoryRunState = null;
    else if (run && !run.loading) refreshFactoryTasks(run);
  } catch (err) {
    if (seq !== factoriesSeq || err?.unauthorized) return;
    state.factoriesError = err?.message || "Could not load code factories.";
  } finally {
    if (seq === factoriesSeq) {
      state.factoriesLoading = false;
      if (state.route.name === "factories") renderKeepingFocus();
    }
  }
}

async function submitFactoryImport() {
  const folder = String(state.factoriesImport.folder || "").trim();
  const name = String(state.factoriesImport.name || "").trim();
  if (!folder) {
    state.factoriesImport.error = "Enter the folder path to import.";
    renderCurrentRoute();
    return;
  }
  state.factoriesImport.busy = true;
  state.factoriesImport.error = "";
  renderCurrentRoute();
  try {
    const payload = name ? { folder, name } : { folder };
    await importLocalFactory(payload);
    state.factoriesImport = { open: false, folder: "", name: "", busy: false, error: "" };
    if (state.factoriesMachine !== "local" && state.factoriesMachine !== "all") {
      state.factoriesMachine = "local";
    }
    await loadFactories({ silent: true });
  } catch (err) {
    if (err && err.unauthorized) return;
    state.factoriesImport.error =
      err && err.message ? err.message : "Could not import that folder.";
  } finally {
    state.factoriesImport.busy = false;
    if (state.route.name === "factories") renderCurrentRoute();
  }
}

async function loadMakers({ silent = false } = {}) {
  if (state.needsSignIn) return;
  if (!silent) {
    state.makersLoading = true;
    state.makersError = "";
    if (state.route.name === "factories") renderKeepingFocus();
  }
  try {
    const data = await fetchLocalMakers();
    state.makersUnavailable = false;
    state.makersData = data || { makers: [] };
    state.makersError = "";
  } catch (err) {
    if (err && err.unauthorized) return;
    if (err && err.status === 404) {
      state.makersUnavailable = true;
      state.makersData = null;
      state.makersError = "";
    } else {
      state.makersError = (err && err.message) || "Could not load makers.";
    }
  } finally {
    state.makersLoading = false;
    if (!state.needsSignIn && state.route.name === "factories") renderKeepingFocus();
  }
}

async function handleMakerSkillSubmit() {
  if (state.makerSkillForm.submitting || state.needsSignIn) return;
  const name = String(state.makerSkillForm.name || "").trim();
  const description = String(state.makerSkillForm.description || "").trim();
  const instructions = String(state.makerSkillForm.instructions || "").trim();
  if (!name) {
    state.makerSkillForm.error = "Enter a skill name first.";
    renderCurrentRoute();
    return;
  }
  state.makerSkillForm.submitting = true;
  state.makerSkillForm.error = "";
  renderCurrentRoute();
  try {
    const result = await createMakerSkill({ name, description, instructions });
    state.makerSkillForm.result = result;
    state.makerSkillForm.error = "";
    announce("Skill staged and validated. Not enabled yet.");
  } catch (err) {
    if (err && err.unauthorized) return;
    state.makerSkillForm.error = (err && err.message) || "Could not build and validate skill.";
  } finally {
    state.makerSkillForm.submitting = false;
    if (!state.needsSignIn && state.route.name === "factories") renderCurrentRoute();
  }
}

async function handleMakerMcpSubmit() {
  if (state.makerMcpForm.submitting || state.needsSignIn) return;
  const id = String(state.makerMcpForm.id || "").trim();
  const name = String(state.makerMcpForm.name || "").trim();
  const toolName = String(state.makerMcpForm.toolName || "").trim();
  const toolDescription = String(state.makerMcpForm.toolDescription || "").trim();
  const commandApproved = Boolean(state.makerMcpForm.commandApproved);
  if (!id || !name || !toolName) {
    state.makerMcpForm.error = "Enter a server ID, name, and tool name first.";
    renderCurrentRoute();
    return;
  }
  if (!commandApproved) {
    state.makerMcpForm.error =
      "Check the approval box to run the generated server in a scrubbed sandbox and test its tools.";
    renderCurrentRoute();
    return;
  }
  state.makerMcpForm.submitting = true;
  state.makerMcpForm.error = "";
  renderCurrentRoute();
  try {
    const result = await createMakerMcp({
      id,
      name,
      tool_name: toolName,
      tool_description: toolDescription,
      validate: true,
      command_approved: commandApproved,
    });
    state.makerMcpForm.result = result;
    state.makerMcpForm.error = "";
    announce("MCP server registered disabled and sandbox-tested.");
  } catch (err) {
    if (err && err.unauthorized) return;
    state.makerMcpForm.error = (err && err.message) || "Could not build and test MCP server.";
  } finally {
    state.makerMcpForm.submitting = false;
    if (!state.needsSignIn && state.route.name === "factories") renderCurrentRoute();
  }
}

// A folder, step or route change invalidates any pending inspection. Returning
// to the same folder later must not revive an older response or its commands.
function cancelFactoryWizardRead() {
  const w = state.factoriesWizard;
  w.pendingRead = null;
  w.lookLoading = w.planLoading = w.prepareLoading = false;
}

function beginFactoryWizardRead(w, loading) {
  cancelFactoryWizardRead();
  const route = state.route;
  const request = {};
  w.pendingRead = request;
  w[loading] = true;
  return {
    current: () => w.pendingRead === request && state.factoriesWizard === w && w.open &&
      state.route === route && !state.needsSignIn,
    finish: () => {
      if (w.pendingRead !== request || state.factoriesWizard !== w) return;
      w.pendingRead = null;
      w[loading] = false;
      if (!state.needsSignIn && state.route.name === "factories") renderCurrentRoute();
    },
  };
}

async function handleFactoryLook(rawFolder) {
  const w = state.factoriesWizard;
  const folder = String(rawFolder || "").trim();
  if (!folder) {
    w.lookError = "Enter a folder path on this computer first.";
    renderCurrentRoute();
    return;
  }
  const read = beginFactoryWizardRead(w, "lookLoading");
  w.folder = folder;
  w.lookError = w.prepareError = "";
  w.lookResult = w.planResult = null;
  w.checkCommand = w.rulesFile = w.proofProtectedPaths = "";
  renderCurrentRoute();
  try {
    const res = await fetchLocalLook(folder);
    if (!read.current()) return;
    w.lookResult = res;
    w.folder = res?.folder || folder;
    if (!w.name) w.name = defaultFactoryNameFromFolder(w.folder);
    w.checkCommand = factoryCheckCommands(res?.proposed_check?.commands).join(" && ");
    w.rulesFile = res?.agent_rules?.[0]?.path || "";
  } catch (err) {
    if (!read.current() || err?.unauthorized) return;
    w.lookError = err?.message || "Could not inspect that folder.";
  } finally {
    read.finish();
  }
}

async function handleFactoryPlan() {
  const w = state.factoriesWizard;
  const folder = String(w.folder || "").trim();
  if (!folder) {
    w.planError = "Enter a folder path first.";
    renderCurrentRoute();
    return;
  }
  const read = beginFactoryWizardRead(w, "planLoading");
  w.planResult = null;
  w.planError = "";
  renderCurrentRoute();
  try {
    const plan = await planLocalFactory({
      folder,
      purpose: String(w.purpose || "").trim(),
      planner_model: String(w.plannerModel || "").trim(),
    });
    if (!read.current()) return;
    w.planResult = plan || null;
    if (plan) {
      if (plan.suggested_name) w.name = plan.suggested_name;
      w.checkCommand = factoryCheckCommands(plan.suggested_checks).join(" && ");
      w.rulesFile = plan.suggested_rules_file || "";
      w.worker = plan.suggested_worker || "auto";
      w.level = plan.suggested_level || "guarded";
      w.proofProtectedPaths = Array.isArray(plan.suggested_protected_paths)
        ? plan.suggested_protected_paths.join("\n") : "";
    }
  } catch (err) {
    if (!read.current() || err?.unauthorized) return;
    w.planError = err?.message || "Could not suggest checks for this folder.";
  } finally {
    read.finish();
  }
}

async function handleFactoryPrepare() {
  const w = state.factoriesWizard;
  const folder = String(w.folder || "").trim();
  const name = String(w.name || "").trim();
  const checkCmd = String(w.checkCommand || "").trim();
  const autonomous = w.level === "autonomous";
  if (autonomous && (state.level !== "build" || state.workLevel?.level !== "turbo" || !factoryWizardLimits(w))) {
    w.prepareError = "Autonomous requires Everything in Settings, Turbo on this computer and three valid run limits.";
    w.prepareErrorCommand = "";
    renderCurrentRoute();
    return;
  }
  if (!folder || !name) {
    w.prepareError = "Enter both a folder path and a factory name.";
    renderCurrentRoute();
    return;
  }
  const urlCheck = parseLoopbackBrowserUrls(w.proofBrowserUrls);
  if (!urlCheck.ok) {
    w.prepareError = urlCheck.error;
    w.prepareErrorCommand = "";
    renderCurrentRoute();
    return;
  }
  const proofProtectedPaths = parseProtectedPaths(w.proofProtectedPaths);
  const requireArtifacts = Boolean(w.proofRequireArtifacts);
  const freshVerifier = Boolean(w.proofFreshVerifier);
  const proofEnabled = Boolean(
    requireArtifacts || freshVerifier || urlCheck.urls.length > 0 || proofProtectedPaths.length > 0,
  );
  const read = beginFactoryWizardRead(w, "prepareLoading");
  w.prepareError = "";
  w.prepareErrorCommand = "";
  renderCurrentRoute();
  try {
    const payload = {
      folder,
      name,
      checks: checkCmd ? [checkCmd] : [],
      worker: String(w.worker || "auto").trim() || "auto",
      level: w.level || "guarded",
      proof: {
        enabled: proofEnabled,
        require_artifacts: requireArtifacts,
        fresh_verifier: freshVerifier,
        browser_urls: urlCheck.urls,
        protected_paths: proofProtectedPaths,
      },
    };
    if (autonomous) payload.limits = factoryWizardLimits(w);
    if (String(w.rulesFile || "").trim()) {
      payload.rules_file = String(w.rulesFile).trim();
    }
    if (String(w.purpose || "").trim()) {
      payload.purpose = String(w.purpose).trim();
    }
    if (String(w.plannerModel || "").trim()) {
      payload.planner_model = String(w.plannerModel).trim();
    }
    const res = await prepareLocalFactory(payload);
    if (!read.current()) return;
    if (!matchesFactoryReview(w, res)) {
      w.prepareError = "Eva returned different run settings. Check the worker, level and limits and review again.";
      return;
    }
    w.prepareResult = res;
    w.step = 4;
    w.trustConfirmed = false;
    w.confirmName = "";
    w.confirmError = "";
    w.confirmErrorCode = "";
    w.confirmFailedCommand = "";
    w.confirmOutputTail = "";
  } catch (err) {
    if (!read.current() || err?.unauthorized) return;
    w.prepareError = err && err.message ? err.message : "Could not prepare that factory.";
    w.prepareErrorCommand = (err && err.command) || "";
    noteWorkLevelError(err);
  } finally {
    read.finish();
  }
}

async function handleFactoryConfirm() {
  const w = state.factoriesWizard;
  if (!w.prepareResult?.confirm_id || !w.trustConfirmed || w.confirmLoading || !matchesFactoryReview(w, w.prepareResult)) return;
  if (w.prepareResult.autonomous && (state.level !== "build" || state.workLevel?.level !== "turbo" ||
      w.confirmName !== w.prepareResult.recipe.name)) return;
  w.confirmLoading = true;
  w.confirmError = "";
  w.confirmErrorCode = "";
  w.confirmErrorCommand = "";
  w.confirmFailedCommand = "";
  w.confirmOutputTail = "";
  renderCurrentRoute();
  try {
    const payload = {
      confirm_id: w.prepareResult.confirm_id,
      trust: true,
    };
    if (w.prepareResult.autonomous) payload.confirm = w.confirmName;
    const res = await confirmLocalFactory(payload);
    w.confirmResult = res;
    w.step = 5;
    const createdName = (res && res.recipe && res.recipe.name) || w.name;
    await loadFactories({ silent: true });
    if (createdName) {
      await openFactoryGraph(createdName);
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    w.confirmError = err && err.message ? err.message : "Could not save that factory.";
    w.confirmErrorCode = (err && err.code) || "";
    w.confirmErrorCommand = (err && err.command) || "";
    noteWorkLevelError(err);
    w.confirmFailedCommand = (err && err.failedCommand) || "";
    w.confirmOutputTail = (err && err.outputTail) || "";
  } finally {
    w.confirmLoading = false;
    if (state.route.name === "factories") renderCurrentRoute();
  }
}

async function openFactoryGraph(name) {
  const seq = ++factoryGraphSeq;
  const current = () => seq === factoryGraphSeq && state.factoryGraphName === name;
  state.factoryGraphName = name;
  state.factoryGraphLoading = true;
  state.factoryGraphError = "";
  state.factoryGraphData = null;
  state.factoryGraphZoom = 1;
  state.factorySelectedNodeId = "";
  if (state.route.name === "factories") renderCurrentRoute();
  try {
    const graph = await fetchLocalFactoryGraph(name);
    if (!current()) return;
    state.factoryGraphData = graph;
    state.factoryGraphError = "";
  } catch (err) {
    if (!current() || err?.unauthorized) return;
    state.factoryGraphError = err?.message || "Could not load the pipeline graph.";
  } finally {
    if (current()) {
      state.factoryGraphLoading = false;
      if (state.route.name === "factories") renderKeepingFocus();
    }
  }
}

// A panel is its own request owner. Reopening the same name makes a new
// owner. Neither an old detail read nor a late command can populate it.
function localFactory(name) {
  if (!["local", "all"].includes(state.factoriesMachine)) return null;
  const rows = state.factoriesData?.factories?.filter((item) => item.name === name && !item.machine);
  return rows?.length === 1 ? rows[0] : null;
}

function factoryTarget(recipe, effective = recipe?.effective_level) {
  if (!recipe?.folder || !recipe.worker || !recipe.level) return "";
  return JSON.stringify([recipe.name, recipe.folder, recipe.worker, recipe.level, effective || recipe.level, recipe.checks]);
}

function openWatchedList(name, id) {
  const factory = localFactory(name);
  const target = factoryTarget(factory);
  const previous = state.factoryRunState;
  const machine = state.factoriesData?.machine;
  if (!target || factory.batch_supported !== true || factory.batch_preview || (machine && machine !== "local") ||
      !/^[a-zA-Z0-9_-]{1,64}$/.test(name) ||
      !/^[a-zA-Z0-9_-]{1,80}$/.test(id)) {
    state.factoriesError = "This task list is unavailable on this computer.";
    return;
  }
  if (previous?.loading || previous?.listPosting) {
    state.factoriesError = "Wait for the current request to finish, then reopen the task list.";
    return;
  }
  if (previous && previous.target !== target && (previous.task || previous.hasListDraft)) {
    state.factoriesError = "Close the open task panel before following another task list.";
    return;
  }
  const run = previous?.target === target ? previous :
    { name, target, task: "", dryRun: true, requirePin: true, version: 0 };
  run.watchList = id;
  state.factoryRunState = run;
  refreshFactoryTasks(run);
}

function openFactoryTasks(name, draft = "", requirePin = false, prepareList = false) {
  const target = factoryTarget(localFactory(name));
  if (!target || state.route.name !== "factories") return;
  const run = { name, target, task: draft, dryRun: true, requirePin, prepareList, version: 0 };
  state.factoryRunState = run;
  refreshFactoryTasks(run);
  if (!prepareList) $("factory-run-task-input")?.focus({ preventScroll: true });
}

function markFactoryChanged(run) {
  run.changed = true;
  run.result = null;
  run.active = null;
  run.latest = null;
  run.conflict = "";
  run.error = "This factory changed. Review the current setup before starting.";
}

async function refreshFactoryTasks(run) {
  if (!run || run !== state.factoryRunState || run.changed || state.needsSignIn || state.route.name !== "factories") return;
  const version = ++run.version;
  run.checking = true;
  run.checkedAt = null;
  run.active = null;
  run.latest = null;
  renderKeepingFocus();
  try {
    const data = await fetchLocalFactory(run.name);
    if (run !== state.factoryRunState || version !== run.version || state.needsSignIn) return;
    if (run.target !== factoryTarget(localFactory(run.name)) ||
        run.target !== factoryTarget(data?.recipe, data?.effective_level)) {
      markFactoryChanged(run);
      return;
    }
    const rev = data.recipe_revision;
    if (rev !== undefined && (typeof rev !== "string" || !/^[0-9a-f]{64}$/.test(rev))) return;
    if (!rev && !run.revision && !run.requirePin &&
        (data.recipe.version !== 1 || data.active_runs !== undefined || data.recipe.machine)) return;
    // Older hosts can only compare the recipe immediately before a real run.
    // Never let a successful read replace a pin the user already reviewed.
    const fingerprint = rev || JSON.stringify(data.recipe);
    if ((run.requirePin && !rev) || (run.fingerprint && run.fingerprint !== fingerprint)) {
      markFactoryChanged(run);
      return;
    }
    run.fingerprint = fingerprint;
    run.revision = rev;
    run.checkedAt = Date.now();
    const rows = data.active_runs;
    if (Array.isArray(rows) && rows.every((r) =>
      r?.status === "running" && typeof r.id === "string" && r.id && typeof r.task_summary === "string"
    )) run.active = rows;
    const latest = data.latest_result;
    if (rev && run.active && ["finished", "failed"].includes(latest?.status) &&
        typeof latest.id === "string" && /^run-\d{1,19}-[1-9]\d{0,18}$/.test(latest.id) &&
        typeof latest.finished_at === "string" && Number.isFinite(Date.parse(latest.finished_at)) &&
        !run.active.some((row) => row.id === latest.id)) {
      run.latest = latest;
    }
    return true;
  } catch {
    // An unavailable ledger is different from an empty one.
    return false;
  } finally {
    if (run === state.factoryRunState && version === run.version) {
      run.checking = false;
      if (state.route.name === "factories") renderKeepingFocus();
    }
  }
}

async function reviewFactoryChange(run) {
  if (run !== state.factoryRunState || run.loading) return;
  await loadFactories();
  if (state.factoryRunState === run && !state.factoriesError) {
    openFactoryTasks(run.name, run.task, Boolean(run.revision || run.requirePin));
  }
}

async function handleFactoryRun(run) {
  if (run !== state.factoryRunState || run.loading || run.checking || !run.checkedAt ||
      run.changed || state.route.name !== "factories" || state.needsSignIn) return;
  if (run.conflict && run.active?.some((row) => row.id === run.conflict)) return;
  const task = run.task.trim();
  const dryRun = run.dryRun;
  if (!task || run.target !== factoryTarget(localFactory(run.name))) {
    if (!task) run.error = "Describe the task before running.";
    else markFactoryChanged(run);
    renderKeepingFocus();
    return;
  }
  run.loading = true;
  run.error = run.conflict = "";
  run.result = null;
  renderKeepingFocus();
  let sent = false;
  let timer;
  try {
    if (!dryRun && !run.revision && !(await refreshFactoryTasks(run))) return;
    if (run !== state.factoryRunState || state.route.name !== "factories" || state.needsSignIn) return;
    const payload = { task, dry_run: dryRun };
    if (run.revision) payload.expected_recipe_revision = run.revision;
    // The run request waits for the worker. Take one snapshot during long runs.
    if (!dryRun) timer = setTimeout(() => refreshFactoryTasks(run), 1500);
    sent = true;
    const res = await runLocalFactory(run.name, payload);
    if (run.changed) return;
    if (res?.name !== run.name || res.dry_run !== dryRun) {
      run.error = "Eva could not confirm the response for this task. Check activity and worker output before starting again.";
    } else {
      run.result = res;
    }
  } catch (err) {
    if (run.changed || err?.unauthorized) return;
    if (err?.status === 409 && err.code === "recipe_changed") {
      markFactoryChanged(run);
    } else if (err?.status === 409 && err.code === "task_in_progress") {
      run.conflict = err.activeRunId;
      run.error = "This task was already claimed" + (run.conflict ? " by " + run.conflict : "") + ". No second run started.";
    } else {
      run.error = err?.message || "Could not run that task.";
      if (!dryRun && (!err?.status || err.status >= 500)) run.error += " Check activity and worker output before starting again.";
    }
  } finally {
    clearTimeout(timer);
    run.loading = false;
    if (run === state.factoryRunState && state.route.name === "factories") {
      if (sent && !dryRun && !run.changed) refreshFactoryTasks(run);
      else renderKeepingFocus();
    }
  }
}

async function handleFactoryLevelSubmit(factory) {
  const ls = state.factoryLevelState;
  const payload = { level: ls.choice };
  if (ls.choice === "autonomous") {
    if (state.level !== "build") return;
    payload.minutes_per_run = Number(ls.minutesPerRun) || 20;
    payload.runs_at_once = Number(ls.runsAtOnce) || 1;
    payload.runs_per_day = Number(ls.runsPerDay) || 5;
    payload.confirm = String(ls.confirmName || "").trim();
  }
  ls.saving = true;
  ls.error = "";
  ls.errorCommand = "";
  renderCurrentRoute();
  try {
    await updateLocalFactoryLevel(factory.name, payload);
    if (ls === state.factoryLevelState) state.factoryLevelPanelName = "";
    await loadFactories({ silent: true });
    if (state.factoryGraphName === factory.name) {
      await openFactoryGraph(factory.name);
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    ls.error = err && err.message ? err.message : "Could not update the factory level.";
    ls.errorCommand = (err && err.command) || "";
    noteWorkLevelError(err);
  } finally {
    ls.saving = false;
    if (state.route.name === "factories") renderCurrentRoute();
  }
}

async function handleFactoryDelete(name) {
  if (state.factoryDeletingName || state.factoryConfirmDeleteName !== name || !localFactory(name)) return;
  const errors = state.factoriesActionErrorsByName;
  state.factoryDeletingName = name;
  delete state.factoriesActionErrorsByName[name];
  renderCurrentRoute();
  try {
    await deleteLocalFactory(name);
    if (state.factoriesActionErrorsByName !== errors) return;
    if (state.factoryConfirmDeleteName === name) state.factoryConfirmDeleteName = "";
    if (state.factoryGraphName === name) {
      state.factoryGraphName = "";
      state.factoryGraphData = null;
      state.factorySelectedNodeId = "";
    }
    if (state.factoryRunState?.name === name) state.factoryRunState = null;
    if (state.factoryLevelPanelName === name) state.factoryLevelPanelName = "";
    await loadFactories({ silent: true });
  } catch (err) {
    if (err && err.unauthorized) return;
    if (state.factoriesActionErrorsByName !== errors) return;
    const active = err?.status === 409 && err.code === "factory_active";
    state.factoriesActionErrorsByName[name] = active
      ? "Delete blocked" + (err.activeRunId ? " by " + err.activeRunId : "") + ". Open Tasks and runs to check activity."
      : err?.message || "Could not delete that factory.";
    if (active && state.factoryRunState?.name === name) refreshFactoryTasks(state.factoryRunState);
  } finally {
    state.factoryDeletingName = "";
    if (state.route.name === "factories") renderCurrentRoute();
  }
}

async function loadMachines({ fresh = false } = {}) {
  if (state.needsSignIn) return;
  state.machinesLoading = true;
  state.machinesError = "";
  if (state.route.name === "machines") renderKeepingFocus();
  try {
    const report = await fetchLocalMachines({ fresh });
    state.machinesData = report;
    state.machinesError = "";
  } catch (err) {
    if (err && err.unauthorized) return;
    state.machinesError = err && err.message ? err.message : "Could not load your computers.";
  } finally {
    state.machinesLoading = false;
    if (!state.needsSignIn && state.route.name === "machines") {
      renderKeepingFocus();
    }
  }
}

async function handleCheckMachine(name) {
  if (!name || state.checkingMachines.has(name) || state.needsSignIn) return;
  let seen = null;
  state.checkingMachines.add(name);
  state.machineCheckErrors = { ...state.machineCheckErrors, [name]: "" };
  if (state.route.name === "machines") renderKeepingFocus();
  try {
    const res = await checkLocalMachine(name);
    seen = res?.machine;
    if (res && res.machine && state.machinesData && Array.isArray(state.machinesData.machines)) {
      state.machinesData = {
        ...state.machinesData,
        checked_at: res.checked_at || state.machinesData.checked_at,
        machines: state.machinesData.machines.map((m) =>
          m.name === name ? res.machine : m,
        ),
      };
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    state.machineCheckErrors = {
      ...state.machineCheckErrors,
      [name]: err && err.message ? err.message : "Could not check that computer.",
    };
  } finally {
    state.checkingMachines.delete(name);
    if (!state.needsSignIn && state.route.name === "machines") {
      renderKeepingFocus();
    }
  }
  return seen;
}

// Bound both the response and its body, even if a transport ignores abort.
async function pluginCheck(request, timeoutMessage) {
  const controller = new AbortController();
  let timer;
  try {
    const timeout = new Promise((_, reject) => {
      timer = window.setTimeout(() => {
        reject(new Error(timeoutMessage));
        controller.abort();
      }, 60000);
    });
    return await Promise.race([request(controller.signal), timeout]);
  } finally {
    window.clearTimeout(timer);
  }
}

async function loadPlugins({ fresh = false, silent = false } = {}) {
  if (state.needsSignIn) return;
  const pending = {};
  state.pluginCatalogueRequest = pending;
  if (!silent) {
    state.pluginsLoading = true;
    state.pluginsError = "";
    if (state.route.name === "plugins") renderCurrentRoute();
  }
  try {
    const pluginsReport = await pluginCheck(
      (signal) => fetchLocalPlugins({ fresh, signal }),
      "The plugin list took too long to load. Try again.",
    );
    if (state.pluginCatalogueRequest !== pending) return;
    if (!Array.isArray(pluginsReport?.plugins)) throw new Error("Eva could not read the plugin list.");
    state.pluginsData = pluginsReport;
    state.pluginsError = "";
  } catch (err) {
    if (err?.unauthorized || state.pluginCatalogueRequest !== pending) return;
    state.pluginsError = err && err.message ? err.message : "Could not load plugins.";
  } finally {
    if (state.pluginCatalogueRequest !== pending) return;
    state.pluginCatalogueRequest = null;
    state.pluginsLoading = false;
    if (!state.needsSignIn && state.route.name === "plugins") {
      renderCurrentRoute();
    }
  }
}

// --- Multi-question batches, Chat mode/engine controls & inline Quick Run ---

// Legacy daemons have no agent report. Pi and the programs that sign in by themselves
// require an explicit positive report.
const BUILTIN_CHAT_ENGINES = ["harness", "freehand", "omp", "claude", "codex", "agy", "classic"];
const BUILTIN_ENGINE_LABELS = {
  harness: "Eva Native",
  freehand: "FreeHand",
  omp: "Oh-My-Pi (OMP)",
  pi: "Pi CLI",
  claude: "Claude Code",
  codex: "Codex CLI",
  agy: "Antigravity",
  classic: "Classic",
  ...ACP_ENGINE_LABELS,
};

function chatEngineLabel(id) {
  const clean = String(id || "").trim().toLowerCase();
  const avail =
    state.harnessData && Array.isArray(state.harnessData.available_agents)
      ? state.harnessData.available_agents
      : [];
  const found = avail.find((a) => a && String(a.id || "").toLowerCase() === clean);
  if (found && found.label) return found.label;
  return BUILTIN_ENGINE_LABELS[clean] || clean || "Eva Native";
}

function isAllowedChatEngine(clean) {
  if (!state.harnessData?.available_agents?.length) return BUILTIN_CHAT_ENGINES.includes(clean);
  return canUseChatEngine(state.harnessData, clean);
}

function activeChatProjectId() {
  if (state.chatNewDraft) return state.chatNewProjectId || "";
  const activeThread = state.chatThreads.find((t) => t && t.id === state.chatThreadId) || null;
  return (activeThread && activeThread.project_id) || "";
}

function quickRunForChat() {
  const qr = state.chatQuickRun;
  return qr.launched && qr.launched.chat !== composerKey() ? { ...qr, launched: null } : qr;
}

async function loadChatQuickRunChoices() {
  const qr = state.chatQuickRun;
  if (state.needsSignIn || qr.loading) return;
  if (!state.harnessData && !state.harnessUnavailable && !state.harnessLoading) {
    loadHarnessSettings({ silent: true });
  }
  const before = state.runCardRoute ? JSON.stringify(state.runCardRoute) : "";
  qr.loading = true;
  qr.loadError = "";
  if (!before && state.route.name === "chat" && qr.open) renderKeepingFocus();
  try {
    const route = await fetchWorkbenchRoute();
    state.runCardRoute = route && typeof route === "object" ? route : null;
    state.runCardRouteAt = Date.now();
  } catch (err) {
    if (err && err.unauthorized) {
      qr.loading = false;
      return;
    }
    qr.loadError = serverSentence(err, "Could not load folders for starting a run.");
  } finally {
    qr.loading = false;
  }
  if (state.needsSignIn || state.route.name !== "chat" || !qr.open) return;
  if (!qr.folder && state.runCardRoute) {
    const { defaultValue } = quickRunFolderChoices(
      state.runCardRoute,
      state.projects,
      activeChatProjectId(),
    );
    if (defaultValue) qr.folder = defaultValue;
  }
  const after = state.runCardRoute ? JSON.stringify(state.runCardRoute) : "";
  if (before && !qr.loadError && after === before) return;
  renderKeepingFocus();
}

function toggleChatQuickRun() {
  const qr = state.chatQuickRun;
  if (qr.open) {
    closeChatQuickRun();
    return;
  }
  const draftText = String(state.chatDraft || "").trim();
  if (draftText && !isDesktopCommand(draftText) && !isSettingsCommand(draftText)) {
    qr.task = draftText;
  }
  const workflows = quickRunWorkflowChoices(state.harnessData);
  if (!workflows.some((w) => w.id === qr.workflow)) {
    const rec = workflows.find((w) => w.recommended) || workflows[0];
    qr.workflow = rec ? rec.id : "explain-loop";
  }
  if (!qr.profile) qr.profile = "auto";
  if (state.runCardRoute) {
    const { folders, defaultValue } = quickRunFolderChoices(
      state.runCardRoute,
      state.projects,
      activeChatProjectId(),
    );
    if (!folders.some((f) => f.value === qr.folder)) {
      qr.folder = defaultValue;
    }
  }
  qr.open = true;
  qr.error = "";
  qr.errorField = "";
  qr.loadError = "";
  qr.launched = null;
  renderCurrentRoute();
  focusById($("chat-quick-run-task") ? "chat-quick-run-task" : "chat-quick-run-panel");
  loadChatQuickRunChoices();
}

function closeChatQuickRun() {
  const qr = state.chatQuickRun;
  if (qr.busy) return;
  qr.open = false;
  qr.error = "";
  qr.errorField = "";
  if (state.route.name === "chat") {
    renderCurrentRoute();
    focusById("chat-quick-run-btn");
  }
}

function changeChatQuickRun(field, value) {
  const qr = state.chatQuickRun;
  if (!["task", "profile", "workflow", "folder", "newName"].includes(field)) return;
  qr[field] = value;
  if (field === "task" && qr.errorField === "task" && String(value || "").trim()) {
    qr.error = "";
    qr.errorField = "";
  }
  if (field === "workflow" && state.route.name === "chat") {
    renderKeepingFocus();
  }
}

async function submitChatQuickRun() {
  const qr = state.chatQuickRun;
  if (qr.busy || state.needsSignIn) return;
  const task = String(qr.task || "").trim();
  if (!task) {
    qr.error = "Say what you want done first.";
    qr.errorField = "task";
    if (state.route.name === "chat") {
      renderCurrentRoute();
      focusById("chat-quick-run-task");
    }
    announce(qr.error);
    return;
  }
  const { folders, defaultValue } = quickRunFolderChoices(
    state.runCardRoute,
    state.projects,
    activeChatProjectId(),
  );
  const folder =
    folders.find((f) => f.value === qr.folder) ||
    folders.find((f) => f.value === defaultValue) ||
    folders[0] ||
    null;
  if (!folder) {
    qr.error = "No allowed project folder is available on this server.";
    qr.errorField = "";
    if (state.route.name === "chat") renderCurrentRoute();
    announce(qr.error);
    return;
  }
  const { profiles, onlyAgy } = quickRunProfileChoices(state.harnessData, state.runCardRoute);
  const chosenProfile = onlyAgy
    ? "agy-cli"
    : profiles.some((p) => p.id === qr.profile)
      ? qr.profile
      : "auto";
  const workflows = quickRunWorkflowChoices(state.harnessData);
  const defaultWf = (workflows.find((w) => w.recommended) || workflows[0] || { id: "explain-loop" }).id;
  const workflow = workflows.some((w) => w.id === qr.workflow) ? qr.workflow : defaultWf;

  qr.busy = true;
  qr.error = "";
  qr.errorField = "";
  if (state.route.name === "chat") renderKeepingFocus();

  let started = false;
  const chat = composerKey();
  try {
    const res = await startRun({
      dotId: RUNS_DOT_ID,
      repo: folder.kind === "new" ? "new:" + String(qr.newName || "").trim() : folder.value,
      profile: chosenProfile,
      workflow,
      task,
    });
    started = true;
    const runId = res?.run_id || res?.id || "";
    qr.open = false;
    qr.task = "";
    if (folder.kind === "new") {
      folder.name = qr.newName.trim();
      qr.newName = "";
      qr.folder = "";
    }
    if (chat === composerKey() && String(state.chatDraft || "").trim() === task) {
      state.chatDraft = "";
    }
    qr.launched = {
      runId,
      chat,
      message: "Started a run in " + folder.name + ".",
    };
  } catch (err) {
    if (err && err.unauthorized) {
      qr.busy = false;
      return;
    }
    qr.error = serverSentence(err, "Could not start the run.");
  } finally {
    qr.busy = false;
  }

  if (state.needsSignIn || qr !== state.chatQuickRun || chat !== composerKey()) return;
  if (state.route.name === "chat") {
    renderCurrentRoute();
    focusById(started ? "chat-input" : "chat-quick-run-submit");
  }
  announce(started ? qr.launched.message : qr.error);
}

function handleChangeChatMode(mode) {
  if (!["chat", "freeform", "plan", "build"].includes(mode) ||
      state.needsSignIn || state.chatStreaming || state.chatCreatingThread) return;
  state.chatModeOverride = mode;
  if (state.route.name === "chat") renderKeepingFocus();
}

function handlePickStarterFlow(flow, { fromFirstSteps = false } = {}) {
  if (!flow || typeof flow !== "object") return;
  if (state.chatCreatingThread || (state.chatStreaming && !fromFirstSteps) || state.needsSignIn) {
    announce("Finish the current reply before using a starter.");
    return;
  }
  if (fromFirstSteps) startSetupChat("", state.harnessData?.chat_engine);
  if (state.chatDraft?.trim() || state.chatRetry || state.chatConnection) {
    announce("Your draft is still here. Send or clear it before using a starter.");
    return;
  }
  const nextMode = String(flow.mode || "chat").trim().toLowerCase();
  if (["chat", "freeform", "plan", "build"].includes(nextMode)) {
    state.chatModeOverride = nextMode;
  }
  if (typeof flow.prompt === "string" && flow.prompt.trim()) {
    state.chatDraft = flow.prompt.trim();
  }
  if (fromFirstSteps) {
    state.firstStepsSkipped = true;
    writeStorage(FIRST_STEPS_SKIPPED_STORAGE_KEY, "1");
    if (state.route.name !== "chat") {
      window.location.hash = "#/";
    } else {
      renderCurrentRoute();
    }
  } else if (state.route.name === "chat") {
    renderCurrentRoute();
  }
  window.setTimeout(() => {
    const input = $("chat-input");
    if (input) {
      input.focus();
      try {
        const len = input.value.length;
        input.setSelectionRange(len, len);
      } catch (_err) {
        // Ignore selection errors.
      }
    }
  }, 0);
}

function isChatProfile(id) {
  return /^vp_[a-f0-9]{32}$/.test(String(id || ""));
}

function latestSavedMessage() {
  if (state.chatNewDraft) return 0;
  return state.chatMessages.reduce((id, row) =>
    Number.isSafeInteger(row?.id) ? Math.max(id, row.id) : id, 0);
}

// Drafts are scoped to this conversation. Derive the last destination from
// the saved user row, even if a turn failed before an answer was recorded.
// Match the daemon's handoff boundary. A reasoning change stays on the
// same Native lane. A preset can change providers, even on the same CLI.
function modelTarget(agent, selector) {
  if (agent === "omp") return selector || "";
  if (agent !== "harness" || !selector?.startsWith("lane:")) return "";
  const matches = state.chatAccounts?.catalog || [];
  if (matches.some(row => row.kind === "lane" && row.selector === selector)) return selector;
  const base = selector.replace(/:(?:auto|default|low|medium|high|xhigh|max)$/, "");
  return base.startsWith("lane:") ? base : selector;
}

// An account keeps its own model. Eva Native can ask it for another effort in one message.
function accountEffort(agent, profile) {
  const account = agent === "harness" && directChatAccounts(state.chatAccounts, agent).find(row => row.id === profile);
  return account?.thinking_levels?.some(level => state.chatNativeModel === "thinking:" + level) ? state.chatNativeModel : "";
}

// The underlying OMP model ID without its effort suffix, so effort changes on one model do not ask.
function ompBaseModel(raw) {
  const trimmed = String(raw || "").trim();
  if (!trimmed) return "";
  const presets = Array.isArray(state.chatAccounts?.omp_presets) ? state.chatAccounts.omp_presets : [];
  const preset = presets.find(p => p?.name === trimmed);
  const model = preset?.model ? String(preset.model).trim() : trimmed;
  const base = model.replace(/:(?:off|minimal|low|medium|high|xhigh|max|default|auto)$/i, "");
  return base.includes("/") ? base : model;
}

function defaultOmpModel() {
  const presets = Array.isArray(state.chatAccounts?.omp_presets) ? state.chatAccounts.omp_presets : [];
  const def = presets.find(p => p?.name?.toLowerCase() === "default");
  return String(ompChatDefault(state.chatAccounts)?.model || def?.model || state.chatAccounts?.omp_default_model || "").trim();
}

function defaultNativeLane(space) {
  const own = space?.options?.model;
  if (own?.engine === "harness" && !own.profile && own.model?.startsWith("lane:")) return own.model;
  const primary = agentChatAccounts()?.active_native_preset?.primary;
  if (!own?.engine && primary) return "lane:" + primary;
  const chat = state.chatAccounts?.active_summary?.chat;
  if (chat?.engine === "harness" && !chat.account_id && chat.ready !== false && chat.preset?.startsWith("lane:")) return chat.preset;
  if (state.chatAccounts?.native_first) return "lane:" + state.chatAccounts.native_first;
  const saved = menuView()?.current?.chat?.route;
  if (saved?.engine === "harness" && !saved.profile && saved.model?.startsWith("lane:")) return saved.model;
  const first = (state.chatAccounts?.catalog || []).find(c => c.kind === "lane" && c.ready);
  return first?.selector || "";
}

function effectiveModelTarget(agent, selector, space) {
  const raw = modelTarget(agent, selector);
  if (agent === "harness") return raw || defaultNativeLane(space);
  if (agent === "omp") return ompBaseModel(raw || defaultOmpModel());
  return raw;
}

// The first model outside this computer and its network that also reads this chat when the chosen one
// does not answer: `{ name }`, or null. What Eva cannot find in the menu counts as outside.
function outsideStandIn(agent, profile, target, selector, space) {
  if (agent !== "harness" || state.chatConnection) return null;
  // An agent with a model of its own has backups of its own too, or none.
  const own = space?.options;
  if (own?.model?.engine) {
    const unnamed = !profile && !target;
    const asked = unnamed || activeRoutes({ ...own, worker_model: null }, agent, profile, state.chatNativeModel, state.chatAccounts);
    if (!asked || (!unnamed && (!desktopChatHere() || state.pausedAgentRoutes.has(state.chatDotId)))) return null;
    for (const m of own.fallbacks || []) {
      const found = findRow({ engine: m.engine, profile: m.profile || "", model: selectorOf(m) });
      if (found?.account?.local !== true) return { name: found ? rowName(found.row) : "one of its backups" };
    }
    return null;
  }
  const lane = profile ? "" : (target || defaultNativeLane(space)).replace(/^lane:/, "");
  // A model of the settings file that was chosen by hand answers alone.
  if (target && !profile && !lane.includes(":")) return null;
  const next = menuView()?.next;
  const accounts = menuView()?.accounts || [];
  if (othersAnswer(profile || lane, profile ? selector : "")) {
    const far = next.models.find(m => m.on && m.ready && accounts.find(a => a.id === m.account)?.local !== true);
    if (far) return { name: nextName(far) };
  }
  if (profile || target || next?.on === false) return null;
  const fallback = state.chatAccounts?.active_summary?.fallback_order;
  const far = Array.isArray(fallback) && fallback.find(l => l.on && l.ready && l.category !== "local");
  return far ? { name: far.label || far.id } : null;
}

// The names and the places of the models come with the menu, often after the chat is drawn.
let menuCame = false;
watchMenu(() => {
  const came = Boolean(menuView()) && !menuCame;
  menuCame = Boolean(menuView());
  if ((came || state.agentSettings[state.chatDotId]?.options?.local_model_only) &&
      state.route.name === "chat" && !state.chatStreaming) renderKeepingFocus();
});

// Whether the chosen model runs on this computer or in its network. OMP does not say where its
// models are, so those never count.
function nearModel(agent, profile, target, row, space) {
  if (profile) return row?.local === true || findRow({ engine: agent, profile, model: "" })?.account?.local === true;
  const lane = agent === "harness" ? target || defaultNativeLane(space) : "";
  if (!lane) return false;
  const item = (state.chatAccounts?.catalog || []).find(c => c.kind === "lane" && c.selector === lane);
  if (item) return item.category === "local";
  return findRow({ engine: "harness", profile: "", model: lane })?.account?.local === true;
}

function workerNotice(destination) {
  return destination.outsideWorker ? "Eva may send independent tasks and the files they need to " + destination.outsideWorker + "." : "";
}

function chatDestination() {
  const rows = state.chatNewDraft ? [] : state.chatMessages;
  const prevUser = rows.findLast(m => m.sender === "user");
  const prev = rows.findLast(m => m.sender === "user" || m.route_engine);
  const connected = Array.isArray(state.chatAccounts?.vendor_profiles) || healthHasFeature("agent_profiles");
  const fresh = !rows.length && !state.chatTarget && !state.chatConnection;
  // A chat brought from another program has messages but was never sent anywhere from here. Where a
  // new chat uses an account, it does too.
  const unsent = !rows.some(m => m.route_engine);
  const starts = fresh || (unsent && !state.chatTarget && !state.chatConnection &&
    state.chatAccounts?.native_default_configured === false);
  // A configured assistant chooses its own engine. A matching account can
  // still be preferred, and existing conversations keep their saved route.
  const override = fresh ? state.harnessData?.assistant_engines?.[state.chatDotId] : null;
  const assistant = typeof override === "string" ? override : "";
  const space = state.agentSettings[state.chatDotId];
  const pinned = space?.options.model.engine && (starts || (!prev && !state.chatTarget && !state.chatConnection) ||
    (prev && namesNoModel(prev, space.options.model))) ? space.options.model : null;
  const preferred = starts && !pinned ? signIns(state.chatAccounts).find(r =>
    r.preferred && (!assistant || r.agent === assistant)) : null;
  const configured = assistant || state.chatEngine || state.harnessData?.chat_engine || "harness";
  const freshShared = fresh && !assistant &&
    configured === "classic" && defaultChatAccount(state.chatAccounts, "harness");
  const noNative = state.chatAccounts?.native_default_configured === false ||
    (state.lanesData && !hasAnsweringLane(state.lanesData));
  const soleChoices = starts && !pinned && !preferred && !assistant &&
    (configured === "harness" || configured === "classic") &&
    noNative && !defaultChatAccount(state.chatAccounts, "harness")
    ? [
        ...signIns(state.chatAccounts).filter(p => chatSignIn(p) && isAllowedChatEngine(p.agent)),
        ...directChatAccounts(state.chatAccounts, "harness").filter(row => row.ready === true),
      ]
    : [];
  const sole = soleChoices.length === 1 ? soleChoices[0] : null;
  const soleAgent = sole ? (sole.agent || "harness") : "";
  const agent = state.chatTarget?.agent || prev?.route_engine || pinned?.engine || preferred?.agent || soleAgent ||
    (!connected && state.chatLegacyAgent) || (freshShared ? "harness" : configured);
  const model = starts ? defaultChatAccount(state.chatAccounts, agent) : null;
  const profile = state.chatTarget?.profile ?? prev?.route_profile ?? pinned?.profile ?? preferred?.id ?? sole?.id ?? model?.id ?? "";
  const project = activeChatProjectId();
  const previousLimit = prevUser?.route_plugins_reset ? NO_CHAT_PLUGINS :
    agent === "harness" && prevUser?.route_native ? prevUser.route_native :
    Array.isArray(prevUser?.route_plugins) ? prevUser.route_plugins : null;
  const draft = state.chatPluginDraft;
  const choice = !draft ? previousLimit : isVendorEngine(agent) && draft.project !== project
    ? NO_CHAT_PLUGINS : draft.ids;
  const plugins = agent !== "harness" && choice?.accounts ? choice.accounts : choice;
  const limitChange = plugins?.accounts ? { native: plugins }
    : plugins ? { accounts: plugins } : previousLimit ? "restore_defaults" : null;
  const nativeAccess = agent === "harness" && !state.chatConnection && (state.chatDotId === "eva" || (space?.custom && !space.archived))
    && state.dots.some(d => d.id === state.chatDotId && d.enabled !== false && d.capability === "orchestrator")
    && healthHasFeature("native_project_tools");
  // In a project of Eva Native the access alone decides about changes. "Plan first" only reads, and
  // so does a question about the screen of this computer.
  const picked = activeChatMode();
  const screenQuestion = agent === "harness" && isDesktopCommand(state.chatDraft);
  const editable = nativeAccess && Boolean(project)
    && Boolean(state.projects?.some(p => p.id === project && p.shown !== false && !p.sandbox_enabled));
  const projectTools = editable && picked !== "plan" && !screenQuestion;
  // The daemon gives project tools only to these two modes.
  const mode = projectTools ? (picked === "freeform" ? "freeform" : "build")
    : screenQuestion && picked !== "plan" ? "chat" : picked;
  const lent = agent === "harness" && profile ? nativeSignIn(state.chatAccounts, profile) : null;
  const explicitNative = agent === "harness" && !profile && !state.chatConnection && state.chatNativeModel?.startsWith("lane:");
  // The first message uses the same route as the next ones, so Eva has the
  // same abilities from the start.
  const guarded = Boolean((space && !state.chatConnection) || (connected && fresh && agent === "harness") || (connected && explicitNative) || projectTools || limitChange || profile || prev?.route_profile ||
    (connected && (state.chatTarget || prev?.route_engine)));
  const selector = (CLI_MODEL_AGENTS.includes(agent) && !state.chatConnection ? state.chatCliModels[agent] :
    lent ? state.chatNativeModel.replace(/^lane:.*/, "") : profile ? accountEffort(agent, profile) : state.chatConnection ? "" : agent === "harness" ? state.chatNativeModel : agent === "omp" ? state.chatOmpModel : "") || "";
  // The service records the exact destination of an automatic preset, so
  // a change of preset is reviewed just like a change in the model picker.
  const automatic = agent === "harness" && !profile && !state.chatConnection &&
    !space?.options?.model?.engine && !selector.startsWith("lane:");
  const preset = automatic ? agentChatAccounts()?.active_native_preset : null;
  const nativeReview = automatic ? JSON.stringify(preset || null) : undefined;
  const target = modelTarget(agent, selector) || (preset?.primary ? "lane:" + preset.primary : "");
  const sameAccount = m => m?.route_engine === agent && (m.route_profile || "") === profile;
  const previousTarget = m => m.route_target || modelTarget(agent, m.route_model);
  const changedModel = m => sameAccount(m) && !profile && previousTarget(m) !== target;
  const retry = state.chatRetry?.question;
  const retryChange = Boolean(retry?.route_engine && (!sameAccount(retry) || changedModel(retry)));
  const modelChange = changedModel(prev) || changedModel(retry);
  const review = Boolean(guarded && ((rows.length && (!sameAccount(prev) || modelChange)) || retryChange));
  const api = profile && !lent && !isChatProfile(profile);
  const row = profile && (lent || (api
    ? directChatAccounts(state.chatAccounts, agent).find((item) => item.id === profile)
    : signIns(state.chatAccounts).find(r => r.agent === agent && r.id === profile)));
  // Changing an account's main model can keep its profile ID. A review of the
  // old destination does not cover that change.
  const profileModel = api && row?.model || "";
  const switchKey = JSON.stringify([composerKey(), agent, profile, target, profileModel]);
  // No review when nothing leaves this computer or when the same model answers again.
  const localPin = space?.options?.local_model_only &&
    matchesModel(space.options.model, {engine:agent,profile,model:target});
  const near = nearModel(agent, profile, target, row, space) && (!localPin ||
    (localTaskModels(state.chatAccounts).some(c => matchesModel(c.model, space.options.model)) &&
      findRow({engine:agent,profile,model:target})?.account?.local !== false));
  const standIn = near ? outsideStandIn(agent, profile, target, selector, space) : null;
  const routes = desktopChatHere() && !state.chatConnection && space && healthHasFeature("native_agent_routes") &&
    (!project || state.projects?.some(p=>p.id===project && !p.sandbox_enabled))
    ? activeRoutes(space.options,agent,profile,state.chatNativeModel,state.chatAccounts) : null;
  if (routes) routes.paused = state.pausedAgentRoutes.has(state.chatDotId);
  const agentRouting = Boolean(routes && !routes.paused);
  const assigned = agentRouting && space.options.offer_worker && routes.worker && space.options.worker_model;
  let outsideWorker = "";
  if (near && !screenQuestion && (!project || projectTools)) {
    if (assigned && !nearModel(agent, assigned.profile, assigned.model, null, space)) {
      outsideWorker = routes.worker;
    } else if (preset) {
      const helpers = new Set([preset.worker, ...Object.values(preset.routes || {})]);
      outsideWorker = [...helpers].filter(id => id && id !== preset.primary &&
        !nearModel(agent, "", "lane:" + id, null, space)).join(", ");
    }
  }
  const local = near && !standIn && !outsideWorker;
  const effectiveTarget = !profile ? effectiveModelTarget(agent, selector, space) : "";
  const sameWriter = m => Boolean(m && sameAccount(m) && (profile ||
    previousTarget(m) === target ||
    (!m.route_target && effectiveTarget && effectiveModelTarget(agent, m.route_model, space) === effectiveTarget)));
  const sameModel = (!rows.length || sameWriter(prev)) && (!retry?.route_engine || sameWriter(retry));
  // Eva's own models are all set up by this person, so a switch between them needs no question.
  const evaModel = m => !m || (m.route_engine === "harness" && !m.route_profile);
  const ask = review && !local && !sameModel && !(agent === "harness" && !profile && evaModel(prev) && evaModel(retry)) &&
    !state.chatSwitchesAccepted.has(composerKey()) && state.chatSwitchAgreed !== switchKey;
  // Other models answer when this account cannot.
  const covered = agent === "harness" && profile && !space?.options.model.engine && othersAnswer(profile, selector);
  const waitingForOmp = agent === "omp" && state.chatAccountsRequest?.ompOnly;
  const pendingDefault = (fresh && ((!state.harnessData && state.harnessLoading) ||
    (state.chatAccountsRequest && !state.chatAccountsRequest.ompOnly))) ||
    (!state.agentsKnown && Boolean(chatReading || agentsReading));
  const loadingHistory = (state.chatLoading && Boolean(space || !state.chatLoaded)) ||
    Boolean(chatPress && unsettled());
  const loadingProject = Boolean(project && !state.projectsChecked);
  const checking = Boolean(pendingDefault ||
    ((profile || ["pi", "harness", "classic"].includes(agent)) && !state.chatAccounts && state.chatAccountsRequest));
  let issue = "";
  let pluginIssue = false;
  // The chosen model itself cannot answer, so another one could.
  let modelIssue = false;
  if ((limitChange && !healthHasFeature("chat_plugin_scope")) ||
      (limitChange?.native && !healthHasFeature("native_tool_scope"))) {
    issue = "Update Eva on this computer to keep the plugin limit for this chat.";
  } else if (plugins?.length && isVendorEngine(agent) && (!healthHasFeature("vendor_chat_plugins") ||
      activeChatMode() === "plan" || state.projects?.find(p => p.id === activeChatProjectId())?.sandbox_enabled)) {
    pluginIssue = true;
    issue = "Turn off Plugins for this chat to continue with the selected agent and mode.";
  } else if (!state.chatConnection && !isAllowedChatEngine(agent)) {
    issue = "This agent is unavailable in Chat. Choose another agent or check its installation.";
    modelIssue = true;
  } else if (waitingForOmp) {
    issue = "Checking installed OMP models…";
  } else if (agent === "omp" && state.chatAccounts?.omp_failed) {
    issue = "Could not check OMP models. Refresh or choose another agent.";
  } else if (checking) {
    issue = pendingDefault ? "Checking the default agent and account…" : "Checking this sign-in…";
  } else if (localPin && !local) {
    issue = "Couldn’t verify this model is local. Check its address or choose another model.";
  } else if (fresh && (state.harnessData?.assistant_engines || healthHasFeature("agent_profiles")) &&
      (!state.chatAccounts || (!state.harnessData && state.harnessError))) {
    // A failed lookup is not permission to use a host account instead.
    issue = "Could not check the default agent and account. Refresh before sending.";
  } else if (loadingProject) {
    issue = "Checking this project…";
  } else if (loadingHistory) {
    issue = "Loading this conversation…";
  } else if (nativeAccess && askingOff.busy && askingOff.isFor({ dot_id: state.chatDotId, thread_id: activeApiThreadId() })) {
    issue = "Saving this chat’s mode…";
  } else if (space?.archived) {
    issue = "This agent is archived. Restore it in Agents.";
  } else if (pinned && !state.chatPickerChanged && !findRow({ ...pinned, model: selectorOf(pinned) }) && !catalogChoices(state.chatAccounts).some(c =>
      c.ready && matchesModel(c.model, pinned) && (!pinned.effort || c.levels.includes(pinned.effort)))) {
    issue = "This agent’s saved model is unavailable. Choose a model here or change it in Agents.";
  } else if (agent === "pi" && !profile) {
    issue = healthHasFeature("pi_chat_signin") ? "Choose a Pi sign-in or a shared API account." : "Choose a saved API account for Pi.";
  } else if (api) {
    if (!row?.ready && !covered) issue = row?.detail || "That API account is unavailable. Choose another account in Models.";
    modelIssue = Boolean(issue);
  } else if (profile && checkedSignIn(row) && !chatSignIn(row)) {
    issue = row.agent === "freehand"
      ? "FreeHand runs commands without asking. Choose another agent at this safety level."
      : row.agent === "pi" && !row.model ? "Choose a model for this Pi profile in Models."
      : "This agent is unavailable in Chat. Choose another agent.";
  } else if (profile && !checkedSignIn(row) && !covered) {
    issue = row?.detail || (state.chatAccounts
      ? "This sign-in is unavailable. Choose another account."
      : "Could not verify this sign-in. Refresh or check Models.");
    modelIssue = true;
  } else if (explicitNative && Array.isArray(state.chatAccounts?.catalog)) {
    const route = state.chatAccounts.catalog.find(c => c.kind === "lane" && c.selector === state.chatNativeModel)
      || state.chatAccounts.catalog.find(c => c.kind === "lane" && c.selector &&
        c.thinking_levels?.some(level => state.chatNativeModel === c.selector + ":" + level));
    if (!route?.ready || route.can_use_in_chat === false) {
      issue = "This model is unavailable. Select another model or check Models.";
      modelIssue = true;
    }
  } else if (!profile && !state.chatConnection && (agent === "harness" || agent === "classic") &&
      state.chatAccounts?.native_default_configured === false) {
    issue = directChatAccounts(state.chatAccounts, agent).some(item => item.ready) ||
      signIns(state.chatAccounts).some(chatSignIn)
      ? "Choose an account to send." : "Connect a model before sending.";
  }
  // The mode shown in the message box goes with the message. Eva checks it again: this computer's
  // level and the agent's settings are the limit.
  const level = state.workLevel?.level;
  const trusted = projectTools && level === "turbo" && (space?.options?.full || space?.options?.full_projects?.includes(project));
  const hosted = nativeAccess && !desktopChatHere();
  const choices = nativeAccess && level && healthHasFeature("native_project_access")
    ? chatModes(space?.options?.ask_changes ? "This agent is set to ask before changes. Change it in Agents."
      : level === "safe" ? "This computer is at the Safe level. Raise it at the computer with: " + workLevelRaiseCommand(state.workLevel, "balanced") : "")
    : null;
  const isNewChat = state.chatNewDraft || !state.chatThreadId;
  // Eva keeps the mode of a chat, also one that was chosen in a terminal.
  const kept = !isNewChat && state.chatThreads.find((chat) => chat?.id === state.chatThreadId)?.asks;
  const access = kept || state.chatAccess.get(chatModeKey());
  const modeChosen = Boolean(choices?.some(o => o.id === access && o.allowed));
  const projectPolicy = !choices ? "" : modeChosen ? access
    : !hosted && trusted && !space.options.ask_changes ? "full" : usualMode(choices);
  // Keep the requested mode on the wire. The daemon restricts non-local turns
  // and distinguishes a deliberate Strict choice (also asks before each page).
  const accessOptions = hosted && choices ? [{
    hosted: true, level, canAllow: !space?.options?.ask_changes, id: projectPolicy, label: projectPolicy === "strict" ? modeLabel("strict") : "Extra checks", allowed: true,
    description: "Hosted Chat checks changes and commands. You can allow similar reads in this chat when offered.",
  }] : choices?.map(option => ({ ...option, level })) || null;
  return { agent, profile, project, mode, projectTools, projectPolicy, modeChosen, accessOptions, nativeAccess, plugins, limitChange, review, ask, local, localPin, standIn, outsideWorker, sameModel, guarded, issue, pluginIssue, modelIssue: modelIssue && !space?.options.model.engine, checking: Boolean(checking || waitingForOmp || loadingHistory || loadingProject), routes, agentRouting, label: row?.label || "Agent default",
    sameAgent: prev?.route_engine === agent, unsent, selector, modelChange, retryChange, target, nativeReview, profileModel, switchKey };
}

// Keep each agent's last choice in this conversation, including an explicit
// default. A Work API draft stays pinned separately until its owner changes it.
function selectChatTarget(agent, profile) {
  const prior = chatDestination();
  const accounts = new Map(state.chatTarget?.accounts);
  if (!state.chatConnection) accounts.set(prior.agent, prior.profile);
  const remembered = state.chatConnection ? undefined : accounts.get(agent);
  const preferred = signIns(state.chatAccounts).find(r => r.preferred && r.agent === agent) ||
    defaultChatAccount(state.chatAccounts, agent);
  const next = profile ?? remembered ?? preferred?.id ?? "";
  if ((agent !== prior.agent || next !== prior.profile) && healthHasFeature("vendor_chat_plugins") &&
      (isVendorEngine(prior.agent) || isVendorEngine(agent))) {
    // A previous agent’s list must never opt the next account into a new CLI.
    pinChatPlugins(NO_CHAT_PLUGINS);
  }
  writeSession(TAB_MODEL_KEY, "");
  state.chatTarget = { agent, profile: next, accounts };
}

function closeChatHandoff() {
  const dialog = $("chat-handoff");
  if (dialog?.open) dialog.close("cancel");
}

async function reviewChatSwitch() {
  if (state.chatStreaming || state.chatCreatingThread || state.needsSignIn || movingChat() || state.chatConnection || state.chatRetry) return;
  if ((unread() || !state.agentsKnown || unsettled() || chatDestination().checking) && !(await readsDone())) return;
  const destination = chatDestination();
  if (destination.issue || !destination.ask) return;
  const key = composerKey();
  const revision = currentSessionRevision();
  if (!(await confirmChatHandoff(destination, { send: false }))) return;
  if (state.needsSignIn || state.route.name !== "chat" || key !== composerKey() || revision !== currentSessionRevision()) return;
  const after = chatDestination();
  if (after.switchKey !== destination.switchKey) return;
  state.chatSwitchAgreed = destination.switchKey;
  renderKeepingFocus();
  $("chat-input")?.focus();
}

function confirmChatHandoff(destination, { send: sendsNow = true } = {}) {
  // One that was closed a moment ago is still there until the browser has told it.
  const before = $("chat-handoff");
  if (before?.open) return Promise.resolve(false);
  before?.remove();
  return new Promise(resolve => {
    const name = chatEngineLabel(destination.agent);
    const label = chatRecipient(destination);
    const cancel = el("button", { class: "btn", type: "button", text: "Cancel",
      on: { click: () => dialog.close("cancel") } });
    const always = el("input", { type: "checkbox", id: "chat-handoff-always" });
    const send = el("button", { class: "btn primary", type: "button", text: sendsNow ? "Share and send" : "Allow switch",
      id: "chat-handoff-send", on: { click: () => dialog.close("send") } });
    const dialog = el("dialog", { class: "dialog chat-handoff", id: "chat-handoff",
      attrs: { "aria-labelledby": "chat-handoff-title", "aria-describedby": "chat-handoff-note" } },
      el("div", { class: "dialog-head" },
        el("h2", { id: "chat-handoff-title", class: "dialog-title",
          text: destination.unsent ? "Send this chat to " + (label.endsWith(" · Agent default") ? name : label) + "?" : destination.retryChange ? "Retry with a different destination?" :
            destination.modelChange ? "Switch models?" :
            destination.sameAgent ? "Switch accounts?" : "Switch to " + name + "?" })),
      el("div", { class: "dialog-body" },
        destination.unsent ? null : el("strong", { text: label }),
        el("p", { id: "chat-handoff-note", text:
          (destination.unsent && destination.agent !== "classic" ? "It will read all questions and replies in this chat."
            : destination.agent === "classic" ? "Classic uses the six most recent messages."
            : "This agent will read the saved questions and replies in this chat again.") +
          (destination.standIn ? " If it does not answer, " + destination.standIn.name + " reads them instead." : "") +
          (destination.outsideWorker ? " " + workerNotice(destination) : "") +
          " The provider may count them toward usage. Start a new chat to leave this history here." }),
        el("label", { class: "check-row" }, always, el("span", { text: "Don’t ask again for this chat" })),
        el("div", { class: "chat-handoff-actions" }, cancel, send)),
    );
    dialog.addEventListener("close", () => {
      const accepted = dialog.returnValue === "send";
      if (accepted && always.checked) state.chatSwitchesAccepted.add(composerKey());
      dialog.remove();
      if (!accepted && state.route.name === "chat") $("chat-input")?.focus();
      resolve(accepted);
    }, { once: true });
    document.body.append(dialog);
    dialog.showModal();
    cancel.focus();
  });
}

async function handleQuickSwitchChatEngine(engine) {
  const clean = String(engine || "").trim().toLowerCase();
  if (state.harnessSaving || !isAllowedChatEngine(clean)) return;
  const previous = state.chatEngine;
  state.harnessSaveError = "";
  state.chatEngine = clean;
  const save = !state.harnessUnavailable && !state.needsSignIn;
  if (save) {
    ++harnessRevision;
    state.harnessSaving = true;
  }
  if (state.route.name === "chat" || state.route.name === "first-steps") {
    renderKeepingFocus();
  }
  if (!save) return;
  const revision = currentSessionRevision();
  try {
    const updated = await saveHarnessSettings({
      chat_engine: clean,
      chat_mode: state.chatMode || "chat",
    });
    if (revision !== currentSessionRevision() || state.needsSignIn) return;
    if (updated && typeof updated === "object" && state.chatEngine === clean) {
      applyHarnessSettingsResponse(updated);
      if (state.route.name === "first-steps") updateFirstStepsNavVisibility();
    }
    announce("Switched chat agent to " + chatEngineLabel(clean) + ".");
  } catch (err) {
    if (err?.unauthorized || revision !== currentSessionRevision() || state.needsSignIn) return;
    if (state.chatEngine === clean) {
      state.chatEngine = previous;
      state.harnessSaveError = err?.message || "Could not switch assistants. Try again.";
    }
    if (err && err.status === 404) {
      state.harnessUnavailable = true;
    }
  } finally {
    if (revision === currentSessionRevision()) {
      state.harnessSaving = false;
      if (
        !state.needsSignIn &&
        (state.route.name === "chat" ||
          state.route.name === "first-steps" ||
          state.route.name === "settings")
      ) {
        renderKeepingFocus();
      }
    }
  }
}

async function handleAnswerQuestionBatch(batchId, payload) {
  if (!batchId || state.chatQuestionSubmittingId || state.needsSignIn) return;
  state.chatQuestionSubmittingId = batchId;
  state.chatQuestionErrors = { ...state.chatQuestionErrors, [batchId]: "" };
  renderCurrentRoute();

  const responseObj = {
    batch_id: batchId,
    cancelled: Boolean(payload && payload.cancelled),
    answers: Array.isArray(payload && payload.answers) ? payload.answers : [],
  };
  const nextStatus = responseObj.cancelled ? "cancelled" : "answered";

  try {
    await answerQuestionBatch(batchId, {
      cancelled: responseObj.cancelled,
      answers: responseObj.answers,
    });
    const markBatch = (b) =>
      b && String(b.id) === String(batchId)
        ? { ...b, status: nextStatus, response: responseObj }
        : b;
    if (state.chatStreaming && Array.isArray(state.chatStreaming.questions)) {
      state.chatStreaming.questions = state.chatStreaming.questions.map(markBatch);
      const stillPending = state.chatStreaming.questions.some(
        (b) => String((b && b.status) || "pending").toLowerCase() === "pending",
      );
      if (!stillPending) {
        state.chatStreaming.activityText = "Continuing with your answers…";
      }
    }
    state.chatPendingQuestions = state.chatPendingQuestions.filter(
      (b) => !b || String(b.id) !== String(batchId),
    );
    state.chatMessages = state.chatMessages.map((m) =>
      m && Array.isArray(m.questions) && m.questions.some((b) => b && String(b.id) === String(batchId))
        ? { ...m, questions: m.questions.map(markBatch) }
        : m,
    );
    const nextDrafts = { ...state.chatQuestionDrafts };
    delete nextDrafts[batchId];
    state.chatQuestionDrafts = nextDrafts;
    announce(responseObj.cancelled ? "Questions skipped." : "Answers submitted.");
  } catch (err) {
    if (err && err.unauthorized) return;
    state.chatQuestionErrors = {
      ...state.chatQuestionErrors,
      [batchId]: (err && err.message) || "Could not submit your answers.",
    };
  } finally {
    state.chatQuestionSubmittingId = "";
    if (!state.needsSignIn && (state.route.name === "chat" || state.route.name === "run-detail")) {
      renderCurrentRoute();
    }
  }
}

// --- Painless Plugin Account CRUD ---

function handleOpenAddPluginAccount(plugin) {
  if (!plugin || !plugin.id) return;
  state.pluginFormOpenIds.add(plugin.id);
  state.pluginAccountNotice = "";
  const formKey = "add:" + plugin.id;
  state.pluginFormErrors = { ...state.pluginFormErrors, [formKey]: "" };
  renderCurrentRoute();
}

function handleOpenEditPluginAccount(plugin, account) {
  if (!account || !account.id) return;
  state.pluginEditAccountId = account.id;
  state.pluginAccountNotice = "";
  const formKey = "edit:" + account.id;
  state.pluginFormErrors = { ...state.pluginFormErrors, [formKey]: "" };
  const nextDrafts = { ...state.pluginFormDrafts };
  delete nextDrafts[formKey];
  state.pluginFormDrafts = nextDrafts;
  // The form stands on the page of the app.
  const page = "#/plugins?app=" + encodeURIComponent(account.id);
  if (window.location.hash === page) renderCurrentRoute();
  else window.location.hash = page;
}

function handleClosePluginAccountForm(formKey) {
  if (!formKey) return;
  if (formKey.startsWith("add:")) {
    state.pluginFormOpenIds.delete(formKey.slice(4));
  } else if (formKey.startsWith("edit:")) {
    if (state.pluginEditAccountId === formKey.slice(5)) {
      state.pluginEditAccountId = "";
    }
  }
  const nextDrafts = { ...state.pluginFormDrafts };
  delete nextDrafts[formKey];
  state.pluginFormDrafts = nextDrafts;
  state.pluginFormErrors = { ...state.pluginFormErrors, [formKey]: "" };
  renderCurrentRoute();
}

// A local build may outlive this browser login. A late reply must not
// clear or update an identically named form opened after sign-in.
function pluginWriteGuard(key) {
  const revision = currentSessionRevision();
  state.pluginFormSavingKey = key;
  return () => revision === currentSessionRevision() && !state.needsSignIn && state.pluginFormSavingKey === key;
}

function finishPluginWrite(current) {
  if (!current()) return;
  state.pluginFormSavingKey = "";
  if (state.route.name === "plugins") renderCurrentRoute();
}

async function handleSubmitPluginAccountForm(formKey, payload) {
  if (!formKey || !payload || state.needsSignIn || state.pluginFormSavingKey) return;
  if (payload._validationError) {
    state.pluginFormErrors = { ...state.pluginFormErrors, [formKey]: payload._validationError };
    renderCurrentRoute();
    return;
  }
  const isEdit = formKey.startsWith("edit:");
  const current = pluginWriteGuard(formKey);
  state.pluginFormErrors = { ...state.pluginFormErrors, [formKey]: "" };
  state.pluginAccountNotice = "";
  renderCurrentRoute();

  try {
    let accountId = payload.accountId;
    if (isEdit) {
      const body = {
        fields: payload.fields || {},
      };
      if (payload.secrets && Object.keys(payload.secrets).length) {
        body.secrets = payload.secrets;
      }
      await updatePluginAccount(payload.accountId, body);
      if (!current()) return;
      state.pluginEditAccountId = "";
      state.pluginAccountNotice = "Saved plugin account changes.";
    } else {
      const body = {
        service: payload.service,
        label: payload.label,
        fields: payload.fields || {},
        secrets: payload.secrets || {},
      };
      // My Chrome is shared with a press of its own.
      if (Array.isArray(payload.enabled_harnesses)) body.enabled_harnesses = payload.enabled_harnesses;
      if (payload.full_access === true && body.enabled_harnesses?.includes("eva")) body.full_access = true;
      if (payload.install_adapter === true) body.install_adapter = true;
      const saved = await createPluginAccount(body);
      if (!current()) return;
      accountId = saved?.account?.id;
      state.pluginFormOpenIds.delete(payload.service);
      state.pluginAccountNotice = "";
      if (accountId && payload.service !== "my-chrome") {
        // The app is asked for its tools once. A problem shows on its page.
        const seen = await checkPlugin(accountId).catch(() => null);
        if (!current()) return;
        if (seen?.ok) flash(payload.label + " is ready. " + inShort(seen.app));
      }
    }
    const nextDrafts = { ...state.pluginFormDrafts };
    delete nextDrafts[formKey];
    state.pluginFormDrafts = nextDrafts;
    delete state.pluginTestResults[accountId];
    if (state.pluginAccountNotice) announce(state.pluginAccountNotice);
    await loadPlugins({ fresh: true, silent: true });
    return accountId;
  } catch (err) {
    if (!current() || err?.unauthorized) return;
    state.pluginFormErrors = {
      ...state.pluginFormErrors,
      [formKey]: (err && err.message) || (payload.install_adapter
        ? "Could not install this adapter. Check the prerequisites and connection on the Eva host."
        : "Could not save plugin account."),
    };
  } finally {
    finishPluginWrite(current);
  }
}

async function handleInstallAdapter(id, service, repair) {
  if (!id || !service || state.pluginFormSavingKey || state.needsSignIn || state.route.name !== "plugins") return;
  const plugin = state.pluginsData?.plugins?.find((p) => p.id === service);
  if (!plugin?.setup?.installable || plugin.setup.installed !== repair ||
      !plugin.accounts?.some((a) => a.id === id)) return;
  const key = "adapter:" + service;
  const current = pluginWriteGuard(key);
  state.pluginAccountNotice = "";
  delete state.pluginFormErrors[key];
  renderCurrentRoute();
  try {
    const installed = await installPluginAdapter(id, service, repair);
    if (!current()) return;
    if (!installed?.installed) throw new Error("Installation could not be verified. Check the adapter again.");
    // All accounts for this service use the same local adapter. Retire
    // old discovery data, including any result still in flight.
    for (const account of plugin.accounts) delete state.pluginTestResults[account.id];
    state.pluginAccountNotice = plugin.label + " adapter installed. Your choices are unchanged.";
    announce(state.pluginAccountNotice);
    await loadPlugins({ fresh: true, silent: true });
  } catch (error) {
    if (current() && !error?.unauthorized) {
      state.pluginFormErrors[key] = error?.message || "Could not install this adapter.";
    }
  } finally {
    finishPluginWrite(current);
  }
}

async function handleBrowserChoice(id, service, action, managed) {
  if (!id || state.needsSignIn || state.pluginFormSavingKey || state.route.name !== "plugins") return;
  const plugin = state.pluginsData?.plugins?.find((p) => p.id === service);
  const account = plugin?.accounts?.find((a) => a.id === id);
  const b = plugin?.setup?.browser;
  if (!account || !b || (account.managed_browser === true) !== managed ||
      !["playwright", "chrome-devtools"].includes(service) ||
      !["install", "repair", "use", "system"].includes(action)) return;
  if (action !== "system" && (!b.supported || !plugin.setup.installed ||
      (action === "use" ? !b.installed : b.missing_launcher))) return;
  const key = "browser:" + id;
  const current = pluginWriteGuard(key);
  delete state.pluginFormErrors[key];
  state.pluginAccountNotice = "";
  renderCurrentRoute();
  try {
    const result = await selectPluginBrowser(id, service, action, managed);
    if (!current()) return;
    const headless = action !== "system";
    if (!result?.ok || result.managed_browser !== headless || (headless && !result.browser_installed)) {
      throw new Error("Couldn’t confirm the browser choice. Refresh Plugins to check.");
    }
    const affected = action === "repair" || action === "install"
      ? state.pluginsData.plugins.filter((p) => p.setup?.browser).flatMap((p) => p.accounts || []) : [account];
    for (const a of affected) {
      if (a.id === id || a.managed_browser) delete state.pluginTestResults[a.id];
    }
    const name = account.label || plugin.label;
    state.pluginAccountNotice = (headless ? "Headless browser" : "System browser") +
      " selected for " + name + ". What it may do is unchanged.";
    announce(state.pluginAccountNotice);
    await loadPlugins({ fresh: true, silent: true });
  } catch (error) {
    if (!current() || error?.unauthorized) return;
    if (error?.status === 409) {
      state.pluginFormErrors[key] = "Browser choice changed elsewhere. Review the current selection.";
      await loadPlugins({ fresh: true, silent: true });
    } else {
      state.pluginFormErrors[key] = error?.message || "Could not update the browser. Refresh Plugins before trying again.";
    }
  } finally { finishPluginWrite(current); }
}

async function handleTestPluginAccount(accountId) {
  if (!accountId || state.needsSignIn || state.pluginTestResults[accountId]?.loading) return;
  const pending = { loading: true };
  state.pluginTestResults[accountId] = pending;
  state.pluginAccountActionErrors = { ...state.pluginAccountActionErrors, [accountId]: "" };
  renderCurrentRoute();
  try {
    const res = await pluginCheck(
      (signal) => testPluginAccount(accountId, { signal }),
      "The connection check took too long. Check the plugin setup and try again.",
    );
    if (state.pluginTestResults[accountId] !== pending) return;
    const ok = res?.ok === true && res.ready === true;
    state.pluginTestResults[accountId] = { ...res, ok, checkedAt: Date.now() };
    announce(!ok ? "Plugin check failed." : res.sign_in_verified === false ?
      "Tools listed. Sign-in unverified." : "Plugin check passed.");
  } catch (err) {
    if (err?.unauthorized || state.pluginTestResults[accountId] !== pending) return;
    state.pluginTestResults[accountId] = {
      ok: false, detail: err?.message || "Could not check this plugin.", checkedAt: Date.now(),
    };
  } finally {
    if (!state.needsSignIn && state.route.name === "plugins") renderCurrentRoute();
  }
}

async function handleTogglePluginAccountHarness(account, harnessId, enabled) {
  if (!account || !account.id || !harnessId || state.needsSignIn) return;
  const accountId = account.id;
  const prev = Array.isArray(account.enabled_harnesses) ? account.enabled_harnesses : [];
  const nextSet = new Set(prev);
  if (enabled) nextSet.add(harnessId);
  else nextSet.delete(harnessId);
  state.pluginTogglingHarnessId = accountId;
  state.pluginAccountActionErrors = { ...state.pluginAccountActionErrors, [accountId]: "" };
  renderCurrentRoute();
  try {
    await updatePluginAccount(accountId, { enabled_harnesses: Array.from(nextSet) });
    await loadPlugins({ fresh: true, silent: true });
  } catch (err) {
    if (err && err.unauthorized) return;
    state.pluginAccountActionErrors = {
      ...state.pluginAccountActionErrors,
      [accountId]: (err && err.message) || "Could not update account availability.",
    };
  } finally {
    state.pluginTogglingHarnessId = "";
    if (!state.needsSignIn && state.route.name === "plugins") {
      renderCurrentRoute();
    }
  }
}

async function handleDeletePluginAccount(accountId) {
  if (!accountId || state.pluginDeletingAccountId || state.needsSignIn) return;
  state.pluginDeletingAccountId = accountId;
  state.pluginAccountActionErrors = { ...state.pluginAccountActionErrors, [accountId]: "" };
  state.pluginAccountNotice = "";
  renderCurrentRoute();
  try {
    await deletePluginAccount(accountId);
    state.pluginConfirmDeleteId = "";
    if (state.pluginEditAccountId === accountId) state.pluginEditAccountId = "";
    delete state.pluginTestResults[accountId];
    state.pluginAccountNotice = "Removed plugin account.";
    if (state.route.params.app === accountId) window.location.hash = "#/plugins";
    announce(state.pluginAccountNotice);
    await loadPlugins({ fresh: true, silent: true });
  } catch (err) {
    if (err && err.unauthorized) return;
    state.pluginAccountActionErrors = {
      ...state.pluginAccountActionErrors,
      [accountId]: (err && err.message) || "Could not remove this plugin account.",
    };
  } finally {
    state.pluginDeletingAccountId = "";
    if (!state.needsSignIn && state.route.name === "plugins") {
      renderCurrentRoute();
    }
  }
}

// --- Chat engine & FreeHand settings ---

function applyHarnessSettingsResponse(data) {
  if (!data || typeof data !== "object") return;
  state.harnessData = data;
  state.harnessUnavailable = false;
  state.harnessError = "";
  if (typeof data.chat_engine === "string" && data.chat_engine) {
    state.chatEngine = data.chat_engine;
  }
  if (typeof data.chat_mode === "string" && ["chat", "freeform", "plan", "build"].includes(data.chat_mode)) {
    state.chatMode = data.chat_mode;
  }
  const fh = data.freehand && typeof data.freehand === "object" ? data.freehand : {};
  state.harnessDraft = {
    chat_mode: data.chat_mode || state.chatMode || "chat",
    provider: fh.provider || "openai-responses",
    model: fh.model || "",
    effort: fh.effort || "high",
    local_lane: fh.local_lane || "",
    enable_thinking: fh.enable_thinking !== false,
  };
}

function applyPresetsForHarness(presets) {
  if (!presets || typeof presets !== "object") return;
  if (presets.sandbox && typeof presets.sandbox === "object") {
    state.presetsSandbox = presets.sandbox;
  }
  const fh = presets.freehand && typeof presets.freehand === "object" ? presets.freehand : null;
  if (!fh) return;
  if (!state.freehandSwitchedInSession && Array.isArray(fh.connections) && fh.connections.length) {
    state.freehandConnections = fh.connections;
    const active = fh.connections.find((c) => c && c.active);
    state.freehandActiveConnection =
      (typeof fh.active_connection === "string" && fh.active_connection) ||
      (active && active.id) ||
      "";
    if (active && active.provider) state.freehandActiveProvider = String(active.provider);
    const chatgpt = fh.connections.find(
      (c) => c && String(c.provider || "").toLowerCase() === "openai-responses",
    );
    if (chatgpt) {
      state.freehandChatgptSignedIn = Boolean(chatgpt.ready);
    }
  }
}

// Do not let a slower settings read undo an agent selected during setup.
let harnessRevision = 0;
let harnessRead = 0;
async function loadHarnessSettings({ silent = false, setup = false } = {}) {
  if (state.needsSignIn) return;
  const started = harnessRevision;
  const request = ++harnessRead;
  const current = () => request === harnessRead && !state.needsSignIn;
  state.harnessLoading = true;
  if (!silent) {
    state.harnessError = "";
    if (state.route.name === "settings") renderCurrentRoute();
  }
  try {
    const [harnessRes, presetsRes] = await Promise.allSettled([
      fetchHarnessSettings({ composer: state.route.name === "chat" && !setup }),
      // Project options load their own sandbox details. Chat and setup only
      // need the agent list and should not wait for a preset scan.
      state.route.name === "settings" ? fetchLocalPresets() : null,
    ]);
    if (!current() || started !== harnessRevision || state.harnessSaving) return;
    if (presetsRes.status === "fulfilled" && presetsRes.value) {
      applyPresetsForHarness(presetsRes.value);
    }
    if (harnessRes.status === "fulfilled") {
      applyHarnessSettingsResponse(harnessRes.value);
      const fh =
        harnessRes.value && harnessRes.value.freehand && typeof harnessRes.value.freehand === "object"
          ? harnessRes.value.freehand
          : null;
      if (fh && !state.freehandSwitchedInSession) {
        // The settings answer is the fuller source (it says which connections use a ChatGPT plan).
        if (Array.isArray(fh.connections) && fh.connections.length) {
          state.freehandConnections = fh.connections;
        }
        if (typeof fh.active_connection === "string" && fh.active_connection) {
          state.freehandActiveConnection = fh.active_connection;
        }
        if (typeof fh.chatgpt_signed_in === "boolean") {
          state.freehandChatgptSignedIn = fh.chatgpt_signed_in;
        }
      }
    } else {
      throw harnessRes.reason;
    }
  } catch (err) {
    if (!current() || started !== harnessRevision || state.harnessSaving || err?.unauthorized) return;
    if (err && err.status === 404) {
      state.harnessUnavailable = true;
      state.harnessData = null;
      state.harnessError = "";
    } else {
      state.harnessError = (err && err.message) || "Could not load chat engine settings.";
    }
  } finally {
    if (request === harnessRead) state.harnessLoading = false;
    if (
      current() && !setup &&
      (state.route.name === "settings" ||
        state.route.name === "chat" ||
        state.route.name === "first-steps")
    ) {
      renderKeepingFocus();
    }
  }
}

async function handleSaveHarnessSettings() {
  if (state.harnessSaving || state.needsSignIn || !state.harnessDraft) return;
  const d = state.harnessDraft;
  ++harnessRevision;
  state.harnessSaving = true;
  state.harnessSavedMessage = "";
  state.harnessSaveError = "";
  if (state.route.name === "settings") renderCurrentRoute();
  const revision = currentSessionRevision();
  try {
    const body = {
      chat_mode: d.chat_mode || state.chatMode || "chat",
      freehand: {
        provider: d.provider || "openai-responses",
        model: String(d.model || "").trim() || null,
        effort: d.effort || "high",
        local_lane: String(d.local_lane || "").trim() || null,
        enable_thinking: Boolean(d.enable_thinking),
      },
    };
    const updated = await saveHarnessSettings(body);
    if (revision !== currentSessionRevision() || state.needsSignIn) return;
    applyHarnessSettingsResponse(updated);
    state.harnessSavedMessage = "Saved engine settings.";
    announce(state.harnessSavedMessage);
  } catch (err) {
    if (err?.unauthorized || revision !== currentSessionRevision() || state.needsSignIn) return;
    state.harnessSaveError = (err && err.message) || "Could not save engine settings.";
  } finally {
    if (revision === currentSessionRevision()) {
      state.harnessSaving = false;
      if (!state.needsSignIn && state.route.name === "settings") {
        renderCurrentRoute();
      }
    }
  }
}

// Saves only the "switch to the ChatGPT plan at the Gemini limit" choice, so other unsaved
// engine edits on the page stay as they are.
async function handleToggleFreehandSwitchOnLimit(next) {
  if (state.freehandLimitSaving || state.needsSignIn) return;
  const on = Boolean(next);
  state.freehandLimitSaving = true;
  state.freehandLimitError = "";
  if (state.harnessData && state.harnessData.freehand) {
    state.harnessData = { ...state.harnessData, freehand: { ...state.harnessData.freehand, switch_on_limit: on } };
  }
  if (state.route.name === "settings") renderKeepingFocus();
  const revision = currentSessionRevision();
  try {
    const updated = await saveHarnessSettings({ freehand: { switch_on_limit: on } });
    if (revision !== currentSessionRevision() || state.needsSignIn) return;
    if (updated && typeof updated === "object") {
      state.harnessData = updated;
    }
    announce(
      on
        ? "FreeHand will switch to your ChatGPT plan when Gemini reaches its limit."
        : "FreeHand will stay on Gemini when it reaches its limit.",
    );
  } catch (err) {
    if (err?.unauthorized || revision !== currentSessionRevision() || state.needsSignIn) return;
    if (state.harnessData && state.harnessData.freehand) {
      state.harnessData = { ...state.harnessData, freehand: { ...state.harnessData.freehand, switch_on_limit: !on } };
    }
    state.freehandLimitError = (err && err.message) || "Could not save this choice.";
  } finally {
    if (revision === currentSessionRevision()) {
      state.freehandLimitSaving = false;
      if (!state.needsSignIn && state.route.name === "settings") {
        renderKeepingFocus();
      }
    }
  }
}

async function handleInstallFreehandBatteries() {
  if (state.freehandInstallingBatteries || state.needsSignIn) return;
  const revision = currentSessionRevision();
  state.freehandInstallingBatteries = true;
  state.freehandBatteriesError = "";
  state.freehandBatteriesResult = null;
  if (state.route.name === "settings") renderCurrentRoute();
  try {
    const res = await installFreehandBatteries();
    if (revision !== currentSessionRevision() || state.needsSignIn) return;
    state.freehandBatteriesResult = res;
    announce("FreeHand tools installed.");
    await loadHarnessSettings({ silent: true });
  } catch (err) {
    if (err?.unauthorized || revision !== currentSessionRevision()) return;
    state.freehandBatteriesError = err?.message || "Could not install FreeHand tools.";
  } finally {
    if (revision === currentSessionRevision()) state.freehandInstallingBatteries = false;
    if (!state.needsSignIn && state.route.name === "settings") {
      renderCurrentRoute();
    }
  }
}

async function handleSwitchFreehandConnection(connectionId) {
  const id = String(connectionId || "").trim();
  if (!id || state.freehandSwitchingId || state.needsSignIn) return;
  state.freehandSwitchingId = id;
  state.freehandSwitchMessage = "";
  state.freehandSwitchError = "";
  state.freehandSwitchUnavailable = false;
  state.freehandCallbackMessage = "";
  state.freehandCallbackError = "";
  if (state.route.name === "settings") renderCurrentRoute();
  const revision = currentSessionRevision();
  try {
    const res = await switchFreehandConnection({ connection: id });
    if (revision !== currentSessionRevision() || state.needsSignIn) return;
    state.freehandSwitchedInSession = true;
    const activeId = (res && res.active_connection) || id;
    state.freehandActiveConnection = activeId;
    if (res && typeof res.provider === "string" && res.provider) {
      state.freehandActiveProvider = res.provider;
      if (state.harnessDraft) state.harnessDraft.provider = res.provider;
    }
    if (res && typeof res.model === "string" && state.harnessDraft) {
      state.harnessDraft.model = res.model;
    }
    if (res && typeof res.chatgpt_signed_in === "boolean") {
      state.freehandChatgptSignedIn = res.chatgpt_signed_in;
    }
    if (res && Array.isArray(res.connections) && res.connections.length) {
      state.freehandConnections = res.connections;
    } else if (state.freehandConnections.length) {
      state.freehandConnections = state.freehandConnections.map((c) => ({
        ...c,
        active: c.id === activeId,
      }));
    }
    state.freehandSwitchMessage =
      (res && (res.message || res.status_line)) || "Switched FreeHand connection.";
    announce(state.freehandSwitchMessage);
  } catch (err) {
    if (err?.unauthorized || revision !== currentSessionRevision() || state.needsSignIn) return;
    if (err && err.status === 404) {
      state.freehandSwitchUnavailable = true;
      state.freehandSwitchError = "";
    } else {
      state.freehandSwitchError = (err && err.message) || "Could not switch FreeHand connection.";
    }
  } finally {
    if (revision === currentSessionRevision()) {
      state.freehandSwitchingId = "";
      if (!state.needsSignIn && state.route.name === "settings") {
        renderCurrentRoute();
      }
    }
  }
}

async function handleRelayFreehandCallback(url) {
  if (!url || state.freehandCallbackBusy || state.needsSignIn) return;
  state.freehandCallbackBusy = true;
  state.freehandCallbackMessage = "";
  state.freehandCallbackError = "";
  if (state.route.name === "settings") renderCurrentRoute();
  const revision = currentSessionRevision();
  try {
    const res = await relayFreehandCallback(url);
    if (revision !== currentSessionRevision() || state.needsSignIn) return;
    state.freehandSwitchedInSession = true;
    if (res && typeof res.chatgpt_signed_in === "boolean") {
      state.freehandChatgptSignedIn = res.chatgpt_signed_in;
    }
    if (res && Array.isArray(res.connections) && res.connections.length) {
      state.freehandConnections = res.connections;
    } else if (res && res.chatgpt_signed_in && state.freehandConnections.length) {
      state.freehandConnections = state.freehandConnections.map((c) =>
        String(c.provider || "").toLowerCase() === "openai-responses"
          ? { ...c, ready: true, detail: "Signed in with ChatGPT." }
          : c,
      );
    }
    state.freehandCallbackMessage =
      (res && res.message) || "Delivered callback to local FreeHand sign-in listener.";
    announce(state.freehandCallbackMessage);
  } catch (err) {
    if (err?.unauthorized || revision !== currentSessionRevision() || state.needsSignIn) return;
    if (err && err.status === 404) {
      state.freehandSwitchUnavailable = true;
      state.freehandCallbackError = "";
    } else {
      state.freehandCallbackError = (err && err.message) || "Could not relay the sign-in callback.";
    }
  } finally {
    if (revision === currentSessionRevision()) {
      state.freehandCallbackBusy = false;
      if (!state.needsSignIn && state.route.name === "settings") {
        renderCurrentRoute();
      }
    }
  }
}

function harnessSettingsViewProps() {
  if (state.harnessUnavailable) return null;
  return {
    loading: state.harnessLoading,
    unavailable: state.harnessUnavailable,
    error: state.harnessError,
    data: state.harnessData,
    draft: state.harnessDraft,
    saving: state.harnessSaving,
    savedMessage: state.harnessSavedMessage,
    saveError: state.harnessSaveError,
    installingBatteries: state.freehandInstallingBatteries,
    batteriesResult: state.freehandBatteriesResult,
    batteriesError: state.freehandBatteriesError,
    freehandConnections: state.freehandConnections,
    freehandActiveConnection: state.freehandActiveConnection,
    freehandActiveProvider: state.freehandActiveProvider,
    freehandChatgptSignedIn: state.freehandChatgptSignedIn,
    freehandSwitchingId: state.freehandSwitchingId,
    freehandSwitchMessage: state.freehandSwitchMessage,
    freehandSwitchError: state.freehandSwitchError,
    freehandSwitchUnavailable: state.freehandSwitchUnavailable,
    freehandCallbackBusy: state.freehandCallbackBusy,
    freehandCallbackMessage: state.freehandCallbackMessage,
    freehandCallbackError: state.freehandCallbackError,
    freehandLimitSaving: state.freehandLimitSaving,
    freehandLimitError: state.freehandLimitError,
    onChangeDraft: (field, value) => {
      const base = state.harnessDraft || {};
      state.harnessDraft = { ...base, [field]: value };
      state.harnessSavedMessage = "";
      state.harnessSaveError = "";
      if (
        field === "chat_mode" ||
        field === "provider" ||
        field === "enable_thinking"
      ) {
        renderCurrentRoute();
      }
    },
    onSave: () => handleSaveHarnessSettings(),
    onInstallBatteries: () => handleInstallFreehandBatteries(),
    onSwitchFreehandConnection: (id) => handleSwitchFreehandConnection(id),
    onRelayFreehandCallback: (url) => handleRelayFreehandCallback(url),
    onToggleFreehandSwitchOnLimit: (on) => handleToggleFreehandSwitchOnLimit(on),
    onRetry: () => loadHarnessSettings(),
  };
}

// --- Web Terminal ---

function stopSessionSocket(session) {
  if (!session) return;
  if (session.pingTimer) {
    window.clearInterval(session.pingTimer);
    session.pingTimer = 0;
  }
  if (session.ws) {
    try {
      session.ws.close();
    } catch (_err) {
      // Ignore close errors.
    }
    session.ws = null;
  }
}

function closeAllTerminalSessions() {
  for (const s of state.terminalSessions) {
    stopSessionSocket(s);
  }
  state.terminalSessions = [];
  state.terminalActiveSessionId = "";
  state.terminalLastAutoPresetKey = "";
  detachTerminalObservers();
}

function sendTerminalFrame(sessionId, frame) {
  const sess = state.terminalSessions.find((s) => s && s.id === sessionId);
  if (!sess || !sess.ws || sess.ws.readyState !== WebSocket.OPEN) return;
  try {
    sess.ws.send(JSON.stringify(frame));
  } catch (_err) {
    // Ignore transient send errors.
  }
}

// The dock reuses the owner's terminal client. It shows only the sessions
// opened here for this agent and folder. No agent can submit terminal input.
let terminalPanel = null;

function drawTerminal(host, panel = null) {
  const sessions = panel ? state.terminalSessions.filter(s=>s.panelKey===panel.key) : state.terminalSessions;
  if (panel) {
    panel.sessionId = sessions.find(s=>s.id===state.terminalActiveSessionId)?.id || sessions[0]?.id || "";
  }
  renderTerminal(host, {
    projectPanel: panel?.name || "",
    loading: state.terminalLoading,
    enabled: state.terminalEnabled,
    error: state.terminalError,
    presets: state.terminalPresets,
    sessions,
    activeSessionId: panel ? panel.sessionId : state.terminalActiveSessionId,
    launchingPreset: state.terminalLaunchingPreset,
    onLaunchPreset: (presetId) => {
      if (!panel) return launchTerminalSession(presetId);
      if (panel === terminalPanel && host.isConnected && presetId === "shell") {
        return launchTerminalSession("shell", {cwd:panel.folder,panelKey:panel.key});
      }
    },
    onSelectSession: (sessionId) => {
      state.terminalActiveSessionId = sessionId;
      redrawTerminal();
    },
    onCloseSession: (sessionId) => handleCloseTerminalSession(sessionId),
    onSendInput: (sessionId, data) => sendTerminalFrame(sessionId, { type: "input", data }),
    onSendSignal: (sessionId, sigName) =>
      sendTerminalFrame(sessionId, { type: "signal", name: sigName }),
    onResizeSession: (sessionId, cols, rows) => handleResizeTerminalSession(sessionId, cols, rows),
    onClearSession: (sessionId) => handleClearTerminalSession(sessionId),
    onRetry: () => loadTerminalView({ refresh: true }),
  });
}

function redrawTerminal() {
  if (state.needsSignIn) return;
  if (state.route.name === "terminal") renderCurrentRoute();
  else if (["chat", "work"].includes(state.route.name) && terminalPanel?.host.isConnected) {
    drawTerminal(terminalPanel.host, terminalPanel);
  }
}

function openPanelTerminal(ctx) {
  if (ctx.project?.sandbox_enabled || ctx.project?.shown===false ||
      (ctx.destination.project && !ctx.project?.folder)) {
    const box=el("div",{class:"agent-terminal"});
    box.append(notice("info","Choose a local project outside a sandbox to open a terminal here."));
    return {box};
  }
  return mountPanelTerminal({name:ctx.project?.name || "Your default folder", folder:ctx.project?.folder || "",
    key:JSON.stringify([ctx.agent.id,ctx.project?.id || "",ctx.project?.folder || ""])});
}

// Shells opened here start in one folder and show only in this panel and in Terminal.
function mountPanelTerminal({name, folder, key}) {
  const box=el("div",{class:"agent-terminal"});
  const panel={host:box, name, folder, key};
  terminalPanel=panel;
  if (!state.terminalPresets.length && !state.terminalLoading) void loadTerminalView();
  drawTerminal(box,panel);
  return {box,dispose(){
    if (terminalPanel!==panel) return;
    terminalPanel=null;
    detachTerminalObservers();
  }};
}

function handleResizeTerminalSession(sessionId, cols, rows) {
  const sess = state.terminalSessions.find((s) => s && s.id === sessionId);
  if (!sess) return;
  sess.cols = cols;
  sess.rows = rows;
  if (sess.buffer) sess.buffer.resize(cols, rows);
  sendTerminalFrame(sessionId, { type: "resize", cols, rows });
  if (state.route.name === "terminal" || terminalPanel?.sessionId === sess.id) {
    patchTerminalScreen(sess);
  }
}

function handleClearTerminalSession(sessionId) {
  const sess = state.terminalSessions.find((s) => s && s.id === sessionId);
  if (!sess || !sess.buffer) return;
  sess.buffer.clear();
  redrawTerminal();
}

async function handleCloseTerminalSession(sessionId) {
  const sess = state.terminalSessions.find((s) => s && s.id === sessionId);
  if (sess) stopSessionSocket(sess);
  state.terminalSessions = state.terminalSessions.filter((s) => s && s.id !== sessionId);
  if (state.terminalActiveSessionId === sessionId) {
    state.terminalActiveSessionId = state.terminalSessions.length
      ? state.terminalSessions[state.terminalSessions.length - 1].id
      : "";
  }
  redrawTerminal();
  try {
    await closeTerminalSession(sessionId);
  } catch (_err) {
    // Session may already be closed on the server.
  }
}

// Typing goes to a shell the person just opened, unless they moved on to another control.
function focusNewTerminal(session) {
  if (!session.takeFocus) return;
  session.takeFocus = false;
  const active = document.activeElement;
  const view = document.getElementById("terminal-view");
  if (state.terminalActiveSessionId !== session.id || (active && active !== document.body && !view?.contains(active))) return;
  document.getElementById(session.watchDraft ? "terminal-mobile-input" : "terminal-screen-wrap")?.focus({ preventScroll: true });
}

async function launchTerminalSession(presetId = "shell", handoff = null) {
  if (state.needsSignIn || state.terminalLaunchingPreset) return;
  state.terminalLaunchingPreset = presetId;
  state.terminalError = "";
  redrawTerminal();

  try {
    const created = await createTerminalSession({
      ...(handoff?.cwd ? { cwd: handoff.cwd } : {}),
      preset: presetId || "shell",
      cols: 100,
      rows: 28,
    });
    const sessionId = String((created && created.session_id) || "");
    const ticket = String((created && created.ws_ticket) || "");
    if (!sessionId) throw new Error("Server did not return a terminal session ID.");
    const cols = Number(created.cols) || 100;
    const rows = Number(created.rows) || 28;
    const presetMeta = state.terminalPresets.find((p) => p && p.id === presetId);
    const session = {
      id: sessionId,
      preset: presetId,
      label: (presetMeta && presetMeta.label) || created.shell || presetId || "Shell",
      shell: created.shell || "",
      cwd: created.cwd || "",
      watchDraft: handoff?.command || "",
      takeFocus: true,
      panelKey: handoff?.panelKey || "",
      cols,
      rows,
      status: "connecting",
      exitCode: null,
      error: "",
      buffer: new AnsiScreenBuffer(cols, rows),
      ws: null,
      pingTimer: 0,
    };
    state.terminalSessions = [...state.terminalSessions, session];
    state.terminalActiveSessionId = sessionId;
    redrawTerminal();

    if (typeof WebSocket === "function") {
      const ws = new WebSocket(terminalWebSocketUrl(sessionId));
      session.ws = ws;
      ws.addEventListener("open", () => {
        try {
          ws.send(JSON.stringify({ type: "auth", ticket }));
        } catch (_err) {
          // Ignore send failures on closing sockets.
        }
      });
      ws.addEventListener("message", (ev) => {
        let frame = null;
        try {
          frame = JSON.parse(String(ev.data || ""));
        } catch (_err) {
          return;
        }
        if (!frame || typeof frame !== "object") return;
        const kind = String(frame.type || "").toLowerCase();
        if (kind === "ready") {
          session.status = "connected";
          if (frame.shell) session.shell = frame.shell;
          if (frame.cwd) session.cwd = frame.cwd;
          if (frame.cols && frame.rows) {
            session.cols = Number(frame.cols);
            session.rows = Number(frame.rows);
            session.buffer.resize(session.cols, session.rows);
          }
          if (!session.pingTimer) {
            session.pingTimer = window.setInterval(() => {
              sendTerminalFrame(session.id, { type: "ping" });
            }, 25000);
          }
          redrawTerminal();
          focusNewTerminal(session);
        } else if (kind === "output") {
          session.buffer.write(frame.data || "");
          if ((state.route.name === "terminal" && state.terminalActiveSessionId === session.id) ||
              terminalPanel?.sessionId === session.id) {
            if (!patchTerminalScreen(session)) redrawTerminal();
          }
        } else if (kind === "exit") {
          session.status = "exited";
          session.exitCode = typeof frame.code === "number" ? frame.code : 0;
          stopSessionSocket(session);
          redrawTerminal();
        } else if (kind === "error") {
          session.error = frame.message || "Terminal session error.";
          if (session.status === "connecting") session.status = "error";
          redrawTerminal();
        }
      });
      ws.addEventListener("error", () => {
        if (session.status !== "exited") {
          session.status = "error";
          session.error = session.error || "Could not connect to the terminal stream.";
          redrawTerminal();
        }
      });
      ws.addEventListener("close", () => {
        if (session.pingTimer) {
          window.clearInterval(session.pingTimer);
          session.pingTimer = 0;
        }
        session.ws = null;
        if (session.status === "connected" || session.status === "connecting") {
          session.status = "exited";
          redrawTerminal();
        }
      });
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    state.terminalError = (err && err.message) || "Could not start terminal session.";
  } finally {
    state.terminalLaunchingPreset = "";
    redrawTerminal();
  }
}

async function loadTerminalView({ preset = "", refresh = false } = {}) {
  if (state.needsSignIn) return;
  const needLoad = refresh || !state.terminalPresets.length;
  if (needLoad) {
    state.terminalLoading = true;
    state.terminalError = "";
    redrawTerminal();
    try {
      const [presetsRes] = await Promise.allSettled([
        fetchTerminalPresets(),
        fetchTerminalSessions(),
      ]);
      if (presetsRes.status === "fulfilled" && presetsRes.value) {
        state.terminalPresets = Array.isArray(presetsRes.value.presets)
          ? presetsRes.value.presets
          : [];
        state.terminalEnabled = presetsRes.value.enabled !== false;
        state.terminalError = "";
      } else if (presetsRes.status === "rejected") {
        const err = presetsRes.reason;
        if (err && err.unauthorized) return;
        state.terminalError = (err && err.message) || "Could not load terminal presets.";
      }
    } finally {
      state.terminalLoading = false;
      redrawTerminal();
    }
  }

  const cleanPreset = String(preset || "").trim();
  if (cleanPreset && state.terminalEnabled) {
    const autoKey = cleanPreset + "@" + window.location.hash;
    if (state.terminalLastAutoPresetKey !== autoKey) {
      state.terminalLastAutoPresetKey = autoKey;
      launchTerminalSession(cleanPreset);
    }
  }
}

function emptyMcpSettings() {
  return {
    mcpLoading: false,
    mcpUnavailable: false,
    mcpError: "",
    mcpServers: null,
    mcpForm: { kind: "stdio", id: "", name: "", command: "", args: "", url: "" },
    mcpAdding: false,
    mcpFormError: "",
    mcpNotice: "",
    mcpTogglingId: "",
    mcpDeletingId: "",
    mcpConfirmValidateId: "",
    mcpValidatingId: "",
    mcpValidationById: {},
    mcpValidationErrorById: {},
    mcpActionErrorById: {},
  };
}

function customMcpSectionProps() {
  return {
    mcpLoading: state.mcpLoading,
    mcpUnavailable: state.mcpUnavailable,
    mcpError: state.mcpError,
    mcpServers: state.mcpServers || [],
    mcpForm: state.mcpForm,
    mcpAdding: state.mcpAdding,
    mcpFormError: state.mcpFormError,
    mcpNotice: state.mcpNotice,
    mcpTogglingId: state.mcpTogglingId,
    mcpDeletingId: state.mcpDeletingId,
    mcpConfirmValidateId: state.mcpConfirmValidateId,
    mcpValidatingId: state.mcpValidatingId,
    mcpValidationById: state.mcpValidationById,
    mcpValidationErrorById: state.mcpValidationErrorById,
    mcpActionErrorById: state.mcpActionErrorById,
    onMcpFormChange: (field, val) => {
      state.mcpForm = { ...state.mcpForm, [field]: val };
      if (field === "command" || field === "args") {
        state.mcpForm.passEnv = false;
        const box = $("mcp-pass-env");
        if (box) box.checked = false;
      }
    },
    onMcpKindChange: (kind) => {
      state.mcpForm = { ...state.mcpForm, passEnv: false, kind: kind === "http" ? "http" : "stdio" };
      state.mcpFormError = "";
      renderCurrentRoute();
    },
    onMcpAddSubmit: () => handleAddCustomMcpServer(),
    onMcpRefresh: () => {
      loadCustomMcpServers();
      loadPlugins({ fresh:true, silent:true });
    },
    onMcpEdit: server => {
      if (state.mcpAdding) return;
      const previous = state.mcpForm.previous || state.mcpForm;
      if (server) {
        const { id, name, revision, transport } = server;
        state.mcpForm = { id, name, revision, kind: transport.kind, previous, command: transport.command || "",
          args: JSON.stringify(transport.args || []), url: transport.url || "", envKeys:transport.env_keys || [] };
        state.mcpConfirmValidateId = "";
      } else state.mcpForm = previous;
      state.mcpFormError = state.mcpNotice = "";
      renderCurrentRoute();
      $(server ? "mcp-server-name" : "mcp-server-id")?.focus();
    },
    onMcpToggleEnabled: (id, enabled) => handleToggleCustomMcpServer(id, enabled),
    onMcpCommandApproval: (id, approved) => handleToggleCustomMcpServer(id, approved, true),
    onMcpRequestValidate: (id) => {
      state.mcpConfirmValidateId = id;
      state.mcpValidationErrorById = { ...state.mcpValidationErrorById, [id]: "" };
      renderCurrentRoute();
    },
    onMcpCancelValidate: () => {
      state.mcpConfirmValidateId = "";
      renderCurrentRoute();
    },
    onMcpConfirmValidate: (id) => handleValidateCustomMcpServer(id),
    onMcpDelete: (id) => handleDeleteCustomMcpServer(id),
  };
}

function rerenderPluginsMcpSection() {
  if (state.needsSignIn || state.route.name !== "plugins" || state.pluginsTab !== "plugins") return;
  const host = $("main-content");
  const slot = host && host.querySelector(".mcp-custom");
  if (slot) {
    renderCustomMcpSection(slot, customMcpSectionProps());
    requestAnimationFrame(focusPluginSettings);
  }
}

async function loadCustomMcpServers({ silent = false } = {}) {
  if (state.needsSignIn) return;
  const session = currentSessionRevision();
  if (!silent) {
    state.mcpLoading = true;
    state.mcpError = "";
    rerenderPluginsMcpSection();
  }
  try {
    const report = await fetchCustomMcpServers();
    if (session !== currentSessionRevision()) return;
    const list = Array.isArray(report && report.servers)
      ? report.servers
      : Array.isArray(report)
        ? report
        : [];
    state.mcpServers = list;
    state.mcpValidationById = {};
    state.mcpActionErrorById = {};
    state.mcpValidationErrorById = {};
    state.mcpConfirmValidateId = "";
    state.mcpNotice = "";
    state.mcpUnavailable = false;
    state.mcpError = "";
  } catch (err) {
    if (session !== currentSessionRevision() || err?.unauthorized) return;
    if (err && err.status === 404) {
      state.mcpUnavailable = true;
      state.mcpServers = [];
      state.mcpError = "";
    } else {
      state.mcpUnavailable = false;
      state.mcpError = err?.serverError || err?.message || "Could not load custom MCP servers.";
    }
  } finally {
    if (session !== currentSessionRevision()) return;
    state.mcpLoading = false;
    rerenderPluginsMcpSection();
  }
}

async function handleAddCustomMcpServer() {
  if (state.needsSignIn || state.mcpAdding) return;
  const session = currentSessionRevision();
  const f = state.mcpForm;
  const id = String(f.id || "").trim();
  const name = String(f.name || "").trim();
  if (!id || !name) {
    state.mcpFormError = "Enter both an ID and a name.";
    renderCurrentRoute();
    return;
  }
  let transport;
  if (f.kind === "http") {
    const url = String(f.url || "").trim();
    if (!url) {
      state.mcpFormError = "Enter an HTTP or SSE URL.";
      renderCurrentRoute();
      return;
    }
    transport = { kind: "http", url };
  } else {
    const command = String(f.command || "").trim();
    if (!command) {
      state.mcpFormError = "Enter a local command to run.";
      renderCurrentRoute();
      return;
    }
    const raw = String(f.args || "").trim();
    let args;
    try {
      args = raw.startsWith("[") ? JSON.parse(raw) : raw.split(/\s+/).filter(Boolean);
      if (!Array.isArray(args) || args.some(item => typeof item !== "string")) throw new Error();
    } catch {
      state.mcpFormError = 'Use a list of strings such as ["--root", "Demo folder"].';
      renderCurrentRoute();
      return;
    }
    transport = { kind: "stdio", command, args, env_keys: f.passEnv ? f.envKeys : [] };
  }

  state.mcpAdding = true;
  state.mcpFormError = "";
  state.mcpNotice = "";
  renderCurrentRoute();
  try {
    const created = f.revision ? await editCustomMcpServer(id, f.revision, {name, transport})
      : await createCustomMcpServer({ id, name, transport });
    if (session !== currentSessionRevision()) return;
    const server = created && created.server ? created.server : created;
    const current = Array.isArray(state.mcpServers) ? state.mcpServers : [];
    state.mcpServers = [...current.filter((s) => s && s.id !== server.id), server];
    state.mcpForm = f.previous || { kind: f.kind, id: "", name: "", command: "", args: "", url: "" };
    delete state.mcpValidationById[id];
    delete state.mcpValidationErrorById[id];
    delete state.mcpActionErrorById[id];
    state.mcpNotice = (f.revision ? "Updated " : "Added ") + (server.name || server.id) + ". It starts disabled.";
    announce(state.mcpNotice);
  } catch (err) {
    if (session !== currentSessionRevision() || err?.unauthorized) return;
    state.mcpFormError = err.serverError || err.message || "Could not save this server.";
  } finally {
    if (session !== currentSessionRevision()) return;
    state.mcpAdding = false;
    if (!state.needsSignIn && state.route.name === "plugins") {
      renderCurrentRoute();
    }
  }
}

const serverRevision = id => state.mcpServers?.find(server => server.id === id)?.revision;

async function handleToggleCustomMcpServer(id, enabled, commandApproval = false) {
  if (!id || state.needsSignIn) return;
  const session = currentSessionRevision();
  state.mcpTogglingId = id;
  state.mcpActionErrorById = { ...state.mcpActionErrorById, [id]: "" };
  state.mcpNotice = "";
  renderCurrentRoute();
  try {
    const change = commandApproval ? setCustomMcpCommandApproval : setCustomMcpServerEnabled;
    const resp = await change(id, enabled, serverRevision(id));
    if (session !== currentSessionRevision()) return;
    const updated = resp && resp.server ? resp.server : resp;
    const nextEnabled = updated?.enabled ?? (commandApproval ? state.mcpServers.find(s => s.id === id)?.enabled : enabled);
    state.mcpServers = (state.mcpServers || []).map((s) =>
      s && s.id === id ? { ...s, ...(updated || {}), enabled: nextEnabled } : s,
    );
    announce(commandApproval ? (enabled ? "Approved " : "Stopped sharing ") + id + " for terminal use."
      : (nextEnabled ? "Enabled " : "Disabled ") + id + ".");
  } catch (err) {
    if (session !== currentSessionRevision() || err?.unauthorized) return;
    state.mcpActionErrorById = {
      ...state.mcpActionErrorById,
      [id]: err?.serverError || err?.message || "Could not update server state.",
    };
  } finally {
    if (session !== currentSessionRevision()) return;
    state.mcpTogglingId = "";
    if (!state.needsSignIn && state.route.name === "plugins") {
      renderCurrentRoute();
    }
  }
}

async function handleValidateCustomMcpServer(id) {
  if (!id || state.needsSignIn) return;
  const session = currentSessionRevision();
  state.mcpValidatingId = id;
  delete state.mcpValidationById[id];
  state.mcpValidationErrorById = { ...state.mcpValidationErrorById, [id]: "" };
  state.mcpActionErrorById = { ...state.mcpActionErrorById, [id]: "" };
  renderCurrentRoute();
  try {
    const revision = serverRevision(id);
    const report = await validateCustomMcpServer(id, { commandApproved: true, revision });
    if (session !== currentSessionRevision() || revision !== serverRevision(id)) return;
    state.mcpConfirmValidateId = "";
    state.mcpValidationById = { ...state.mcpValidationById, [id]: report };
    const count = Array.isArray(report && report.tools) ? report.tools.length : 0;
    announce("Connection test finished with " + count + " discovered tools.");
  } catch (err) {
    if (session !== currentSessionRevision() || err?.unauthorized) return;
    state.mcpValidationErrorById = {
      ...state.mcpValidationErrorById,
      [id]: err?.serverError || err?.message || "Connection test failed.",
    };
  } finally {
    if (session !== currentSessionRevision()) return;
    state.mcpValidatingId = "";
    if (!state.needsSignIn && state.route.name === "plugins") {
      renderCurrentRoute();
    }
  }
}

async function handleDeleteCustomMcpServer(id) {
  if (!id || state.needsSignIn) return;
  const session = currentSessionRevision();
  state.mcpDeletingId = id;
  state.mcpActionErrorById = { ...state.mcpActionErrorById, [id]: "" };
  state.mcpNotice = "";
  renderCurrentRoute();
  try {
    await deleteCustomMcpServer(id, serverRevision(id));
    if (session !== currentSessionRevision()) return;
    if (state.mcpForm.revision && state.mcpForm.id === id) state.mcpForm = state.mcpForm.previous;
    state.mcpServers = (state.mcpServers || []).filter((s) => s && s.id !== id);
    if (state.mcpConfirmValidateId === id) state.mcpConfirmValidateId = "";
    const nextVal = { ...state.mcpValidationById };
    delete nextVal[id];
    state.mcpValidationById = nextVal;
    state.mcpNotice = "Removed \"" + id + "\".";
    announce(state.mcpNotice);
  } catch (err) {
    if (session !== currentSessionRevision() || err?.unauthorized) return;
    state.mcpActionErrorById = {
      ...state.mcpActionErrorById,
      [id]: err?.serverError || err?.message || "Could not remove server.",
    };
  } finally {
    if (session !== currentSessionRevision()) return;
    state.mcpDeletingId = "";
    if (!state.needsSignIn && state.route.name === "plugins") {
      renderCurrentRoute();
    }
  }
}

async function loadSessions({ folder = "", silent = false } = {}) {
  if (state.needsSignIn) return;
  if (!silent) {
    state.sessionsLoading = true;
    state.sessionsError = "";
    if (state.route.name === "sessions") renderCurrentRoute();
  }
  try {
    const report = await fetchLocalSessions(folder || undefined, 50);
    state.sessionsData = report;
    if (!state.sessionsFolder && report && report.folder) {
      state.sessionsFolder = report.folder;
    }
    state.sessionsError = "";
  } catch (err) {
    if (err && err.unauthorized) return;
    state.sessionsError = err && err.message ? err.message : "Could not load coding sessions.";
  } finally {
    state.sessionsLoading = false;
    if (!state.needsSignIn && state.route.name === "sessions") {
      renderCurrentRoute();
    }
  }
}

async function selectSession(id, inFolder = "") {
  if (!id || state.needsSignIn) return;
  state.sessionsSelectedId = id;
  state.sessionsDetailLoading = true;
  state.sessionsDetailError = "";
  state.sessionsActionError = "";
  state.sessionsActionNotice = "";
  if (state.route.name === "sessions") renderCurrentRoute();
  const folder = inFolder || (state.sessionsData && state.sessionsData.folder) || state.sessionsFolder || "";
  try {
    const detail = await fetchLocalSessionDetail(id, { folder, limit: 50 });
    if (state.sessionsSelectedId === id) {
      state.sessionsDetailData = detail;
      state.sessionsDetailError = "";
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    if (state.sessionsSelectedId === id) {
      state.sessionsDetailError =
        err && err.message ? err.message : "Could not load session details.";
    }
  } finally {
    if (state.sessionsSelectedId === id) {
      state.sessionsDetailLoading = false;
    }
    if (!state.needsSignIn && state.route.name === "sessions") {
      renderCurrentRoute();
    }
  }
}

async function handleEndSession(id, folder) {
  if (!id || state.needsSignIn || state.sessionsEndingId) return;
  state.sessionsEndingId = id;
  state.sessionsActionError = "";
  state.sessionsActionNotice = "";
  renderCurrentRoute();
  try {
    const resp = await endLocalSession(id, { folder });
    const endedAt = (resp && resp.ended_at) || new Date().toISOString();
    if (state.sessionsData && Array.isArray(state.sessionsData.sessions)) {
      state.sessionsData = {
        ...state.sessionsData,
        sessions: state.sessionsData.sessions.map((s) =>
          s && s.id === id ? { ...s, ended: true, ended_at: endedAt } : s,
        ),
      };
    }
    if (state.sessionsDetailData && state.sessionsDetailData.id === id) {
      state.sessionsDetailData = { ...state.sessionsDetailData, ended: true, ended_at: endedAt };
    }
    state.sessionsActionNotice = "Session marked as ended.";
    announce(state.sessionsActionNotice);
  } catch (err) {
    if (err && err.unauthorized) return;
    state.sessionsActionError = err && err.message ? err.message : "Could not end session.";
  } finally {
    state.sessionsEndingId = "";
    if (!state.needsSignIn && state.route.name === "sessions") {
      renderCurrentRoute();
    }
  }
}

async function handleResumeSession(id, folder) {
  if (!id || state.needsSignIn || state.sessionsResumingId) return;
  state.sessionsResumingId = id;
  state.sessionsActionError = "";
  state.sessionsActionNotice = "";
  renderCurrentRoute();
  try {
    const resp = await resumeLocalSession(id, { folder });
    state.sessionsResumeById = { ...state.sessionsResumeById, [id]: resp };
    if (state.sessionsData && Array.isArray(state.sessionsData.sessions)) {
      state.sessionsData = {
        ...state.sessionsData,
        sessions: state.sessionsData.sessions.map((s) =>
          s && s.id === id ? { ...s, ended: false, ended_at: null } : s,
        ),
      };
    }
    if (state.sessionsDetailData && state.sessionsDetailData.id === id) {
      state.sessionsDetailData = { ...state.sessionsDetailData, ended: false, ended_at: null };
    }
    state.sessionsActionNotice = "Resume command ready.";
    announce(state.sessionsActionNotice);
  } catch (err) {
    if (err && err.unauthorized) return;
    state.sessionsActionError = err && err.message ? err.message : "Could not prepare resume command.";
  } finally {
    state.sessionsResumingId = "";
    if (!state.needsSignIn && state.route.name === "sessions") {
      renderCurrentRoute();
    }
  }
}

// --- Packs ---

function stopPackJobPolling() {
  state.packJobPollSeq += 1;
  if (state.packJobPollTimer) {
    window.clearTimeout(state.packJobPollTimer);
    state.packJobPollTimer = null;
  }
}

function setStoredPackJobId(jobId) {
  state.packActiveJobId = jobId || "";
  writeSession(PACK_JOB_STORAGE_KEY, state.packActiveJobId);
}

async function loadPacks({ silent = false } = {}) {
  if (state.needsSignIn) return;
  if (!silent) {
    state.packsLoading = true;
    state.packsError = "";
    if (state.route.name === "packs") renderCurrentRoute();
  }
  try {
    const report = await fetchLocalPacks();
    state.packsData = report;
    state.packsError = "";
  } catch (err) {
    if (err && err.unauthorized) return;
    state.packsError = err && err.message ? err.message : "Could not load packs.";
  } finally {
    state.packsLoading = false;
    if (!state.needsSignIn && state.route.name === "packs") {
      renderCurrentRoute();
    }
  }
}

async function loadPackPlan(packId) {
  if (!packId || state.needsSignIn) return;
  // Reopening a pack or changing the model choice supersedes an older plan.
  const request = Symbol();
  state.packPlanLoadingById = { ...state.packPlanLoadingById, [packId]: request };
  const current = () => state.packPlanLoadingById[packId] === request;
  state.packPlanErrorsById = { ...state.packPlanErrorsById, [packId]: "" };
  if (state.route.name === "packs") renderCurrentRoute();

  try {
    const withoutLocalModel = Boolean(state.packWithoutLocalModelById[packId]);
    const plan = await fetchLocalPackPlan(packId, { withoutLocalModel });
    if (!current()) return;
    state.packPlansById = { ...state.packPlansById, [packId]: plan };
    state.packPlanErrorsById = { ...state.packPlanErrorsById, [packId]: "" };
  } catch (err) {
    if (!current() || err?.unauthorized) return;
    state.packPlanErrorsById = {
      ...state.packPlanErrorsById,
      [packId]: err && err.message ? err.message : "Could not load the plan for this pack.",
    };
  } finally {
    if (current()) {
      state.packPlanLoadingById = { ...state.packPlanLoadingById, [packId]: false };
      if (!state.needsSignIn && state.route.name === "packs") renderCurrentRoute();
    }
  }
}

function handleTogglePack(packId, isOpen) {
  if (isOpen) {
    state.expandedPackIds.add(packId);
    renderCurrentRoute();
    loadPackPlan(packId);
  } else {
    state.expandedPackIds.delete(packId);
    if (state.packConfirmingRemoveId === packId) {
      state.packConfirmingRemoveId = "";
    }
    renderCurrentRoute();
  }
}

function handleTogglePackWithoutLocalModel(packId, withoutLocalModel) {
  state.packWithoutLocalModelById = {
    ...state.packWithoutLocalModelById,
    [packId]: Boolean(withoutLocalModel),
  };
  loadPackPlan(packId);
}

async function pollPackJob(jobId) {
  if (!jobId || state.needsSignIn) return;
  stopPackJobPolling();
  const seq = state.packJobPollSeq;
  try {
    const job = await fetchLocalPackJob(jobId);
    if (seq !== state.packJobPollSeq) return;
    state.packActiveJob = job;
    state.packJobError = "";
    const jobState = String((job && job.state) || "").toLowerCase();
    const isActive = jobState === "waiting" || jobState === "running";
    if (isActive) {
      setStoredPackJobId(job.job_id || jobId);
      if (state.route.name === "packs") renderCurrentRoute();
      state.packJobPollTimer = window.setTimeout(() => {
        if (seq === state.packJobPollSeq && state.packActiveJobId === (job.job_id || jobId)) {
          pollPackJob(job.job_id || jobId);
        }
      }, 600);
    } else {
      setStoredPackJobId("");
      state.packStoppingJob = false;
      if (state.route.name === "packs") renderCurrentRoute();
      await loadPacks({ silent: true });
      if (job && job.pack_id && state.expandedPackIds.has(job.pack_id)) {
        loadPackPlan(job.pack_id);
      }
    }
  } catch (err) {
    if (seq !== state.packJobPollSeq) return;
    if (err && err.unauthorized) return;
    if (err && err.status === 404) {
      setStoredPackJobId("");
      state.packActiveJob = null;
      state.packJobError = "";
      state.packStoppingJob = false;
      if (state.route.name === "packs") {
        renderCurrentRoute();
        loadPacks({ silent: true });
      }
    } else {
      state.packJobError = err && err.message ? err.message : "Could not check setup progress.";
      if (state.route.name === "packs") renderCurrentRoute();
    }
  }
}

async function handleStartPackSetup(packId, opts = false) {
  if (!packId || state.packStartingId || state.needsSignIn) return;
  const withoutLocalModel =
    typeof opts === "object" && opts !== null ? Boolean(opts.withoutLocalModel) : Boolean(opts);
  const downloadOwnModel =
    typeof opts === "object" && opts !== null ? Boolean(opts.downloadOwnModel) : false;
  state.packStartingId = packId;
  stopPackJobPolling();
  state.packActionErrorsById = { ...state.packActionErrorsById, [packId]: "" };
  state.packJobError = "";
  if (state.route.name === "packs") renderCurrentRoute();

  try {
    const job = await startLocalPackSetup(packId, { withoutLocalModel, downloadOwnModel });
    state.packActiveJob = job;
    const jobId = job && job.job_id ? job.job_id : "";
    if (jobId) {
      setStoredPackJobId(jobId);
      if (state.route.name === "packs") renderCurrentRoute();
      const jobState = String((job && job.state) || "").toLowerCase();
      if (jobState === "waiting" || jobState === "running") {
        state.packJobPollTimer = window.setTimeout(() => pollPackJob(jobId), 400);
      } else {
        setStoredPackJobId("");
        await loadPacks({ silent: true });
        if (state.expandedPackIds.has(packId)) loadPackPlan(packId);
      }
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    state.packActionErrorsById = {
      ...state.packActionErrorsById,
      [packId]: err && err.message ? err.message : "Could not start pack setup.",
    };
  } finally {
    state.packStartingId = "";
    if (!state.needsSignIn && state.route.name === "packs") {
      renderCurrentRoute();
    }
  }
}

async function handleStopPackJob(jobId) {
  if (!jobId || state.packStoppingJob || state.needsSignIn) return;
  state.packStoppingJob = true;
  stopPackJobPolling();
  state.packJobError = "";
  if (state.route.name === "packs") renderCurrentRoute();

  try {
    const job = await stopLocalPackJob(jobId);
    state.packActiveJob = job;
    const jobState = String((job && job.state) || "").toLowerCase();
    if (jobState !== "waiting" && jobState !== "running") {
      stopPackJobPolling();
      setStoredPackJobId("");
      await loadPacks({ silent: true });
      if (job && job.pack_id && state.expandedPackIds.has(job.pack_id)) {
        loadPackPlan(job.pack_id);
      }
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    state.packJobError = err && err.message ? err.message : "Could not stop setup.";
  } finally {
    state.packStoppingJob = false;
    if (!state.needsSignIn && state.route.name === "packs") {
      renderCurrentRoute();
    }
  }
}

function handleDismissPackJob() {
  stopPackJobPolling();
  setStoredPackJobId("");
  state.packActiveJob = null;
  state.packJobError = "";
  state.packStoppingJob = false;
  if (state.route.name === "packs") renderCurrentRoute();
}

async function handleRemovePack(packId) {
  if (!packId || state.packRemovingId || state.needsSignIn) return;
  state.packRemovingId = packId;
  state.packActionErrorsById = { ...state.packActionErrorsById, [packId]: "" };
  if (state.route.name === "packs") renderCurrentRoute();

  try {
    const report = await removeLocalPack(packId);
    state.packConfirmingRemoveId = "";
    state.packRemoveResultsById = { ...state.packRemoveResultsById, [packId]: report };
    await loadPacks({ silent: true });
    if (state.expandedPackIds.has(packId)) {
      loadPackPlan(packId);
    }
  } catch (err) {
    if (err && err.unauthorized) return;
    state.packActionErrorsById = {
      ...state.packActionErrorsById,
      [packId]: err && err.message ? err.message : "Could not remove this pack.",
    };
  } finally {
    state.packRemovingId = "";
    if (!state.needsSignIn && state.route.name === "packs") {
      renderCurrentRoute();
    }
  }
}

async function loadKits({ fresh = false } = {}) {
  if (state.needsSignIn) return;
  state.kitsLoading = true;
  state.pluginsError = "";
  if (state.route.name === "plugins") renderCurrentRoute();
  try {
    const kitsReport = await fetchLocalKits({ fresh });
    state.kitsData = kitsReport;
    state.pluginsError = "";
  } catch (err) {
    if (err && err.unauthorized) return;
    state.pluginsError = err && err.message ? err.message : "Could not load starter kits.";
  } finally {
    state.kitsLoading = false;
    if (!state.needsSignIn && state.route.name === "plugins") {
      renderCurrentRoute();
    }
  }
}

async function loadComputer({ fresh = false } = {}) {
  if (state.needsSignIn) return;
  if (fresh && (state.hardware || state.doctor || state.servers)) {
    state.computerRefreshing = true;
  } else {
    state.computerLoading = true;
  }
  state.computerError = "";
  if (state.route.name === "computer") renderCurrentRoute();

  try {
    const [hw, doc, srv] = await Promise.all([
      fetchLocalHardware({ fresh }),
      fetchLocalDoctor({ fresh }),
      fetchLocalServers({ fresh }),
    ]);
    state.hardware = hw;
    state.doctor = doc;
    state.servers = srv;
    state.computerError = "";
  } catch (err) {
    if (err && err.unauthorized) return;
    state.computerError = err && err.message ? err.message : "Could not inspect this computer.";
  } finally {
    state.computerLoading = false;
    state.computerRefreshing = false;
    if (!state.needsSignIn && state.route.name === "computer") {
      renderCurrentRoute();
    }
  }
}

async function loadModels({ fresh = false } = {}) {
  if (state.needsSignIn) return;
  state.modelsLoading = true;
  state.modelsError = "";
  if (state.route.name === "models") renderCurrentRoute();

  try {
    const [recRes, listRes, lanesRes] = await Promise.allSettled([
      fetchLocalRecommendation({ fresh }),
      fetchLocalModels({ fresh }),
      fetchLocalLanes({ fresh }),
    ]);

    for (const r of [recRes, listRes, lanesRes]) {
      if (r.status === "rejected" && r.reason && r.reason.unauthorized) return;
    }

    if (lanesRes.status === "fulfilled") {
      state.lanesUnavailable = false;
      state.lanesData = lanesRes.value;
      state.lanesError = "";
    } else if (lanesRes.reason && lanesRes.reason.status === 404) {
      state.lanesUnavailable = true;
      state.lanesData = null;
      state.lanesError = "";
    }

    if (recRes.status === "fulfilled" && listRes.status === "fulfilled") {
      state.recommendation = recRes.value;
      state.models = listRes.value;
      state.modelsError = "";
    } else {
      if (recRes.status === "fulfilled") state.recommendation = recRes.value;
      if (listRes.status === "fulfilled") state.models = listRes.value;
      const err =
        (recRes.status === "rejected" && recRes.reason) ||
        (listRes.status === "rejected" && listRes.reason);
      state.modelsError = err && err.message ? err.message : "Could not load models.";
    }
    syncLevelDefaultFromSetup({ rerender: false });
  } finally {
    state.modelsLoading = false;
    if (!state.needsSignIn && state.route.name === "models") {
      renderCurrentRoute();
    }
  }
}

async function loadSettings({ silent = false, fresh = false } = {}) {
  if (state.needsSignIn) return;
  loadWorkLevel();
  loadPhonePairStatus();
  loadHarnessSettings({ silent: Boolean(state.harnessData) });
  if (!silent) {
    state.routeLoading = true;
    state.routeError = "";
    state.lanesLoading = true;
    state.lanesError = "";
    state.updateStatusLoading = true;
    if (modelOrderSupported()) {
      state.modelOrderLoading = true;
      state.modelOrderError = "";
    }
    if (state.route.name === "settings") renderCurrentRoute();
  }
  try {
    const wantOrder = modelOrderSupported();
    const [routeRes, lanesRes, updateRes, orderRes] = await Promise.allSettled([
      fetchWorkbenchRoute(),
      fetchLocalLanes({ fresh }),
      fetchUpdateStatus(),
      wantOrder ? fetchModelOrder() : Promise.resolve(null),
    ]);

    if (wantOrder) {
      if (orderRes.status === "fulfilled") {
        state.modelOrder = orderRes.value && typeof orderRes.value === "object" ? orderRes.value : null;
        state.modelOrderError = "";
      } else {
        const err = orderRes.reason;
        if (err && err.unauthorized) return;
        if (err && err.status === 404) {
          state.modelOrderMissing = true;
          state.modelOrder = null;
          state.modelOrderError = "";
        } else {
          state.modelOrderError = (err && err.message) || "Could not load the order of the models.";
        }
      }
    }

    if (routeRes.status === "fulfilled") {
      state.workbenchRoute = routeRes.value;
      state.routeError = "";
    } else {
      const err = routeRes.reason;
      if (err && err.unauthorized) return;
      state.routeError = err && err.message ? err.message : "Could not load run route.";
    }

    if (lanesRes.status === "fulfilled") {
      state.lanesUnavailable = false;
      state.lanesData = lanesRes.value;
      state.lanesError = "";
    } else {
      const err = lanesRes.reason;
      if (err && err.unauthorized) return;
      if (err && err.status === 404) {
        state.lanesUnavailable = true;
        state.lanesData = null;
        state.lanesError = "";
      } else {
        state.lanesUnavailable = false;
        state.lanesError = err && err.message ? err.message : "Could not load models.";
      }
    }

    if (updateRes.status === "fulfilled") {
      state.updateStatusUnavailable = false;
      state.updateStatusData = updateRes.value;
    } else {
      const err = updateRes.reason;
      if (err && err.unauthorized) return;
      state.updateStatusUnavailable = true;
      state.updateStatusData = null;
    }
    syncLevelDefaultFromSetup({ rerender: false });
  } finally {
    state.routeLoading = false;
    state.lanesLoading = false;
    state.updateStatusLoading = false;
    state.modelOrderLoading = false;
    if (!state.needsSignIn && state.route.name === "settings") {
      renderCurrentRoute();
    }
  }
}

async function saveWorkbenchRoute(policy) {
  if (state.routeSaving || state.routePickSaving || state.needsSignIn) return;
  state.settingsFocus = { selector: '[data-route-choice="' + policy + '"]' };
  state.routeSaving = true;
  state.routeError = "";
  state.routeSavedMessage = "";
  if (state.route.name === "settings") renderCurrentRoute();
  try {
    const updated = await updateWorkbenchRoute(policy);
    state.workbenchRoute = updated;
    state.routeSavedMessage =
      "Saved: " + (updated && updated.policy_label ? updated.policy_label : policy) + ".";
  } catch (err) {
    if (err && err.unauthorized) return;
    state.routeError = serverSentence(err, "Could not update run route.");
  } finally {
    state.routeSaving = false;
    if (!state.needsSignIn && state.route.name === "settings") {
      renderCurrentRoute();
    }
    announce(state.routeError || state.routeSavedMessage);
  }
}

// The daemon's own sentence for a refused change (409, 422, and a 500 that says what failed).
function serverSentence(err, fallback) {
  if (err && typeof err.serverError === "string" && err.serverError) return err.serverError;
  return (err && err.message) || fallback;
}

function profileLabel(route, id) {
  const list = route && Array.isArray(route.profiles) ? route.profiles : [];
  const found = list.find((p) => p && p.id === id);
  return (found && found.label) || "";
}

// Eva's first pick under "Eva chooses"; null goes back to the settings file's value.
async function saveFirstPick(profileId) {
  if (state.routeSaving || state.routePickSaving || state.needsSignIn) return;
  state.routePickSaving = profileId || "file";
  state.routeError = "";
  state.routeSavedMessage = "";
  state.settingsFocus = profileId
    ? { selector: '[data-pick-id="' + profileId + '"]' }
    : { selector: "#settings-first-pick-file", fallback: '#settings-agents [aria-checked="true"]' };
  if (state.route.name === "settings") renderCurrentRoute();
  try {
    const updated = await updateWorkbenchFirstPick(profileId);
    state.workbenchRoute = updated;
    const label = profileLabel(updated, updated && updated.default_profile);
    state.routeSavedMessage = profileId
      ? "Saved: Eva’s first pick is " + (label || "the chosen agent") + "."
      : "Saved: Eva’s first pick comes from the settings file" + (label ? " (" + label + ")" : "") + ".";
  } catch (err) {
    if (err && err.unauthorized) return;
    state.routeError = serverSentence(err, "Could not change Eva’s first pick.");
  } finally {
    state.routePickSaving = "";
    if (!state.needsSignIn && state.route.name === "settings") {
      renderCurrentRoute();
    }
    announce(state.routeError || state.routeSavedMessage);
  }
}

function modelOrderViewProps() {
  return {
    available: modelOrderSupported(),
    loading: state.modelOrderLoading,
    error: state.modelOrderError,
    data: state.modelOrder,
    onRetry: () => loadSettings({ force: true }),
  };
}

// Which control has the keyboard focus inside Settings, as a selector that finds it again after
// the view is drawn again.
function settingsFocusKey(host) {
  const node = document.activeElement;
  if (!node || node === document.body || !host.contains(node)) return null;
  const d = node.dataset || {};
  if (d.orderLane && d.orderAction) {
    return { selector: '[data-order-lane="' + d.orderLane + '"][data-order-action="' + d.orderAction + '"]' };
  }
  if (d.pickId) return { selector: '[data-pick-id="' + d.pickId + '"]' };
  if (d.routeChoice) return { selector: '[data-route-choice="' + d.routeChoice + '"]' };
  if (node.id) return { selector: "#" + node.id };
  return null;
}

// After Settings is drawn again, put the keyboard focus back (only when it was lost): on the
// control a change asked for, else on the control that had it.
function restoreSettingsFocus(host, kept) {
  const want = state.settingsFocus || kept;
  if (!want) return;
  const active = document.activeElement;
  if (active && active !== document.body) return;
  const node =
    (want.selector && host.querySelector(want.selector)) ||
    (want.fallback && host.querySelector(want.fallback)) ||
    null;
  const busy = state.modelOrderSaving || state.routeSaving || state.routePickSaving;
  if (state.settingsFocus && !busy) state.settingsFocus = null;
  if (!node) return;
  if (!node.hasAttribute("tabindex") && !/^(BUTTON|A|INPUT|SELECT|TEXTAREA|SUMMARY)$/.test(node.tagName)) {
    node.setAttribute("tabindex", "-1");
  }
  node.focus({ preventScroll: true });
}

function updateFirstStepsNavVisibility() {
  const { allDone } = evaluateFirstSteps({
    accounts: state.setupAccounts,
    harnessSettings: state.harnessData,
    hardware: state.hardware,
    doctor: state.doctor,
    servers: state.servers,
    lanes: state.lanesData,
    lanesUnavailable: state.lanesUnavailable,
    packs: state.packsData,
  });
  state.firstStepsEvaluated = true;
  state.firstStepsAllDone = allDone;
  syncLevelDefaultFromSetup({ rerender: false });
  syncNavigation();
  return allDone;
}

function skipFirstSteps() {
  state.firstStepsSkipped = true;
  state.firstStepsChecked = true;
  writeStorage(FIRST_STEPS_SKIPPED_STORAGE_KEY, "1");
  announce("Skipped first steps. You can open it again from Settings.");
  window.location.hash = "#/";
}

function askFirstQuestion(question) {
  handlePickStarterFlow({ prompt: String(question || "") }, { fromFirstSteps: true });
}

const trialChat = createTrialChat(() => {
  if (state.needsSignIn || state.route.name !== "chat" || !state.chatLoaded ||
      state.chatThreadId || state.chatStreaming || state.chatCreatingThread ||
      state.chatMessages.length || state.chatRetry || state.chatConnection) return null;
  return { health: state.health, composer: composerKey(), projects: state.projects, projectId: activeChatProjectId() };
});

function offlineCheckProps() {
  if (!healthHasFeature("offline_checks")) return null;
  return { ...state.offlineCheck, onRun: checkSetupOffline };
}

async function checkSetupOffline() {
  if (state.needsSignIn || state.offlineCheck?.running || !healthHasFeature("offline_checks")) return;
  const source = state.route.name;
  const job = { running: true };
  state.offlineCheck = job;
  renderKeepingFocus();
  const scroll = $("view-host")?.scrollTop;
  try {
    job.report = await runOfflineChecks();
  } catch (e) {
    job.error = e?.status === 409
      ? "Another check is running. Try again shortly."
      : "Could not finish the checks. Check this computer’s temporary storage and try again.";
  } finally {
    job.running = false;
    if (state.offlineCheck === job && !state.needsSignIn && ["settings", "first-steps"].includes(state.route.name)) {
      // Reveal a result below the phone toolbar only if the user stayed
      // with the check. A slow response must not pull them back to it.
      const reveal = source === state.route.name && scroll === $("view-host")?.scrollTop &&
        (document.activeElement === document.body || focusIsInside("run-offline-checks"));
      renderKeepingFocus();
      if (reveal) {
        $("run-offline-checks")?.closest(".offline-checks")?.querySelector(".offline-result")
          ?.scrollIntoView({ block: "nearest", behavior: "instant" });
      }
    }
  }
}

// A failed local read is not an empty list. Never route a new chat through
// an agent default because the user's saved account could not be checked.
async function readSetupAccounts(current) {
  const request = new AbortController();
  const timeout = setTimeout(() => request.abort(), 8000);
  const read = () => fetchModelConnections({ signal: request.signal, composer: true });
  try {
    try { return await read(); }
    catch (err) {
      if (![0, 502, 503, 504].includes(err?.status) || err.retryAfterSeconds) throw err;
      await new Promise(resolve => setTimeout(resolve, 180));
      if (!current() || state.route.name !== "first-steps" || request.signal.aborted) throw err;
      return await read();
    }
  } finally { clearTimeout(timeout); }
}
let setupRead = 0;
async function loadFirstSteps({ fresh = false, silent = false } = {}) {
  if (state.needsSignIn) return;
  const revision = currentSessionRevision();
  const request = ++setupRead;
  const current = () => request === setupRead && !state.needsSignIn && revision === currentSessionRevision();
  state.firstStepsLoading = true;
  if (state.setupAccountsFailed) state.firstStepsProjects = null;
  if (!silent) {
    state.firstStepsError = "";
    if (state.route.name === "first-steps") renderCurrentRoute();
  }

  try {
    // Let the user open a draft as soon as its folder, agent and account are
    // known. Doctor, hardware and tool discovery can take seconds on Windows.
    const quick = Promise.allSettled([
      fetchProjectsSettled(),
      healthHasFeature("model_connections") ? readSetupAccounts(current) : null,
      loadHarnessSettings({ silent: true, setup: true }),
    ]);
    const models = fetchLocalLanes({ fresh });
    const diagnostics = Promise.allSettled([
      fetchLocalHardware({ fresh }),
      fetchLocalDoctor({ fresh }),
      fetchLocalServers({ fresh }),
      models,
      fetchLocalPacks(),
      loadPlugins({ fresh, silent: true }),
    ]);
    const [projectsRes, accountsRes] = await quick;
    if (!current()) return;
    const saved = projectsRes.status === "fulfilled" && projectsRes.value?.ok
      ? projectsRes.value.value?.projects : null;
    state.firstStepsProjects = Array.isArray(saved) ? saved : [];
    state.setupAccounts = accountsRes.status === "fulfilled" ? accountsRes.value : null;
    state.setupAccountsFailed = healthHasFeature("model_connections") && !state.setupAccounts;
    if (state.route.name === "first-steps") renderKeepingFocus();
    if (!state.lanesData) {
      models.then((data) => {
        if (!current() || !state.firstStepsLoading) return;
        state.lanesData = data;
        if (state.route.name === "first-steps") renderKeepingFocus();
      }, () => {});
    }
    const [hwRes, docRes, srvRes, lanesRes, packsRes, pluginsRes] = await diagnostics;
    if (!current()) return;
    for (const r of [hwRes, docRes, srvRes, lanesRes, packsRes, pluginsRes, accountsRes]) {
      if (r.status === "rejected" && r.reason && r.reason.unauthorized) return;
    }

    let anyOk = false;
    let firstErr = "";

    if (hwRes.status === "fulfilled") {
      state.hardware = hwRes.value;
      anyOk = true;
    } else if (!firstErr) {
      firstErr = (hwRes.reason && hwRes.reason.message) || "Could not load hardware information.";
    }

    if (docRes.status === "fulfilled") {
      state.doctor = docRes.value;
      anyOk = true;
    } else if (!firstErr) {
      firstErr = (docRes.reason && docRes.reason.message) || "Could not load health checks.";
    }

    if (srvRes.status === "fulfilled") {
      state.servers = srvRes.value;
      anyOk = true;
    }

    if (lanesRes.status === "fulfilled") {
      state.lanesUnavailable = false;
      state.lanesData = lanesRes.value;
      state.lanesError = "";
      anyOk = true;
    } else if (lanesRes.reason && lanesRes.reason.status === 404) {
      state.lanesUnavailable = true;
      state.lanesData = null;
      state.lanesError = "";
    } else if (!firstErr) {
      firstErr = (lanesRes.reason && lanesRes.reason.message) || "Could not load models.";
    }

    if (packsRes.status === "fulfilled") {
      state.packsData = packsRes.value;
      anyOk = true;
    } else if (!firstErr) {
      firstErr = (packsRes.reason && packsRes.reason.message) || "Could not load packs.";
    }

    state.firstStepsError = anyOk ? "" : firstErr || "Could not check setup status.";
    const evalRes = evaluateFirstSteps({
      accounts: state.setupAccounts,
      harnessSettings: state.harnessData,
      hardware: state.hardware,
      doctor: state.doctor,
      servers: state.servers,
      lanes: state.lanesData,
      lanesUnavailable: state.lanesUnavailable,
      packs: state.packsData,
    });
    updateFirstStepsNavVisibility();
    const doneCount = Object.values(evalRes.steps).filter((s) => s.state === "done").length;
    const summaryMsg = evalRes.allDone
      ? "All 5 first steps are done."
      : doneCount + " of 5 first steps done.";
    if (summaryMsg !== state.firstStepsLastAnnouncement) {
      state.firstStepsLastAnnouncement = summaryMsg;
      announce(summaryMsg);
    }
  } finally {
    if (current()) {
      state.firstStepsLoading = false;
      if (state.route.name === "first-steps") renderKeepingFocus();
    }
  }
}

async function handleFirstStepsLiveCheck() {
  if (state.firstStepsComputerCheck.running || state.needsSignIn) return;
  state.firstStepsComputerCheck = {
    running: true,
    checked: false,
    ok: false,
    summary: "",
    detail: "",
    error: "",
  };
  if (state.route.name === "first-steps") renderCurrentRoute();

  try {
    const [healthRes, modelsRes, hwRes, docRes, srvRes, lanesRes, packsRes] = await Promise.allSettled([
      fetchHealth(),
      fetchLocalModels({ fresh: true }),
      fetchLocalHardware({ fresh: true }),
      fetchLocalDoctor({ fresh: true }),
      fetchLocalServers({ fresh: true }),
      fetchLocalLanes({ fresh: true }),
      fetchLocalPacks(),
    ]);

    for (const r of [modelsRes, hwRes, docRes, srvRes, lanesRes, packsRes]) {
      if (r.status === "rejected" && r.reason && r.reason.unauthorized) return;
    }

    if (healthRes.status === "fulfilled" && healthRes.value) {
      state.health = healthRes.value;
    }
    if (modelsRes.status === "fulfilled" && modelsRes.value) {
      state.models = modelsRes.value;
    }
    if (hwRes.status === "fulfilled" && hwRes.value) {
      state.hardware = hwRes.value;
    }
    if (docRes.status === "fulfilled" && docRes.value) {
      state.doctor = docRes.value;
    }
    if (srvRes.status === "fulfilled" && srvRes.value) {
      state.servers = srvRes.value;
    }
    if (lanesRes.status === "fulfilled" && lanesRes.value) {
      state.lanesUnavailable = false;
      state.lanesData = lanesRes.value;
      state.lanesError = "";
    } else if (lanesRes.reason && lanesRes.reason.status === 404) {
      state.lanesUnavailable = true;
      state.lanesData = null;
    }
    if (packsRes.status === "fulfilled" && packsRes.value) {
      state.packsData = packsRes.value;
    }

    const healthOk =
      healthRes.status === "fulfilled" &&
      healthRes.value &&
      String(healthRes.value.status || "ok").toLowerCase() === "ok";
    const modelsList =
      modelsRes.status === "fulfilled" && modelsRes.value && Array.isArray(modelsRes.value.models)
        ? modelsRes.value.models
        : [];
    const evalRes = evaluateFirstSteps({
      accounts: state.setupAccounts,
      harnessSettings: state.harnessData,
      hardware: state.hardware,
      doctor: state.doctor,
      servers: state.servers,
      lanes: state.lanesData,
      lanesUnavailable: state.lanesUnavailable,
      packs: state.packsData,
    });
    const computerOk = evalRes.steps.computer.state === "done" && healthOk;
    const modelText =
      modelsList.length === 1 ? "1 model checked" : modelsList.length + " models checked";
    const summary = computerOk
      ? "Live check passed: daemon is healthy and " + modelText + "."
      : healthOk
        ? "Live check finished with warnings: " + modelText + "."
        : "Live check could not confirm daemon health.";
    const detail = evalRes.steps.model.summary || "";

    state.firstStepsComputerCheck = {
      running: false,
      checked: true,
      ok: computerOk,
      summary,
      detail,
      error: "",
    };
    updateFirstStepsNavVisibility();
    announce(summary);
  } catch (err) {
    if (err && err.unauthorized) return;
    state.firstStepsComputerCheck = {
      running: false,
      checked: true,
      ok: false,
      summary: "",
      detail: "",
      error: (err && err.message) || "Live check failed.",
    };
  } finally {
    state.firstStepsComputerCheck.running = false;
    if (!state.needsSignIn && state.route.name === "first-steps") {
      renderCurrentRoute();
    }
  }
}

function handleRouteChange({ moveFocus = true } = {}) {
  if (!state.needsSignIn) parkOpenDrafts();
  leaveRoutineEditor();
  closeSettingsGuide();
  closeTemplateEditor();
  closeTemplatePicker();
  closeDesktopReview();
  closeChatHandoff();
  if (state.route.name === "chat" && parseHash(window.location.hash).name !== "chat") closeProjectDialog();
  leavePendingChat();
  const connectFirstModel = state.connectFirstModel && state.route.name === "first-steps";
  state.connectFirstModel = false;
  const previous = state.route;
  state.route = parseHash(window.location.hash);
  if (state.route.name === "settings" && state.route.params.section === "messaging") {
    state.pendingSettingsAnchor = "settings-messaging-panel";
  } else if (state.pendingSettingsAnchor === "settings-messaging-panel") {
    state.pendingSettingsAnchor = "";
  }
  if (previous.name !== state.route.name || previous.params?.session !== state.route.params?.session) voiceLeaves();
  const setupFocus = state.setupChatFocus;
  state.setupChatFocus = null;
  // Keep the return path in this signed-in tab. No draft, arbitrary URL or
  // project path belongs in the Models link. Preserve it across its tabs.
  if (state.needsSignIn || state.route.name !== "models") state.modelsReturn = null;
  else if (previous.name === "chat") state.modelsReturn = { text: "Back to Chat", href: "#/" };
  else if (previous.name === "connections") state.modelsReturn = { text: "Back to Tools", href: "#/connections" };
  else if (previous.name === "work") {
    const { project, session, launch } = previous.params;
    const suffix = session ? "/s/" + encodeURIComponent(session) : project ? "/p/" + encodeURIComponent(project) : "";
    const review = !session && ["1", "review"].includes(launch) ? "?launch=" + launch : "";
    state.modelsReturn = { text: "Back to Work", href: "#/work" + suffix + review };
  } else if (previous.name !== "models") state.modelsReturn = null;
  state.chatAccountsRequest?.abort();
  state.chatAccountsRequest = null;
  state.chatAccounts = null;
  state.checkedSignIns = {};
  state.pluginAccountNotice = "";
  if (state.route.name !== "plugins" || state.route.params.tab === "kits") {
    state.transferredPlugins = null;
    // Keep ordinary unsaved edits, never a secret from a form the user left.
    for (const draft of Object.values(state.pluginFormDrafts)) draft.secrets = {};
  }
  if (state.route.name === "plugins" && state.route.params.tab === "kits") state.pluginsTab = "kits";
  else if (state.route.name === "plugins" && (state.route.params.app || state.route.params.section === "connectors" || previous.name === "connections")) {
    state.pluginsTab = "plugins";
    if (!state.route.params.from) state.pluginsSearch = "";
  }
  if (state.route.name === "templates" && state.route.params.id !== state.templateSelectedId) clearTemplateDetail();
  if (state.route.name !== "settings") stopPhonePairTimers();
  if (previous.name === "chat" && state.route.name !== "chat" && state.route.name !== "work") void refreshLastChange(null);
  if (state.needsSignIn) return;
  if (state.route.gone) {
    // After the page and its title, and after a form that closes now: it would take the sentence along.
    setTimeout(flash, 0, state.route.gone);
    history.replaceState(null, "", "#/");
    state.route = parseHash("");
  }
  state.chatLinkFailed = false;
  if (state.route.name === "chat" && !isThere()) {
    const { invalidChat, agent, thread } = state.route.params;
    const draft = draftPlaces.get(history.state?.evaDraft);
    if (invalidChat) {
      chatLoadSeq++;
      state.chatLoading = false;
      state.chatLinkFailed = true;
      renderCurrentRoute({ moveFocus });
      return;
    }
    if (agent && (agent !== state.chatDotId || thread !== state.chatThreadId || state.chatNewDraft)) {
      prepareChatThread(agent, thread);
    } else if (!agent && draft) startNewChat(draft.project, draft.dot, true);
  }
  // Recheck saved projects on entry. The previous list may refer to a
  // removed folder, even when the other setup cards can render from cache.
  if (state.route.name === "first-steps") {
    state.firstStepsProjects = null;
    state.firstStepsLoading = true;
  }
  // The first Build render can contain a previous ledger. Follow a deep link
  // only once the request for this visit settles, even on a silent refresh.
  if (state.route.name === "factories" && state.route.params.focus === "proofs") state.proofsLoading = true;
  // Before the first drawing, so that Send never looks ready for the moment before the check begins.
  const chatAccounts = state.route.name === "chat" ? loadChatAccounts() : null;
  renderCurrentRoute({ moveFocus });
  resumeHere();

  if (state.route.name === "first-steps") {
    state.firstStepsChecked = true;
    loadFirstSteps({
      fresh: false,
      silent: Boolean(state.hardware && state.doctor && state.lanesData && state.packsData),
    });
  } else if (state.route.name === "chat") {
    const settings = !state.harnessData && !state.harnessUnavailable && !state.harnessLoading
      ? loadHarnessSettings({ silent: true }) : null;
    const route = state.route;
    const accounts = Promise.all([settings, chatAccounts]);
    const chat = loadChatData({ silent: state.chatLoaded, accounts });
    // After a reload the chat behind an unfinished tool choice is known only now.
    chat.then(() => {
      if (state.route === route && !document.querySelector("dialog[open]")) resumeHere("chat-tools");
    });
    if (setupFocus) chat.then(() => {
      if (state.needsSignIn || state.route !== route || composerKey() !== setupFocus ||
          state.chatStreaming || document.querySelector("dialog[open]")) return;
      const active = document.activeElement;
      if (active === document.body || (active?.tagName === "H1" && $("main-content")?.contains(active))) {
        $("chat-input")?.focus({ preventScroll: true });
      }
    });
    refreshWorkNeedsYou();
  } else if (state.route.name === "templates") {
    loadTemplates({ silent: Boolean(state.templatesData) });
    if (state.route.params.id && !state.templateDetail && !state.templateDetailLoading) {
      openTemplateDetail(state.route.params.id);
    }
  } else if (state.route.name === "runs") {
    if (state.newRun.open) loadNewRunChoices();
    loadRuns({ silent: Boolean(state.runsData && !state.runsData._fromOverview) });
  } else if (state.route.name === "run-detail") {
    loadRunDetail(state.route.params.id, {
      silent: state.detailId === state.route.params.id && Boolean(state.detailRun),
    });
  } else if (state.route.name === "sessions") {
    loadSessions({
      folder: state.sessionsFolder,
      silent: Boolean(state.sessionsData),
    });
    if (state.route.params && state.route.params.id) {
      selectSession(state.route.params.id);
    }
  } else if (state.route.name === "routines") {
    loadRoutines({ silent: Boolean(state.routinesData || state.routinesUnavailable) });
    ensureRoutineFormLookups();
  } else if (state.route.name === "factories") {
    if (state.route.params && state.route.params.focus === "proofs") {
      state.factoriesActiveTab = "proofs";
    }
    loadFactories({ silent: Boolean(state.factoriesData) });
    loadMakers({ silent: Boolean(state.makersData) });
    loadWorkLevel();
    if (state.route.params && state.route.params.name) {
      openFactoryGraph(state.route.params.name);
    }
  } else if (state.route.name === "computer") {
    if (!state.hardware || !state.doctor || !state.servers) {
      loadComputer({ fresh: false });
    }
  } else if (state.route.name === "models") {
    // The catalog already carries the active routes. Only the Local tab needs
    // a hardware recommendation, installed weights and a live lane scan.
    if (state.route.params.tab === "local" && (!state.recommendation || !state.models)) {
      loadModels({ fresh: false });
    }
    // Only the explicit first-run action opens the chooser. A bookmark or
    // refresh returns to the list and never restarts account setup.
    if (connectFirstModel && state.route.params.from === "setup") $("models-add-provider-btn")?.click();
  } else if (state.route.name === "packs") {
    loadPacks({ silent: Boolean(state.packsData) });
    if (state.packActiveJobId) {
      pollPackJob(state.packActiveJobId);
    }
  } else if (state.route.name === "machines") {
    if (!state.machinesData) {
      loadMachines({ fresh: false });
    }
  } else if (state.route.name === "plugins") {
    if (state.pluginsTab === "kits") {
      if (!state.kitsData && !state.kitsLoading) {
        loadKits({ fresh: false });
      }
    } else {
      loadPlugins({ fresh: true, silent: Boolean(state.pluginsData) });
    }
    if (state.mcpServers === null && !state.mcpLoading && !state.mcpUnavailable) {
      loadCustomMcpServers({ silent: false });
    }
  } else if (state.route.name === "terminal") {
    loadTerminalView({
      preset: (state.route.params && state.route.params.preset) || "",
      refresh: false,
    });
  } else if (state.route.name === "settings") {
    loadSettings({ silent: Boolean(state.workbenchRoute && (state.lanesData || state.lanesUnavailable)) });
  }
}

function wireShellControls() {
  onConnectionChange(({ state: markState, label }) => {
    const markNode = $("conn-mark");
    const textNode = $("conn-text");
    if (markNode) setMark(markNode, markState);
    if (textNode) textNode.textContent = visiting && markState === "ok" ? visiting : label;
    theWay(markState, { look: () => void checkHealthVersion(), back: refreshCurrentView });
  });

  onUnauthorized(() => {
    // On the sign-in page already, a late answer to an older request changes nothing: the
    // page keeps its own sentence about the code or token just tried, and a sign-in still
    // under way keeps its token.
    if (state.needsSignIn) return;
    performSignOut({ expired: true });
  });

  $("theme-toggle").addEventListener("click", cycleTheme);
  $("view-host").addEventListener("scroll", syncLatestReply, { passive: true });
  window.addEventListener("eva:setup", (event) => { event.detail.read = refreshAgents(true); });
  // The result of a Work session that this chat started.
  window.addEventListener("eva:chat-result", () => { if (state.route.name === "chat") loadChatData({ silent: true }); });
  window.addEventListener("eva:programs-changed", (event) => { event.detail.read = loadHarnessSettings({ silent: true }); });
  window.addEventListener("eva:discuss", ({ detail }) => discussSetup(detail));
  window.addEventListener("eva:steps", () => { if (state.route.name === "routines") loadRoutines({ silent: true }); });
  wireModeSwitcherAndRail();
  wireCodeCopy();
  wireMenus();
  wireChatMenus(chatMenuHost);
  onRefer(addToDraft);

  try {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    mq.addEventListener("change", () => {
      if (document.documentElement.dataset.themeChoice === "system") {
        applyTheme("system");
      }
    });
  } catch (_err) {
    // Ignore older browsers without matchMedia listeners.
  }

  const bringChatDialog = $("bring-chat-dialog");
  wireDialogBackdropClose(bringChatDialog);
  const bringChatClose = $("bring-chat-close");
  if (bringChatClose && bringChatDialog) {
    bringChatClose.addEventListener("click", () => {
      closeDialog(bringChatDialog);
    });
  }

  const showMoreDialog = $("show-more-dialog");
  if (showMoreDialog) {
    wireDialogBackdropClose(showMoreDialog);
  }
  const showMoreClose = $("show-more-close");
  if (showMoreClose) {
    showMoreClose.addEventListener("click", () => closeShowMoreDialog());
  }
  const showMoreCancel = $("show-more-cancel");
  if (showMoreCancel) {
    showMoreCancel.addEventListener("click", () => closeShowMoreDialog());
  }
  const showMoreConfirm = $("show-more-confirm");
  if (showMoreConfirm) {
    showMoreConfirm.addEventListener("click", () => {
      const next = nextLevelFor(state.level);
      closeShowMoreDialog({ restoreFocus: false });
      if (next) setLevel(next, { persist: true });
    });
  }

  wireDialogBackdropClose($("cmd-palette"));
  wireFind({
    ready: () => !state.needsSignIn,
    pages: pagesToFind,
    run: runPaletteItem,
    open: openRow,
    ask: (text) => {
      if (state.needsSignIn || state.chatCreatingThread) return;
      openNewChat("", "eva");
      // Never mix a search question into a draft that is already waiting.
      if (state.chatDraft.trim()) {
        state.chatSendIssue = "A draft was already waiting here. From Search: " + text;
        if (state.route.name === "chat") renderKeepingFocus();
      } else {
        addToDraft(text);
      }
    },
    show: openDialogWithReturn,
    hide: closeDialog,
  });
  // "g" then "c", "w" or "b" jumps to Chat, Work or Build, unless you are typing.
  let spaceChordAt = 0;
  document.addEventListener("keydown", (event) => {
    if (state.needsSignIn || event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
    const t = event.target;
    const typing =
      t &&
      (t.isContentEditable ||
        t.tagName === "TEXTAREA" ||
        t.tagName === "SELECT" ||
        (t.tagName === "INPUT" && !["checkbox", "radio", "button", "submit"].includes(t.type)));
    if (typing || document.querySelector("dialog[open]")) {
      spaceChordAt = 0;
      return;
    }
    const key = String(event.key || "").toLowerCase();
    const now = Date.now();
    if (spaceChordAt && now - spaceChordAt < 1200) {
      const target = { t: "#/today", c: "#/", w: "#/work", b: "#/factories" }[key];
      spaceChordAt = 0;
      if (target) {
        event.preventDefault();
        if (window.location.hash !== target) window.location.hash = target;
      }
      return;
    }
    spaceChordAt = key === "g" ? now : 0;
  });

  const versionReloadBtn = $("version-reload-btn");
  if (versionReloadBtn) {
    versionReloadBtn.addEventListener("click", () => {
      window.location.reload();
    });
  }

  const workLevelBannerLink = $("work-level-banner-link");
  $("work-level-banner")?.addEventListener("click", event => {
    const dismiss = event.target.closest("[data-hide-turbo]");
    if (!dismiss) return;
    turboNoticeClosed = true;
    if (dismiss.dataset.hideTurbo === "remember") writeStorage(turboNoticeKey, "1");
    updateWorkLevelBanner();
  });
  if (workLevelBannerLink) {
    workLevelBannerLink.addEventListener("click", (ev) => {
      ev.preventDefault();
      openSettingsPanel(WORK_LEVEL_PANEL);
    });
  }

  $("settings-file-banner-link")?.addEventListener("click", (ev) => {
    ev.preventDefault();
    openSettingsPanel(HEALTH_CHECKS_PANEL);
  });

  if (window.visualViewport) {
    window.visualViewport.addEventListener("resize", updateKeyboardOffset);
    window.visualViewport.addEventListener("scroll", updateKeyboardOffset);
    updateKeyboardOffset();
  }

  $("refresh-btn").addEventListener("click", refreshCurrentView);

  $("signout-btn").addEventListener("click", performSignOut);

  const signinCmdHost = $("signin-cmd-host");
  if (signinCmdHost && !trialPage) {
    clear(signinCmdHost);
    signinCmdHost.append(commandBox(signinCmdHost.dataset.command));
  }
  syncSignInRememberDefault();

  const signinTokenToggle = $("signin-token-toggle");
  if (signinTokenToggle) {
    signinTokenToggle.addEventListener("click", () => {
      if (trialPage) return;
      const input = $("signin-token");
      if (!input) return;
      const showing = input.type === "text";
      input.type = showing ? "password" : "text";
      signinTokenToggle.textContent = showing ? "Show" : "Hide";
      signinTokenToggle.setAttribute("aria-pressed", String(!showing));
    });
  }

  bindTrialFilePicker();

  $("signin-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    if ($("signin-submit").disabled) return;
    // With a connect link open, Enter does what the one button does.
    if (pendingPairCode) {
      connectPendingPairCode();
      return;
    }
    const input = $("signin-token");
    const submitBtn = $("signin-submit");
    const raw = input.value.trim();
    if (!raw) {
      showSignIn(trialPage ? "Enter the token for this trial." : "Enter your access token or one-time code before signing in.");
      return;
    }
    if (trialPage && raw.startsWith("EVA_API_BEARER_TOKEN=")) {
      showSignIn("Paste only the value after the equals sign in the trial file.");
      return;
    }
    submitBtn.disabled = true;
    try {
      // A pasted connect link or one-time code goes the same way as an opened link.
      const code = trialPage ? "" : pairCodeFromText(raw);
      if (code) {
        try {
          await connectWithPairCode(code, { fallbackToken: code === raw.toLowerCase() ? raw : "" });
        } catch (err) {
          showSignIn(err && err.message ? err.message : pairRefusalMessage(null));
        }
        return;
      }
      try {
        await finishSignIn(raw);
      } catch (err) {
        showSignIn(tokenRefusalMessage(err));
      }
    } finally {
      submitBtn.disabled = false;
    }
  });

  const pairConnectBtn = $("signin-pair-connect");
  if (pairConnectBtn) pairConnectBtn.addEventListener("click", connectPendingPairCode);
  const pairCancelBtn = $("signin-pair-cancel");
  if (pairCancelBtn) {
    pairCancelBtn.addEventListener("click", () => {
      // The unused code is dropped here; on the server it runs out by itself.
      pendingPairCode = "";
      if (state.authEnforced && !hasToken()) {
        showSignIn();
      } else {
        hideSignIn();
        handleRouteChange({ moveFocus: true });
        loadSideNames();
      }
    });
  }

  $("skip-link").addEventListener("click", (event) => {
    event.preventDefault();
    const host = $("view-host");
    if (host) host.focus();
  });

  // These forms load their own data, so they can open again on any page they were left on.
  setOpener("plan", (draft) => reviewWorkPlan({ draft }));
  setOpener("remote", (draft) => remoteSessions({ draft }));
  setOpener("chat-tools", (draft) => state.route.name === "chat" ? openChatPlugins(draft) : "");
  setOpener("routine", resumeRoutine);
  for (const [kind, open] of Object.entries(skillDrafts)) setOpener(kind, open);

  window.addEventListener("hashchange", () => {
    // A connect link pasted into a tab that already shows Eva changes only the part after `#`.
    if (takePairCodeFromHash()) openPairLink();
    handleRouteChange({ moveFocus: true });
  });
}

// A browser can keep a sign-in that Eva no longer takes. One question tells, before the whole page
// asks with it and Eva counts too many wrong tries. The code of the link then signs in.
async function forgetOldSignIn() {
  try {
    await fetchOverview({ suppressUnauthorized: true });
  } catch (err) {
    // 429: it asked too often already.
    if (err?.status === 401 || err?.status === 429) clearToken();
  }
}

// After a connect link was taken from the address: show the one-click card, or say what is
// wrong with the link. A browser that is already signed in keeps its page.
// Returns whether the sign-in page is now showing.
function openPairLink() {
  if (pendingPairCode && state.authEnforced && (!hasToken() || state.needsSignIn)) {
    showSignIn();
    return true;
  }
  // No code to use: the browser is signed in, the link was cut short, or this Eva asks for no sign-in.
  pendingPairCode = "";
  const problem = pairLinkProblem && trialPage ? "This link is not complete. " + TRIAL_LINK_AGAIN : pairLinkProblem;
  pairLinkProblem = "";
  if (state.authEnforced && (!hasToken() || state.needsSignIn)) {
    showSignIn(problem);
    return true;
  }
  return false;
}

function performSignOut({ expired = false } = {}) {
  const access = usesBrowserAccess();
  if (access && !expired && !window.confirm("Sign out of Cloudflare Access? This also signs you out of other apps that use this Access session.")) return;
  voiceOff();
  if (!expired && state.route.name === "chat" && !isThere()) {
    history.replaceState(null, "", "#/");
    state.route = parseHash("");
  }
  $("plugin-sharing")?.close();
  $("plugin-first-setup")?.close();
  clearSettingsSession();
  state.setupAccounts = null;
  state.setupAccountsFailed = false;
  state.offlineCheck = null;
  state.firstProjectChat = null;
  state.firstStepsProjects = null;
  state.firstStepsProjectId = "";
  state.firstStepsLoading = false;
  ++setupRead;
  ++harnessRead;
  ++harnessRevision;
  stopAgentProfiles();
  stopConnectionAccounts();
  state.needsSignIn = true;
  stopWatch();
  stopToday();
  clearTemplateSession();
  closeDesktopReview();
  stopChatStream({ notify: !expired });
  state.chatAnswer = null;
  unsavedAnswers.clear();
  state.chatNews.clear();
  stopWork();
  setWorkNeedsYouCount(0);
  state.workSessionsCache = [];
  closeAllTerminalSessions();
  clearArtifactCache();
  clearToken();
  state.runsData = null;
  state.projects = null;
  state.detailRun = null;
  state.detailRequest = null;
  state.detailLoading = false;
  state.expandedRunTasks = {};
  state.newRun = newRunDefaults();
  state.chatQuickRun = chatQuickRunDefaults();
  state.runReply = runReplyDefaults();
  state.routinesData = null;
  state.routinesError = "";
  state.routinesUnavailable = false;
  state.routinesComposerOpen = false;
  state.routinesPromptText = "";
  state.routinesDraftLoading = false;
  state.routinesDraftError = "";
  state.routinesEditor = null;
  state.routinesSaving = false;
  state.routinesSaveError = "";
  state.routinesSaveErrorField = "";
  state.expandedRoutineIds.clear();
  state.routineRunsById = {};
  state.routineTogglingIds.clear();
  state.routineStartingIds.clear();
  state.routineStoppingIds.clear();
  state.routineConfirmingDeleteId = "";
  state.routineDeletingId = "";
  state.routineActionErrorsById = {};
  state.factoriesData = null;
  state.factoriesError = "";
  proofsSeq++;
  state.proofsLoading = false;
  state.proofsUnavailable = false;
  state.proofsData = null;
  state.proofsError = "";
  state.factoriesActionErrorsByName = {};
  resetFactoryWizard(false);
  state.factoryGraphName = "";
  state.factoryGraphData = null;
  state.factoryGraphError = "";
  state.factoryGraphZoom = 1;
  state.factorySelectedNodeId = "";
  state.factoryRunState = null;
  factoriesSeq++;
  factoryGraphSeq++;
  state.factoryLevelPanelName = "";
  state.factoryConfirmDeleteName = "";
  state.factoryDeletingName = "";
  state.chatMessages = [];
  state.chatHasEarlier = false;
  state.chatThreads = [];
  state.projectsChecked = false;
  state.chatHasDefaultMessages = false;
  state.chatNewDraft = false;
  state.dots = [];
  state.agentSettings = {};
  state.agentsKnown = false;
  state.pausedAgentRoutes.clear();
  writeSession(TAB_MODEL_KEY, "");
  state.chatPickerChanged = false;
  state.chatLoaded = false;
  state.chatReview = null;
  state.approvals = [];
  state.activeTurnApprovalId = "";
  state.decidingApprovalId = "";
  state.decidingApprovalSession = false;
  state.confirmingApproval = null;
  sessionAllowsSeq += 1;
  state.chatSessionAllows = [];
  state.chatSessionAllowsResetting = false;
  state.chatSessionAllowsUnsupported = false;
  updateChatBadge();
  state.bringChatReport = null;
  state.bringChatError = "";
  state.bringChatCarryingId = "";
  state.bringChatCarried = {};
  state.bringChatCarryErrors = {};
  state.bringChatCarryUnsupported = false;
  state.hardware = null;
  state.doctor = null;
  state.servers = null;
  state.recommendation = null;
  state.models = null;
  stopPackJobPolling();
  setStoredPackJobId("");
  state.packsData = null;
  state.packsError = "";
  state.expandedPackIds.clear();
  state.packPlansById = {};
  state.packPlanLoadingById = {};
  state.packPlanErrorsById = {};
  state.packWithoutLocalModelById = {};
  state.packActiveJob = null;
  state.packJobError = "";
  state.packStoppingJob = false;
  state.packStartingId = "";
  state.packConfirmingRemoveId = "";
  state.packRemovingId = "";
  state.packActionErrorsById = {};
  state.packRemoveResultsById = {};
  state.machinesData = null;
  state.checkingMachines.clear();
  state.machineCheckErrors = {};
  state.pluginCatalogueRequest = null;
  state.pluginsLoading = false;
  state.pluginsData = null;
  Object.assign(state, emptyMcpSettings());
  state.kitsData = null;
  state.pluginsSearch = "";
  state.transferredPlugins = null;
  state.expandedPluginIds.clear();
  state.expandedKitIds.clear();
  state.pluginFormOpenIds.clear();
  state.pluginEditAccountId = "";
  state.pluginFormDrafts = {};
  state.pluginFormSavingKey = "";
  state.pluginFormErrors = {};
  state.pluginAccountNotice = "";
  state.pluginTestResults = {};
  state.pluginConfirmDeleteId = "";
  state.pluginDeletingAccountId = "";
  state.pluginTogglingHarnessId = "";
  state.pluginAccountActionErrors = {};
  state.chatPendingQuestions = [];
  state.chatQuestionDrafts = {};
  state.chatQuestionSubmittingId = "";
  state.chatQuestionErrors = {};
  Object.assign(state, emptyHarnessSettings());
  state.workbenchRoute = null;
  state.routePickSaving = "";
  state.modelOrder = null;
  state.modelOrderMissing = false;
  state.modelOrderError = "";
  state.modelOrderActionError = "";
  state.modelOrderSaving = false;
  state.settingsFocus = null;
  state.lanesData = null;
  state.lanesError = "";
  state.lanesUnavailable = false;
  state.expandedLaneIds.clear();
  state.updateStatusLoading = false;
  state.updateStatusData = null;
  state.updateStatusUnavailable = false;
  state.workLevel = null;
  state.workLevelError = "";
  state.workLevelConfirmId = "";
  state.workLevelNotice = "";
  state.workLevelActionError = "";
  state.workLevelActionCommand = "";
  stopPhonePairTimers();
  state.phonePair = null;
  state.phonePairStatus = null;
  state.phonePairError = "";
  state.phonePairConnected = "";
  state.phonePairExpired = false;
  state.pendingSettingsAnchor = "";
  state.firstStepsChecked = false;
  state.firstStepsAllDone = false;
  state.firstStepsEvaluated = false;
  state.firstStepsError = "";
  state.firstStepsLastAnnouncement = "";
  closeBringChatDialog({ restoreFocus: false });
  closeShowMoreDialog({ restoreFocus: false });
  forgetFind();
  clearLastChanges();
  clear($("main-content"));
  if (access && !expired) {
    location.replace("/cdn-cgi/access/logout");
    return;
  }
  showSignIn(access ? "Your Cloudflare Access session ended. Reload this page to sign in again."
    : expired ? "Your session token was not accepted. Sign in again." : "");
}

function startPolling() {
  if (state.pollTimer) return;
  state.pollTimer = window.setInterval(() => {
    if (document.hidden) return;
    checkHealthVersion();
    if (state.needsSignIn) return;
    if (state.route.name === "today") return; // Owns one cancellable refresh while visible.
    if (state.route.name === "work") refreshWorkActivity();
    if (canReadElsewhere()) {
      // Also after a lost connection: the saved chat says what became of the question once Eva answers again.
      const pending = state.chatMessages.find(m => ["running", "unverified"].includes(m.turn_outcome));
      if (pending) refreshChatReply(pending);
      else {
        readLateNote();
        readRoutineAnswers();
        readFromElsewhere();
      }
    }
    if (state.route.name === "chat" && state.chatThreads.some((t) => t.running && (t.id !== state.chatThreadId || !state.chatStreaming))) refreshThreadList();
    if (state.route.name === "chat" || state.route.name === "runs") {
      loadRuns({ silent: true });
    } else if (state.route.name === "run-detail" && state.route.params.id) {
      loadRunDetail(state.route.params.id, { silent: true });
    } else if (state.route.name === "routines" && !state.routinesUnavailable) {
      const hasRunning =
        state.routinesData &&
        Array.isArray(state.routinesData.routines) &&
        state.routinesData.routines.some(
          (r) => r && r.last_run && String(r.last_run.outcome || "").toLowerCase() === "running",
        );
      if (hasRunning) {
        loadRoutines({ silent: true });
      }
    }
    // Outside Chat only a count is needed. Avoid building cards or walking
    // project folders in the background when the compact endpoint is available.
    if (state.route.name === "chat" || !healthHasFeature("today")) refreshApprovalsBadge();
    // Another window may have changed the mode.
    if (state.route.name === "chat") askingOff.refresh();
    refreshWorkNeedsYou();
  }, 10000);
  // Whoever comes back to this window may have written in another one.
  window.addEventListener("focus", readFromElsewhere);
  document.addEventListener("visibilitychange", readFromElsewhere);
}

async function boot() {
  // First of all: a connect link's one-time code leaves the address before anything else reads it.
  const openedPairLink = takePairCodeFromHash();
  if (location.hash === "#/ops/connection") history.replaceState(null, "", "#/settings");
  if (!location.hash && readStorage("eva.start") === "today") {
    history.replaceState(null, "", "#/today");
  }
  // Installed clients can still receive a click from the root notification worker.
  if (navigator.serviceWorker) {
    navigator.serviceWorker.addEventListener("message", (event) => {
      const data = event.data;
      if (event.origin !== location.origin || !data || data.type !== "eva-open") return;
      if (typeof data.hash === "string" && /^#\/[A-Za-z0-9._~%/-]*$/.test(data.hash)) {
        location.hash = data.hash;
      }
    });
  }
  applyTheme(document.documentElement.dataset.themeChoice || "system");
  syncNavigation();
  wireShellControls();
  installCompanion();
  state.route = parseHash(window.location.hash);
  if (state.route.name === "settings" && state.route.params.section === "messaging") {
    state.pendingSettingsAnchor = "settings-messaging-panel";
  } else if (state.pendingSettingsAnchor === "settings-messaging-panel") {
    state.pendingSettingsAnchor = "";
  }

  // The shell can be ready before the local service or SSH connection.
  // Never leave a stale launch overlay over the sign-in or recovery views.
  const check = new AbortController();
  const slow = setTimeout(() => {
    const status = $("eva-launch-progress");
    if (status) status.textContent = "Still waiting for the Eva service…";
    const retry = $("eva-launch-retry");
    if (retry && !openedPairLink) {
      retry.hidden = false;
      retry.addEventListener("click", () => window.location.reload(), { once: true });
    }
  }, 2000);
  const deadline = setTimeout(() => check.abort(), 8000);
  try {
    const health = await fetchHealth({ signal: check.signal, bootstrap: !openedPairLink });
    state.health = health;
    state.loadedVersion =
      health && typeof health.version === "string" ? health.version.trim() : "";
    state.authEnforced = Boolean(health && health.bearer_auth_enforced);
    updateSettingsFileBanner();
  } catch (_err) {
    // Health check failure is already reflected in connection status; proceed so views can retry.
  } finally {
    clearTimeout(slow);
    clearTimeout(deadline);
    $("eva-launch")?.remove();
  }

  updateSignOutVisibility();

  // An opened connect link shows the sign-in page with its one button (or says what is wrong
  // with the link); nothing is sent to the server until that button is pressed.
  if (pendingPairCode && state.authEnforced && hasToken()) await forgetOldSignIn();
  const showingPairLink = openedPairLink && openPairLink();
  const arrived = await arrive({ claim: claimPairCode, signIn: finishSignIn, refused: showSignIn });
  if (!showingPairLink && !arrived) {
    if ((state.authEnforced || trialPage) && !hasToken()) {
      showSignIn();
    } else {
      hideSignIn();
      handleRouteChange({ moveFocus: false });
      loadSideNames();
      if (state.route.name !== "settings" && state.route.name !== "factories") loadWorkLevel();
    }
  }

  startPolling();
}

boot();
