// The model button of the message box: what the next message uses, in the words of the model menu.
import { CLI_MODEL_AGENTS, hostSignIn, modelAndLevel, modelName, nativePresetDetail, splitCliModel } from "./chat-model-picker.js";
import { modelMenu } from "./model-menu.js";
import { menuView, ompChatDefault, withLevel } from "./model-store.js";

// A chat that names no model gets the saved default, when that is for the same program and account.
// Eva Native finds its default sign-in without the chat naming it.
function value(engine, profile, selector) {
  const saved = selector ? null : menuView()?.current?.chat;
  const own = !profile && /^(?:codex|vp_)/.test(saved?.route?.profile || "");
  return saved?.account && saved.route?.engine === engine && (own || (saved.route.profile || "") === profile)
    ? { account: saved.account, model: saved.model, effort: saved.effort }
    : { engine, profile, model: selector };
}

const laneName = (lane) => modelName(lane.model || lane.label || lane.id);

/**
 * `selector` is the model and level of the next message, empty for the default of `engine` and
 * `profile`. `lanes` are Eva's own models that answer now, `first` the one Eva takes first.
 * `omp`: { model, level, presets }. `account`: the saved API account, `signIn`: the sign-in.
 * `workOnly` are the accounts that only Work can use, `connection` the one that is chosen now.
 */
export function chatModelButton({ engine, profile, selector, agent, lanes, first, omp, account, signIn, report, connection, workOnly = [], ...rest }) {
  const extra = [];
  const pick = (model) => () => rest.onPick({ chat: { engine, profile: "", model } });
  let model = selector, fallback = { name: "" };
  const { model: base, effort: level } = splitCliModel(selector);
  const effort = level || (!selector && value(engine, profile, "").effort) || "";
  if (engine === "harness" && !profile) {
    const lane = base ? lanes.find(l => "lane:" + l.id === base) : first;
    fallback = lane ? { name: laneName(lane), title: lane.model || lane.id, effort, default_effort: lane.default_thinking || lane.own_thinking,
      own_effort: !lane.default_thinking, efforts: lane.thinking_levels }
      : { name: base ? "Model unavailable" : "" };
    const preset = !connection && report?.active_native_preset;
    if (preset) {
      const detail = nativePresetDetail(preset);
      extra.push({
        name: "Native preset · " + preset.name, detail, active: !base, onPick: pick(""),
        shown: { ...fallback, name: (first ? laneName(first) : "Model unavailable") + " · " + preset.name, title: detail },
        uses: { engine, profile: "", model: "lane:" + preset.primary }, onLevel: name => pick(name && "thinking:" + name)(),
      });
    } else if (first && lanes.length > 1) extra.push({
      name: "Automatic", detail: laneName(first) + " answers. If it cannot, the next one takes over.", active: !base, shown: fallback, onPick: pick(""),
      // Another level keeps the order.
      uses: { engine, profile: "", model: "lane:" + first.id }, onLevel: (name) => pick(name && "thinking:" + name)(),
    });
    else if (first && !base) model = "lane:" + first.id + (effort ? ":" + effort : "");
  } else if (engine === "omp" && !profile) {
    const usual = ompChatDefault(report) || omp;
    fallback = { name: modelName(base || usual.model) || "OMP default", title: base || usual.model, effort: base ? effort : usual.level };
    if (!base && usual.model) model = withLevel(usual.model, usual.level);
    const override = usual.model !== omp.model || usual.level !== omp.level;
    if ((base || override) && omp.model) extra.push({ name: "OMP default", detail: modelAndLevel(omp.model),
      onPick: pick(override ? withLevel(omp.model, omp.level) : "") });
    for (const preset of omp.presets) {
      if (preset.name.toLowerCase() === "default" || preset.ready === false) continue;
      extra.push({ name: preset.name, detail: [modelAndLevel(preset.model), "OMP preset"].filter(Boolean).join(" · "),
        active: base === preset.name, onPick: pick(preset.name) });
    }
  } else if (account) {
    fallback = { name: modelName(account.model || account.label), title: account.model, effort: effort || account.default_thinking };
  } else if (CLI_MODEL_AGENTS.includes(engine)) {
    const known = profile ? [] : hostSignIn(report, engine)?.models || [];
    const chosen = known.find(m => m.id === base);
    fallback = { name: chosen?.label || modelName(base || signIn?.model) || agent + " default", title: base || signIn?.model,
      effort: effort || chosen?.default_effort };
  } else {
    fallback = { name: modelName(signIn?.model) || signIn?.label || agent, title: signIn?.model, effort };
  }
  for (const row of workOnly) extra.push({ ...row, detail: "Only for Work. Opens your draft there." });
  if (connection) {
    if (!extra.some(row => row.active)) extra.push({ name: connection.name, active: true, onPick() {} });
    model = "";
  }
  const button = modelMenu({ id: "chat-model-picker", place: "chat", value: value(engine, profile, model), fallback, extra, levels: true, thisChat: true, ...rest });
  Object.assign(button.dataset, { agent: engine, account: connection?.id || profile });
  return button;
}
