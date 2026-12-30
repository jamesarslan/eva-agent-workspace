// The model of a routine: the agent's usual ones, or one that alone may answer. Eva Native runs
// every routine, so the menu offers only what it can use itself.
import { el } from "./dom.js";
import { effortLabel } from "./chat-model-picker.js";
import { modelMenu } from "./model-menu.js";
import { findRow, loadMenu, menuView, rowName } from "./model-store.js";

const USUAL = "Default model";

// `lane:<id>` or `lane:<id>:<level>`, as Eva saves it, in the words of the menu.
function parts(saved) {
  const own = { harness: "eva", preset: saved, model_connection: "", agent_model: "" };
  const at = saved.lastIndexOf(":");
  if (findRow(own) || at <= "lane:".length) return own;
  return { ...own, preset: saved.slice(0, at), agent_model: "thinking:" + saved.slice(at + 1) };
}

// The model as text. It gets its proper name when the menu is there.
export function routineModelName(saved) {
  const name = el("span");
  const draw = () => {
    const found = findRow(parts(saved));
    name.textContent = found
      ? [rowName(found.row), found.effort && effortLabel(found.effort)].filter(Boolean).join(" · ")
      : saved.replace(/^lane:/, "");
  };
  draw();
  if (!menuView()) loadMenu().then(draw);
  return name;
}

export function routineModel({ value, disabled, onChange, compact = false }) {
  const hint = el("small", { class: "hint" });
  const view = () => ({
    value: value ? parts(value) : null,
    fallback: { name: value ? value.replace(/^lane:/, "") : USUAL },
    extra: [{ name: USUAL, detail: "The agent’s own model, or the default for chats", active: !value, onPick: () => set("") }],
  });
  function draw() {
    if (compact) {
      hint.textContent = value ? "Only this model can answer." : "Review the agent’s models before you schedule.";
      return;
    }
    hint.textContent = value
      ? "Only this model answers. If it is not available, the run fails and says so."
      : "The model of the agent answers. An agent without one takes the default for chats, and if that cannot, the next one takes over, as set in Models.";
  }
  function set(next) {
    value = next;
    trigger.update(view());
    draw();
    onChange(next);
  }
  const trigger = modelMenu({
    id: "routine-field-model", place: "work", wide: true, label: "Model", disabled, ...view(),
    allow: (account) => account.engine === "harness",
    onPick: ({ work, effort }) => set(work.preset + (effort ? ":" + effort : "")),
  });
  draw();
  return el("div", {}, trigger, hint);
}
