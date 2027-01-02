// Chat start page: attention strip, top approvals, streaming conversation, folded activity steps, and earlier chats panel.
import { DEFAULT_THREAD_ID } from "./chat-pins.js";
import { runHref, runLink } from "./chat-runs.js";
import { reviewSuggestions } from "./agent-suggestions.js";
import { assistantIntent, scheduleIntent } from "./chat-schedule.js";
import { setupCard } from "./setup-card.js";
import { FOLDER_CARD, folderCard } from "./folder-card.js";
import { setupLine } from "./setup-steps.js";
import { helperProgress } from "./step-groups.js";
import { hasCard, messageCard } from "./message-cards.js";
import { nextSteps } from "./persistent.js";
import { saysRefused } from "./plugin-key.js";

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
  chatSignIn, checkedSignIn, choiceName, connectionSummary, directChatAccounts, hasSignIns,
  modelConnectionPicker, nativeSignIn, shortModelDisplay, signIns, usesSignIns,
} from "./model-connections.js";
import {
  CLI_MODEL_AGENTS, effortLabel, hostSignIn, modelName, signInText,
} from "./chat-model-picker.js";
import { ACP_ENGINE_LABELS } from "./agent-model.js";
import { answerWithDefault } from "./answer-with-default.js";
import { chatModelButton } from "./chat-model-button.js";
import { isSettingsCommand } from "./settings-guide.js";
import { messageActions } from "./chat-actions.js";
import { fileInput, goodFiles, sentFiles, waitingFiles } from "./chat-attachments.js";
import { takeFiles } from "./file-drop.js";
import { chatTakeover } from "./takeover-question.js";
import { videoFix } from "./video-watch.js";
import { ownWords } from "./own-words.js";
import { chatChangePlace, chatChangeTarget, isNativeChat, lastChange } from "./last-change.js";
import { refreshMenu, writerName } from "./model-store.js";
import { commandMenu, pageCommand } from "./chat-commands.js";
import { boxRow, closeBox, listButton, roundButton } from "./message-box.js";
import { modeButton } from "./box-mode.js";
import { mentionMenu, mentionNodes, mentionRow } from "./chat-references.js";
import { emptyChat, exampleQuestions, examplePicker, isMain } from "./chat-welcome.js";
import { templateCommand, templateList, templateQuery } from "./template-picker.js";
import { desktopChatPanel, isDesktopCommand } from "./plugin-desktop.js";
import { ALLOW_KIND, ALLOW_ONCE, allowAllButton, allowedMark, answerKey, isLong, isQuestion, keysHint, stepFacts, wholeText, whyNotAll } from "./approval-session.js";
import { canSteerQueued, waitingMessages } from "./work-session.js";
import { appQuestion } from "./app-question.js";
import { folderQuestion } from "./folder-question.js";
import { attachPastedSecretGuard, withHiddenKeys } from "./secrets.js";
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

export { buildQuestionBatchCard, formatQuestionBatchAnswers, initQuestionDraft };
import {
  fetchArtifactDataUrl,
  getCachedArtifactDataUrl,
  chatPlace,
  isEvaFile,
  triggerArtifactDownload,
  undoCoreNote,
} from "./api.js";
import { artifactFilenameFromUrl, renderMarkdown } from "./markdown.js";
import {
  buildChatProjectBar,
} from "./view-projects.js";
import { runAgentChoices, runFolderChoices } from "./view-runs.js";
import { needsPerson, personActions } from "./person-card.js";
import { learnedLine } from "./own-skills.js";
import { voiceButton, voiceLine, voiceListens, voiceSends } from "./voice.js";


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
    if (!isEvaFile(src)) continue;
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
  if (!parts.length && card && card.source_dot && String(card.kind || "").toLowerCase() !== "harness_tool") {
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
    if (needsPerson(payload)) return agent + " waits until you answer the check or skip the page.";
    return "";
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

  if (payload?.screen) {
    const detail = String(payload.detail || "").trim();
    return detail ? { text: detail, isCommand: false, label: "" } : null;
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
    .map((f) => ({ value: f.kind === "scratch" && !f.exists && f.path !== run.repo ? "scratch" : f.path, path: f.path, label: f.label }));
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

function newFolderField(id, active, value, disabled, update) {
  const input = el("input", {
    type: "text", id, value: value || "", disabled: disabled || !active,
    placeholder: "For example, inventory", maxLength: 80, required: true,
    attrs: { autocomplete: "off", autocapitalize: "off" },
    on: { input: () => update(input.value) },
  });
  const field = el("div", { class: "field", hidden: !active },
    el("label", { class: "field-label", attrs: { for: id }, text: "New folder name" }),
    input,
  );
  return { field, input, toggle(show) {
    field.hidden = !show;
    input.disabled = disabled || !show;
    if (show) input.focus();
  } };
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
  const scratch = runFolderChoices(route).find((f) => f.kind === "scratch");
  const destination = (folder, name) => folder === "new:" && scratch
    ? scratch.path + (scratch.path.includes("\\") ? "\\" : "/") + (String(name || "").trim() || "…")
    : pathOf(folder);
  const whereNode = el("code", { class: "approval-run-path", text: destination(chosenFolder, choice?.newName) });
  const create = newFolderField("approval-run-new-" + suffix, chosenFolder === "new:", choice?.newName, disabled, (name) => {
    whereNode.textContent = destination("new:", name);
    if (onRunChoice) onRunChoice(card.id, "newName", name);
  });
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
          create.toggle(ev.target.value === "new:");
          whereNode.textContent = destination(ev.target.value, create.input.value);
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
    create.field,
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

const LEGACY_CHAT_ALLOW_KEYS = new Set([
  "tool:write_file",
  "tool:edit_file",
  "tool:send_file",
  "new_packages",
]);

function isDisallowedChatAllowKey(key) {
  return !key || key.startsWith("cmd:") || key.startsWith("scoped:") || LEGACY_CHAT_ALLOW_KEYS.has(key);
}

function sessionAllowDisplayLabel(item) {
  const label = typeof item?.label === "string" ? item.label.trim() : "";
  if (label && !label.startsWith("scoped:")) return label;
  const key = typeof item?.allow_key === "string" ? item.allow_key.trim() : "";
  if (key && !key.startsWith("scoped:")) return key;
  return "Scoped chat approval";
}

export function sessionAllowInfo(card, payload = null) {
  const kind = String((card && card.kind) || "").toLowerCase();
  if (kind !== "harness_tool") return null;
  const parsed =
    payload !== null && payload !== undefined
      ? payload
      : parseActionPayload(card && card.action_payload_json);
  if (!parsed || typeof parsed !== "object" || needsPerson(parsed)) return null;
  const key = typeof parsed.session_allow_key === "string" ? parsed.session_allow_key.trim() : "";
  if (isDisallowedChatAllowKey(key)) return null;
  const rawLabel =
    typeof parsed.session_allow_label === "string" ? parsed.session_allow_label.trim() : "";
  if (rawLabel.startsWith("scoped:")) return null;
  if (key === "scoped") {
    return rawLabel ? { key, label: rawLabel } : null;
  }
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
      el("p", { class: "hint", text: "Eva Native remembers these choices in this chat until you reset them or change projects. Scoped folder and app approvals also clear when you change mode or safety level. Saved plugin permissions stay the same." }),
      list.map(item => {
        const label = sessionAllowDisplayLabel(item);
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
  const labels = list
    .map((a) => sessionAllowDisplayLabel(a))
    .filter(Boolean);
  // A read grant can cover several tools. Count it once, alongside any single tools.
  const grouped = labels.some(label => /^reads from \S/.test(label) || label === "web searches and public pages");
  const summary = grouped ? (count === 1 ? "1 approval in this chat" : count + " approvals in this chat")
    : count === 1 ? "1 tool allowed in this chat" : count + " tools allowed in this chat";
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

// Only a question that waits has a card. The answer stands at the step itself.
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
    asking = null,
    onCloseError = null,
  },
) {
  const cardErr = errorById && errorById[card.id];
  if (!isWaiting(card)) {
    // Approved, but the action itself did not run.
    return cardErr ? el("section", { class: "approval-card", attrs: { "data-approval-id": card.id || "" } },
      el("span", { class: "approval-card-title", text: card.title || "Approved action" }), notice("danger", cardErr),
      onCloseError && el("div", { class: "approval-card-actions" },
        el("button", { class: "btn sm", type: "button", text: "Close", on: { click: () => onCloseError(card.id) } }))) : null;
  }
  const isHarness = String((card && card.kind) || "").toLowerCase() === "harness_tool";
  const isBusy = decidingId === card.id;
  const isConfirming = confirming && confirming.id === card.id;

  const { draft, checkLines } = parseApprovalBody(card.body);
  const payload = parseActionPayload(card.action_payload_json);
  if (isHarness && payload?.trust) {
    return folderQuestion(payload.trust, {
      id: card.id, cls: "approval-card" + (inline ? " is-inline" : ""), error: cardErr, busy: isBusy,
      attrs: { "data-approval-kind": card.kind, "data-approval-status": "pending" },
      answer: (pick) => onConfirmDecide(card.id, { yes: "approve", no: "decline" }[pick] || pick, "", null, null),
    });
  }
  if (isHarness && payload?.app) {
    const all = payload.covered && asking?.isFor(payload);
    return appQuestion(payload.app, {
      id: card.id, cls: "approval-card" + (inline ? " is-inline" : ""), why: payload.why, error: cardErr, busy: isBusy,
      attrs: { "data-approval-kind": card.kind, "data-approval-status": "pending" },
      note: inline ? "" : approvalTargetText(card, payload, dots).join(" · "), kind: sessionAllowInfo(card, payload),
      everything: all && allowAllButton(asking, { disabled: isBusy }), notAll: all && whyNotAll(asking),
      answer: (pick) => onConfirmDecide(card.id, pick === "deny" ? "decline" : "approve", "", null,
        pick === "reads" ? { allowSession: true, reads: true } : pick === "kind" ? { allowSession: true } : pick === "always" ? { always: true } : null),
    });
  }
  const isOutsideFolder = Boolean(
    card?.outside_folder ||
      payload?.outside_folder ||
      payload?.reason === "read_outside" ||
      payload?.session_allow_key === "read_outside",
  );
  const targets = approvalTargetText(card, payload, dots);
  const run = runCardInfo(card, payload);
  const editableRun = run && run.task && Array.isArray(runRoute?.run_folders);
  const action = editableRun ? null : approvalActionDetails(card, draft, payload, inline);
  const folder = String(payload?.folder || payload?.workspace || "").trim();
  const titleText = editableRun ? "Start a Workbench run" : card.title || "Approval needed";
  const statusChip = isOutsideFolder ? chip("Outside project folder", "warn") : null;
  const bodyText = approvalWhatWillHappen(card, draft, payload, dots);

  const root = el(
    "section",
    {
      class: "approval-card" + (inline ? " is-inline" : ""),
      attrs: {
        "aria-label": "Approval request: " + titleText,
        "data-approval-id": card.id || "",
        "data-approval-kind": card.kind || "",
        "data-approval-status": "pending",
      },
      id: "approval-" + card.id,
      tabIndex: 0,
      on: { keydown: (ev) => {
        const pick = isHarness && !isBusy && !isConfirming ? answerKey(ev) : "";
        const kind = pick === "kind" && sessionAllowInfo(card, payload);
        if (!pick || (pick === "kind" && !kind)) return;
        ev.preventDefault();
        if (pick === "deny") onConfirmDecide(card.id, "decline", "");
        else onConfirmDecide(card.id, "approve", "", kind ? null : runOverrides(), kind ? { allowSession: true } : null);
      } },
    },
    el(
      "div",
      { class: "approval-card-head" },
      el("span", { class: "approval-card-title", text: titleText, attrs: folder ? { title: folder } : {} }),
      statusChip,
    ),
    bodyText ? el("p", { class: "approval-card-body", text: bodyText }) : null,
  );

  if (editableRun) {
    const plan = run.workflow === "explain-loop" ? "Review the plan before building"
      : run.workflow === "direct" || run.workflow === "sdlc" ? "Plan and build without pausing" : run.workflow;
    root.append(el("p", { class: "hint", text: plan }),
      el("div", { class: "approval-run-task", tabIndex: 0, attrs: { role: "region", "aria-label": "Task" }, text: run.task }));
  }
  // Eva names the command, folder, change and reason. Older cards have only a text.
  const facts = isHarness && payload?.why ? stepFacts(payload) : [];
  if (facts.length) {
    if (!payload.command && !payload.address && action?.text) {
      root.append(...(isLong(action.text) ? wholeText(action.text, { class: "ask-command" }) : [el("p", { class: "ask-line", text: action.text })]));
    }
    root.append(...facts);
  } else if (action && action.text) {
    if (action.label && !isHarness) {
      root.append(el("div", { class: "approval-action-label", text: action.label }));
    }
    root.append(
      el("div", {
        class: "approval-action-box" + (action.isCommand ? " is-command" : ""),
        attrs: folder ? { title: folder } : {},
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
    const repo = folder?.value === "new:" ? "new:" + runChoicesNode.querySelector("input").value.trim() : folder?.value;
    return runCardOverrides(run, repo, agent && !agent.disabled ? agent.value : "");
  };

  if (cardErr) {
    root.append(notice("danger", cardErr));
  }

  if (needsPerson(payload)) {
    root.append(personActions(card, isBusy, decision => onConfirmDecide(card.id, decision, "")));
  } else {
    if (isConfirming) {
      root.append(el(
        "div",
        { class: "approval-confirm", attrs: { role: "alert" } },
        el("span", { class: "approval-confirm-text", text: "Approve this action now?" }),
        el(
          "div",
          { class: "approval-confirm-btns" },
          el("button", {
            class: "btn sm primary",
            type: "button",
            disabled: isBusy,
            text: isBusy ? "Saving…" : "Confirm approve",
            on: { click: () => onConfirmDecide(card.id, "approve", "") },
          }),
          el("button", {
            class: "btn sm",
            type: "button",
            disabled: isBusy,
            text: "Cancel",
            on: { click: () => onCancelConfirm() },
          }),
        ),
      ));
    } else {
      const sessionAllow = isHarness ? sessionAllowInfo(card, payload) : null;
      const sessionAction = sessionAllow?.key === "scoped" && ["search_web", "read_page"].includes(payload?.tool)
        ? "Allow web reads in this chat" : ALLOW_KIND;
      if (sessionAllow) {
        root.append(el("p", { class: "hint chat-allow-note" },
          "“" + sessionAction + "” covers ",
          sessionAllow.key === "scoped" ? "only " : "",
          el("strong", { text: sessionAllow.label }),
          sessionAllow.key === "scoped"
            ? " in this chat until you reset it or change mode, safety level, or project."
            : " in this chat until you reset it or change projects."));
      }
      root.append(
        el(
          "div",
          { class: "approval-card-actions" },
          el("button", {
            class: "btn sm primary",
            type: "button",
            disabled: isBusy,
            text: isBusy && !decidingSession ? "Saving…" : isQuestion(payload?.tool) ? "Yes" : isHarness ? payload?.yes || ALLOW_ONCE : "Approve",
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
                text: isBusy && decidingSession ? "Saving…" : sessionAction,
                attrs: {
                  "data-action": "approve-session",
                  title:
                    sessionAllow.key === "scoped"
                      ? "Allow only " +
                        sessionAllow.label +
                        " in this chat until you reset it or change mode, safety level, or project"
                      : "Allow " +
                        sessionAllow.label +
                        " for the rest of this chat without asking again",
                  "aria-label": sessionAction + ": " + sessionAllow.label,
                },
                on: {
                  click: () =>
                    onConfirmDecide(card.id, "approve", "", null, { allowSession: true }),
                },
              })
            : null,
          payload?.covered && asking?.isFor(payload) ? allowAllButton(asking, { disabled: isBusy }) : null,
          el("button", {
            class: "btn sm quiet",
            type: "button",
            disabled: isBusy,
            text: isOutsideFolder ? "Skip" : isQuestion(payload?.tool) ? "No" : "Deny",
            on: { click: () => onConfirmDecide(card.id, "decline", "") },
          }),
          isHarness ? keysHint(sessionAllow, payload?.yes && "yes") : null,
        ),
      );
      const notAll = payload?.covered && asking?.isFor(payload) ? whyNotAll(asking) : null;
      if (notAll) root.append(notAll);
    }
  }

  return root;
}

function isDeclinedOrRefusedEntry(entry) {
  if (!entry || typeof entry !== "object") return false;
  const summary = String(entry.summary || entry.label || "")
    .trim()
    .toLowerCase();
  if (!summary || saysRefused(summary)) return false;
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
  if (entry.failed || entry.kind === "tool_failed" || entry.kind === "source_failed") {
    return { key: "failed", verb: "", singular: "step failed", plural: "steps failed", isFailed: true };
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
  if (name === "find_skill" || name === "connect_app") return { key: "card", verb: "showed", singular: "card", plural: "cards" };
  if (name === "read_chat") return { key: "read_chat", verb: "read", singular: "chat", plural: "chats" };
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
    return { key: "run_cmd", verb: "", singular: "command", plural: "commands" };
  }
  if (
    name.includes("write") ||
    name.includes("edit") ||
    name.includes("save") ||
    /^(wrote|edited|updated|saved)\s/.test(summary)
  ) {
    return { key: "edit", verb: "", singular: "edit", plural: "edits" };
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
  const failedPhrases = [];
  const notRunPhrases = [];
  for (const g of groups.values()) {
    const noun = g.count === 1 ? g.singular : g.plural;
    const phrase = g.verb ? g.verb + " " + g.count + " " + noun : g.count + " " + noun;
    if (g.isNotRun) notRunPhrases.push(phrase);
    else if (g.isFailed) failedPhrases.push(phrase);
    else normalPhrases.push(phrase);
  }
  const phrases = [...normalPhrases, ...failedPhrases, ...notRunPhrases];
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

export function buildWhatEvaDid(toolsUsed, omitted = 0, fallbackSteps = null, runs = []) {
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

  const list = el("ul", { class: "chat-steps-list" });
  for (const item of entries) {
    const text = String((item && (item.summary || item.name)) || "").trim();
    if (!text) continue;
    const dur = formatToolDuration(item);
    const failed = Boolean(item && item.failed);
    const isNotRun = isDeclinedOrRefusedEntry(item);
    const started = !failed && !isNotRun && (item.name === "start_workbench_run" || /^Started Workbench run in /.test(text));
    list.append(
      el(
        "li",
        { class: failed ? "is-failed" : "" },
        el(
          "span",
          { class: "chat-step-main" },
          failed ? mark("warn") : null,
          started ? el("a", { class: "link", text, href: runHref(runs.length === 1 ? runs[0] : null) }) : el("span", { text }),
          failed && !saysRefused(text)
            ? el("span", {
                class: "chat-step-failed-label",
                text: isNotRun ? "Not run" : "Failed",
              })
            : null,
          item.allowed ? allowedMark() : null,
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
    case "memory_not_saved":
    case "memory_full":
    case "skill_learned":
      return "notice-memory";
    case "page_saved":
      return "notice-page";
    case "task_not_started":
      return "notice-task";
    case "needs_approval":
      return "notice-approval";
    default:
      return "notice-info";
  }
}

function undoNote(item) {
  if (item.undone) return el("span", { text: " Undone." });
  if (!item.undo) return null;
  const button = el("button", { class: "btn link sm chat-notice-link", type: "button", text: "Undo", on: { click: async () => {
    button.disabled = true;
    try {
      await undoCoreNote(item.undo);
      item.undone = true;
      button.replaceWith(el("span", { text: " Undone.", attrs: { role: "status" } }));
    } catch (e) {
      button.replaceWith(el("span", { text: " " + (e?.message || "The note could not be changed."), attrs: { role: "status" } }));
    }
  } } });
  return button;
}

const ACCOUNT_REPAIR = { key: "Change the key", sign_in: "Sign in again", account: "Open the account" };

// The account of a model that did not answer, with what repairs it.
const accountRepair = (account) => "#/models" + (account ? "?repair=" + encodeURIComponent(account) : "");
const accountFix = (kind, data) => kind === "agent_backup" && data?.account && Object.hasOwn(ACCOUNT_REPAIR, data.fix) ? el("a", {
  class: "btn link sm chat-notice-link", href: accountRepair(data.account), text: ACCOUNT_REPAIR[data.fix],
}) : null;

export function buildMessageNotices(notices, { hasPendingApprovals = false, onOpenApprovals = null, onSuggestions = null, choice = null, message = null } = {}) {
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
    // The card below the reply, or the step, says this itself.
    if (kind === "agent_setup" || kind === "approval_declined" || hasCard(item) || kind.startsWith(FOLDER_CARD)) continue;
    const showOpenApprovals =
      kind.toLowerCase() === "needs_approval" && Boolean(hasPendingApprovals);
    const textWrap = el(
      "span",
      { class: "chat-msg-notice-text" },
      kind === "setup_needed" && item.setup ? setupLine(...item.setup.split("/"), text)
        : kind === "skill_learned" && message ? learnedLine(text, { message }) : ownWords(text, choice ? {
        // The buttons stay while the message box still has the choice that this line is about.
        undo: typeof item.before === "string" && kind === "chat_model:" + choice.now && (() => choice.undo(item.before)),
        switchTo: item.switch_to, onPick: choice.pick,
      } : {}),
      kind === "agent_suggestions" && onSuggestions ? el("button", {
        class:"btn link sm chat-notice-link", type:"button", text:"Review suggestions", on:{click:onSuggestions},
      }) : null,
      kind === "memory_saved" ? undoNote(item) : null,
      kind === "task_started" || kind === "task_finished" ? runLink(item.data, { finished: kind === "task_finished" }) : null,
      videoFix(kind),
      accountFix(kind, item.data),
      kind === "default_model" && item.data?.asks ? chatTakeover(item.data, text) : null,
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

export const DEFAULT_CHAT_AGENTS = [
  {
    id: "harness",
    label: "Eva Native",
    kind: "native",
    available: true,
    ready: true,
    detail: "Built into Eva",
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
  ...ACP_ENGINE_LABELS,
};

// A saved chat can refer to an agent that is no longer installed. Keep the
// destination visible, but never override an explicit availability check.
export function canUseChatEngine(settings, id) {
  const rows = Array.isArray(settings?.available_agents) ? settings.available_agents : [];
  const row = rows.find(a => a && String(a.id || "").toLowerCase() === id);
  if (row) return row.available === true && row.supports_chat === true;
  // Older daemons predate agent discovery. Pi and the programs that sign in by
  // themselves always need explicit support.
  return id === "harness" || id === "classic" ||
    (!rows.length && id !== "pi" && !Object.hasOwn(ACP_ENGINE_LABELS, id) && Object.prototype.hasOwnProperty.call(ENGINE_FALLBACK_LABELS, id));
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
        sign_in: typeof a.sign_in === "string" ? a.sign_in : "",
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
          fhAgent.detail = "Google Vertex AI (Google Cloud sign-in)";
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
      sign_in: (fromRaw && fromRaw.sign_in) || "",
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

  const scratch = folders.find((f) => f.kind === "scratch");
  let defaultValue = scratch && !activeProjectId ? scratch.value : folders[0]?.value || "";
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

function buildQuickRunNotice(quickRun, onDismissQuickRunNotice) {
  if (!quickRun || quickRun.open || !quickRun.launched) return null;
  const launched = quickRun.launched;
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
      runLink({ run_id: launched.runId }, { id: "chat-quick-run-link" }),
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

  const createFolder = newFolderField("chat-quick-run-name", chosenFolder === "new:", quickRun.newName, busy,
    (name) => onChangeQuickRun?.("newName", name));
  const folderSelect = el(
    "select",
    {
      id: "chat-quick-run-folder",
      disabled: busy || !folders.length,
      on: {
        change: (ev) => {
          createFolder.toggle(ev.target.value === "new:");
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
      createFolder.field,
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

const isWaiting = (card) => String(card?.status || "").toLowerCase() === "pending";

function messageApprovalsList(msg) {
  return collectUniqueById(msg && msg.approvals, msg && msg.approval).filter(isWaiting);
}

function messageQuestionsList(msg) {
  return collectUniqueById(msg && msg.questions, null);
}

function streamingApprovalsList(streaming) {
  return collectUniqueById(streaming && streaming.approvals, streaming && streaming.approval).filter(isWaiting);
}

function streamingQuestionsList(streaming) {
  return collectUniqueById(streaming && streaming.questions, null);
}

// Old transcripts have no turn IDs. Never pair a tagged reply by position
// or by prompt text, even when two consecutive questions are identical.
function pairedAnswer(messages, question) {
  const index = messages.indexOf(question);
  if (index < 0 || question?.sender !== "user") return undefined;
  for (const row of messages.slice(index + 1)) {
    if (row.sender === "user" && (!question.turn_id || row.turn_id === question.turn_id)) break;
    if (row.sender === "assistant" && (row.turn_id || "") === (question.turn_id || "")) return row;
  }
  return undefined;
}

export function questionOutcome(messages, question) {
  if (messages.indexOf(question) < 0 || question.sender !== "user") return "";
  const answer = pairedAnswer(messages, question);
  const outcome = question.turn_outcome;
  if (["checking", "running", "unverified", "unsaved", "stopped", "failed", "empty"].includes(outcome)) return outcome;
  if (answer?.stopped) return "stopped";
  if (answer?.notices?.some((notice) => notice.kind === "empty_answer")) return "empty";
  if (answer?.model_used === "offline-router") return "failed";
  if (answer) return String(answer.content || "").trim() ? "" : "empty";
  return outcome === "interrupted" ? outcome : "legacy";
}

// What the failed answer had already carried out, for the person who decides
// whether to send the question again.
function stepsBeforeRetry(question) {
  const done = (question?.tools_used || []).filter((step) => !step.failed && step.summary);
  if (!done.length) return null;
  const last = [...new Set(done.map((step) => step.summary))].slice(-8);
  return el("div", { class: "chat-retry-steps", attrs: { role: "status" } },
    el("strong", { text: "Already carried out" }),
    el("ul", {}, last.map((text) => el("li", { text }))));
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
    // Every answer says which model wrote it.
    const model = answer?.model_used && ![engine, ENGINE_FALLBACK_LABELS[engine]].includes(answer.model_used) ? writerName(answer.model_used, question.route_profile) : "";
    const account = names.get(engine + "/" + question.route_profile);
    // The line under the answer says which model it took over from. A program is known by its sign-in.
    const writer = fallback ? model || "Switching…" : engine === "harness" ? model || account : account || model;
    // Eva's own engine needs no name beside the model.
    return [agentName, engine === "harness" && writer ? "" : ENGINE_FALLBACK_LABELS[engine], writer].filter(Boolean).join(" · ");
  };
}

function buildMessageItem(
  msg,
  agentName = "Eva",
  {
    hasPendingApprovals = false,
    onOpenApprovals = null,
    onSuggestions = null,
    onSetup = null,
    onCard = null,
    choice = null,
    streaming = false,
    onContinue = null,
    onNextStep = null,
    onRegenerate = null,
    onEdit = null,
    dot = "eva",
    approvalProps = null,
    questionProps = null,
    changeNode = null,
  } = {},
) {
  const isUser = msg.sender === "user";
  const label = isUser ? "You" : agentName;

  const bubble = el("div", { class: "chat-bubble" + (isUser ? "" : " md-body"), hidden: isUser && !msg.content });
  if (isUser) {
    bubble.append(...withHiddenKeys(msg.content, mentionNodes));
  } else {
    bubble.append(renderMarkdown(msg.content || "", { breaks: true, charts: !msg.stopped && !msg.cutOff }));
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
    ? buildWhatEvaDid(msg.tools_used, msg.tools_used_omitted || 0, msg.steps,
        (msg.notices || []).filter((n) => n?.kind === "task_started").map((n) => n.data))
    : null;

  return el(
    "article",
    { class: "chat-msg " + (isUser ? "is-user" : "is-assistant"), attrs: { "data-message-id": msg.id } },
    el("span", { class: "chat-msg-label", text: label }),
    sentFiles(chatPlace(dot), msg.files),
    ...inlineApprovals,
    ...inlineQuestions,
    bubble,
    !isUser && msg.helpers?.length ? helperProgress(msg.helpers, { open: false, partial: msg.partialHelpers }) : null,
    whatEvaDid,
    statusBar,
    changeNode,
    messageActions(msg, { busy: streaming, onRegenerate, onEdit }),
    !isUser ? buildMessageNotices(msg.notices, { hasPendingApprovals, onOpenApprovals, onSuggestions, choice, message: msg.id }) : null,
    !isUser && onSetup && msg.notices?.some(n => n?.kind === "agent_setup") ? onSetup() : null,
    ...(!isUser && onCard ? (msg.notices || []).filter(hasCard).map(onCard) : []),
    ...(!isUser && onNextStep ? (msg.notices || []).filter(n => n?.kind === "next_steps" && n.data?.steps?.length).map(n => nextSteps(n.data.steps, onNextStep)) : []),
    ...(isUser ? [] : (msg.notices || []).filter(n => n?.kind?.startsWith(FOLDER_CARD)).map(n => folderCard(n.kind.slice(FOLDER_CARD.length)))),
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

function showLiveHelpers(node, streaming) {
  if (!streamFieldChanged(node, streaming.helpers)) return;
  if (!streaming.helpers?.length) return clear(node);
  const previous = node.firstElementChild;
  const group = helperProgress(streaming.helpers, { previous, open: streaming.helpersOpen, partial: streaming.partialHelpers });
  if (previous) return;
  group.addEventListener("toggle", () => { if (group.isConnected) streaming.helpersOpen = group.open; });
  node.append(group);
}

// A worker update already appears in the group. Keep other steps and the quiet timer.
const helperLine = view => Boolean(view.helpers?.length && !view.quiet && view.helperActivity === view.activityText);

function buildStreamingItem(
  streaming,
  agentName = "Eva",
  approvalProps = null,
  questionProps = null,
  { todosCollapsed = false, onToggleTodos = null, onStopToChoose = null } = {},
) {
  const body = el("div", {
    class: "chat-bubble md-body",
    id: "chat-streaming-body",
    hidden: !streaming.text,
  });
  if (streaming.text) {
    body.append(renderMarkdown(streaming.text, { breaks: true }));
  }

  const liveTodosHost = el("div", { id: "chat-streaming-todos" });
  const liveHelpers = el("div", { id: "chat-streaming-helpers" });
  showLiveHelpers(liveHelpers, streaming);
  const todoStrip = buildTodoStrip(streaming.todos, {
    collapsed: todosCollapsed,
    onToggle: onToggleTodos,
  });
  if (todoStrip) liveTodosHost.append(todoStrip);

  const liveRuns = el("div", { id: "chat-streaming-runs" }, (streaming.runs || []).map((run) => runLink(run)));
  streamValues.set(liveRuns, streaming.runs);
  const liveStepsHost = el("div", { id: "chat-streaming-steps" });
  const liveSteps = buildWhatEvaDid(null, 0, streaming.finishedSteps, streaming.runs);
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
      { class: "chat-activity-live", hidden: hasPendingApproval || helperLine(streaming), attrs: { "aria-live": "polite" } },
      mark(hasPendingApproval || hasPendingQuestion ? "warn" : "busy"),
      el("span", { class: "chat-activity-text", text: streaming.activityText || "Thinking…" }),
      // Not read aloud: a live region would say every new number.
      el("span", { class: "chat-activity-quiet", text: streaming.quiet || "", attrs: { "aria-hidden": "true" } }),
    ),
    streaming.switched ? el("div", { class: "chat-switched", attrs: { role: "status" } },
      el("span", { text: streaming.switched }),
      onStopToChoose ? el("button", { class: "btn sm", id: "chat-stop-choose", type: "button",
        text: "Stop and choose a model", on: { click: onStopToChoose } }) : null) : null,
    liveHelpers,
    liveTodosHost,
    ...inlineApprovals,
    ...inlineQuestions,
    body,
    liveRuns,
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
    textEl.parentElement.hidden = expectedApprovals.length > 0 || helperLine(streaming);
    const nextText = streaming.activityText || "Thinking…";
    if (textEl.textContent !== nextText) {
      textEl.textContent = nextText;
    }
  }
  const quietEl = node.querySelector(".chat-activity-quiet");
  if (quietEl && quietEl.textContent !== (streaming.quiet || "")) quietEl.textContent = streaming.quiet || "";

  showLiveHelpers(node.querySelector("#chat-streaming-helpers"), streaming);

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
      body.append(renderMarkdown(streaming.text, { breaks: true }));
      hydrateArtifactImages(body);
    } else {
      body.hidden = true;
    }
  }
  const runHost = document.getElementById("chat-streaming-runs");
  const runsChanged = runHost && streamFieldChanged(runHost, streaming.runs);
  if (runsChanged) runHost.replaceChildren(...(streaming.runs || []).map((run) => runLink(run)));
  const stepsHost = document.getElementById("chat-streaming-steps");
  if (stepsHost && (streamFieldChanged(stepsHost, streaming.finishedSteps) || runsChanged)) {
    const wasOpen = Boolean(stepsHost.querySelector("details[open]"));
    clear(stepsHost);
    const liveSteps = buildWhatEvaDid(null, 0, streaming.finishedSteps, streaming.runs);
    if (liveSteps) {
      if (wasOpen) liveSteps.setAttribute("open", "");
      stepsHost.append(liveSteps);
    }
  }
  return true;
}

// Browsers with field-sizing already measure wrapped lines, including a paste without newlines.
function autoResizeTextarea(input) {
  if (globalThis.CSS?.supports?.("field-sizing", "content") || typeof getComputedStyle !== "function") return;
  const top = input.scrollTop;
  input.rows = 1;
  const line = Number.parseFloat(getComputedStyle(input).lineHeight);
  if (line > 0) input.rows += Math.min(15, Math.round((input.scrollHeight - input.clientHeight) / line));
  input.scrollTop = top;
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
const NATIVE_THINKING_LEVELS = new Set([...OMP_THINKING_LEVELS, "default"]);
const VERTEX_THINKING_LEVELS = ["low", "medium", "high", "xhigh", "max"];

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

// The place that can fix this sign-in: the agent's own login for its default route, Models for a
// saved account, and OMP's setup for OMP.
function signInHref({ agent, account }, agents) {
  if (account) return "#/models";
  if (agent === "omp") return "#/models?tab=agents";
  const preset = agents.find(a => a.id === agent)?.login_preset;
  return "#/terminal" + (preset ? "?preset=" + encodeURIComponent(preset) : "");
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
        own_thinking: c.own_thinking || "",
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
    return { laneId: "", thinking: NATIVE_THINKING_LEVELS.has(level) ? level : "" };
  }
  if (value.startsWith("lane:")) {
    const rest = value.slice("lane:".length);
    const idx = rest.lastIndexOf(":");
    if (idx > 0) {
      const lvl = rest.slice(idx + 1).trim().toLowerCase();
      if (NATIVE_THINKING_LEVELS.has(lvl)) {
        return { laneId: rest.slice(0, idx), thinking: lvl };
      }
    }
    return { laneId: rest, thinking: "" };
  }
  return { laneId: "", thinking: "" };
}

const formatEffortLabel = effortLabel;

function buildFirstRunWelcome({
  lanesData,
  lanesUnavailable,
  loadingSetup,
  recommendation,
  machinesData,
  packsData,
  serversData,
  ready = false,
  agent = null,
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
      linkText: "Computers",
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

  if (ready) {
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
    return emptyChat({ agent, project: activeProjectName, setup: el(
      "div",
      { class: "chat-ready-setup" },
      setupDetails,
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
    ) });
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
          text: "Connect a model to send your first message. You can add a project or tools when you need them.",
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

// Sending the first message moves the box from the middle to the bottom. The page is drawn again while
// the answer arrives, so every new box goes on from where the last one was.
const MOVE_MS = 260;
let boxMove = null;
function moveBox(form) {
  const gone = boxMove ? performance.now() - boxMove.at : MOVE_MS;
  if (gone >= MOVE_MS || !form.animate || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  const by = boxMove.from - form.getBoundingClientRect().top;
  form.animate([{ transform: "translateY(" + by + "px)" }, { transform: "none" }], { duration: MOVE_MS, easing: "cubic-bezier(.2,.7,.2,1)" }).currentTime = gone;
}

export function renderChat(
  root,
  {
    loading,
    error,
    dots,
    activeDotId,
    threads,
    activeThreadId,
    newDraft,
    creatingThread,
    messages,
    onEarlier,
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
    // What waits to be sent with the draft. A file that cannot go along says why.
    files = [],
    sendingFiles = false,
    onAttach = null,
    onRemoveFile = null,
    history = null,
    onNotebook = null,
    onSchedule = null,
    onAddProject = null,
    // The question that the draft replaces, after Edit.
    editing = null,
    onEditQuestion = null,
    onCancelEdit = null,
    onAnswerAgain = null,
    onStopToChoose = null,
    switchNote = "",
    templateScope,
    // Where spoken words go: { draft, late }, see `voiceButton`.
    voice,
    decidingApprovalId,
    decidingApprovalSession = false,
    confirmingApproval,
    approvalErrors,
    sessionAllows = [],
    resettingSessionAllows = false,
    asking = null,
    onResetSessionAllows = null,
    onDraftChange,
    onSend,
    onEarlySend,
    onJumpLatest = null,
    onOpenChatWork = null,
    returnToWork = null,
    onStop,
    onContinue,
    onNextStep = null,
    browser = null,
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
    projectsLoading = false,
    newChatProjectId = "",
    onPickNewChatProject,
    onPickThreadProject = null,
    movingProject = "",
    onChatActions,
    // Chat mode, engine selector, multi-questions, live todo strip & quick run composer
    chatMode = "chat",
    chatEngine = "",
    chatAccounts = null,
    chatConnection = "",
    chatNativeModel = "",
    chatCliModel = "",
    onCheckChatSignIn = null,
    onPickChatModel = null,
    failedSignIn = null,
    onSendAnyway = null,
    chatModelIssue = false,
    chatUnsent = false,
    onAnswerWithDefault = null,
    chatProfile = "",
    chatNeedsReview = false,
    onReviewSwitch = null,
    chatProfileIssue = "",
    chatProfileChecking = false,
    chatPluginIssue = false,
    chatSendIssue = "",
    chatQueue = [],
    onSteerQueue = null,
    onSendHeldQueue = null,
    onRemoveQueue = null,
    chatReviewProject = null,
    onChangeChatConnection = null,
    onChangeReviewProject = null,
    harnessSettings = null,
    chatNativeTools = false,
    chatProjectTools = false,
    chatProjectPolicy = "ask",
    chatAccessOptions = null,
    chatModeChosen = true,
    onChangeAccess = null,
    onCloseApprovalError = null,
    chatRoutes = null,
    toggleAgentRoutes = null,
    chatProjectAccess = false,
    chatKeywords = false,
    onChoosePlugins = null,
    chatTools = null,
    onChangeChatMode = null,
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
  const selection = hadFocus && [prevInput.selectionStart, prevInput.selectionEnd, prevInput.selectionDirection];
  const innerScroll = prevInput?.scrollTop;
  const openReview = root.querySelector?.("#chat-approvals[open]")?.dataset.owner;
  const startedAt = root.querySelector?.(".chat-view.is-start .message-box")?.getBoundingClientRect().top;

  clear(root);

  const enabledDots = Array.isArray(dots) ? dots.filter((d) => d && d.enabled !== false) : [];
  const activeDot =
    enabledDots.find((d) => d.id === activeDotId) ||
    enabledDots[0] || { id: activeDotId || "eva", name: "Eva", role: "" };
  const agentName = activeDot.name || "Eva";

  const layout = el("div", { class: "chat-layout" });

  const view = el("div", { class: "chat-view" });
  view.append(el("h1", { class: "sr-only", text: "Chat", tabindex: -1 }));

  const activeThreadObj = newDraft
    ? null
    : (Array.isArray(threads) ? threads : []).find((t) => t && t.id === activeThreadId) || null;
  const activeProjectId = newDraft
    ? newChatProjectId || ""
    : (activeThreadObj && activeThreadObj.project_id) || "";
  const projectName = projects?.find((p) => p.id === activeProjectId)?.name || "";

  if (!newDraft && activeThreadObj) {
    const bar = buildChatProjectBar({ thread: activeThreadObj, onChatActions });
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
    asking,
    onCloseError: onCloseApprovalError,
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
      (isWaiting(a) || approvalProps.errorById?.[a.id]),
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
        attrs: { "data-owner": owner, "aria-label": count ? "Waiting for your approval" : "Not run" },
      },
      el("summary", { class: "chat-review-heading" },
        icon("today"),
        el("strong", { text: count === 1 ? "1 approval" : count ? count + " approvals" : "Not run" }),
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
  // `question` is a saved one without an answer. Without it the message box holds what was not sent.
  const offerDefault = (question = null) => onAnswerWithDefault ? answerWithDefault(question
    ? { engine: question.route_engine, profile: question.route_profile || "", model: question.route_model || "" }
    : { engine: activeEngine, profile: chatProfile, model: chatCliModel }, now => onAnswerWithDefault(now, question)) : null;
  let offered = null;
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
  const lentSignIn = activeEngine === "harness" && chatProfile ? nativeSignIn(chatAccounts, chatProfile) : null;
  const checked = profiles.filter(p => chatSignIn(p) && canUseChatEngine(harnessSettings, p.agent));
  const choices = [...checked, ...directAccounts.filter(row => row.ready === true)];
  const usableAccounts = choices.length > 0 && (missing || !findReadyLane(lanesData));
  const practice = !loading && !error && !streaming && !msgList.length && !activeThreadId && !creatingThread &&
    !visibleApprovals.length && !chatProfile && !chatConnection && !configured && !usableAccounts && !findReadyLane(lanesData)
    ? trialPractice?.panel() : null;
  if (!practice) trialPractice?.clear();

  // The page asks which account to use, so the message box does not say it again.
  let choosing = false;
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
      } else if (showFirstRunWelcome && (api?.ready || chosenNative || (chatProfile && checked.some(p => p.id === chatProfile) && choices.length === 1))) {
        const greeting = emptyChat({ agent: activeDot, project: projectName });
        greeting.id = "chat-welcome";
        thread.append(greeting);
      } else if (showFirstRunWelcome && usableAccounts && onChangeChatConnection) {
        choosing = true;
        thread.append(accountWelcome(choices, chatProfile,
          (id) => onChangeChatConnection(id, projectId), onDismissWelcome, creatingThread));
      } else if (showFirstRunWelcome) {
        thread.append(
          buildFirstRunWelcome({
            lanesData,
            lanesUnavailable,
            loadingSetup,
            recommendation,
            machinesData,
            packsData,
            serversData,
            ready: Boolean(findReadyLane(lanesData) || (selectedAgent.kind !== "native" && selectedAgent.ready)),
            activeProjectName: projectName,
            agent: activeDot,
            onDismiss: onDismissWelcome,
          }),
        );
      } else {
        thread.append(emptyChat({ agent: activeDot, project: projectName }));
      }
    }

    if (onEarlier && msgList.length) {
      thread.append(el("button", {
        id: "chat-earlier", type: "button", class: "btn sm quiet", text: "Show earlier messages",
        on: { click: onEarlier },
      }));
    }
    const recovering = msgList.some((m) => ["running", "checking"].includes(m.turn_outcome));
    const changePlace = !newDraft && isNativeChat(msgList)
      ? chatChangePlace(activeDot.id, activeThreadId === DEFAULT_THREAD_ID ? "" : activeThreadId)
      : null;
    const changeAt = changePlace ? chatChangeTarget(msgList, changePlace) : null;
    const changeNode = changeAt
      ? lastChange(changePlace, { busy: Boolean(streaming || recovering), outcome: changeAt.outcome })
      : null;
    const modelChoice = onPickChatModel && {
      now: chatCliModel, pick: onPickChatModel,
      undo: model => onPickChatModel({ chat: { engine: activeEngine, profile: chatProfile, model } }),
    };
    // Only the last question can be answered again or changed, once Eva has saved it.
    const lastQuestion = msgList.findLast((m) => m.sender === "user");
    const canRepeat = !streaming && !recovering && !retryReview && !editing && !movingProject && !creatingThread &&
      Number.isSafeInteger(lastQuestion?.id);
    const shownOffline = new Set();
    for (let i = 0; i < msgList.length; i += 1) {
      const msg = msgList[i];
      if (shownOffline.has(msg)) continue;
      thread.append(
        buildMessageItem(msg, replyLabel(msgList[i - 1], msg), {
          hasPendingApprovals,
          onOpenApprovals,
          onSuggestions: () => reviewSuggestions(activeDot, {message:msg.id}),
          onSetup: () => setupCard(activeDot, msg.id),
          onCard: notice => messageCard(notice, { key: "chat/" + msg.id, agent: activeDot.id, name: activeDot.name, thread: activeThreadId,
            goOn: msg === msgList.at(-1) && !streaming ? onNextStep : null, browser }),
          choice: msg === msgList.at(-1) && !streaming ? modelChoice : null,
          streaming: Boolean(streaming),
          onContinue: msg.turn_id && msg.stopped ? null : onContinue,
          onNextStep: msg === msgList.at(-1) && !streaming ? onNextStep : null,
          onRegenerate: canRepeat && onAnswerAgain && msg === msgList.at(-1) && msgList.at(-2) === lastQuestion
            ? () => onAnswerAgain(lastQuestion) : null,
          onEdit: canRepeat && onEditQuestion && msg === lastQuestion ? () => onEditQuestion(msg) : null,
          dot: activeDot.id,
          approvalProps,
          questionProps,
          changeNode: changeAt?.where === "assistant" && changeAt.msg === msg ? changeNode : null,
        }),
      );
      if (msg && msg.sender === "user") {
        const status = questionOutcome(msgList, msg);
        const pending = i === msgList.length - 1 && (streaming || activeWaitingCard || standaloneQuestions.length);
        if (status && !pending) {
          const answer = pairedAnswer(msgList, msg);
          const offlineText = answer?.model_used === "offline-router" ? String(answer.content || "").trim() : "";
          const reason = msg.notices?.find(n => n.kind === "model_error")?.text || offlineText;
          if (status === "failed" && offlineText && reason === offlineText) shownOffline.add(answer);
          const label = {
            legacy: "No answer was written",
            interrupted: "Eva restarted before the answer was saved.",
            failed: reason || "Eva couldn’t finish this answer.",
            stopped: "Stopped. Any saved text may be incomplete.",
            empty: "The model returned no answer.",
            running: "Eva is still working on this answer.",
            checking: "Checking for a saved answer…",
            unverified: "Connection lost. This question may still be running.",
            unsaved: "This question did not reach Eva.",
          }[status];
          const refresh = status === "running" || status === "unverified";
          // Eva Native keeps every finished step, so a restart costs only the rest of the answer.
          const cutOff = status === "interrupted" && msg.route_engine === "harness" && i === msgList.length - 1 && onNextStep;
          const usedBrowser = msg.tools_used?.some(step => step.name === "agent_screen");
          const review = !cutOff && !refresh && status !== "checking" && msg.id && (msg.content?.trim() || msg.files?.length) && onReviewRetry;
          thread.append(el("div", { class: "chat-turn-status" },
            el("span", { class: "chat-no-answer", text: label }),
            canRepeat && msg === msgList.at(-1) && msg.notices?.some(n => n.kind === "model_error") ? (offered = offerDefault(msg)) : null,
            status === "failed" && / (?:in|under) Models\b/.test(label)
              ? el("a", { class: "btn sm quiet", href: accountRepair(msg.route_profile), text: "Open Models",
                // The page then says what is wrong with this account now, not how it was last time.
                on: { click: () => { if (msg.route_profile) refreshMenu({ account: msg.route_profile }); } } }) : null,
            refresh && onCheckReply ? el("button", {
              class: "btn sm quiet", type: "button", text: "Check for reply",
              on: { click: () => onCheckReply(msg) },
            }) : cutOff && !usedBrowser ? el("button", {
              class: "btn sm quiet", type: "button", text: "Go on", on: { click: () => onNextStep("Go on.") },
            }) : review ? el("button", {
              class: "btn sm quiet chat-review-retry", type: "button", text: "Try again",
              disabled: Boolean(streaming || recovering || retryReview || editing || loading),
              on: { click: () => onReviewRetry(msg) },
            }) : null,
          ));
          if (cutOff && usedBrowser) thread.append(messageCard({ kind: "screen_needed", text: "", data: { agent: activeDot.id, now: "closed" } },
            { key: "cut/" + msg.id, agent: activeDot.id, name: activeDot.name, thread: activeThreadId, goOn: onNextStep, browser }));
        }
        // Steps are kept with the question when no answer could carry them.
        const steps = !pending && buildWhatEvaDid(msg.tools_used, msg.tools_used_omitted || 0);
        if (steps) thread.append(el("div", { class: "chat-turn-steps" }, steps));
        if (!pending && changeAt?.where === "question" && changeAt.msg === msg && changeNode) {
          thread.append(changeNode);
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
          onStopToChoose,
        }),
      );
    }
  }

  view.append(thread);

  // Composer
  // Enter while the button is off is not lost: the page sends the message when it can, or says why not.
  // While somebody speaks, it ends the speech, and the message goes with its words.
  const press = () => {
    if (voiceSends("chat-voice")) return;
    if (!(input.value.trim() || goodFiles(files).length)) {
      if (!streaming && !actionBtn.disabled && chatNeedsReview && !chatConnection && !retryReview) onReviewSwitch?.();
      return;
    }
    if (streaming || !actionBtn.disabled) onSend(input.value, projectId);
    else onEarlySend?.(input.value);
  };
  let composing = false;
  const input = el("textarea", {
    class: "chat-input",
    id: "chat-input",
    readOnly: Boolean(creatingThread),
    rows: 1,
    placeholder: missing ? "Draft a message…" : msgList.length || streaming ? "Message " + agentName + "…"
      : (isMain(activeDot) ? "Ask for anything" : "Ask " + agentName + " for anything") + (projectName ? " in " + projectName : ""),
    value: draft || "",
    attrs: { "aria-label": "Message " + agentName },
    on: {
      compositionstart: () => { composing = true; },
      compositionend: () => { composing = false; },
      input: (ev) => {
        autoResizeTextarea(ev.target);
        onDraftChange(ev.target.value);
        syncLocalCommand();
      },
      keydown: (ev) => {
        if (ev.key !== "Enter" || ev.shiftKey || ev.defaultPrevented || composing || ev.isComposing || ev.keyCode === 229) return;
        ev.preventDefault();
        if (ev.repeat) return;
        if (!ev.ctrlKey && !ev.altKey && !ev.metaKey && queueShortcut()) onSteerQueue(first);
        else press();
      },
    },
  });

  // Before templates and the desktop panel, so Enter picks from an open list first.
  const commands = streaming || retryReview || creatingThread || movingProject ? null
    : commandMenu(input, (command) => onSend(command, projectId));

  const hasPendingApproval = Boolean(
    streamingApprovalsList(streaming).length,
  );
  const hasPendingQuestions = Boolean(
    streamingQuestionsList(streaming).some(
      (b) => String((b && b.status) || "pending").toLowerCase() === "pending",
    ),
  );
  const waitingOnApproval = hasPendingApproval || hasPendingQuestions;
  const steer = streaming?.canSteer && !waitingOnApproval && !creatingThread && !movingProject &&
    !retryReview && !editing && !chatConnection && !chatQueue.some(item => item.sending) ? onSteerQueue : null;
  const first = steer && chatQueue.find(canSteerQueued);
  const queueShortcut = () => Boolean(first && !input.disabled && !input.readOnly && !input.value &&
    !files?.length && !voiceListens("chat-voice"));
  const queueBar = chatQueue.length ? el("div", {
    class: "work-queue-bar", id: "chat-queue-bar", attrs: { "aria-label": "Queued messages", "data-chat-queue-bar": "true" },
  }, ...waitingMessages(chatQueue, {
    disabled: Boolean(streaming || creatingThread), onSend: onSendHeldQueue, onRemove: onRemoveQueue,
    onSteer: steer, shortcut: queueShortcut(),
  })) : null;
  const stopDesc = hasPendingApproval
    ? "Stop waiting for approval and cancel this turn"
    : hasPendingQuestions
      ? "Stop waiting for your answers and cancel this turn"
      : "Stop this answer";

  // A word stays where the button does something else than sending the message or stopping the answer.
  const actionBtn = streaming
    ? roundButton({ id: "chat-stop-btn", sign: "stop", word: waitingOnApproval ? "Stop waiting" : "", name: stopDesc, on: { click: onStop } })
    : roundButton({ id: "chat-send-btn", type: "submit", name: "Send", word: chatConnection ? "Review in Work" : "" });
  const queueBtn = streaming
    ? el("button", {
        id: "chat-queue-btn",
        class: "box-word",
        type: "button",
        hidden: !String(draft || "").trim(),
        text: hasPendingApproval ? "Send" : "Queue",
        title: hasPendingApproval ? "Answer or queue (Enter)" : "Send when the answer finishes (Enter)",
        on: { click: press },
      })
    : null;

  const selectedProject = chatConnection ? chatReviewProject ?? activeProjectId : activeProjectId;
  const allProjects = Array.isArray(projects) ? projects : [];
  const chosenProject = allProjects.find((p) => p?.id === selectedProject);
  const projectId = chosenProject ? selectedProject : "";
  const projectLocked = Boolean(streaming || creatingThread || movingProject || (!chatConnection && !newDraft && activeThreadId && !activeThreadObj));
  const pickProject = (id) => {
    if (id === projectId) return;
    if (chatConnection) onChangeReviewProject(id);
    else if (newDraft || !activeThreadObj) onPickNewChatProject?.(id);
    else onPickThreadProject?.(activeThreadObj, id);
  };
  // Until Chat knows which thread it is restoring, a folder pick could target the wrong draft.
  const restoringChat = loading && !newDraft && !chatConnection && !activeThreadObj;
  const projectEntries = () => projectsLoading || restoringChat ? null : [
    ...allProjects.filter((p) => p?.id && (p.shown !== false || p.id === selectedProject)).map((p) => ({
      id: p.id, icon: "folder", text: p.name || p.folder || p.id, line: p.folder_exists === false ? "This folder is missing" : p.folder || "",
      checked: p.id === projectId, pick: () => pickProject(p.id),
    })),
    { id: "none", icon: "chat", text: "No folder", checked: !projectId, pick: () => pickProject("") },
    "-",
    onAddProject && { id: "add-project", icon: "plus", text: "Add a folder…", pick: () => onAddProject("chat-composer-project") },
  ];
  const projectButton = listButton({
    id: "chat-composer-project", kind: "is-project", icon: "folder", text: chosenProject?.name || "Folder", value: projectId, disabled: projectLocked,
    name: "Folder: " + (chosenProject?.name || "none"), title: chosenProject?.folder || "Choose a folder to work in this chat",
    list: { label: "Folder", side: "trigger", entries: projectEntries },
  });

  const ompPresets = Array.isArray(chatAccounts?.omp_presets)
    ? chatAccounts.omp_presets.filter((p) => p && typeof p.name === "string" && p.name.trim())
    : [];
  const ompDefaultPreset = ompPresets.find((p) => p.name.toLowerCase() === "default") || null;
  const chatSummary = chatAccounts?.active_summary?.chat || null;
  const automatic = chatAccounts?.active_native_preset;
  const readyNativeLane = automatic ? nativeLanes.find(l => l.id === automatic.primary) : noDefault ? null
    : nativeLanes.find(l => l.isDefault) || nativeLanes.find(l => l.id === chatAccounts?.native_first) || nativeLanes[0] || null;
  const ompDefaultModelId = String(
    ompDefaultPreset?.model || chatAccounts?.omp_default_model || (chatSummary?.engine === "omp" ? chatSummary.model : "") || "",
  ).trim();
  const ompDefaultThink = String(
    ompDefaultPreset?.thinking_level || chatAccounts?.omp_default_thinking || (chatSummary?.engine === "omp" ? chatSummary.thinking_level : "") || "",
  ).trim().toLowerCase();

  // The state from the last check, or from the agent list while accounts load.
  const signInState = (eng) => hostSignIn(chatAccounts, eng.id)?.state || eng.sign_in || "";
  const picker = modelConnectionPicker({
    report: chatAccounts, harness: activeEngine, value: chatConnection, chat: true,
    locked: Boolean(streaming), onChange: null,
  });
  const vendorCapable = activeEngine === "pi" || usesSignIns(activeEngine);
  // When the native model is offline, ask for an account. Never automatically redirect a message to
  // another provider.
  const offerAgent = !vendorCapable && native && !configured && usableAccounts;
  // The button names the model and its account. This line says only what is missing or different.
  if (!chatConnection) {
    const pi = activeEngine === "pi" && !directAccount;
    const note = creatingThread ? "Starting chat…"
      : choosing && offerAgent && !chatProfileChecking ? "Pick an account above to send."
      : chatProfileIssue && (chatProfile || !missing || offerAgent) ? chatProfileIssue
      : offerAgent ? "Choose an account to send."
      : missing ? (chatProfileIssue || "Connect a model to send.")
      : [
        pi && chatProfile ? "Chat only, no plugins or files" : "",
        chatProfile && activeEngine === "freehand" ? "Commands run without approval" : "",
        chatNeedsReview ? "Review what this account will receive before sending" : "",
      ].filter(Boolean).join(" · ");
    const blocked = Boolean(!creatingThread && (chatProfileIssue || offerAgent || missing) && !chatProfileChecking);
    picker.hint = note ? el("span", { id: "chat-model-hint",
      class: "hint model-connection-hint" + (blocked ? " is-blocked" : ""),
      attrs: { "aria-live": "polite" } }, note, " ",
      chatPluginIssue && onChoosePlugins ? el("button", { class: "link", type: "button", text: "Review plugins",
        on: { click: onChoosePlugins } }) : chatProfileIssue && !chatProfileChecking && !choosing && !missing
        ? el("a", { class: "link", text: "Manage accounts", href: "#/models" }) : null,
      ...(chatModelIssue && (!offered || offered.hidden) ? [" ", offerDefault()] : [])) : null;
  }
  if (chatConnection && !streaming && picker.hint) {
    if (goodFiles(files).length) picker.hint.prepend("Remove attached files first. ");
    if (!projectId) picker.hint.prepend("Choose a project first. ");
  }

  if (activeEngine === "omp" && !chatProfile && !chatConnection && !picker.hint && !ompDefaultModelId && !chatCliModel && !chatAccounts?.omp_pending) {
    picker.hint = el("span", { class: "hint model-connection-hint" }, "OMP has no model yet. ",
      el("a", { class: "link", text: "Set up OMP", href: "#/models?tab=agents" }));
  }

  const referenceHint = el("span", { id:"chat-reference-hint", class:"hint", hidden:true,
    attrs:{role:"status"}, text:"Link only · Eva Native can read web sources. Add a task to use other tools." });
  let workShortcut = null;
  function syncLocalCommand() {
    if (streaming) {
      const shortcut = queueBar?.querySelector("[data-queue-shortcut]");
      if (shortcut) shortcut.hidden = !queueShortcut();
      if (queueBtn) queueBtn.hidden = !input.value.trim() && !goodFiles(files).length;
      return;
    }
    const template = templateQuery(input.value) !== null;
    const desktop = isDesktopCommand(input.value);
    const team = /^\/team(?:\s|$)/i.test(input.value.trim());
    const remote = /^\/remote(?:\s|$)/i.test(input.value.trim());
    const page = pageCommand(input.value);
    const candidate = input.value.trim();
    referenceHint.hidden = !(chatNativeTools && !chatConnection && /^https?:\/\/\S+$/i.test(candidate)
      && URL.canParse(candidate));
    const schedule = onSchedule && !files.length && scheduleIntent(candidate);
    const local = page || template || desktop || team || remote || isSettingsCommand(input.value);
    const navigation = ["/today", "/watch-factory"].includes(input.value.trim()) && !chatConnection;
    if (workShortcut) workShortcut.disabled = Boolean(local || navigation || asking?.busy);
    const disabled = Boolean(creatingThread || movingProject || (!local && !navigation && (chatProfileIssue || offerAgent || missing))) ||
      (retryReview ? Boolean(retryReview.blocked || retryReview.checking || chatConnection || local)
        : !local && Boolean(chatConnection && (picker.blocked || !projectId || goodFiles(files).length)));
    // Where the message does something else than going to the agent, the button says what.
    const word = retryReview ? (retryReview.checking ? "Checking…" : "Send again")
      : onSchedule && !files.length && assistantIntent(candidate) ? "Review assistant" : schedule ? "Review schedule" : page ? "Open" : template ? "Templates" : remote ? "Remote sessions" : team ? "Plan work" : desktop ? "Computer Use" : local ? "Settings guide" : chatConnection ? "Review in Work" : chatNeedsReview ? "Review switch" : "";
    actionBtn.say({ word, name: word || "Send", disabled });
    if (retryReview) {
      actionBtn.setAttribute("aria-describedby", "chat-retry-note");
      return;
    }
    if (local) actionBtn.removeAttribute("aria-describedby");
    else if (picker.hint?.id) actionBtn.setAttribute("aria-describedby", picker.hint.id);
    else actionBtn.removeAttribute("aria-describedby");
  }
  const fh = harnessSettings && harnessSettings.freehand ? harnessSettings.freehand : null;
  const freehandMissing = Boolean(activeEngine === "freehand" && fh && fh.available === false);
  const selectedCliNeedsSignIn = Boolean(
    selectedAgent &&
      selectedAgent.kind === "cli" &&
      (!selectedAgent.ready || signInState(selectedAgent) === "signed_out") &&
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

  syncLocalCommand();

  // An account that only Work can use opens the draft there for a review.
  const workOnly = picker.supported ? picker.choices.filter((row) => row.ready === true && !directAccounts.some((item) => item.id === row.id)) : [];
  const modelTrigger = onPickChatModel ? chatModelButton({
    engine: activeEngine, profile: chatProfile, selector: chatCliModel, agent: selectedAgent.label, report: chatAccounts,
    lanes: nativeLanes, first: readyNativeLane, omp: { model: ompDefaultModelId, level: ompDefaultThink, presets: ompPresets },
    account: directAccount, signIn: lentSignIn || profiles.find(p => p.id === chatProfile), disabled: Boolean(streaming || creatingThread),
    connection: chatConnection && { id: chatConnection, name: picker.row ? choiceName(picker.row, picker.choices) : "Unavailable account" },
    workOnly: workOnly.map((row) => ({ name: choiceName(row, picker.choices), active: row.id === chatConnection, onPick: () => onChangeChatConnection(row.id, projectId) })),
    allow: account => agents.find(a => a.id === account.engine)?.available !== false, programs: agents.filter(a => a.available),
    signInHref: account => account.id.startsWith("host:") ? signInHref({ agent: account.engine }, agents) : "#/models",
    accountsHref: "#/models", onOpen: () => onCheckChatSignIn?.(false), onPick: onPickChatModel,
  }) : null;

  const locked = Boolean(streaming || creatingThread || movingProject || retryReview);
  // The keyword stays visible in the draft and travels with it. The switch edits the draft only,
  // never sends a message or changes the account.
  const nativeOptions = chatKeywords && !chatConnection && !locked;
  const showHelpers = nativeOptions && ["orchestrator", "worktree_write"].includes(activeDot.capability);
  const keywords = () => input.value.match(/^(?:(?:orchestrate|swarm|ultrathink)(?:\s+|$))*/)?.[0] || "";
  const asksHelpers = () => /(^|\s)(orchestrate|swarm)(\s|$)/.test(keywords());
  function askHelpers() {
    const before = keywords();
    const next = asksHelpers() ? before.replace(/(^|\s)(?:orchestrate|swarm)(?:\s+|$)/g, "$1") : "orchestrate " + before;
    input.setRangeText(next, 0, before.length, "preserve");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  }

  const chooser = onAttach && !chatConnection ? fileInput("chat-file-chooser", onAttach) : null;
  if (chooser) {
    takeFiles("chat", { area: view, input, onFiles: onAttach,
      why: () => locked ? "Files can be added when this message is answered." : "" });
  }
  const eva = activeEngine === "harness" && !chatConnection;
  // Only the latest reply can act on this draft. Reuse the normal file and
  // project pickers, never a path from the model or an automatic retry.
  if (eva && !locked && !loading && !editing && msgList.at(-1)?.sender === "assistant") {
    const note = thread.querySelector('.chat-msg:last-of-type [data-notice-kind="file_outside_workspace"] .chat-msg-notice-text');
    if (note && (chooser || !projectLocked)) {
      note.append(el("span", { class: "chat-file-actions" },
        chooser && el("button", { class: "btn sm", type: "button", id: "chat-recover-attach", on: { click: chooser.choose } },
          icon("attach"), "Attach files"),
        !projectLocked && listButton({
          id: "chat-recover-folder", icon: "folder", text: "Choose folder", name: "Choose folder",
          list: { label: "Folder", side: "trigger", entries: projectEntries },
        }),
      ));
    }
  }
  const planFirst = eva && chatMode === "plan";
  const tools = locked || loading ? null : chatTools;
  const toolList = (title, empty, rows) => ({ title, empty, load: tools.read, entries: () => tools.now() && [...rows(tools.now()),
    "-", { id: "all-tools", icon: "settings", text: "All tools of this chat…", pick: tools.all }, title === "Apps" && { id: "add-app", icon: "plus", text: "Add an app…", pick: tools.add }] });
  const routeNames = chatRoutes ? [
    chatRoutes.backups.length ? "Then " + chatRoutes.backups.join(", then ") : "",
    chatRoutes.worker && "Helpers: " + chatRoutes.worker,
  ].filter(Boolean).join(". ") : "";
  const workText = () => input.value.trim();
  // Commands that Eva answers here and that no Work session knows.
  const ownCommand = () => isDesktopCommand(input.value) || /^\/(team|remote)(?:\s|$)/i.test(workText());
  function reviewWork(back) {
    if (voiceListens("chat-voice")) return announce("Finish dictation first.");
    if (asking?.busy) return announce("Wait for the access change to finish.");
    if (back) return returnToWork(input.value);
    if (onOpenChatWork && !locked) return onOpenChatWork(input.value, projectId);
    window.location.hash = activeProjectId ? "#/work/p/" + encodeURIComponent(activeProjectId) : "#/work";
  }
  const plusEntries = () => [
    chooser && { id: "files", icon: "attach", text: "Files, pictures, video", note: matchMedia("(hover: hover)").matches ? "or drop them" : "", disabled: locked, pick: chooser.choose },
    !locked && { id: "reference", icon: "chat", text: "Include another chat", note: "@",
      line: "Quote a chat or Work session in this message.", pick: () => {
        input.focus({ preventScroll: true });
        const at = input.selectionEnd;
        const text = at && !/\s/.test(input.value[at - 1]) ? " @" : "@";
        input.setRangeText(text, at, at, "end");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      } },
    { id: "project", icon: "folder", text: "Folder", note: chosenProject?.name || "None", disabled: projectLocked, more: { title: "Folder", entries: projectEntries } },
    tools && { id: "apps", icon: "plugins", text: "Apps", note: tools.now()?.note || (tools.limited ? "Chosen for this chat" : ""),
      more: toolList("Apps", "No app is connected yet.", (found) => found.apps) },
    !locked && { id: "connectors", icon: "connections", text: "Connectors", line: "Add or manage accounts and apps", href: "#/connectors" },
    tools?.skills && { id: "skills", icon: "library", text: "Skills", note: tools.now()?.skillsNote, more: toolList("Skills", "No skills yet.", (found) => found.skills) },
    !locked && { id: "templates", icon: "templates", text: "Templates", more: templateList(input, "Chat") },
    "-",
    onNotebook && !locked && { id: "notebook", icon: "edit", text: "Recap and memory…", pick: onNotebook },
    onSchedule && !locked && !files.length && { id: "assistant", icon: "plus", text: "Create a chat assistant…", pick: () => onSchedule(input.value, true) },
    onSchedule && !locked && !files.length && { id: "schedule", icon: "routines", text: "Schedule a routine…", pick: () => onSchedule(input.value) },
    eva && onChangeChatMode && { id: "plan", icon: "list", text: "Plan first", line: "Reads and makes a plan. Changes nothing.", on: planFirst, stay: true,
      disabled: Boolean(streaming || creatingThread), pick: () => onChangeChatMode(planFirst ? "chat" : "plan") },
    showHelpers && { id: "helpers", icon: "people", text: "Use helpers", line: "Eva can choose helpers automatically. Request them for this message. Helpers use extra model calls.", on: asksHelpers(), stay: true, pick: askHelpers },
    routeNames && { id: "backups", icon: "models", text: "Other models when needed", line: routeNames, on: !chatRoutes.paused, stay: true, disabled: locked, pick: toggleAgentRoutes },
    returnToWork && !locked && { id: "back", dom: "chat-return-draft", icon: "work", text: "Return draft to session",
      line: "Move just this text back to the original session.",
      pick: () => reviewWork(true) },
    !chatConnection && !movingProject && !ownCommand() && { id: "work", dom: "chat-open-work", icon: "work", text: "Separate Work session",
      line: "Start a separate history for a terminal agent or sandbox.",
      href: activeProjectId ? "#/work/p/" + encodeURIComponent(activeProjectId) : "#/work",
      pick: () => reviewWork(false) },
  ];
  const plusButton = listButton({
    id: "chat-plus", kind: "is-plus", icon: "plus", text: "Add", name: "Add files, project, apps and more", disabled: Boolean(creatingThread || movingProject),
    list: { label: "Add to this message", entries: plusEntries, onOpen: (redraw) => tools?.read().then(redraw, () => {}) },
  });

  // Eva Native: what it does without asking. Other programs keep the ways of working they really have.
  const reads = (description) => [{ id: "read", label: "Read only", description, allowed: true }];
  const fixedModes = !eva ? [
    ["chat", "Chat", "Questions and answers"], ["plan", "Plan", "Reads and makes a plan. Changes nothing."],
    ["build", "Build", "Makes the change and checks it"], ["freeform", "Autonomous", "Works through the task alone"],
  ].map(([id, label, description]) => ({ id, label, description, allowed: !streaming && !creatingThread }))
    : activeDot.capability && !["orchestrator", "worktree_write"].includes(activeDot.capability) ? reads("This agent only reads. Its page in Agents changes that.")
      : chosenProject?.sandbox_enabled ? reads("This project uses a sandbox. Run it as a Work session to change files.")
        : chosenProject && !chatProjectAccess ? reads("This agent does not change files here. Run it as a Work session.")
          : null;
  const modeSpec = (modes, policy, chosen) => modeButton({
    id: "chat-composer-mode", options: modes, value: !eva ? chatMode || "chat" : modes.length === 1 ? modes[0].id : policy, saved: eva && policy === "full", usual: eva && !chosen,
    watch: eva || asking?.isOff() ? asking : null, plan: planFirst, canPlan: eva, planLocked: locked,
    onPlan: on => onChangeChatMode(on ? "plan" : "chat"),
    work: eva && modes[0]?.hosted ? () => plusEntries().find(row => row?.id === "work") : null,
    onPick: (id) => modes[0]?.hosted ? asking?.end() : (eva ? onChangeAccess(id) : onChangeChatMode(id)),
    note: eva ? streaming ? "Counts from the next step" : chatProjectAccess && chosenProject && !fixedModes ? "File changes and commands stay in this chat." : "" : selectedAgent.label + "’s own permission settings decide what it may do",
    disabled: Boolean(creatingThread || (eva && !activeDot.capability)),
  });
  const modes = fixedModes || chatAccessOptions;
  let mode = chatConnection || !onChangeChatMode || !modes?.length ? null : listButton(modeSpec(modes, chatProjectPolicy, chatModeChosen));

  const form = el(
    "form",
    {
      class: "chat-composer message-box",
      id: "chat-composer-form",
      on: {
        submit: (ev) => {
          ev.preventDefault();
          press();
        },
      },
    },
    retryReview ? stepsBeforeRetry(retryReview.question) : null,
    retryReview ? el("div", { class: "chat-retry-review" },
      el("span", { id: "chat-retry-note", attrs: { role: "status" },
        text: retryReview.warning || (chatConnection
          ? "Choose Agent default or an available Chat sign-in to retry. This API connection needs Work."
          : "Review the agent, account and question. Sending again can repeat earlier actions."),
      }),
      el("button", { class: "btn sm quiet", type: "button", text: "Cancel retry", on: { click: onCancelRetry } }),
    ) : null,
    editing ? el("div", { class: "chat-retry-review", id: "chat-editing" },
      el("span", { attrs: { role: "status" }, text: "Editing your last message. Sending replaces it and the answer." }),
      el("button", { class: "btn sm quiet", id: "chat-edit-cancel", type: "button", text: "Cancel edit", on: { click: onCancelEdit } }),
    ) : null,
    streaming || msgList.length ? el("button", {
      type: "button", id: "chat-jump-latest", class: "btn sm chat-jump-latest", hidden: true,
      attrs: { "aria-label": "Jump to latest reply" }, text: "Latest ↓",
      on: { click: (ev) => {
        const focused = document.activeElement === ev.currentTarget;
        if (onJumpLatest) onJumpLatest();
        else {
          const host = document.getElementById("view-host");
          if (host) host.scrollTop = host.scrollHeight;
        }
        if (focused) input.focus({ preventScroll: true });
      } },
    }) : null,
    desktopChatPanel(input, templateScope, {
      agent: activeEngine, project: selectedProject, unavailable: !!(retryReview || creatingThread || movingProject || streaming),
    }),
    referenceHint,
    waitingFiles(chatPlace(activeDot.id), files, locked && !sendingFiles ? null : onRemoveFile,
      { add: onAttach, toWork: onOpenChatWork && !locked ? () => onOpenChatWork(input.value, projectId) : null }),
    mentionRow(input, { agent: activeDot.id, native: activeEngine === "harness" }),
    locked ? null : mentionMenu(input, { agents: dots || [], projects: allProjects,
      project: chosenProject && !chosenProject.sandbox_enabled ? chosenProject.id : "", thread: activeThreadId }),
    queueBar,
    commands,
    voiceLine("chat-voice"),
    retryReview || creatingThread || movingProject || streaming ? input : templateCommand(input, "Chat", templateScope),
    el("div", { id: "chat-secret-paste-bar", class: "secret-paste-bar", hidden: true }),
    boxRow({ id: "chat-composer-footer", plus: plusButton, project: projectButton, mode, model: modelTrigger, words: queueBtn ? [queueBtn] : [],
      voice: voiceButton({ id: "chat-voice", input, ...voice, changed: syncLocalCommand, send: press, hints: () => [chosenProject?.name, ...(dots || []).map((dot) => dot.name),
        modelTrigger?.querySelector(".model-trigger-name")?.textContent, ...allProjects.map((project) => project.name)] }),
      send: actionBtn }),
    chooser,
    movingProject ? el("span", { id: "chat-move-progress", class: "hint", attrs: { role: "status" }, text: movingProject }) : null,
    chatSendIssue ? el("div", { class: "chat-send-issue", attrs: { role: "alert" } }, el("span", { text: chatSendIssue }), videoFix(chatSendIssue),
      chatUnsent ? offerDefault() : null,
      failedSignIn ? el("span", { class: "chat-sign-in-actions" },
        el("a", { class: "btn sm primary", id: "chat-sign-in", href: signInHref(failedSignIn, agents), text: "Sign in" }),
        failedSignIn.unsent ? el("button", { class: "btn sm quiet", id: "chat-send-anyway", type: "button", text: "Send anyway",
          attrs: { title: "For an agent that uses an API key or its own provider settings" }, on: { click: onSendAnyway } }) : null) : null) : null,
    chatConnection || chatProfile || !selectedAgent.available ? null : signInNote,
    picker.hint,
    asking?.error ? el("span", { class: "hint is-blocked", attrs: { role: "alert" }, text: asking.error }) : null,
    switchNote && !chatProfileIssue ? el("span", { class: "hint", id: "chat-switch-note", attrs: { role: "status" }, text: switchNote }) : null,
    !chatConnection && !chatProfileIssue && activeProjectId && activeEngine === "omp"
      ? el("span", { class: "hint chat-file-hint", text: "Chat uses project notes. Use Work for files." }) : null,
  );

  // The chat title can open the same review as Add. No history is moved or sent.
  if (!locked && !chatConnection && (returnToWork || onOpenChatWork)) {
    const title = returnToWork ? "Return draft to the original Work session" : "Review this draft in a separate Work session";
    form.reviewWork = workShortcut = el("button", {
      type: "button", class: "studio-action quiet", id: "chat-review-work", title,
      attrs: { "aria-label": title }, on: { click: () => reviewWork(Boolean(returnToWork)) },
    }, icon("work"), el("span", { text: returnToWork ? "Return" : "Work" }));
    syncLocalCommand();
  }
  // The safety level can arrive last. Keep the current editor, selection and other open menus.
  if (eva && !fixedModes && onChangeChatMode) form.updateAccess = ({ accessOptions, projectPolicy, modeChosen }) => {
    if (!accessOptions?.length) {
      mode?.update({ disabled: true });
      mode?.remove();
      mode = null;
      return;
    }
    const spec = modeSpec(accessOptions, projectPolicy, modeChosen);
    if (mode) mode.update(spec);
    else {
      mode = listButton(spec);
      projectButton.after(mode);
    }
  };

  const noModelBar = practice || chatConnection || chatProfile || offerAgent || configured || selectedAgent.kind === "cli"
    // The welcome card already says that a model is missing, with the same link.
    || (missing && thread.querySelector?.("#chat-welcome")) ? null : buildNoModelBar(lanesData, lanesUnavailable, missing);

  view.append(
    el(
      "div",
      { class: "chat-composer-wrap" },
      history?.undoBar(),
      noModelBar,
      form,
    ),
  );

  // The start page of a new chat. Everything else keeps its message box at the bottom.
  const start = Boolean(thread.querySelector?.(".chat-empty"));
  if (start) {
    view.className += " is-start";
    view.append(examplePicker(exampleQuestions(activeDot, {
      native, readsProject: Boolean(activeProjectId) && activeEngine !== "omp" && !chatConnection && !chatProfile,
    }), input, tools));
  }

  layout.append(view);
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
  hydrateArtifactImages(view);
  if (startedAt !== undefined && !start && streaming) boxMove = { from: startedAt, at: performance.now() };
  moveBox(form);

  if (hadFocus) {
    input.focus({ preventScroll: true });
    if (prevInput.value === input.value) input.setSelectionRange(...selection);
    else input.setSelectionRange(input.value.length, input.value.length);
  }
  if (prevInput?.value === input.value) input.scrollTop = innerScroll;
  else if (hadFocus) input.scrollTop = input.scrollHeight;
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
    required: true,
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
      text: "Go on here with a chat you had in Claude Code, Codex, OMP, Pi or OpenCode on this computer.",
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
        empty(report.folder_missing ? "There is no such folder on this computer." : "No chats from these programs in that folder."),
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
          text: "Continuing these chats directly in Eva is coming soon. Today you can list them from the terminal and pick one up:",
        }),
        commandBox("eva history --all", {
          hint: "Then run eva history resume <ID> or eva history carry <ID>.",
        }),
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
