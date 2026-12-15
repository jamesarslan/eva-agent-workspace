// Guided First steps view: five live checks from daemon routes, the computer's safety level, copyable commands, and starter chat handoff.

import { trialPage } from "./api.js";
import { defaultChatAccount, signIns, chatSignIn } from "./model-connections.js";
import { clear, el } from "./dom.js";
import { chip, commandBox, mark, notice, offlineChecks, panel, skeleton } from "./components.js";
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

export function evaluateFirstSteps({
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
    modelState = selectedTool.ready ? "done" : "todo";
    modelSummary = selectedTool.ready
      ? selectedTool.name + " uses its own model settings. Try a question in Chat to check the connection."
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
      text: "This is one setting for the whole computer. You can lower it from anywhere; raising it only works at the computer Eva runs on.",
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

function buildEngineChoices(harnessSettings, engineSaving, onSelectChatEngine) {
  const active = harnessSettings?.chat_engine === "classic" ? "harness" : harnessSettings?.chat_engine || "harness";
  const available = Array.isArray(harnessSettings?.available_agents) ? harnessSettings.available_agents : [];
  const choices = [
    { id: "harness", label: "Eva Native" },
    ...available.filter((a) => a?.id && a.id !== "harness" && a.id !== "classic" && a.available && a.supports_chat),
  ];
  return el(
    "div",
    { class: "first-steps-engine-choices", attrs: { role: "group", "aria-label": "Choose an agent" } },
    choices.map((agent) => el("button", {
      class: "btn sm" + (active === agent.id ? " primary" : ""),
      type: "button",
      disabled: Boolean(engineSaving || !onSelectChatEngine),
      text: agent.label || agent.id,
      attrs: { "data-first-steps-engine": agent.id, "aria-pressed": String(active === agent.id) },
      on: { click: () => { onSelectChatEngine(agent.id); } },
    })),
  );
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

function savedProjectControl(projects, busy, selectedId, onPick, onOpen) {
  const multiple = projects.length > 1;
  const selected = projects.find(p => p.id === selectedId);
  const open = el("button", {
    id: "setup-open-project", type: "button", class: "btn primary", disabled: Boolean(busy || (multiple && !selected)),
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
      open.disabled = busy || !project;
      picker.title = project?.folder || "";
      onPick?.(project?.id || "");
    } },
  }, el("option", { value: "", text: "Saved projects" }), projects.map(p => el("option", {
    value: p.id, text: p.name + " · " + p.folder, title: p.folder, selected: p === selected,
  })));
  return el("div", { class: "setup-saved" }, picker, open);
}

export function renderFirstSteps(
  root,
  {
    onSettingsGuide,
    folderChat = false,
    onFolderMode,
    onAddFolder,
    onOpenFolder,
    projects = null,
    savedProjectId = "",
    onPickProject,
    onStartChat,
    onReviewPlugins,
    onConnectModel,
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
    onSelectChatEngine = null,
    plugins = null,
    onPickStarterFlow = null,
  } = {},
) {
  clear(root);

  const evalResult = evaluateFirstSteps({
    hardware,
    doctor,
    servers,
    lanes,
    lanesUnavailable,
    packs,
    harnessSettings,
  });
  const { steps, allDone } = evalResult;
  const engine = harnessSettings?.chat_engine === "classic" ? "harness" : harnessSettings?.chat_engine || "harness";
  const provider = signIns(accounts).find((row) => row.preferred && row.agent === engine) ||
    defaultChatAccount(accounts, engine);
  const modelDone = provider ? (provider.agent ? chatSignIn(provider) : provider.ready) : engine !== "pi" && evalResult.modelDone;
  if (provider) {
    steps.model.state = modelDone ? "done" : "todo";
    steps.model.summary = [provider.label, provider.model, modelDone ? "Selected" : "Check this account"].filter(Boolean).join(" · ");
    steps.model.commands = [];
    steps.model.findings = [];
  }

  const header = el(
    "div",
    { class: "first-steps-hero" },
    buildBrandMarkLarge(),
    el(
      "div",
      { class: "first-steps-hero-copy" },
      el("h1", { class: "title", text: "First steps", tabindex: -1 }),
      el("p", {
        class: "lede",
        text: modelDone ? "Start a conversation or work in a folder." : "Choose what answers your first message.",
      }),
    ),
    el(
      "div",
      { class: "first-steps-hero-actions" },
      settingsGuideButton(onSettingsGuide),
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
  );

  if (error) {
    page.append(
      notice("danger", error, {
        actions: onRetry
          ? [el("button", { class: "btn sm", type: "button", text: "Try again", on: { click: onRetry } })]
          : [],
      }),
    );
  }

  if (loading && !hardware && !doctor && !lanes && !packs) {
    const p = panel("Checking your setup");
    p.body.append(skeleton(5, "setup steps"));
    page.append(p.el);
    root.append(page);
    return evalResult;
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
      text: modelDone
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
        disabled: !modelDone || harnessSaving,
        text: "Ask your first question",
        on: { click: () => onAskFirstQuestion && onAskFirstQuestion(STARTER_QUESTION) },
      }),
    ),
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

  const available = harnessSettings?.available_agents || [];
  const count = (plugins?.plugins || []).filter((item) => item?.ready || item?.accounts?.some((a) => a.ready)).length;
  function step(index, title, detail, action, done = false) {
    return el("div", { class: "setup-row" + (done ? " is-set" : "") },
      el("span", { class: "setup-index", text: done ? "✓" : index, attrs: { "aria-hidden": "true" } }),
      el("div", { class: "setup-copy" }, el("h2", { text: title }), el("p", { text: detail })), action);
  }
  const installed = (id) => available.some(a => a.id === id && a.available && a.supports_chat);
  const suggest = engine === "harness" && (installed("omp") || installed("pi"));
  const hint = {
    omp: provider?.agent ? "This OMP sign-in uses its own models. Check tool access in Plugins."
      : "Use Chat for shared plugins or select project tools when starting Work.",
    pi: provider?.agent ? "Pi uses this sign-in for text chat. For tools, choose an API account."
      : "Use a shared model and selected plugins in Chat. Pi works in Chat only.",
    harness: suggest ? (installed("omp") ? "Try OMP for coding with tools in Chat and Work." : "Try Pi in Chat with a shared model and tools.")
      : "Start with an API account or local model. You can add another agent later.",
    freehand: "Chat uses FreeHand’s own sign-in. A shared API account applies only to Work. FreeHand can run commands without asking.",
  }[engine] || "This agent uses its own sign-in and tools. You can switch agents before sending.";
  const pluginLabel = count ? count + " configured. Access depends on the selected agent." : "Optional. Connect a browser, search, files or other tools later.";
  const go = (text, href, on = {}) => el("a", { class: "btn sm", href, text, on });
  const choose = buildEngineChoices(harnessSettings, harnessSaving, onSelectChatEngine);
  const selected = available.find(a => a.id === engine);
  const chatOnly = engine === "pi" || (selected && engine !== "harness" && selected.supports_runs === false);
  const inChat = Boolean(chatOnly || folderChat);
  const destination = chatOnly ? null : el("div", {
    class: "segmented setup-mode", attrs: { role: "group", "aria-label": "How to open your folder" },
  }, [true, false].map((chat) => el("button", {
    class: "seg-btn", type: "button", text: chat ? "Chat" : "Work",
    attrs: { "aria-pressed": String(chat === inChat), "data-setup-destination": chat ? "chat" : "work" },
    on: { click: () => onFolderMode?.(chat) },
  })));
  const saved = (projects || []).filter(p => p?.id && p.shown !== false && p.folder_exists !== false);
  const existing = saved.length && onOpenFolder && !loading
    ? savedProjectControl(saved, harnessSaving, savedProjectId, onPickProject, project => onOpenFolder(project, inChat, engine))
    : null;
  const setup = el("section", { class: "setup-path", attrs: { "aria-label": "Quick setup" } },
    step(1, provider?.label || (modelDone ? "Your model" : "Connect a model"),
      provider ? [provider.billing || provider.model || "API", modelDone ? "Selected" : "Needs attention"].filter(Boolean).join(" · ")
        : modelDone ? steps.model.summary : "Sign in with an installed agent, add an API account or use a local server.",
      go(modelDone ? "Manage accounts" : "Connect model", "#/models?from=setup", {
        click: (event) => {
          if (!modelDone && !loading && modelConnectionsAvailable && event.button === 0 &&
              !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey) onConnectModel?.();
        },
      }), modelDone),
    step(2, "Choose an agent", hint, choose, modelDone && (engine === "harness" || installed(engine))),
    step(3, "Add tools", pluginLabel, go("Browse plugins", "#/plugins?from=setup", { click: () => onReviewPlugins?.(engine) }), count > 0),
    el("div", { class: "setup-start" },
      el("div", { class: "setup-copy" }, el("h2", { text: "Start in a folder" }),
        el("p", { text: inChat
          ? "Chat with your project and the tools you shared with this agent."
          : "Review the model and permissions before starting a coding session." })),
      el("div", { class: "setup-buttons" }, destination, existing,
        el("button", { id: "setup-project", type: "button", class: existing ? "btn" : "btn primary", disabled: Boolean(harnessSaving),
          text: existing ? "Add folder" : "Choose folder", on: { click: () => onAddFolder ? onAddFolder(inChat, engine) : (window.location.hash = "#/work") } }),
        el("button", { id: "setup-chat", type: "button", class: "btn quiet", disabled: Boolean(harnessSaving),
          text: "Chat without a folder", on: { click: () => onStartChat ? onStartChat(engine) : onSkip?.() } }))));
  if (checks) setup.append(offlineChecks(checks));
  page.append(setup);
  const details = el("details", { class: "setup-checks" },
    el("summary", { text: "Setup checks and troubleshooting" }),
    buildReadinessStrip({
      id: "first-steps-readiness-strip",
      lanesData: lanes,
      lanesUnavailable,
      harnessSettings,
      pluginsData: plugins,
    }), list);
  page.append(details);

  const starterPanel = panel("Try one of these starter flows", { id: "first-steps-starter-panel" });
  starterPanel.body.append(
    buildStarterCards({
      id: "first-steps-starter-cards",
      onPickStarterFlow: (flow) => {
        if (onPickStarterFlow) onPickStarterFlow(flow);
        else if (onAskFirstQuestion && flow && flow.prompt) onAskFirstQuestion(flow.prompt);
      },
    }),
  );
  page.append(starterPanel.el);

  details.append(buildQuickEngineCard({ harnessSettings }));
  root.append(page);
  return evalResult;
}
