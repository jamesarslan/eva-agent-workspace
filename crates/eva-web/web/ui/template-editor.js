// An explicit save is the only way to store a prompt. Never use a filled-in answer as a default.
import { currentSessionRevision, deleteLocalTemplate, saveLocalTemplate } from "./api.js";
import { icon } from "./components.js";
import { announce, el } from "./dom.js";
import { guardSavedText } from "./secrets.js";
import { openDraft, takeDraft } from "./drafts.js";

let editor;
let unfinished;
export function closeTemplateEditor() {
  editor?.close();
  editor?.remove();
  editor = null;
  unfinished?.end();
}

function control(text, click, id, type = "btn") {
  return el("button", { id, type: "button", class: type, text, on: { click } });
}

export function editTemplate({ detail, duplicate, level, onChange, draft = null }) {
  if (editor || !onChange || (detail && !duplicate && !detail.editable)) return;
  const editing = detail && !duplicate;
  const draftKind = detail ? "template" : "template-new";
  const draftKey = detail ? (duplicate ? "copy " : "") + detail.id : "new";
  draft ||= takeDraft(draftKind, draftKey);
  const session = currentSessionRevision();
  const dialog = el("dialog", {
    id: "template-editor", class: "dialog template-dialog",
    attrs: { "aria-labelledby": "template-editor-title" },
  });
  const title = el("h2", { id: "template-editor-title", class: "dialog-title",
    text: editing ? "Edit template" : duplicate ? "Duplicate template" : "New template" });
  const name = el("input", {
    id: "template-name", type: "text", required: true, maxLength: 100, autocomplete: "off",
    placeholder: "Weekly handoff", value: duplicate ? ("Copy of " + detail.title).slice(0, 100) : detail?.title || "",
  });
  const category = el("select", { id: "template-category" },
    el("option", { value: "chat", text: "Chat" }),
    el("option", { value: "work", text: "Work" }),
    el("option", { value: "factory", text: "Build" }),
  );
  category.value = detail?.kind || "chat";
  const summary = el("input", {
    id: "template-summary", type: "text", maxLength: 240, autocomplete: "off",
    value: detail?.summary !== detail?.title ? detail?.summary : "",
  });
  const prompt = el("textarea", {
    id: "template-prompt", rows: 6, required: true, maxLength: 16384, autocomplete: "off",
    value: detail?.prompt || "", placeholder: "Write a handoff for {audience} using these notes.\n{notes}",
    attrs: { "aria-describedby": "template-question-hint" },
  });
  const guard = guardSavedText(name, summary, prompt);
  const label = (field, text) => el("label", { class: "field-label", htmlFor: field.id, text });
  const add = control("Add input", () => {
    const start = prompt.selectionStart;
    const end = prompt.selectionEnd;
    const selected = prompt.value.slice(start, end);
    const key = /^[a-z][a-z0-9_-]{0,63}$/i.test(selected) ? selected : "topic";
    const insertAt = selected === key ? start : end;
    prompt.setRangeText("{" + key + "}", insertAt, end, "end");
    prompt.setSelectionRange(insertAt + 1, insertAt + 1 + key.length);
    prompt.dispatchEvent(new Event("input", { bubbles: true }));
    prompt.focus();
  }, "template-add-input", "btn sm quiet");
  const description = el("details", { class: "template-description" },
    el("summary", { text: "Description (optional)" }),
    el("label", { htmlFor: summary.id, text: "Description", class: "sr-only" }), summary,
  );
  const error = el("p", { class: "field-error", hidden: true, attrs: { role: "alert" } });
  const submit = el("button", { type: "submit", class: "btn primary", id: "template-save",
    text: editing ? "Save changes" : "Save template" });
  let dirty = Boolean(draft);
  let busy = false;
  const current = () => editor === dialog && session === currentSessionRevision();
  const fields = el("div", { class: "dialog-body template-editor-fields" },
    el("div", { class: "template-name-row" },
      el("div", {}, label(name, "Name"), name),
      !detail && level !== "chat" ? el("div", {}, label(category, "Category"), category) : null,
    ),
    el("div", {},
      el("div", { class: "template-actions" }, label(prompt, "Prompt"), add),
      prompt,
      el("p", { id: "template-question-hint", class: "hint",
        text: "Use {topic} to ask for a different answer each time. Use {{topic}} for literal braces." }),
    ),
    description,
    guard.warning,
    el("p", { class: "hint", text: "Anyone with owner access to this Eva server can read saved templates." }),
  );
  const form = el("form", { id: "template-editor-form" }, fields,
    el("div", { class: "dialog-foot template-actions" },
      editing ? control("Delete", () => confirm(true), "template-delete", "btn quiet") : null,
      control("Cancel", cancel, "template-editor-cancel"), submit,
    ),
  );
  const question = el("div", { class: "dialog-body template-confirm", hidden: true });
  const close = el("button", {
    type: "button", class: "btn icon quiet", attrs: { "aria-label": "Close editor" }, on: { click: leave },
  }, icon("close"));

  function cancel() {
    if (busy) return;
    if (!question.hidden) return resume();
    if (dirty) return confirm(false);
    closeTemplateEditor();
  }
  function resume() {
    form.hidden = false;
    question.hidden = true;
    error.hidden = true;
    name.focus();
  }
  function confirm(remove) {
    if (busy) return;
    form.hidden = true;
    error.hidden = true;
    question.hidden = false;
    const back = control("Keep editing", resume, "template-keep");
    question.replaceChildren(
      el("p", { text: remove
        ? "Delete “" + detail.title + "” from this computer? This removes the saved template."
        : "Discard your unsaved changes?" }),
      el("div", { class: "template-actions" }, back,
        control(remove ? "Delete template" : "Discard", () => remove ? change(true) : closeTemplateEditor(),
          "template-confirm", "btn danger")),
    );
    back.focus();
  }
  async function change(remove) {
    if (!current() || busy) return;
    if (!remove && !guard.valid()) {
      if (guard.warning.hidden === false && summary.value) description.open = true;
      return;
    }
    busy = true;
    error.hidden = true;
    form.inert = true;
    question.inert = true;
    close.disabled = true;
    try {
      const result = await unfinished.submit(() => remove
        ? deleteLocalTemplate(detail.id, detail.revision)
        : saveLocalTemplate(editing ? detail.id : "", {
            title: name.value.trim(), kind: category.value, prompt: prompt.value, summary: summary.value.trim(),
            revision: detail?.revision, copy_from: duplicate ? detail.id : undefined,
          }));
      if (!current()) return;
      if (!result?.id) throw new Error("Eva could not confirm the change. Check the template list.");
      closeTemplateEditor();
      announce(remove ? "Template deleted." : "Template saved.");
      onChange(remove ? "" : result.id);
    } catch (reason) {
      if (!current() || reason.unauthorized) return;
      error.hidden = false;
      error.textContent = reason.message || "Could not change the template.";
    } finally {
      busy = false;
      form.inert = false;
      question.inert = false;
      close.disabled = false;
    }
  }
  form.addEventListener("input", () => { dirty = true; error.hidden = true; });
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    if (!form.hidden) change(false);
  });
  // Escape and the close button keep the draft. Cancel asks before it discards one.
  function leave() {
    if (busy) return;
    if (!question.hidden) return resume();
    unfinished.park();
    closeTemplateEditor();
  }
  dialog.addEventListener("cancel", (event) => { event.preventDefault(); leave(); });
  dialog.append(el("div", { class: "dialog-head" }, title, close), form, question, error);
  if (draft) {
    const typed = draft.data;
    [name.value, category.value, summary.value, prompt.value] = [typed.name, typed.category, typed.summary, typed.prompt];
    if (editing && typed.revision !== detail.revision) {
      error.hidden = false;
      error.textContent = "This template changed after you started. Saving replaces it with your version.";
    }
  }
  editor = dialog;
  document.body.append(dialog);
  dialog.showModal();
  unfinished = openDraft(draftKind, {
    key: draftKey, label: title.textContent, root: dialog, restored: Boolean(draft),
    snapshot: () => ({ name: name.value, category: category.value, summary: summary.value, prompt: prompt.value,
      duplicate: Boolean(duplicate), revision: detail?.revision || "" }),
  });
  name.focus();
  name.select();
}
