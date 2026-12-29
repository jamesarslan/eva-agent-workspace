// The model button of Work: what a session starts with, in the words of the model menu.
import { joinCliModel, modelAndLevel, modelName } from "./chat-model-picker.js";
import { withLevel } from "./model-store.js";

/**
 * What the menu shows for the choices of the launcher. `primary` replaces the main model of an OMP
 * preset, `omp` is OMP's own default, `presets` the ready presets of the agent, `account` the row of
 * a pinned account. `onPreset` gets the name of a preset that the person takes from the menu.
 */
export function workModelView({ harness, label, preset, connection, primary, effort, cliModel, omp, base, presets, account, onPreset, native, localUsesPreset }) {
  const own = presets.find(p => p.name === preset);
  const chosen = joinCliModel(cliModel.model, cliModel.effort);
  const value = { harness, model_connection: connection, preset, agent_model: "" };
  const extra = [];
  // A saved model that is gone has no name any more. The menu then asks for another one.
  const named = own?.label || (preset.startsWith("lane:") ? "" : preset);
  let fallback = { name: modelName(own?.model) || named, title: own?.model, effort: effort || own?.thinking_level };
  if (harness === "omp" && !connection) {
    // The launcher already resolved any effort suffix and checked exact model IDs.
    const main = primary?.selector || base.model;
    const level = effort || (primary?.selector && primary.selector !== base.model ? "" : base.thinking) || "";
    value.preset = withLevel(main, level);
    fallback = { name: modelName(main) || own?.label || "OMP default", title: main, effort: level };
    for (const row of presets) {
      const usual = row.name === "default";
      extra.push({ name: usual ? "OMP default" : row.label || row.name,
        detail: [modelAndLevel(usual ? omp.model : row.model), usual ? "" : "OMP preset"].filter(Boolean).join(" · "),
        active: row.name === preset && !primary, shown: fallback, onPick: () => onPreset(row.name) });
    }
  } else if (harness === "eva" && !connection) {
    if (effort) value.agent_model = "thinking:" + effort;
    const auto = presets.find(p => p.name === "local");
    if (auto) {
      const use = native && localUsesPreset;
      extra.push({
        name: use ? auto.label + " · Messages only" : "Automatic",
        detail: use ? auto.detail : "The first model answers. If it cannot, the next one takes over.",
        active: preset === "local", onPick: () => onPreset("local"),
      });
    }
    if (native && preset === "agent-default" && own) {
      extra.push({ name: own.label, detail: own.detail, active: true, shown: { ...fallback, title: own.detail },
        onPick: () => onPreset("agent-default") });
    }
  } else {
    value.agent_model = chosen;
    if (connection) {
      const model = cliModel.model || account?.model || "";
      fallback = { name: modelName(model) || account?.label || label + " default", title: model, effort: cliModel.effort || account?.reasoning_effort };
    } else {
      fallback = { name: modelName(cliModel.model) || label + " default", title: cliModel.model, effort: cliModel.effort };
    }
  }
  return { value, fallback, extra };
}
