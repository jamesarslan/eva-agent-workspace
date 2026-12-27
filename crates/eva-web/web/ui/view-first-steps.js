// Guided First steps view: five live checks from daemon routes, the computer's safety level, copyable commands, and starter chat handoff.

import { agentSetup } from "./agent-setup.js";
import { deviceChecks } from "./device-checks.js";
import { thisComputer } from "./this-computer.js";
import { pluginSetupButton } from "./plugin-start.js";
import { trialPage } from "./api.js";
import { connectionSummary, defaultChatAccount, signIns, chatSignIn, checkedSignIn } from "./model-connections.js";
import { openVertex } from "./vertex-accounts.js";
import { addFoundServer, newServers } from "./found-here.js";
import { openKey, signInList } from "./sign-in-list.js";
import { localModels } from "./local-models.js";
import { setOpener } from "./drafts.js";
import { CHAT_ENGINES, missingLauncher, pluginAccessReason, isVendorEngine } from "./chat-plugins.js";
import { clear, el } from "./dom.js";
import { chip, commandBox, icon, mark, notice, offlineChecks, panel, skeleton } from "./components.js";
import { parseDoctorFix } from "./view-computer.js";
import { buildReadinessStrip, buildStarterCards } from "./view-chat.js";
import { settingsGuideButton } from "./settings-guide.js";

export const STARTER_QUESTION = "What can you help me with on this computer?";

function buildBrandMarkLarge() {
  const source = document.querySelector("#rail .brand svg.brand-mark");
  if (source) {
    const clone = source.cloneNode(true);
    clone.classList.add("brand-mark-lg");
    return clone;
  }
  return el("span", { class: "brand-mark brand-mark-lg", attrs: { "aria-hidden": "true" } });
}

function formatOs(os, arch) {
  const osName =
    os === "darwin" ? "macOS" : os === "windows" ? "Windows" : os === "linux" ? "Linux" : os || "Unknown";
  return arch ? osName + " (" + arch + ")" : osName;
}

function formatGib(val) {
  if (typeof val !== "number" || !Number.isFinite(val)) return "";
  return val >= 10 ? val.toFixed(1) + " GiB" : val.toFixed(2) + " GiB";
}

function formatHealthSummary(doctor) {
  const counts = doctor && doctor.counts && typeof doctor.counts === "object" ? doctor.counts : null;
  if (!counts) return "";
  const parts = [];
  if (counts.ok) parts.push(counts.ok + " ready");
  if (counts.warn) parts.push(counts.warn + (counts.warn === 1 ? " needs attention" : " need attention"));
  if (counts.fail) parts.push(counts.fail + (counts.fail === 1 ? " problem" : " problems"));
  if (counts.skip) parts.push(counts.skip + " skipped");
  return parts.join(", ");
}

function isAgentOrSignInRow(row) {
  const id = String((row && row.id) || "");
  return id === "agents" || id.startsWith("cli-") || id === "google-signin";
}

export function hasAnsweringLane(lanesData) {
  const list = Array.isArray(lanesData && lanesData.lanes) ? lanesData.lanes : [];
  return list.some((lane) => lane && lane.enabled !== false && lane.reachable === true);
}

// Installed tools use their own model settings. An Eva Native model cannot
// establish whether the currently selected tool can take a conversation.
export function selectedChatTool(settings) {
  const active = settings?.chat_engine;
  if (!active || active === "harness" || active === "classic") return null;
  const tools = Array.isArray(settings.available_agents) ? settings.available_agents : [];
  const tool = tools.find((a) => a && a.id === active);
  return {
    name: tool?.label || active,
    ready: Boolean(tool?.supports_chat && tool.available && tool.ready),
  };
}

function pickSuggestedPack(packs) {
  if (!Array.isArray(packs) || !packs.length) return null;
  const byStatus = (want) =>
    packs.find((p) => p && p.local_model && p.local_model.status === want) || null;
  return byStatus("existing_server") || byStatus("selected") || byStatus("not_needed") || packs[0];
}

function setupAccount(accounts, engine) {
  return signIns(accounts).find(row => row.preferred && row.agent === engine) || defaultChatAccount(accounts, engine);
}

// An older host can advertise a saved OMP account for Work alone. Match the
// exact default and leave Chat unavailable, even if another account is ready.
function ompWorkAccount(accounts, agent, provider) {
  if (!provider?.id || agent?.id !== "omp" || !agent.available || !agent.supports_runs) return null;
  if (provider.agent) return checkedSignIn(provider) && !chatSignIn(provider) ? provider : null;
  if (!accounts?.connection_support?.omp?.supported) return null;
  const rows = accounts.model_connections?.filter(row => row?.id === provider.id) || [];
  return rows.length === 1 && rows[0].ready && !rows[0].chat_agents?.includes("omp") ? rows[0] : null;
}

export function evaluateFirstSteps({
  accounts = null,
  hardware = null,
  doctor = null,
  servers = null,
  lanes = null,
  lanesUnavailable = false,
  packs = null,
  harnessSettings = null,
} = {}) {
  // 1. This computer
  const hw = hardware && hardware.hardware ? hardware.hardware : null;
  const doctorRows = Array.isArray(doctor && doctor.rows) ? doctor.rows : null;
  let computerState = "unknown";
  let hardwareLine = "";
  let healthSummary = "";
  if (hw) {
    const fallbackParts = [formatOs(hw.os, hw.arch)];
    if (typeof hw.ram_gib === "number") fallbackParts.push(formatGib(hw.ram_gib) + " RAM");
    hardwareLine = hw.label || fallbackParts.join(" · ");
  }
  if (doctorRows) {
    healthSummary = formatHealthSummary(doctor);
  }
  if (hw && doctorRows) {
    const systemFail = doctorRows.some(
      (r) => r && !isAgentOrSignInRow(r) && String(r.status || "").toLowerCase() === "fail",
    );
    computerState = systemFail ? "todo" : "done";
  }

  // 2. A model
  const lanesList = !lanesUnavailable && Array.isArray(lanes && lanes.lanes) ? lanes.lanes : null;
  const answeringLane = lanesList
    ? lanesList.find((l) => l && l.enabled !== false && l.reachable === true) || null
    : null;
  const endpoints = Array.isArray(servers && servers.endpoints) ? servers.endpoints : [];
  const googleRow = doctorRows ? doctorRows.find((r) => r && r.id === "google-signin") || null : null;
  const cloudSignInOk = Boolean(googleRow && String(googleRow.status || "").toLowerCase() === "ok");
  const cloudSignInFix = googleRow && googleRow.fix ? parseDoctorFix(googleRow.fix) : { sentence: "", command: "" };

  let modelState = "unknown";
  let modelSummary = "";
  const modelFindings = [];
  const modelCommands = [];

  const selectedTool = selectedChatTool(harnessSettings);
  if (selectedTool) {
    // An executable is enough to open a draft. It proves nothing about billing.
    modelState = selectedTool.ready ? "unknown" : "todo";
    modelSummary = selectedTool.ready
      ? selectedTool.name + " is installed. Its own sign-in has not been checked."
      : selectedTool.name + " needs setup. Check its sign-in in Settings or choose another assistant.";
  } else if (lanesList) {
    if (answeringLane) {
      modelState = "done";
      modelSummary = "Answering via " + (answeringLane.label || answeringLane.id || "configured model") + ".";
    } else {
      modelState = "todo";
      if (endpoints.length > 0) {
        const ep = endpoints[0];
        const firstModel = Array.isArray(ep.models) && ep.models.length ? ep.models[0].id : "";
        const label = ep.label || ep.base || "Local model server";
        modelFindings.push(
          "Running local server found: " + label + (firstModel ? " (" + firstModel + ")" : "") + ".",
        );
      }
      if (cloudSignInOk) {
        modelFindings.push("Cloud sign-in found: Google sign-in is working.");
      }

      // Only offer commands for configured names that are safe to paste as a
      // single argument in both PowerShell and POSIX shells.
      const disabled = lanesList.filter((l) =>
        l?.enabled === false && typeof l.id === "string" && /^[a-zA-Z0-9][a-zA-Z0-9_-]*$/.test(l.id),
      );
      if (endpoints.length > 0 || cloudSignInOk || lanesList.some((l) => l && l.enabled !== false)) {
        modelSummary = "Connect a model to Eva Native or choose an installed assistant.";
        for (const lane of disabled) {
          modelCommands.push({
            hint: "Enable " + (lane.label || lane.id) + " and restart Eva.",
            command: "eva lanes on " + lane.id,
          });
        }
      } else {
        modelSummary = "Eva Native needs a model. Choose a service or start a local server.";
        modelCommands.push({
          hint: "Start a local server with a downloaded model.",
          command: "eva serve",
        });
        if (cloudSignInFix.command) {
          modelCommands.push({
            hint: cloudSignInFix.sentence || "Sign in to a cloud account.",
            command: cloudSignInFix.command,
          });
        }
      }
    }
  } else {
    modelSummary = "Could not read model status from the daemon.";
  }

  // A default API connection and a CLI sign-in can be ready independently.
  // Use the same rule for the visible steps, navigation and spoken summary.
  const engine = setupEngine(harnessSettings);
  const provider = setupAccount(accounts, engine);
  if (provider || engine === "pi") {
    const usable = provider?.agent ? chatSignIn(provider) : provider?.ready === true;
    const available = !selectedTool || harnessSettings.available_agents?.some(a =>
      a?.id === engine && a.available && a.supports_chat);
    modelState = usable && available ? "done" : "todo";
    modelSummary = provider
      ? [provider.label, connectionSummary(provider), !available ? "Agent unavailable" :
          usable ? "Selected" : "Check this account"].filter(Boolean).join(" · ")
      : "Choose a shared model or sign in with Pi.";
    modelFindings.length = modelCommands.length = 0;
  }

  // 3. Agents
  const cliRows = doctorRows ? doctorRows.filter((r) => r && String(r.id || "").startsWith("cli-")) : [];
  const agentsSummaryRow = doctorRows ? doctorRows.find((r) => r && r.id === "agents") || null : null;
  let agentsState = "unknown";
  if (doctorRows && (cliRows.length > 0 || agentsSummaryRow)) {
    const anyInstalled = cliRows.some((r) => {
      const s = String(r.status || "").toLowerCase();
      return s === "ok" || s === "warn";
    });
    if ((agentsSummaryRow && String(agentsSummaryRow.status || "").toLowerCase() === "ok") || anyInstalled) {
      agentsState = "done";
    } else {
      agentsState = "todo";
    }
  }

  // 4. What to use Eva for (Packs)
  const packList = Array.isArray(packs && packs.packs) ? packs.packs : null;
  const readyPacks = packList
    ? packList.filter((p) => p && p.status && p.status.state === "ready")
    : [];
  const suggestedPack = packList ? pickSuggestedPack(packList) : null;
  let packsState = "unknown";
  if (packList) {
    packsState = readyPacks.length > 0 ? "done" : "todo";
  }

  // 5. Ready
  const readyState = modelState === "done" ? "done" : modelState === "unknown" ? "unknown" : "todo";

  const steps = {
    computer: {
      id: "computer",
      state: computerState,
      hardwareLine,
      healthSummary,
    },
    model: {
      id: "model",
      state: modelState,
      summary: modelSummary,
      findings: modelFindings,
      commands: modelCommands,
      answeringLane,
      selectedTool,
    },
    agents: {
      id: "agents",
      state: agentsState,
      rows: cliRows,
      summaryRow: agentsSummaryRow,
    },
    packs: {
      id: "packs",
      state: packsState,
      list: packList || [],
      readyPacks,
      suggestedPack,
    },
    ready: {
      id: "ready",
      state: readyState,
    },
  };

  const allDone =
    steps.computer.state === "done" &&
    steps.model.state === "done" &&
    steps.agents.state === "done" &&
    steps.packs.state === "done" &&
    steps.ready.state === "done";

  return {
    steps,
    allDone,
    modelDone: steps.model.state === "done",
    provider, engine,
  };
}

function stepStateMeta(stepState) {
  switch (stepState) {
    case "done":
      return { label: "Done", chipKind: "ok", markState: "ok" };
    case "todo":
      return { label: "To do", chipKind: "warn", markState: "warn" };
    default:
      return { label: "Can not tell", chipKind: "", markState: "idle" };
  }
}

function agentRowStatusInfo(status) {
  switch (String(status || "").toLowerCase()) {
    case "ok":
      return { markState: "ok", label: "Installed", chipKind: "ok" };
    case "warn":
      return { markState: "warn", label: "Outside PATH", chipKind: "warn" };
    case "fail":
      return { markState: "down", label: "Problem", chipKind: "danger" };
    default:
      return { markState: "idle", label: "Not installed", chipKind: "" };
  }
}

function buildStepCard({ number, id, title, stepState, bodyNodes }) {
  const meta = stepStateMeta(stepState);
  return el(
    "li",
    {
      class: "panel first-step-card",
      id: "first-step-" + id,
      attrs: { "data-step": id, "data-state": stepState },
    },
    el(
      "div",
      { class: "panel-head first-step-head" },
      el(
        "div",
        { class: "first-step-title-wrap" },
        el("span", { class: "first-step-num", text: String(number), attrs: { "aria-hidden": "true" } }),
        mark(meta.markState),
        el("h2", { class: "panel-title", text: title }),
      ),
      el("div", { class: "panel-actions" }, chip(meta.label, meta.chipKind)),
    ),
    el("div", { class: "panel-body first-step-body" }, bodyNodes),
  );
}

function buildWorkLevelStepBody(workLevel, onOpenWorkLevel) {
  const data = workLevel && workLevel.available ? workLevel.data : null;
  const levels = data && Array.isArray(data.levels) ? data.levels : [];
  const current = levels.find((l) => l && l.id === data.level) || null;
  if (!current) return null;
  const title = current.title || current.id;
  return [
    el(
      "p",
      { class: "first-step-line", id: "first-step-work-level-current" },
      el("strong", { text: title }),
      current.tagline ? " — " + current.tagline : "",
    ),
    current.summary ? el("p", { class: "first-step-meta", text: current.summary }) : null,
    el("p", {
      class: "first-step-meta",
      text: "This setting covers the whole computer. You can lower it here. Only the computer running Eva can raise it.",
    }),
    el("p", {
      class: "first-step-meta",
      text: "For hands-free edits and tests, start Work with OMP and choose Use once. Balanced is enough. Risky steps still ask.",
    }),
    el(
      "div",
      { class: "first-step-actions" },
      el("a", {
        class: "btn sm quiet",
        id: "first-step-open-work-level",
        href: "#/settings",
        text: "See safety levels in Settings",
        on: {
          click: (ev) => {
            if (onOpenWorkLevel) {
              ev.preventDefault();
              onOpenWorkLevel();
            }
          },
        },
      }),
    ),
  ];
}

function setupEngine(settings) {
  const agent = settings?.chat_engine;
  return !agent || agent === "classic" ? "harness" : agent;
}

function buildEngineChoices(settings, engineSaving, onSelectChatEngine, account, active, onRecheck) {
  const agents = (settings?.available_agents || []).filter(a =>
    a?.id && !["harness", "classic"].includes(a.id) && a.available && a.supports_chat);
  const guide = agentSetup({ settings, onRecheck });
  guide.id = "setup-agent-guide";
  if (!agents.length && active === "harness") return guide;
  const choices = [{id:"harness"}, ...agents];
  const suggestion = !account?.agent && ["omp", "pi"].find(id =>
    agents.some(agent => agent.id === id) && (!account || account.chat_agents?.includes(id)));
  const picker = el("div", {
    class: "first-steps-engine-choices", attrs: { role: "group", "aria-label": "Default Chat agent" },
  }, choices.map(agent => {
    const label = CHAT_ENGINES[agent.id] || agent.label || agent.id;
    return el("button", {
      type: "button", class: "btn sm",
      disabled: Boolean(engineSaving || !onSelectChatEngine),
      attrs: { "data-first-steps-engine": agent.id, "aria-pressed": String(active === agent.id) },
      on: { click: () => {
        changer.open = false;
        summary.focus({ preventScroll: true });
        if (agent.id !== active) onSelectChatEngine(agent.id);
      } },
    }, agent.id === suggestion && agent.id !== active ? label + " (suggested)" : label);
  }));
  const summary = el("summary", { id: "setup-change-agent" }, "Change agent", icon("chevron"));
  const changer = el("details", { id: "setup-engines", class: "setup-engines" }, summary,
    el("p", { class: "hint", text: "Choose the default agent for new chats." }), picker, guide);
  return changer;
}

function sharedAccountCount(plugins, agentId, engine) {
  const agent = plugins?.agents?.find(a => a.id === agentId);
  if (!agent) return 0;
  return (plugins.plugins || []).reduce((count, plugin) => {
    return count + (plugin.accounts || []).filter(account =>
      account.ready && !account.needs_key && !missingLauncher(plugin, account) && !pluginAccessReason(plugin, account, agent, engine)).length;
  }, 0);
}

function openRouterGuide() {
  return el(
    "details",
    { id: "first-steps-openrouter" },
    el("summary", { text: "Use OpenRouter Free without a local model (Eva Native)" }),
    el("div", { class: "first-step-body" },
      el("p", {
        class: "first-step-meta",
        text: "OpenRouter routes your prompts to external providers. In your OpenRouter account, open Settings → API Keys and create a key. Run this command in the terminal you used for setup.",
      }),
      commandBox("eva lanes add openrouter-free --service openrouter --model openrouter/free --key-from-vault"),
      el("p", { class: "first-step-meta",
        text: "Paste the key only at the hidden prompt. Eva saves it in your system credential vault. Restart Eva, then try a question in Chat.",
      }),
    ),
  );
}

function buildQuickEngineCard({ harnessSettings = null }) {
  const fh = harnessSettings && harnessSettings.freehand ? harnessSettings.freehand : null;

  const p = panel("FreeHand and plugins", { id: "first-steps-engine-panel" });
  const content = el(
    "div",
    { class: "first-steps-engine-card" },
    el("p", {
      class: "first-step-line",
      text: "Sign in to FreeHand from the built-in terminal or connect plugins.",
    }),
    fh && fh.status_line
      ? el("p", { class: "first-step-meta", text: fh.status_line })
      : null,
    el(
      "div",
      { class: "first-step-actions" },
      el("a", {
        class: "btn sm",
        id: "first-steps-open-terminal-vertex",
        href: "#/terminal?preset=freehand-login-vertex",
        text: "Sign in with Vertex AI",
      }),
      el("a", {
        class: "btn sm quiet",
        id: "first-steps-open-terminal",
        href: "#/terminal?preset=freehand-login-chatgpt",
        text: "Sign in via Web Terminal",
      }),
      el("a", {
        class: "btn sm quiet",
        id: "first-steps-open-plugins",
        href: "#/plugins",
        text: "Set up Plugins",
      }),
      el("a", {
        class: "btn sm quiet",
        href: "#/settings",
        text: "Engine settings",
      }),
    ),
  );
  p.body.append(content);
  return p.el;
}

function savedProjectControl(projects, busy, selectedId, onPick, onOpen, primary) {
  const multiple = projects.length > 1;
  const selected = projects.find(p => p.id === selectedId);
  const open = el("button", {
    id: "setup-open-project", type: "button", class: primary ? "btn primary" : "btn",
    hidden: multiple && !selected, disabled: Boolean(busy || (multiple && !selected)),
    text: multiple ? "Open" : "Open " + projects[0].name,
    title: multiple ? "Open the selected project" : projects[0].folder,
    on: { click: () => {
      const current = multiple ? projects.find(p => p.id === picker.value) : projects[0];
      if (current && !open.disabled && open.isConnected) onOpen(current);
    } },
  });
  if (!multiple) return open;
  const picker = el("select", {
    id: "setup-saved", title: selected?.folder || "", disabled: Boolean(busy), attrs: { "aria-label": "Saved projects" },
    on: { change: (event) => {
      const project = projects.find(p => p.id === event.target.value);
      open.hidden = !project;
      open.disabled = busy || !project;
      picker.title = project?.folder || "";
      onPick?.(project?.id || "");
    } },
  }, el("option", { value: "", text: "Choose a saved folder" }), projects.map(p => el("option", {
    value: p.id, text: p.name + " · " + p.folder, title: p.folder, selected: p === selected,
  })));
  return el("div", { class: "setup-saved" }, picker, open);
}

// A model server that already runs here needs one press. The dialog of Local models asks when it has more than one model.
// The first one is the next step, so its button is the one that stands out.
function serverRow(step, server, onUseModel, first) {
  const [what, where] = server.detail.split(" · ");
  const say = text => { row.querySelector("p").textContent = text; };
  const button = el("button", { class: first ? "btn primary" : "btn", type: "button", text: "Use it", attrs: { "aria-label": "Use it: " + what }, on: { click: async () => {
    button.disabled = true;
    try {
      const added = await addFoundServer(server);
      const problem = added && onUseModel("harness", "", added.connection);
      if (problem) say(problem);
      if (!added) localModels({ loading: true, onChat: onUseModel, onAdd: () => { window.location.hash = "#/models?from=setup"; } }).add(server.base);
    } catch {
      say("Could not add this server. Check that it still runs, then try again.");
    }
    button.disabled = false;
  } } });
  const row = step("server", "Found " + what + " on this computer", server.name + " · " + where + ". It runs on this computer.", button);
  row.classList.toggle("is-next", first);
  row.querySelector("p").setAttribute("role", "status");
  return row;
}

export function renderFirstSteps(
  root,
  {
    onSettingsGuide,
    folderChat = null,
    agentId = "eva",
    onFolderMode,
    onAddFolder,
    onOpenFolder,
    projects = null,
    savedProjectId = "",
    onPickProject,
    onStartChat,
    onReviewPlugins,
    onConnectModel,
    onUseModel,
    checks = null,
    accounts = null,
    loading = false,
    error = "",
    hardware = null,
    doctor = null,
    servers = null,
    lanes = null,
    lanesUnavailable = false,
    packs = null,
    liveCheck = null,
    onCheckComputer,
    onCheckModel,
    onSkip,
    onAskFirstQuestion,
    onRetry,
    workLevel = null,
    onOpenWorkLevel,
    harnessSettings = null,
    harnessSaving = false,
    modelConnectionsAvailable = false,
    accountsFailed = false,
    firstSetup = false,
    deviceReadiness = false,
    messagingAvailable = false,
    onSelectChatEngine = null,
    onRecheckAgents,
    plugins = null,
    onPickStarterFlow = null,
  } = {},
) {
  // A check or a late inventory refresh must not hide the result the user
  // opened. Leaving First steps discards this page-local disclosure state.
  const openPanels = new Set(Array.from(root.querySelectorAll(".first-steps-view details[id][open]"), d => d.id));
  clear(root);

  const evalResult = evaluateFirstSteps({
    accounts,
    hardware,
    doctor,
    servers,
    lanes,
    lanesUnavailable,
    packs,
    harnessSettings,
  });
  const { steps, engine, modelDone } = evalResult;
  const available = harnessSettings?.available_agents || [];
  const selected = available.find(a => a.id === engine);
  const workAccount = !modelDone && ompWorkAccount(accounts, selected, evalResult.provider);
  const provider = workAccount || evalResult.provider;
  const agentDefault = !provider && engine !== "pi" && steps.model.selectedTool?.ready;
  const canTry = Boolean(modelDone || agentDefault || workAccount);
  // Until the models are known, do not tell a person who has one to connect one.
  const finding = !canTry && !provider && loading && !lanes && !lanesUnavailable;
  const header = el(
    "div",
    { class: "first-steps-hero" },
    buildBrandMarkLarge(),
    el("div", {},
      el("h1", { class: "title", text: "First steps", tabindex: -1 }),
      el("p", { class: "lede", text: canTry ? "You can start now. Change any step whenever you like."
        : "Three steps to your first answer. You can change each one later." })),
    el(
      "div",
      { class: "first-steps-hero-actions" },
      el("button", {
        class: "btn sm quiet",
        id: "first-steps-skip",
        type: "button",
        text: "Skip for now",
        on: { click: () => onSkip && onSkip() },
      }),
    ),
  );

  const isLoaded = Boolean(!loading && (hardware || doctor || packs));
  const page = el(
    "div",
    { class: "view first-steps-view", attrs: { "data-loaded": isLoaded ? "true" : "false" } },
    header,
    thisComputer({ setup: true }),
  );
  function show() {
    for (const section of page.querySelectorAll("details[id]")) {
      if (openPanels.has(section.id)) section.open = true;
    }
    root.append(page);
    return evalResult;
  }

  if (error) {
    page.append(
      notice("danger", error, {
        actions: onRetry
          ? [el("button", { class: "btn sm", type: "button", text: "Try again", on: { click: onRetry } })]
          : [],
      }),
    );
  }

  if (loading && projects === null) {
    const p = panel("Checking your setup");
    p.body.append(skeleton(5, "setup steps"));
    page.append(p.el);
    return show();
  }

  if (accountsFailed) {
    const p = panel("Couldn’t check saved accounts");
    p.body.append(el("p", { text: "Reconnect to Eva and try again. Your saved accounts haven’t changed." }),
      el("button", { class:"btn primary", type:"button", id:"setup-retry-accounts",
        text:"Check accounts again", on:{click:onRetry} }));
    page.append(p.el);
    return show();
  }

  // Step 1 body: This computer
  const computerBody = [];
  if (steps.computer.hardwareLine) {
    computerBody.push(el("p", { class: "first-step-line", text: steps.computer.hardwareLine }));
  }
  if (steps.computer.healthSummary) {
    computerBody.push(
      el("p", { class: "first-step-meta", text: "Health checks: " + steps.computer.healthSummary + "." }),
    );
  }
  if (!steps.computer.hardwareLine && !steps.computer.healthSummary) {
    computerBody.push(
      el("p", { class: "first-step-meta", text: "Could not load hardware or health check details." }),
    );
  }
  if (liveCheck && (liveCheck.running || liveCheck.checked || liveCheck.error)) {
    const liveStatusKind = liveCheck.running
      ? "running"
      : liveCheck.error
        ? "error"
        : liveCheck.ok
          ? "ok"
          : "warn";
    const liveMarkState = liveCheck.running
      ? "idle"
      : liveCheck.error
        ? "down"
        : liveCheck.ok
          ? "ok"
          : "warn";
    computerBody.push(
      el(
        "div",
        {
          class: "first-step-live-status is-" + liveStatusKind,
          id: "first-step-computer-live-status",
          attrs: { role: "status", "aria-live": "polite", "data-status": liveStatusKind },
        },
        mark(liveMarkState),
        el(
          "div",
          { class: "first-step-live-copy" },
          el("p", {
            class: "first-step-live-summary",
            text: liveCheck.running
              ? "Running live checks on this computer and models…"
              : liveCheck.error || liveCheck.summary || "Live check finished.",
          }),
          !liveCheck.running && liveCheck.detail
            ? el("p", { class: "first-step-meta", text: liveCheck.detail })
            : null,
        ),
      ),
    );
  }
  computerBody.push(
    el(
      "div",
      { class: "first-step-actions" },
      el("button", {
        class: "btn sm primary",
        id: "first-step-check-computer-btn",
        type: "button",
        disabled: Boolean(liveCheck && liveCheck.running),
        text: liveCheck && liveCheck.running ? "Checking…" : "Check now",
        on: { click: () => onCheckComputer && onCheckComputer() },
      }),
      el("a", { class: "btn sm quiet", href: "#/computer", text: "Open This computer" }),
    ),
  );

  // Step 2 body: A model
  const modelBody = [];
  if (steps.model.summary) {
    modelBody.push(el("p", { class: "first-step-line", text: steps.model.summary }));
  }
  if (modelConnectionsAvailable === true) {
    modelBody.push(el("p", { class: "first-step-meta" },
      "Add a sign-in, API account or local server in ",
      el("a", { class: "link", id: "first-step-model-accounts", href: "#/models", text: "Models" }),
      ". Your choice stays visible before you send.",
    ));
  }
  for (const finding of steps.model.findings) {
    modelBody.push(el("p", { class: "first-step-meta", text: finding }));
  }
  if (!trialPage && steps.model.state === "todo" && !steps.model.selectedTool && Array.isArray(lanes?.lanes) &&
      !lanes.lanes.some((l) => l?.id === "openrouter-free" || l?.host === "openrouter.ai")) {
    modelBody.push(openRouterGuide());
  }
  for (const cmd of trialPage ? [] : steps.model.commands) {
    modelBody.push(commandBox(cmd.command, { hint: cmd.hint }));
  }
  const modelActions = [
    el("button", {
      class: "btn sm",
      id: "first-step-check-model-btn",
      type: "button",
      disabled: Boolean(liveCheck && liveCheck.running),
      text: liveCheck && liveCheck.running ? "Checking…" : "Check models now",
      on: { click: () => (onCheckModel ? onCheckModel() : onCheckComputer && onCheckComputer()) },
    }),
    el("a", { class: "btn sm quiet", id: "first-step-open-chat", href: "#/chat", text: "Open Chat" }),
    el("a", { class: "btn sm quiet", id: "first-step-open-templates", href: "#/templates", text: "Pick a Template" }),
  ];
  if (steps.model.state === "done") {
    modelActions.push(
      el("a", { class: "btn sm quiet", href: "#/models", text: "Open Models" }),
      el("a", { class: "btn sm quiet", href: "#/settings", text: "Models in Settings" }),
    );
  }
  modelBody.push(el("div", { class: "first-step-actions" }, modelActions));
  // Step 3 body: Agents
  const agentsBody = [];
  if (steps.agents.rows.length > 0) {
    const rowsWrap = el("div", { class: "first-step-agents" });
    for (const row of steps.agents.rows) {
      const info = agentRowStatusInfo(row.status);
      const isMissingOrWarn = info.markState !== "ok";
      const parsedFix = isMissingOrWarn && row.fix ? parseDoctorFix(row.fix) : { sentence: "", command: "" };
      const fixLine = parsedFix.sentence || (isMissingOrWarn && row.fix ? String(row.fix).trim() : "");
      rowsWrap.append(
        el(
          "div",
          { class: "first-step-agent-row" },
          mark(info.markState),
          el(
            "div",
            { class: "first-step-agent-main" },
            el("span", { class: "first-step-agent-name", text: row.title || row.id || "Agent" }),
            el("span", {
              class: "first-step-agent-detail",
              text: row.detail || info.label,
            }),
            fixLine ? el("span", { class: "first-step-agent-fix", text: fixLine }) : null,
          ),
          chip(info.label, info.chipKind),
        ),
      );
    }
    agentsBody.push(rowsWrap);
  } else if (steps.agents.summaryRow) {
    agentsBody.push(el("p", { class: "first-step-line", text: steps.agents.summaryRow.detail || "Agent status checked." }));
    if (steps.agents.summaryRow.fix) {
      agentsBody.push(el("p", { class: "first-step-meta", text: steps.agents.summaryRow.fix }));
    }
  } else {
    agentsBody.push(el("p", { class: "first-step-meta", text: "Could not read installed agent programs." }));
  }
  agentsBody.push(
    el(
      "div",
      { class: "first-step-actions" },
      el("a", { class: "btn sm quiet", id: "first-step-open-factories", href: "#/factories", text: "Open Factories" }),
    ),
  );

  // Step 4 body: What to use Eva for
  const packsBody = [];
  if (steps.packs.list.length > 0) {
    if (steps.packs.suggestedPack) {
      const sp = steps.packs.suggestedPack;
      const reason =
        (sp.local_model && (sp.local_model.note || sp.local_model.reason)) || sp.summary || "";
      packsBody.push(
        el(
          "p",
          { class: "first-step-line" },
          "Suggested for this computer: ",
          el("strong", { text: sp.name || sp.id }),
          reason ? " — " + reason : "",
        ),
      );
    }
    const packRowList = el("div", { class: "first-step-packs" });
    for (const pack of steps.packs.list) {
      const pState = pack && pack.status && pack.status.state ? pack.status.state : "not_set_up";
      const isSuggested = Boolean(steps.packs.suggestedPack && pack.id === steps.packs.suggestedPack.id);
      const statusLabel =
        pState === "ready" ? "Ready" : pState === "partly_set_up" ? "Partly set up" : "Not set up";
      const chipKind = pState === "ready" ? "ok" : pState === "partly_set_up" ? "warn" : "";
      packRowList.append(
        el(
          "div",
          { class: "first-step-pack-row" },
          el(
            "span",
            { class: "first-step-pack-name" },
            pack.name || pack.id,
            isSuggested ? el("span", { class: "first-step-suggested-tag", text: " · Suggested" }) : null,
          ),
          chip(statusLabel, chipKind),
        ),
      );
    }
    packsBody.push(packRowList);
  } else {
    packsBody.push(el("p", { class: "first-step-meta", text: "Could not load packs from the daemon." }));
  }
  packsBody.push(
    el(
      "div",
      { class: "first-step-actions" },
      el("a", { class: "btn sm", href: "#/packs", text: "Open Packs" }),
    ),
  );

  // Step 5 body: Ready
  const readyBody = [
    el("p", {
      class: "first-step-line",
      text: canTry
        ? "Try a starter question in Chat. You can edit it before sending."
        : "Finish the model step above to enable your first question.",
    }),
    el(
      "div",
      { class: "first-step-actions" },
      el("button", {
        class: "btn primary",
        id: "first-steps-ask-btn",
        type: "button",
        disabled: !canTry || harnessSaving,
        text: "Ask your first question",
        on: { click: () => onAskFirstQuestion && onAskFirstQuestion(STARTER_QUESTION) },
      }),
    ),
    el("p", { class: "first-step-meta" },
      "Eva can also look things up in your earlier chats. This is off until you turn it on, because up to four excerpts per search go to the model you chose. ",
      el("a", { class: "link", id: "first-steps-chat-search", href: "#/agents?id=eva&section=memory", text: "Choose in Memory" }), "."),
  ];

  // Optional step: the computer's safety level (hidden quietly on daemons without it).
  const workLevelBody = buildWorkLevelStepBody(workLevel, onOpenWorkLevel);

  let stepNumber = 0;
  const nextNumber = () => {
    stepNumber += 1;
    return stepNumber;
  };
  const list = el(
    "ol",
    { class: "first-steps-list" },
    buildStepCard({
      number: nextNumber(),
      id: "computer",
      title: "This computer",
      stepState:
        liveCheck && liveCheck.checked && liveCheck.ok && steps.computer.state !== "done"
          ? "done"
          : steps.computer.state,
      bodyNodes: computerBody,
    }),
    buildStepCard({
      number: nextNumber(),
      id: "model",
      title: "Chat model & provider",
      stepState: steps.model.state,
      bodyNodes: modelBody,
    }),
    buildStepCard({
      number: nextNumber(),
      id: "agents",
      title: "Agents",
      stepState: steps.agents.state,
      bodyNodes: agentsBody,
    }),
    workLevelBody
      ? buildStepCard({
          number: nextNumber(),
          id: "work-level",
          title: "How much Eva may do",
          stepState: "done",
          bodyNodes: workLevelBody,
        })
      : null,
    buildStepCard({
      number: nextNumber(),
      id: "packs",
      title: "What to use Eva for",
      stepState: steps.packs.state,
      bodyNodes: packsBody,
    }),
    buildStepCard({
      number: nextNumber(),
      id: "ready",
      title: "Ready",
      stepState: steps.ready.state,
      bodyNodes: readyBody,
    }),
  );

  const chatOnly = engine === "pi" || (selected && engine !== "harness" && selected.supports_runs === false);
  // Selecting an agent should not silently turn the first question into a
  // background job. Keep an explicit destination while the agent supports it.
  const workOnly = !chatOnly && (selected?.supports_chat === false || workAccount);
  const inChat = chatOnly || (!workOnly && (folderChat ?? (!canTry || ["harness", "freehand", "omp"].includes(engine))));
  const engineName = CHAT_ENGINES[engine] || selected?.label || engine;
  const count = sharedAccountCount(plugins, agentId, engine);
  const basic = provider?.agent && ["pi", "omp", "freehand"].includes(engine);
  const toolsForAgent = basic ? "This sign-in uses its own tools in Chat."
    : !inChat && engine === "omp" && provider?.shared ? "Share with OMP Chat, then connect a folder and enable OMP project in Plugins."
    : !inChat ? "Chat and Work have separate tool settings."
    : isVendorEngine(engine) && count ? "Select an account in Chat before sending."
    : count ? count + (count === 1 ? " account" : " accounts") + " shared with " + engineName + " in Chat."
    : "Web search, browser tests or Blender.";
  const hint = {
    omp: workOnly ? "This account supports OMP in Work only." :
      provider?.agent ? "This sign-in uses OMP’s own models." : "Chat for questions, Work for file edits.",
    pi: provider?.agent ? "Chat only. Uses Pi’s own tools." : modelDone ? "Chat only." : "Choose a shared model or sign in with Pi.",
    harness: "Built in. No agent install needed.",
    freehand: "API accounts work in Work only. FreeHand can run commands without asking.",
  }[engine] || "Uses its own sign-in.";
  const badge = (number, done) => el("span", { class: "setup-number" + (done ? " is-done" : "") },
    done ? icon("check") : number, el("span", { class: "sr-only", text: done ? "Step " + number + ", done: " : ". " }));
  function step(index, title, detail, action, done = false, number = 0) {
    return el("div", { class: "setup-row" + (done ? " is-set" : "") + (index === 1 && !canTry && !finding && !found.length ? " is-next" : ""), attrs: { "data-setup-step": index } },
      el("h2", {}, number ? badge(number, done) : null, title), detail && el("p", { text: detail }), action);
  }

  const found = !canTry && !accounts?.model_connections?.length && onUseModel ? newServers(servers?.endpoints) : [];
  const modelName = provider?.label ||
    (agentDefault ? engineName + " default" : modelDone ? steps.model.answeringLane?.label || "Your model" : "");
  const modelDescription = provider
    ? [connectionSummary(provider), !canTry && "Check this account"].filter(Boolean).join(" · ")
    : agentDefault ? "Uses the agent’s own settings. Sign-in unverified."
    : modelDone ? ""
      : finding ? "Looking for models you already have…"
      : "Use a subscription you already have, an API key, or a model on this computer.";
  const model = step(1, canTry || finding ? "Model" : found.length ? "Or choose another model" : "Choose a model", [modelName, modelDescription].filter(Boolean).join(" · "),
    el("a", { class: canTry || finding ? "btn link" : found.length ? "btn" : "btn primary", href: "#/models?from=setup",
      attrs: { "aria-label": canTry ? "Change model" : provider ? "Check account" : "Connect model" }, on: {
      click: (event) => {
        if (!provider && !canTry && modelConnectionsAvailable && event.button === 0 &&
            !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey) onConnectModel?.();
      },
    } }, canTry ? "Change" : provider ? "Check" : "Connect",
    el("span", { class: "setup-label", text: canTry ? "model" : provider ? "account" : "model" }),
    canTry ? null : icon("forward")), Boolean(modelDone || workAccount), 1);

  const destination = chatOnly || workOnly ? null : el("div", {
    class: "segmented setup-mode", attrs: { role: "group", "aria-label": "How to open your folder" },
  }, [true, false].map((chat) => el("button", {
    class: "seg-btn", type: "button", id: chat ? "setup-mode-chat" : "setup-mode-work",
    attrs: { "aria-pressed": String(chat === inChat), "data-setup-destination": chat ? "chat" : "work" },
    on: { click: () => { if (chat !== inChat) onFolderMode?.(chat); } },
  }, icon(chat ? "chat" : "work"), chat ? "Chat" : "Background Work")));
  const ompLevel = !inChat && engine === "omp" && selected?.available && workLevel?.available
    ? workLevel.data?.level : "";
  const folderTip = ompLevel === "safe" ? "Safe asks before edits and commands. To use hands-free edits, set Balanced on the computer running Eva."
    : ["balanced", "turbo"].includes(ompLevel) ? "For hands-free edits and tests, choose OMP → Use once when offered. Risky steps still ask."
    : !inChat ? "Review permissions before starting a background task."
    : !canTry ? "Connect a model to send." : "";
  const saved = (projects || []).filter(p => p?.id && p.shown !== false && p.folder_exists !== false);
  const canOpen = onOpenFolder && (saved.length === 1 || saved.some(p => p.id === savedProjectId));
  // One button stands out: the folder already picked, else a plain chat, else choosing a folder.
  const chatFirst = canTry && inChat && !workOnly;
  const add = el("button", { id: "setup-project", type: "button", class: canTry && !canOpen && !chatFirst ? "btn primary" : "btn",
    disabled: Boolean(harnessSaving),
    on: { click: () => onAddFolder ? onAddFolder(inChat, engine) : (window.location.hash = "#/work") } },
    icon("folder"), saved.length ? "Add folder" : "Choose folder");
  const justChat = workOnly ? null : el("button", { id: "setup-chat", type: "button",
    class: chatFirst && !canOpen ? "btn primary" : "btn", disabled: Boolean(harnessSaving),
    text: inChat ? "Start chatting" : "Just chat", title: "Chat without a folder", on: { click: () => onStartChat ? onStartChat(engine) : onSkip?.() } });
  const existing = saved.length && onOpenFolder
    ? savedProjectControl(saved, harnessSaving, savedProjectId, id => {
        (chatFirst ? justChat : add).className = canTry && !id ? "btn primary" : "btn";
        onPickProject?.(id);
      }, project => onOpenFolder(project, inChat, engine), canTry)
    : null;
  const launch = el("div", { class: canTry ? "setup-start is-next" : "setup-start" },
    el("h2", {}, badge(3, false), chatOnly ? "Start a chat" : workOnly ? "Start in Work" : "Start"), destination,
    el("p", { text: folderTip || (inChat ? "Ask anything, or open a folder so your agent can read it." : "") }),
    el("div", { class: "setup-buttons" }, !chatFirst ? [existing, add, justChat] : canOpen ? [existing, justChat, add] : [justChat, existing, add]));

  const addSeveral = firstSetup && Array.isArray(plugins?.plugins) ? pluginSetupButton(plugins.plugins, onRetry) : null;
  if (addSeveral) addSeveral.textContent = "Add tools";
  if (onUseModel) setOpener("vertex", draft => openVertex({ useModel: onUseModel, draft }));
  const setupWays = !canTry && !finding ? signInList({
    title: "Sign in",
    onPick: one => {
      window.location.hash = one.kind === "local" ? "#/models?tab=local" : "#/models?from=setup&sign_in=" + encodeURIComponent(one.id);
    },
    onKey: (anyKey, pasted, report) => openKey(anyKey, {
      preview: report?.preview === true,
      initialKey: pasted,
      rows: report?.sign_ins || [],
      onAdded: msg => {
        setupWays.refresh();
        setupWays.say(msg);
        onRetry?.();
      },
    }),
  }) : null;
  const setup = el("section", { class: "setup-path", attrs: { "aria-label": "Quick setup" } },
    found.map((server, n) => serverRow(step, server, onUseModel, n === 0)),
    // The same list as on Models and behind /login. Models opens the way that is taken here.
    setupWays?.node,
    model,
    !canTry && accounts?.vertex_adc_hint && onUseModel && step("google",
      "Google Cloud found", "Check the sign-in on this computer and choose a Gemini model.",
      el("button", { class:"btn", type:"button", text:"Use Gemini", on:{click:()=>openVertex({useModel:onUseModel})} })),
    step(2, "Agent", engineName + " · " + hint,
      buildEngineChoices(harnessSettings, harnessSaving, onSelectChatEngine, provider, engine, onRecheckAgents),
      engine === "harness" || Boolean(selected?.available), 2),
    launch,
    el("p", { class: "setup-later", text: "When you need it" }),
    step(3, "Plugins", toolsForAgent,
      el("div", { class: "setup-plugins" }, addSeveral,
        el("a", { class: "btn link", href: "#/plugins?from=setup",
          text: addSeveral ? (count ? "Review" : "Browse") : count ? "Manage plugins" : "Add plugins",
          on: { click: () => onReviewPlugins?.() } })), count > 0 && !basic && !isVendorEngine(engine) && inChat),
    messagingAvailable && step("messaging", "Chat from your phone",
      "Connect a Telegram bot or a WhatsApp Business number. Try the commands without an account first.",
      el("a", { class: "btn", href: "#/settings?section=messaging", text: "Open Messaging" })),
    deviceReadiness && step("permissions","Folders and agent screens","Check that agents can reach your folders, their browser and other computers.",
      el("button",{class:"btn",type:"button",text:"Check access",on:{click:()=>deviceChecks({project:savedProjectId,section:savedProjectId?"project":""})}})));
  page.append(setup);
  const details = el("details", { id: "setup-diagnostics", class: "setup-checks", open: Boolean(checks?.running || checks?.report || checks?.error) },
    el("summary", {}, loading ? "Checking this computer…" : "Setup checks and troubleshooting", icon("chevron")),
    settingsGuideButton(onSettingsGuide),
    buildReadinessStrip({
      id: "first-steps-readiness-strip",
      lanesData: lanes,
      lanesUnavailable,
      harnessSettings,
      pluginsData: plugins,
    }), list, checks && offlineChecks(checks));
  if (loading) {
    details.replaceChildren(details.firstElementChild, skeleton(3, "setup checks"));
    page.append(details);
    return show();
  }
  const starterPanel = el("details", { class: "setup-checks", id: "first-steps-starter-panel" },
    el("summary", {}, "Ideas for your first chat", icon("chevron")),
    buildStarterCards({
      id: "first-steps-starter-cards",
      onPickStarterFlow: (flow) => {
        if (onPickStarterFlow) onPickStarterFlow(flow);
        else if (onAskFirstQuestion && flow && flow.prompt) onAskFirstQuestion(flow.prompt);
      },
    }),
  );
  if (modelDone) page.append(starterPanel);
  details.append(buildQuickEngineCard({ harnessSettings }));
  page.append(details);
  if (!modelDone) page.append(starterPanel);
  return show();
}
