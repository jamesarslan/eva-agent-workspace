// The model a chat uses now, as a person would name it: "Gemini 4 Neon · Medium".
// The saved choice is a short code such as `thinking:medium`. That code never reaches the page.
import { catalogChoices, engineLabel } from "./agent-model.js";
import { effortLabel, hostSignIn, modelName, splitCliModel } from "./chat-model-picker.js";
import { directChatAccounts, signIns } from "./model-connections.js";

const named = (model, effort) => [modelName(model), effort && effortLabel(effort)].filter(Boolean).join(" · ");

// `lane:<id>`, `lane:<id>:<effort>` or `thinking:<effort>`. An ID can hold a colon itself.
function nativeName(report, selector) {
  const models = catalogChoices(report).filter(c => c.model.engine === "harness" && c.item.kind === "lane");
  const chosen = models.find(c => selector === c.model.model || c.levels.some(level => selector === c.model.model + ":" + level));
  if (!chosen && selector.startsWith("lane:")) return models.length ? "Model unavailable" : "Checking model…";
  const ready = models.filter(c => c.ready);
  const automatic = report?.active_native_preset;
  const used = chosen || (automatic ? ready.find(c => c.model.model === "lane:" + automatic.primary)
    : ready.find(c => c.item.is_chat_default) || ready.find(c => c.model.model === "lane:" + report.native_first) || ready[0]);
  if (automatic && !used) return "Model unavailable";
  if (!used) return "";
  const asked = chosen ? selector.slice(chosen.model.model.length + 1) : splitCliModel(selector).effort;
  return named(used.item.model || used.item.model_label, used.levels.includes(asked) ? asked : used.item.default_thinking);
}

/** `selector` is the chat's saved choice, `profile` its account. Empty when Eva cannot tell. */
export function chatModelName(report, { agent, profile = "", selector = "" }) {
  const { model, effort } = splitCliModel(selector);
  if (profile) {
    const account = directChatAccounts(report, agent).find(row => row.id === profile) || signIns(report).find(row => row.id === profile);
    const saved = account?.default_thinking ?? (account?.reasoning_effort === "auto" ? "" : account?.reasoning_effort);
    return account ? named(model || account.model || account.label, effort || saved) : "";
  }
  if (agent === "harness") return nativeName(report, selector);
  if (!model && !effort) return engineLabel(agent) + " default";
  const known = hostSignIn(report, agent)?.models.find(row => row.id === model);
  return known ? [known.label, effort && effortLabel(effort)].filter(Boolean).join(" · ") : named(model || engineLabel(agent) + " default", effort);
}
