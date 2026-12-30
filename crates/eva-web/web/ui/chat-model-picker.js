// The names of models and effort levels, and the text `model:level` that a message carries.
import { shortModelDisplay } from "./model-connections.js";

export const ACP_ENGINE_LABELS = {
  copilot: "GitHub Copilot",
  grok: "Grok Build",
  cursor: "Cursor",
  kimi: "Kimi Code",
  qwen: "Qwen Code",
  opencode: "OpenCode",
  goose: "Goose",
  gemini: "Gemini CLI",
};
export const CLI_MODEL_AGENTS = ["codex", "claude", "agy", ...Object.keys(ACP_ENGINE_LABELS)];

const EFFORTS = {
  off: ["Off", "No extra thinking"],
  minimal: ["Minimal", "Almost no thinking"],
  low: ["Low", "Fastest"],
  medium: ["Medium", "Balanced"],
  high: ["High", "Slower, more careful"],
  xhigh: ["Extra high", "For hard problems"],
  max: ["Max", "The most thinking, slowest"],
};
const LEVELS = Object.keys(EFFORTS);
// Only a model on your own server has this choice. It leaves the level up to the model.
EFFORTS.default = ["Model’s own", "Eva asks for no level"];

export function effortLabel(level) {
  const key = String(level || "").trim().toLowerCase();
  if (!key) return "Default";
  return EFFORTS[key]?.[0] || key.charAt(0).toUpperCase() + key.slice(1);
}

export const effortText = (level) => EFFORTS[level]?.[1] || "";

// "gemini-4-neon" is an ID, "Gemini 4 Neon" is a name. A label that already has spaces is kept.
export function modelName(raw) {
  const short = shortModelDisplay(raw);
  if (!short || /\s/.test(short)) return short;
  return short.replace(/(\d)-(?=\d(?!\d))/g, "$1.").split(/[-_]+/).filter(Boolean)
    .map(part => /^(gpt|glm|oss)|^\d+b$/i.test(part) ? part.toUpperCase() : part.charAt(0).toUpperCase() + part.slice(1))
    .join(" ").replace(/^GPT /, "GPT-");
}

// `model`, `model:effort` or `thinking:effort`, the same form the daemon reads.
export function splitCliModel(raw) {
  const value = String(raw || "").trim();
  const at = value.lastIndexOf(":");
  const effort = at > 0 ? value.slice(at + 1) : "";
  const model = value.slice(0, at);
  const own = effort === "default" && (model === "thinking" || model.startsWith("lane:"));
  if (!own && !LEVELS.includes(effort)) return { model: value, effort: "" };
  return { model: model === "thinking" ? "" : model, effort };
}

// A Native preset changes the models behind Automatic. Never send its name as a lane.
export function nativePresetDetail(preset) {
  return "Main " + preset.primary + " · Worker " + (preset.worker || preset.primary) +
    Object.entries(preset.routes || {}).map(([key,id]) => " · " + key + " " + id).join("");
}

// The name of a model with the level that is a part of its text.
export function modelAndLevel(raw) {
  const { model, effort } = splitCliModel(raw);
  return [modelName(model), effort && effortLabel(effort)].filter(Boolean).join(" · ");
}

export function joinCliModel(model, effort) {
  return model && effort ? model + ":" + effort : effort ? "thinking:" + effort : model || "";
}

// Without a chosen model, offer only what every model of the agent accepts.
export function cliEfforts(models, id) {
  if (id) return models.find(m => m.id === id)?.efforts || [];
  return LEVELS.filter(level => models.length > 0 && models.every(m => m.efforts?.includes(level)));
}

const SIGN_IN_TEXT = {
  not_checked: "Sign-in not checked",
  signed_in: "Signed in on this computer",
  signed_out: "Not signed in",
  unclear: "Could not check the sign-in",
  missing: "Not installed",
};
export const signInText = (state) => SIGN_IN_TEXT[state] || "";

// What Eva last learned about an agent on its default route. Reading it never starts a check.
export function hostSignIn(report, agent) {
  const known = report?.agent_sign_in?.[agent];
  return typeof known?.sign_in === "string"
    ? { state: known.sign_in, at: known.checked_at ? known.checked_at * 1000 : 0, models: known.models || [] }
    : null;
}
