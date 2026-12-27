// The picker can only insert text into the exact composer that opened it.
import { currentSessionRevision, fetchLocalTemplate, fetchLocalTemplates, renderLocalTemplate } from "./api.js";
import { icon } from "./components.js";
import { announce, el } from "./dom.js";
import { detectSecrets } from "./secrets.js";
import { renderTemplates } from "./view-templates.js";

let picker;
// A Chat refresh can replace the textarea while its picker is open. Only
// registered replacements for the same draft may receive an insertion.
const scopes = new WeakMap();
export function closeTemplatePicker() {
  picker?.close();
  picker?.remove();
  picker = null;
}

export function templateQuery(text) {
  const clean = text.trim();
  if (/[\n\r]/.test(clean)) return null;
  if (clean === "/") return "";
  const match = clean.match(/^\/(?:templates?|mall|mallar)(?:\s+([^\n\r]*))?$/i);
  return match ? match[1] || "" : null;
}

export function handleTemplateCommand(input, destination) {
  if (!input || templateQuery(input.value) === null) return false;
  showPicker(input, destination);
  return true;
}

// The templates as they were read last, so that the list of the message box shows them at once.
let known = null;
/** The second list "Templates" of a message box. One press opens the template with its questions. */
export const templateList = (input, destination) => ({
  title: "Templates", empty: "No templates yet.",
  load: () => fetchLocalTemplates().then(({ templates }) => { known = templates || []; }),
  entries: () => known && known.map(t => ({ id: "template-" + t.id, text: t.title || t.id, line: t.summary || "",
    pick: () => showPicker(document.getElementById(input.id) || input, destination, t.id) })),
});

/** "/template" and Enter open the picker in a message box, where the list behind "+" holds the templates. */
export function templateCommand(input, destination, scope) {
  if (scope) scopes.set(input, scope);
  // Some task fields use Enter for a new line. A complete slash command can
  // open the picker there too, without invoking the enclosing form.
  input.addEventListener("keydown", event => {
    if (event.key !== "Enter" || event.isComposing || event.keyCode === 229 ||
        event.shiftKey || event.altKey || event.metaKey || event.ctrlKey) return;
    if (handleTemplateCommand(input, destination)) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  }, true);
  return input;
}

export function withTemplates(input, destination) {
  templateCommand(input, destination);
  const label = "Insert a template";
  const button = el("button", {
    id: input.id + "-templates", class: "btn icon sm quiet template-trigger", type: "button",
    attrs: { title: label + " (/template)", "aria-label": label, "aria-haspopup": "dialog" },
    on: { click: () => showPicker(input, destination) },
  }, icon("templates"));
  return el("div", { class: "template-composer" }, input, button);
}

function showPicker(input, destination, first = "") {
  if (picker || !input.isConnected || input.disabled || input.readOnly) return;
  const session = currentSessionRevision();
  const draft = input.value;
  const owner = scopes.get(input)?.();
  const query = templateQuery(draft);
  const append = query === null && draft.length > 0;
  const dialog = el("dialog", {
    class: "dialog template-dialog template-picker", id: "template-picker",
    attrs: { "aria-labelledby": "template-picker-title" },
  });
  const body = el("div", { class: "dialog-body" });
  picker = dialog;
  const current = () => picker === dialog && session === currentSessionRevision();
  const draw = () => { if (current()) renderTemplates(body, props); };
  let revision = 0;
  const props = {
    uiLevel: destination === "Chat" ? document.documentElement.dataset.level : "work",
    activeTab: "all",
    initialSearch: query && !detectSecrets(query).length && !query.includes(":L$$") ? query : "",
    onSelectTab(key) { props.activeTab = key; draw(); },
    onSelectTemplate: select,
    onRetry: load,
    onRetryDetail: select,
    onCloseDetail() { select(""); },
    onInputChange(name, value) {
      props.inputValues = { ...props.inputValues, [name]: value };
      props.rendered = null;
      props.renderError = "";
    },
    onSubmitRender: preview,
    insertLabel: append ? "Append to draft" : "Insert in " + destination,
    onInsert(text) {
      if (!current() || !text || text !== props.rendered?.rendered) return;
      const target = owner === undefined ? input : document.getElementById(input.id);
      if (!target?.isConnected || target.disabled || target.readOnly || target.value !== draft ||
          scopes.get(target)?.() !== owner) {
        props.renderError = "This draft changed. Close Templates and reopen it in the current draft.";
        draw();
        return;
      }
      closeTemplatePicker();
      target.value = append ? draft + "\n\n" + text : text;
      target.dispatchEvent(new Event("input", { bubbles: true }));
      target.focus();
      target.setSelectionRange(target.value.length, target.value.length);
      announce("Template added to the draft.");
    },
  };
  async function load() {
    props.loading = true;
    props.error = "";
    draw();
    try {
      props.data = await fetchLocalTemplates();
    } catch (error) {
      props.error = error.message || "Could not load templates.";
    }
    props.loading = false;
    draw();
    if (first && !props.error) return select(first);
    if (current()) body.querySelector("#templates-search")?.focus();
  }
  async function select(id) {
    const turn = ++revision;
    Object.assign(props, {
      selectedId: id, detail: null, detailError: "", rendered: null, renderError: "", rendering: false, inputValues: {},
    });
    draw();
    if (!id) return;
    try {
      const t = await fetchLocalTemplate(id);
      if (!current() || turn !== revision) return;
      props.detail = t;
      props.inputValues = Object.fromEntries(t.inputs.map(b => [b.name, b.default ?? ""]));
    } catch (error) {
      if (turn !== revision) return;
      props.detailError = error.message || "Could not open this template.";
    }
    draw();
  }
  async function preview(id) {
    if (!current() || props.rendering || props.selectedId !== id) return;
    const turn = revision;
    const answers = props.inputValues;
    props.rendering = true;
    props.renderError = "";
    draw();
    try {
      const rendered = await renderLocalTemplate(id, answers, props.detail.revision);
      if (turn === revision && answers === props.inputValues) props.rendered = rendered;
    } catch (error) {
      if (turn === revision && answers === props.inputValues) props.renderError = error.message || "Check the answers and try again.";
    }
    if (turn === revision) {
      props.rendering = false;
      draw();
    }
  }
  const close = el("button", {
    type: "button", class: "btn icon quiet", attrs: { "aria-label": "Close templates" },
    on: { click: closeTemplatePicker },
  }, icon("close"));
  dialog.append(el("div", { class: "dialog-head" },
    el("h2", { id: "template-picker-title", class: "dialog-title", text: "Templates" }), close), body);
  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    if (props.selectedId) select("");
    else closeTemplatePicker();
  });
  document.body.append(dialog);
  dialog.showModal();
  load();
}
