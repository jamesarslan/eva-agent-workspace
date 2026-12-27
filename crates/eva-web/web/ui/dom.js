// Plain DOM and formatting helpers.

export function $(id) {
  return document.getElementById(id);
}

export function el(tag, props, ...children) {
  const node = document.createElement(tag);
  if (props) {
    for (const [key, value] of Object.entries(props)) {
      if (value === undefined || value === null || value === false) continue;
      if (key === "class") node.className = value;
      else if (key === "text") node.textContent = String(value);
      else if (key === "attrs") {
        for (const [attr, attrVal] of Object.entries(value)) {
          if (attrVal !== undefined && attrVal !== null) {
            node.setAttribute(attr, String(attrVal));
          }
        }
      } else if (key === "on") {
        for (const [ev, fn] of Object.entries(value)) {
          node.addEventListener(ev, fn);
        }
      } else if (key in node) {
        node[key] = value;
      } else {
        node.setAttribute(key, String(value));
      }
    }
  }
  for (const child of children.flat()) {
    if (child === undefined || child === null || child === false) continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return node;
}

export function clear(node) {
  node.replaceChildren();
}

const agingNodes = new Map();
let agingTimer = 0;

function stopAgingTimer() {
  if (!agingTimer) return;
  clearInterval(agingTimer);
  agingTimer = 0;
}

export function renewAgingText() {
  for (const [node, text] of agingNodes) {
    if (!node.isConnected) {
      agingNodes.delete(node);
      continue;
    }
    const next = String(text() ?? "");
    if (node.textContent !== next) node.textContent = next;
  }
  if (!agingNodes.size) stopAgingTimer();
  return agingNodes.size;
}

/** Text that says how long ago something was: it is written again every half minute while it is on the page. */
export function agingText(node, text) {
  if (!node) return node;
  if (typeof text !== "function") {
    agingNodes.delete(node);
    if (!agingNodes.size) stopAgingTimer();
    return node;
  }
  const next = String(text() ?? "");
  if (node.textContent !== next) node.textContent = next;
  agingNodes.set(node, text);
  if (!agingTimer) agingTimer = setInterval(renewAgingText, 30_000);
  return node;
}

export function announce(message) {
  const region = $("live-announcer");
  if (!region || !message) return;
  region.textContent = "";
  window.requestAnimationFrame(() => {
    region.textContent = String(message);
  });
}

export function formatSize(bytes) {
  if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes < 0) return "";
  if (bytes === 0) return "0 B";
  const gb = 1_000_000_000;
  const mb = 1_000_000;
  const kb = 1_000;
  if (bytes >= gb) return (bytes / gb).toFixed(1) + " GB";
  if (bytes >= mb) return (bytes / mb).toFixed(1) + " MB";
  if (bytes >= kb) return (bytes / kb).toFixed(1) + " KB";
  return Math.round(bytes) + " B";
}

export function formatDownloadSize(bytes) {
  if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes <= 0) {
    return "Nothing to download";
  }
  return formatSize(bytes) + " download";
}

export function formatDuration(seconds) {
  if (typeof seconds !== "number" || !Number.isFinite(seconds) || seconds < 0) return "";
  const total = Math.round(seconds);
  if (total < 60) return total + "s";
  const mins = Math.floor(total / 60);
  const secs = total % 60;
  if (mins < 60) return secs > 0 ? mins + "m " + secs + "s" : mins + "m";
  const hrs = Math.floor(mins / 60);
  const remMins = mins % 60;
  return remMins > 0 ? hrs + "h " + remMins + "m" : hrs + "h";
}

function isSameLocalDay(a, b) {
  return (
    a.getFullYear() === b.getFullYear() &&
    a.getMonth() === b.getMonth() &&
    a.getDate() === b.getDate()
  );
}

function formatLocalTime(date, locale) {
  try {
    return new Intl.DateTimeFormat(locale, {
      hour: "2-digit",
      minute: "2-digit",
    }).format(date);
  } catch (_err) {
    return date.toTimeString().slice(0, 5);
  }
}

function formatLocalShortDate(date, now, locale) {
  const sameYear = date.getFullYear() === now.getFullYear();
  const opts = sameYear
    ? { month: "short", day: "numeric" }
    : { month: "short", day: "numeric", year: "numeric" };
  try {
    return new Intl.DateTimeFormat(locale, opts).format(date);
  } catch (_err) {
    return date.toISOString().slice(0, 10);
  }
}

export function formatDateTime(isoOrMs, nowMs = Date.now(), locale = undefined) {
  if (isoOrMs === undefined || isoOrMs === null || isoOrMs === "") return "";
  const ts = typeof isoOrMs === "number" ? isoOrMs : Date.parse(String(isoOrMs));
  if (!Number.isFinite(ts)) return "";
  const nowVal = typeof nowMs === "number" && Number.isFinite(nowMs) ? nowMs : Date.now();
  const diffMs = nowVal - ts;
  const date = new Date(ts);
  const now = new Date(nowVal);

  if (diffMs >= 0) {
    const diffSec = Math.floor(diffMs / 1000);
    if (diffSec < 60) return "Just now";
    if (diffSec < 3600) {
      const mins = Math.floor(diffSec / 60);
      return mins + " min ago";
    }
    if (isSameLocalDay(date, now)) {
      return "Today " + formatLocalTime(date, locale);
    }
    const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
    if (isSameLocalDay(date, yesterday)) {
      return "Yesterday " + formatLocalTime(date, locale);
    }
  }

  return formatLocalShortDate(date, now, locale);
}

// A time in the future: "today 08:00", "tomorrow 08:00", "Monday 08:00", or a date.
export function formatNextTime(iso, nowMs = Date.now(), locale = undefined) {
  const date = new Date(iso);
  if (!Number.isFinite(date.getTime())) return "";
  const now = new Date(nowMs);
  const days = Math.round((new Date(date.getFullYear(), date.getMonth(), date.getDate())
    - new Date(now.getFullYear(), now.getMonth(), now.getDate())) / 86400000);
  const day = days === 0 ? "today" : days === 1 ? "tomorrow"
    : days > 1 && days < 7 ? date.toLocaleDateString(locale, { weekday: "long" })
    : formatLocalShortDate(date, now, locale);
  return day + " " + formatLocalTime(date, locale);
}

export function formatRelativeTime(isoOrMs, nowMs = Date.now(), locale = undefined) {
  return formatDateTime(isoOrMs, nowMs, locale);
}

export function formatClockTime(isoOrMs) {
  const ts = typeof isoOrMs === "number" ? isoOrMs : Date.parse(isoOrMs || "");
  if (!Number.isFinite(ts)) return "";
  try {
    return new Intl.DateTimeFormat(undefined, {
      dateStyle: "medium",
      timeStyle: "short",
    }).format(new Date(ts));
  } catch (_err) {
    return new Date(ts).toISOString();
  }
}

export function prefersReducedMotion() {
  try {
    return Boolean(
      typeof window !== "undefined" &&
        window.matchMedia &&
        window.matchMedia("(prefers-reduced-motion: reduce)").matches,
    );
  } catch (_err) {
    return false;
  }
}

export function isHeldBack(run) {
  return Boolean(run && (run.status === "blocked" || run.state_label === "Held back"));
}

// Older hosts grouped queued jobs with running ones and every pause with a reply request.
export const runQueued = r => r?.state === "running" && r.status === "queued";
export const runPaused = r => r?.state === "waiting" && r.status === "paused";
export const runGuardReview = r => r?.state === "waiting" &&
  r.status === "awaiting_approval" && (r.stage?.id === "guardrails" || r.needs?.separate_review === true);

export function runWantsReply(run) {
  if (!run || run.state !== "waiting" || isHeldBack(run) || runGuardReview(run)) return false;
  if ("reply_available" in run && run.reply_available !== true) return false;
  if (run.status) return ["needs_input", "awaiting_approval"].includes(run.status);
  // A legacy waiting state needs a plan or an explicit request before offering a reply.
  return Boolean(run.plan?.text?.trim?.() || ["approval", "input"].includes(run.needs?.kind));
}

export function runStageState(run, state) {
  if (state !== "running" && state !== "waiting") return state;
  if (runQueued(run)) return "queued";
  if (runPaused(run)) return "paused";
  return state;
}

export function runStateLabel(run) {
  if (!run) return "Unknown";
  if (isHeldBack(run)) return "Held back";
  if (runQueued(run)) return "Queued";
  if (runPaused(run)) return "Paused";
  if (run.state === "waiting" && !runWantsReply(run) && !runGuardReview(run)) return "Waiting";
  if (run.state_label) return run.state_label;
  switch (run.state) {
    case "running":
      return "Running";
    case "waiting":
      return "Waiting for you";
    case "done":
      return "Finished";
    case "failed":
      return "Failed";
    case "stopped":
      return "Stopped";
    default:
      return "Unknown";
  }
}

export function runMarkState(run) {
  if (!run || runQueued(run)) return "idle";
  if (isHeldBack(run)) return "warn";
  switch (run.state) {
    case "running":
      return run.live && run.live.stalled ? "warn" : "busy";
    case "waiting":
      return "warn";
    case "done":
      return "ok";
    case "failed":
      return "down";
    case "stopped":
      return "idle";
    default:
      return "idle";
  }
}

export function runChipKind(run) {
  if (!run || runQueued(run)) return "";
  if (isHeldBack(run)) return "warn";
  switch (run.state) {
    case "running":
      return run.live && run.live.stalled ? "warn" : "accent";
    case "waiting":
      return "warn";
    case "done":
      return "ok";
    case "failed":
      return "danger";
    default:
      return "";
  }
}

export function needsAttention(run) {
  if (!run || runQueued(run)) return false;
  if (run.state === "waiting") return true;
  if (isHeldBack(run)) return true;
  if (run.state === "failed") return true;
  if (run.state === "running" && run.live && run.live.stalled) return true;
  return false;
}

export function heldBackReason(run) {
  if (!run || !isHeldBack(run)) return "";
  if (Array.isArray(run.timeline)) {
    const failedStage = run.timeline.find((s) => s.state === "failed" && s.detail);
    if (failedStage && failedStage.detail) return failedStage.detail;
    const guard = run.timeline.find((s) => s.id === "guardrails" && s.detail);
    if (guard && guard.detail) return guard.detail;
  }
  if (run.needs && run.needs.summary) return run.needs.summary;
  if (run.verification && run.verification.detail) return run.verification.detail;
  return "Safety checks held this run back before it finished.";
}

export function currentActivity(run) {
  if (!run) return "";
  if (runQueued(run)) return "Waiting to start.";
  if (runPaused(run)) return "Check the computer running Eva for details.";
  if (runGuardReview(run)) return "Review the safety approval separately. On the computer running Eva, use wb inbox to see the finding.";
  if (run.state === "running") {
    if (run.live && run.live.line) {
      return run.live.stalled ? "Quiet for a while: " + run.live.line : run.live.line;
    }
    if (run.stage && run.stage.title) return run.stage.title;
    return "Working";
  }
  if (run.state === "waiting") {
    if (run.reply_available === false) return "There is no reply available here. Review this run on the host.";
    if (!runWantsReply(run)) return "No request for you was reported.";
    if (run.needs && run.needs.summary) return run.needs.summary;
    return "Waiting for your approval or reply.";
  }
  if (isHeldBack(run)) {
    return heldBackReason(run);
  }
  if (run.state === "failed") {
    if (Array.isArray(run.timeline)) {
      const failedStage = run.timeline.find((s) => s.state === "failed" && s.detail);
      if (failedStage && failedStage.detail) return failedStage.detail;
    }
    return "Stopped with an error.";
  }
  if (run.state === "done") {
    if (run.verification && run.verification.label) return run.verification.label;
    return "Finished.";
  }
  if (run.state === "stopped") {
    return "Stopped before finishing.";
  }
  return "";
}

export function shortRunTitle(raw, maxLen = 80) {
  const clean = String(raw || "").replace(/\s+/g, " ").trim();
  if (!clean) return "Untitled run";
  const sentenceMatch = clean.match(/^(.+?[.!?])(?:\s|$)/);
  const first = sentenceMatch ? sentenceMatch[1].trim() : clean;
  if (first.length <= maxLen) return first;
  const limit = Math.max(10, maxLen - 1);
  const slice = first.slice(0, limit);
  const lastSpace = slice.lastIndexOf(" ");
  const cut = lastSpace >= Math.floor(limit * 0.4) ? slice.slice(0, lastSpace) : slice;
  return cut.replace(/[,;:\-–—]+$/, "").trim() + "…";
}

export function friendlyWorkerName(raw) {
  const clean = String(raw || "").trim();
  if (!clean) return "";
  const lower = clean.toLowerCase();
  if (lower === "omp") return "OMP";
  if (lower === "agy" || lower.startsWith("agy/")) {
    return "Antigravity";
  }
  if (lower.startsWith("vertex/")) {
    const model = clean.slice(7).trim();
    return model ? "Vertex AI · " + model : "Vertex AI";
  }
  if (lower.startsWith("codex")) {
    return "Codex";
  }
  if (lower.startsWith("claude")) {
    return "Claude Code";
  }
  const acp = {
    copilot: "GitHub Copilot",
    grok: "Grok Build",
    cursor: "Cursor",
    kimi: "Kimi Code",
    qwen: "Qwen Code",
    opencode: "OpenCode",
    goose: "Goose",
    gemini: "Gemini CLI",
  };
  if (Object.hasOwn(acp, lower)) return acp[lower];
  return clean;
}
