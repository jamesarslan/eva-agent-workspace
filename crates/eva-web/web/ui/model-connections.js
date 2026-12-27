// Named API accounts are independent of the agent's usual model and permissions.
import { el } from "./dom.js";

export function formatOmpProviderLabel(raw) {
  const key = String(raw || "").trim().toLowerCase();
  const known = {
    "google-vertex": "Google Vertex",
    google: "Google",
    anthropic: "Anthropic",
    "openai-codex": "OpenAI Codex",
    openai: "OpenAI",
    openrouter: "OpenRouter",
    deepseek: "DeepSeek",
    xai: "xAI",
    "github-copilot": "GitHub Copilot",
    local: "Local",
    ollama: "Ollama",
    "lm-studio": "LM Studio",
  };
  if (known[key]) return known[key];
  return key
    .split(/[-_]+/)
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(" ") || "OMP";
}

// A model ID can contain a vendor path. Display names can contain ratios or
// units such as "tok/s". Only split a path when the value actually looks like one.
export function shortModelDisplay(raw) {
  const text = String(raw || "").trim();
  if (/\s/.test(text)) return text.replace(/\s+\([^()]{18,}\)$/, "");
  const id = text.replace(/@default$/, "");
  return id.slice(id.lastIndexOf("/") + 1) || id;
}

// Keep provider paths in the searchable value even when the control has room
// for only the model's short name. The OMP catalog determines availability.
export function ompModelOptions(models, shortLabel, seen = new Set()) {
  const options = [];
  for (const model of models) {
    const value = model.selector;
    if (seen.has(value)) continue;
    seen.add(value);
    const id = value.slice(value.indexOf("/") + 1);
    const label = model.name || model.model || id;
    options.push({
      value, label, shortLabel: shortLabel(label),
      group: formatOmpProviderLabel(value.split("/")[0]),
      subtitle: label === id ? "" : id,
    });
  }
  return options.sort((a, b) => a.group.localeCompare(b.group) || a.label.localeCompare(b.label));
}

// A sign-in names the installed agent. Never treat a duplicate identifier as
// a usable account, even if the labels or agents disagree.
export const hasSignIns = (report) => Array.isArray(report?.vendor_profiles);
export const piSubscriptions = {
  "openai-codex": "ChatGPT",
  xai: "Grok",
  "kimi-coding": "Kimi Code",
};
export const namedPiProfile = (row) => row.agent === "pi" && row.existing === false &&
  typeof row.provider === "string" && Object.hasOwn(piSubscriptions, row.provider);
export const usesSignIns = (agent) => ["codex", "claude", "omp", "freehand"].includes(agent);
export const checkedSignIn = (row) => row?.installed === true && row.ready === true && row.state === "ready";
// Account status and permission to use this agent in Chat are independent.
export const chatSignIn = (row) => checkedSignIn(row) &&
  (row.agent === "pi" ? row.chat_allowed === true && typeof row.model === "string" && Boolean(row.model.trim())
    : row.chat_allowed === true || (!("chat_allowed" in row) && row.agent !== "freehand"));

export function signIns(report) {
  if (!hasSignIns(report)) return [];
  const found = new Map();
  for (const row of report.vendor_profiles) {
    if (typeof row?.id !== "string" || !/^vp_[a-f0-9]{32}$/.test(row.id)) continue;
    if (found.has(row.id) || !(usesSignIns(row.agent) || namedPiProfile(row)) ||
        typeof row.label !== "string" || !row.label.trim()) {
      found.set(row.id, null);
    } else {
      found.set(row.id, row);
    }
  }
  return [...found.values()].filter(Boolean);
}

// A sign-in that Eva Native uses itself: a saved one, or the one that the vendor's own program has.
// That one is named after the program. Eva asks the program again before a message goes out.
export function nativeSignIn(report, id) {
  const saved = signIns(report).find(row => row.id === id);
  if (saved) return saved.native === true ? saved : null;
  const known = report?.agent_sign_in?.[id];
  if (known?.native !== true) return null;
  const out = known.sign_in === "signed_out" || known.installed !== true;
  return { id, agent: id, label: id === "codex" ? "ChatGPT plan" : id, installed: known.installed === true, ready: !out, state: out ? "signed_out" : "ready",
    existing: true, detail: out ? "This sign-in is not ready on the computer running Eva. Sign in there or choose another model." : "" };
}

export function hasModelConnections(report) {
  return Array.isArray(report?.model_connections) && Boolean(report.connection_support);
}

export function choiceName(row, choices) {
  if (!choices.some((other) => other.id !== row.id && other.label === row.label)) return row.label;
  return row.label + (row.shared ? " (" + row.model + ")" : row.managed ? " (Eva)" : " (CLI)");
}

export function connectionSummary(row) {
  const effort = row.shared && row.reasoning_effort && row.reasoning_effort !== "auto"
    ? row.reasoning_effort + " effort" : "";
  const model = row.model && row.model !== row.label && !row.billing?.includes(row.model) ? row.model : "";
  const account = row.shared && row.account_id && row.account_label ? "via " + row.account_label : "";
  return [account, row.billing, model, effort].filter(Boolean).join(" · ");
}

export function modelConnectionInfo(report, harness, id) {
  const available = hasModelConnections(report);
  const agent = harness === "omp" ? "OMP" : harness === "freehand" ? "FreeHand" : "";
  const support = agent && available && report.connection_support[harness];
  const choices = available ? report.model_connections.filter((row) => row?.id && typeof row.id === "string") : [];
  const row = id && choices.find((item) => item.id === id);
  const supported = support?.supported === true;
  let reason = "";
  if (!available) reason = "Could not verify the saved connection. Refresh to try again.";
  else if (!agent) reason = "Choose OMP or FreeHand to use a named account.";
  else if (!supported) reason = support?.detail || "Named connections are unavailable for " + agent + " on this computer.";
  else if (id && !row) reason = "The saved connection is missing. Choose another account or Agent default.";
  else if (id && row.ready !== true) reason = row.detail || "This account needs attention in Models.";
  else if (!id && !choices.length) reason = "Add an API account in Models.";
  else if (!id && !choices.some((item) => item.ready === true)) reason = "Your accounts need attention in Models.";
  // A connection alone never grants tool access.
  const tools = id && agent
    ? (supported && support.detail || (harness === "omp"
      ? "OMP can read, write and edit local files. Select individual project tools when starting a supported Work session."
      : "FreeHand runs shell commands without asking. Eva plugins are unavailable.")) +
      (harness === "omp"
        ? " For GitHub, use Chat with Eva Native or share approved tools with OMP Chat."
        : " For GitHub, use Eva Native in Chat with the GitHub plugin enabled.")
    : "";
  return {
    tools,
    visible: Boolean(id || support),
    blocked: Boolean(id && reason),
    supported,
    detail: support?.detail,
    agent,
    reason,
    choices,
    row,
    label: row ? [choiceName(row, choices), connectionSummary(row)].filter(Boolean).join(" · ") :
      available ? "Missing connection" : "Unverified connection",
  };
}

export function manageAccountsLink(text = "Manage accounts") {
  return el("a", { class: "link", href: "#/models", text });
}

// Return separate nodes to fit both the compact Chat footer and the Work form.
export function modelConnectionPicker({ report, harness, value, chat = false, locked = false, conflict = "", onChange }) {
  const info = modelConnectionInfo(report, harness, value);
  if (!info.visible) return { ...info, select: null, hint: null };
  const id = chat ? "chat-model-connection" : "work-launch-connection";
  const select = el(
    "select",
    {
      id,
      title: "Model connection",
      class: chat ? "chat-composer-select" : "",
      disabled: locked || (!value && (!info.supported || !info.choices.length)),
      attrs: {
        "aria-label": "Model connection",
        "aria-describedby": id + "-hint",
        "aria-invalid": info.blocked || conflict ? "true" : null,
      },
      on: { change: (event) => onChange(event.target.value) },
    },
    el("option", { value: "", selected: !value, text: "Agent default" }),
    value && !info.row ? el("option", { value, selected: true, disabled: true, text: info.label }) : null,
    info.choices.map((row) => el("option", {
      value: row.id,
      selected: value === row.id,
      disabled: !info.supported || row.ready !== true,
      text: choiceName(row, info.choices) + (row.account_id && row.account_label ? " · " + row.account_label : "")
        + (row.ready === true ? "" : " (needs attention)"),
    })),
  );
  let note = info.reason;
  if (info.row) {
    const details = [info.agent, !chat && info.row.label, connectionSummary(info.row)].filter(Boolean).join(" · ");
    const action = note || conflict || (chat ? "New Work session. Chat history stays here." : "");
    note = [details + ".", action, !info.blocked && info.tools].filter(Boolean).join(" ");
  } else if (!note && !chat) {
    note = "Use " + info.agent + "’s own model and billing.";
  }
  const link = !info.choices.length && !value ? "Add account" : "Manage accounts";
  if (chat && !note) {
    select.removeAttribute("aria-describedby");
    return { ...info, select, hint: null };
  }
  const hint = el(
    "span",
    {
      class: "hint model-connection-hint" + (info.blocked || conflict ? " is-blocked" : ""),
      id: id + "-hint",
      attrs: { "aria-live": "polite" },
    },
    note ? note + " " : "",
    manageAccountsLink(link),
  );
  return { ...info, select, hint };
}

// A server must explicitly advertise direct Chat routing for this agent.
// Keep ambiguous IDs out even if one of the returned rows looks ready.
export function directChatAccounts(report, agent) {
  const rows = Array.isArray(report?.model_connections) ? report.model_connections : [];
  const found = new Map();
  for (const row of rows) {
    if (typeof row?.id !== "string" || !/^(?:shared:|mc_).+/.test(row.id)) continue;
    found.set(row.id, found.has(row.id) ? null : row);
  }
  const choices = [...found.values()].filter((row) =>
    typeof row?.label === "string" && row.label.trim() &&
    Array.isArray(row.chat_agents) && row.chat_agents.includes(agent));
  // An npm launcher can run OMP itself on Windows but cannot host the
  // isolated API route. Keep the saved identity visible and block sending.
  const support = agent === "omp" && report?.connection_support?.omp;
  if (support?.supported !== false) return choices;
  return choices.map(row => ({ ...row, ready: false,
    detail: support.detail || "This OMP installation cannot use a shared API account." }));
}

export function defaultChatAccount(report, agent) {
  // FreeHand API accounts belong to Work. Never reinterpret one as a
  // FreeHand Chat identity. A missing direct account still blocks sending.
  if (!["harness", "omp", "pi"].includes(agent)) return undefined;
  const defaults = report?.default_harnesses?.[agent === "harness" ? "eva" : agent];
  const rows = directChatAccounts(report, agent);
  const id = defaults?.connection_id || defaults?.model_connection;
  if (defaults) return id ? rows.find((row) => row.id === id) ||
    { id, label: "Unavailable API account", ready: false } : undefined;
  return report?.default_harnesses ? undefined : rows.find((row) => row.preferred);
}
