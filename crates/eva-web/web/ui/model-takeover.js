// "This model answers. If it cannot, the next one takes over." The list below the default model for
// chats. It reads and changes the same menu as the pickers, so the two never disagree.
import { icon } from "./components.js";
import { announce, el } from "./dom.js";
import { fill, modelMenu } from "./model-menu.js";
import { changeMenu, menuView, nextName as shown } from "./model-store.js";
import { takeoverQuestion } from "./takeover-question.js";

const button = (text, press, kind) => el("button", { type: "button", class: kind, text, on: { click: press } });

// Eva Native asks the models itself. Only then can it ask the next one.
const nativeAccounts = () => (menuView()?.accounts || []).filter(a => a.engine === "harness" && a.state === "ready" && a.models.length);

export function takeover(watch) {
  const list = el("ol", { class: "models-order", attrs: { "aria-label": "Models that take over, in order" } });
  const note = el("p", { class: "field-error", attrs: { role: "alert" } });
  const lead = el("span", {});
  const box = el("input", { type: "checkbox", id: "models-takeover-on", attrs: { role: "switch" }, on: {
    change: () => save({ on: box.checked }, box.checked ? "The next model takes over." : "No other model takes over.", "models-takeover-on"),
  } });
  const toggle = el("label", { class: "models-switch" }, lead, box, el("span", { class: "model-switch", attrs: { "aria-hidden": "true" } }));
  const alone = el("p", { class: "row-meta models-takeover-alone" });
  const question = el("div", { hidden: true });
  const add = modelMenu({
    id: "models-takeover-add", place: "chat", label: "Add a model that takes over",
    // The menu asks for an account alone when it does not know its models yet.
    allow: (account, row) => account.engine === "harness" && !(row && taken(account, row)),
    onPick: ({ account, model, name }) => send({ action: "add_next", account, model }, name + " takes over when the others cannot answer."),
  });
  add.update({ value: null, fallback: { name: "Add a model" } });
  const block = el("div", { id: "models-takeover", class: "models-takeover", hidden: true, attrs: { role: "group", "aria-label": "If the default model for chats does not answer" } },
    question, toggle, alone, list, note, add);
  let models = [], drawn = "", saving = false, waiting = null;

  const now = () => menuView()?.next;
  const taken = (account, row) => {
    const chat = menuView()?.current?.chat;
    return (chat?.account === account.id && chat.model === row.id) ||
      models.some(m => m.on && m.account === account.id && m.row === row.id);
  };

  async function send(action, done, focus = "") {
    if (saving) return;
    saving = true;
    note.textContent = "";
    try {
      await changeMenu(action);
      announce(done);
    } catch (error) {
      note.textContent = error?.message || "The change could not be saved.";
    }
    saving = false;
    drawn = "";
    if (!waiting) return paint(focus);
    const next = waiting;
    waiting = null;
    return save(next.change, next.done, next.focus);
  }

  // Quick presses count too: what comes while a change is being saved is sent right after it.
  function save(change, done, focus) {
    if (saving) waiting = { change: { ...waiting?.change, ...change }, done, focus };
    else send({ action: "next", ...change }, done, focus);
  }

  function move(id, to) {
    const from = models.findIndex(m => m.id === id);
    const next = [...models];
    const [model] = next.splice(from, 1);
    next.splice(Math.max(0, Math.min(to, next.length)), 0, model);
    if (next.every((m, i) => m.id === models[i].id)) return;
    models = next;
    draw(id);
    save({ order: next.map(m => m.id) }, shown(model) + " is now number " + (next.indexOf(model) + 1) + ".", id);
  }

  function leaveOut(model, out) {
    models = models.map(m => m.id === model.id ? { ...m, on: !out } : m);
    draw(model.id);
    const off = models.filter(m => !m.on && !m.off_in_file).map(m => m.id);
    save({ off }, shown(model) + ": " + words({ ...model, on: !out }).toLowerCase() + ".", model.id);
  }

  // A model of the settings file answers routines and notes too. An added one only takes over in chats.
  const words = (model) => model.added ? (model.on ? "Takes over" : "Does not take over") : model.on ? "Used everywhere" : "Not used anywhere";

  function line(model, index) {
    const name = shown(model);
    const usable = model.on && model.ready;
    const several = models.length > 1;
    const step = (to, way, text) => several && model.on && el("button", { type: "button", class: "btn sm quiet icon models-order-" + way, disabled: to < 0 || to >= models.length,
      title: text, attrs: { "aria-label": text + " · " + name }, on: { click: () => move(model.id, to) } }, icon("chevron"));
    const use = el("input", { type: "checkbox", checked: model.on, disabled: model.off_in_file, attrs: { role: "switch", "aria-label": words(model) + " · " + name },
      on: { change: () => leaveOut(model, !use.checked) } });
    const state = model.off_in_file ? "Switched off in the settings file" : model.on && !model.ready ? model.problem || "Not ready" : "";
    const item = el("li", { class: "models-order-row" + (usable ? "" : " is-off") + (several ? "" : " is-only"), draggable: several, tabindex: 0,
      attrs: { "data-order": model.id, "aria-label": (index + 1) + ". " + name, "aria-keyshortcuts": "Alt+ArrowUp Alt+ArrowDown" },
      on: {
        keydown: (event) => {
          if (!event.altKey || !["ArrowUp", "ArrowDown"].includes(event.key)) return;
          event.preventDefault();
          move(model.id, index + (event.key === "ArrowUp" ? -1 : 1));
        },
        dragstart: (event) => {
          event.dataTransfer.setData("text/plain", model.id);
          event.dataTransfer.effectAllowed = "move";
          list.dataset.dragging = model.id;
        },
        dragend: () => { delete list.dataset.dragging; },
        dragover: (event) => {
          if (!list.dataset.dragging) return;
          event.preventDefault();
          item.classList.add("is-target");
        },
        dragleave: () => item.classList.remove("is-target"),
        drop: (event) => {
          if (!list.dataset.dragging) return;
          event.preventDefault();
          move(list.dataset.dragging, index);
        },
      } },
    several && el("span", { class: "models-order-grip", title: "Drag to change the order", attrs: { "aria-hidden": "true" } }),
    el("span", { class: "row-main" }, el("span", { class: "row-title", text: name, title: model.model || model.id }),
      el("span", { class: "row-meta", text: [model.detail === name ? "" : model.detail, state].filter(Boolean).join(" · ") })),
    el("span", { class: "models-order-actions" },
      usable && model.account ? button("Make default", () => send(
        { action: "default", place: "chat", account: model.account, model: model.row, effort: model.effort },
        "New chats start with " + name + ".", "models-default-chat"), "btn sm") : null,
      !model.on && model.added ? button("Remove", () => save(
        { order: models.filter(m => m !== model).map(m => m.id) }, name + " is removed.", "models-takeover-add"), "btn sm quiet") : null,
      step(index - 1, "up", "Move up"), step(index + 1, "down", "Move down")),
    el("label", { class: "models-switch" }, el("span", { class: "models-switch-word", text: words(model) }), use,
      el("span", { class: "model-switch", attrs: { "aria-hidden": "true" } })));
    return item;
  }

  function draw(focus = "") {
    fill(list, models.map(line));
    if (focus) (document.getElementById(focus) || list.querySelector('[data-order="' + CSS.escape(focus) + '"]'))?.focus({ preventScroll: true });
  }

  function paint(focus = "") {
    const next = now();
    const others = nativeAccounts().length > 1;
    block.hidden = !next || (next.can ? !next.models.length && !others : !next.models.length);
    if (block.hidden || saving) return;
    const key = JSON.stringify([next, menuView().current?.chat]);
    if (key === drawn) return;
    drawn = key;
    models = next.models;
    const on = next.can && next.on;
    const asks = next.can ? takeoverQuestion(text => { note.textContent = text; }) : null;
    question.hidden = !asks;
    fill(question, asks);
    toggle.hidden = !next.can || Boolean(asks);
    lead.textContent = "If it does not answer, the next one takes over";
    box.checked = on;
    alone.hidden = on || Boolean(asks);
    alone.textContent = next.can ? "Only this model answers."
      : (menuView().accounts.find(a => a.id === menuView().current?.chat?.account)?.engine_label || "This program") +
        " answers by itself. Choose a model in Eva Native to use automatic backups.";
    list.hidden = !on || !models.length;
    add.hidden = !on || !others;
    draw(focus);
  }
  watch(() => paint());
  return block;
}
