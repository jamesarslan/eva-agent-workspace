// Core notes go into every chat that uses shared memory. The list lives apart
// from the memory locations, so changing one never reloads the other.
import { clear, el } from "./dom.js";
import { chip, notice } from "./components.js";
import { deleteCoreNote, fetchCoreNotes, saveCoreNote, undoCoreNote } from "./api.js";
import { detectSecrets } from "./secrets.js";

const TYPES = [["constraint","Rule"],["style","Reply style"],["preference","Preference"],["project","Project"],["status","Status"],["fact","Fact"]];
const typeName = (id) => TYPES.find(([key]) => key === id)?.[1] || "Fact";
// "" for a note that the person wrote themselves.
export const noteAuthor = (note) => ({ agent: "Saved by an agent", connected: "Saved by a connected agent" })[note.origin] || "";
const blank = () => ({ key: "", value: "", category: "preference", known: false });

export const newCoreNotes = () => ({ notes: null, leftOut: 0, open: false, busy: false, message: "", undo: "", problem: "", confirm: "", draft: null });

export function coreNotesSection(state) {
  // Settings can draw this section again at any moment. Remember the click before the browser
  // reports it, and send the answer of a request to the newest copy of the section.
  const summary = el("summary", { on: { click: () => { state.open = !root.open; } } }, "Notes for every chat");
  const body = el("div", { class: "core-notes-body" });
  const root = el("details", { id: "memory-core", class: "core-notes", open: state.open,
    on: { toggle: () => { state.open = root.open; if (root.open && !state.notes) load(); } } }, summary, body);
  const button = (text, click, style = "btn sm quiet") =>
    el("button", { class: style, type: "button", text, disabled: state.busy, on: { click } });

  async function load() {
    try {
      const { notes, left_out } = await fetchCoreNotes();
      state.notes = notes;
      state.leftOut = left_out;
      state.problem = "";
    } catch (e) {
      state.problem = e?.message || "The notes could not be loaded.";
    }
    state.draw();
  }

  async function change(run, message, undoable = true) {
    if (state.busy) return;
    state.busy = true;
    state.problem = state.message = state.undo = state.confirm = "";
    draw();
    try {
      const result = await run();
      state.message = message;
      state.undo = undoable && result?.undo || "";
      state.draft = null;
      await load();
    } catch (e) {
      state.problem = e?.message || "The note could not be changed. Try again.";
    }
    state.busy = false;
    state.draw();
  }

  function editor() {
    const draft = state.draft;
    const input = (tag, key, label, max) => el(tag, { value: draft[key], maxLength: max, required: true, placeholder: label,
      disabled: state.busy || key === "key" && draft.known, attrs: { "aria-label": label },
      on: { input: event => { draft[key] = event.target.value; } } });
    const type = el("select", { disabled: state.busy, attrs: { "aria-label": "Note type" }, on: { change: event => { draft.category = event.target.value; } } },
      TYPES.map(([key, text]) => el("option", { value: key, text, selected: key === draft.category })));
    const save = (event) => {
      event.preventDefault();
      const key = draft.key.trim(), value = draft.value.trim();
      if (!key || !value) return;
      if (value.includes(":L$$") || detectSecrets(key + "\n" + value).length) {
        state.problem = "Remove secrets and protected placeholders before saving a note.";
        return draw();
      }
      if (!draft.known && draft.replaces !== key && state.notes.some(note => note.key === key)) {
        draft.replaces = key;
        state.problem = "A note with this name exists. Save to replace it.";
        return draw();
      }
      change(() => saveCoreNote(key, { value, category: draft.category }), "Note saved.");
    };
    return el("form", { class: "memory-add-box", on: { submit: save } },
      el("div", { class: "memory-add-row" }, type, input("input", "key", "Short name, such as reply style", 80)),
      input("textarea", "value", "What should Eva know in every chat?", 240),
      el("div", { class: "core-notes-actions" },
        el("button", { type: "submit", class: "btn sm primary", text: "Save note", disabled: state.busy }),
        button("Cancel", () => { state.draft = null; state.problem = ""; draw(); })));
  }

  function item(note) {
    if (state.draft?.known && state.draft.key === note.key) return editor();
    const remove = () => change(() => deleteCoreNote(note.key), "Note deleted.");
    const controls = state.confirm === note.key
      ? [button("Cancel", () => { state.confirm = ""; draw(); }), button("Delete note", remove, "btn sm danger")]
      : [!note.protected && button("Edit", () => {
          state.draft = { key: note.key, value: note.value, category: TYPES.some(([k]) => k === note.category) ? note.category : "fact", known: true };
          draw();
        }), button("Delete", () => { state.confirm = note.key; draw(); })];
    const details = [noteAuthor(note), !note.in_prompt && !note.protected && "Does not fit in chats"].filter(Boolean);
    return el("article", { class: "memory-entry-card", attrs: { "data-core-note": note.key } },
      el("div", { class: "memory-entry-head" }, chip(typeName(note.category)), el("strong", { text: note.key }),
        el("div", { class: "memory-entry-actions" }, ...controls)),
      el("p", { class: "memory-entry-body", text: note.value }),
      details.length > 0 && el("small", { class: "memory-skipped", text: details.join(" · ") }));
  }

  function draw() {
    clear(body);
    const count = state.notes?.length;
    summary.textContent = "Notes for every chat" + (count ? " · " + count : "");
    body.append(el("p", { class: "hint", text: "Eva adds these short notes to each chat, except for agents that keep their own memory. Rules go first." }));
    if (state.problem) body.append(notice("danger", state.problem));
    const undo = state.undo;
    if (state.message) body.append(el("p", { class: "hint", attrs: { role: "status" } }, state.message + " ",
      undo && button("Undo", () => change(() => undoCoreNote(undo), "Change undone.", false), "btn link sm")));
    if (!state.notes) {
      body.append(state.problem ? button("Try again", load, "btn sm") : el("p", { class: "hint", attrs: { role: "status" }, text: "Loading notes…" }));
      return;
    }
    if (state.leftOut) body.append(el("p", { class: "hint", text: state.leftOut +
      (state.leftOut === 1 ? " note does" : " notes do") + " not fit in the 2,000 characters for each chat. Shorten or delete some." }));
    body.append(...state.notes.map(item));
    if (!count) body.append(el("p", { class: "hint", text: "No notes yet. Ask Eva to remember something, or add a note here." }));
    body.append(state.draft && !state.draft.known ? editor()
      : button("Add note for every chat", () => { state.draft = blank(); draw(); }, "btn sm"));
  }

  state.draw = draw;
  draw();
  if (state.open && !state.notes) load();
  return root;
}
