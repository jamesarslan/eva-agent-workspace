// One owner-controlled list for the service and the command line. Only request it
// when the dialog opens, so a change made at the terminal is visible on the next visit.
import { request } from "./api.js";
import { el } from "./dom.js";
import { libraryDialog, libraryField } from "./model-library.js";

const path = "/api/local/native-presets";
const button = (text, click, style = "") =>
  el("button", { type: "button", class: "btn sm " + style, text, on: { click } });
const hint = text => el("p", { class: "row-meta", text });
const laneName = ({ id, label }) => label && label !== id ? label + " · " + id : id;

export function openNativePresets(onSelection) {
  const ui = libraryDialog("Native presets");
  const scope = el("p", { text: "Native chats, work sessions, bots and routines share this default with the CLI. Pinned models stay in place." });
  const workers = hint("Eva can assign independent questions to read-only workers. By default they use the main model.");
  let data;

  function change(operation, message, focus) {
    return ui.run(async () => {
      const body = { revision: data.revision, change: operation };
      let result;
      try {
        result = await request(path, { method: "POST", redirect: "error", body });
      } catch (error) {
        if (ui.live() && error.code === "native_presets_changed") {
          ui.body.replaceChildren(scope);
          ui.actions.replaceChildren(button("Reload presets", load, "primary"));
        }
        throw error;
      }
      if (!ui.live()) return;
      data = result;
      show(focus);
      ui.status.textContent = message;
    });
  }

  function create(back) {
    const name = el("input", { type: "text", name: "name", required: true, maxLength: 128, placeholder: "daily-work", autocomplete: "off" });
    const picker = (role, prompt) => el("select", { name: role, required: role === "primary" },
      el("option", { value: "", text: prompt }),
      data.lanes.map(lane => el("option", { value: lane.id, text: laneName(lane) })));
    const main = picker("primary", "Choose a model");
    const worker = picker("worker", "Same as main");
    const form = el("form", { id: "native-preset-form", class: "stack" },
      libraryField("Preset name", name), libraryField("Main model", main), libraryField("Worker model", worker),
      hint("Saving leaves the default unchanged."));
    form.addEventListener("submit", event => {
      event.preventDefault();
      const preset = { name: name.value.trim(), primary: main.value };
      if (worker.value && worker.value !== main.value) preset.worker = worker.value;
      change({ action: "add", preset }, "Saved “" + preset.name + "”.", preset.name);
    });
    ui.status.textContent = "";
    ui.body.replaceChildren(scope, workers, form);
    ui.actions.replaceChildren(button("Cancel", () => back ? show(back) : ui.close(), "quiet"),
      el("button", { type: "submit", attrs: { form: form.id }, class: "btn sm primary", text: "Save preset" }));
    if (!ui.body.inert) name.focus();
  }

  function remove(name) {
    ui.status.textContent = "";
    ui.body.replaceChildren(el("p", { text: "Remove “" + name + "” from this computer? Its models will stay connected." }));
    const cancel = button("Cancel", () => show(name));
    ui.actions.replaceChildren(cancel, button("Remove preset", () => change({ action: "remove", name }, "Preset removed."), "danger"));
    cancel.focus();
  }

  function show(focus) {
    const { active, presets, lanes } = data;
    onSelection(presets.find(p => p.name === active) || null);
    if (!presets.length && lanes.length) return create();
    const current = el("strong", { text: "Default · " + (active || "Automatic") });
    ui.body.replaceChildren(scope, workers, current);
    ui.status.textContent = "";
    ui.actions.replaceChildren();
    if (!lanes.length) ui.body.append(hint("No compatible models are ready. Enable a Native model in eva.toml before saving a preset."));
    if (!presets.length) return;

    const picker = el("select", { name: "preset" }, presets.map(({ name }) => el("option", { value: name, text: name })));
    picker.value = focus || active || presets[0].name;
    const details = el("div", { class: "library-name" });
    ui.body.append(libraryField("Saved preset", picker), details);
    const review = () => {
      const { name, primary, worker } = presets.find(p => p.name === picker.value);
      const lookup = id => lanes.find(l => l.id === id);
      const label = id => lookup(id) ? laneName(lookup(id)) : id + " (unavailable)";
      details.replaceChildren(hint("Main · " + label(primary)),
        hint("Worker · " + (worker && worker !== primary ? label(worker) : "Same as main")));
      if (worker && worker !== primary) details.append(hint("The worker’s account receives its assigned task and the files it reads."));
      ui.status.textContent = "";
      ui.actions.replaceChildren();
      if (lanes.length) ui.actions.append(button("New preset", () => create(name)));
      if (name === active) {
        ui.actions.append(button("Clear default", () => change({ action: "clear" }, "Native will choose automatically.", name)));
      } else {
        ui.actions.append(button("Remove", () => remove(name), "quiet danger"));
        if (lookup(primary) && (!worker || lookup(worker))) ui.actions.append(button("Use as default",
          () => change({ action: "use", name }, "Default updated."), "primary"));
      }
    };
    picker.addEventListener("change", review);
    review();
  }

  const load = () => ui.run(async () => {
    try {
      const result = await request(path);
      if (!ui.live()) return;
      data = result;
      show();
    } catch (error) {
      if (ui.live()) ui.actions.replaceChildren(button("Try again", load));
      throw error;
    }
  });
  ui.show();
  load();
}
