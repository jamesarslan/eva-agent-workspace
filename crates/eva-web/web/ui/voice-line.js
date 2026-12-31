// What a person sees of speaking: the microphone, the line above the text, the list of languages, and
// how words get into a text field.
import { el } from "./dom.js";
import { icon } from "./components.js";
import { showList } from "./message-box.js";

const MOST = 5;
const names = new Intl.DisplayNames(["en"], { type: "language" });
// Browsers have no name for these two.
const others = { ba: "Bashkir", bo: "Tibetan" };
export const languageName = (code) => others[code] || names.of(code) || code;
export const isMac = () => /Mac|iPhone|iPad/.test(navigator.platform);

/** The microphone and the line of one message box. They stay while the page around them is drawn again. */
export function voiceNodes(id, { onLanguages }) {
  const button = el("button", { type: "button", id, class: "box-pick is-voice", hidden: true }, icon("mic"));
  const level = el("span", { class: "voice-level", attrs: { "aria-hidden": "true" } }, el("i"), el("i"), el("i"), el("i"));
  const state = el("span", { class: "voice-state", attrs: { role: "status" } });
  const committed = el("span"), live = el("span", { class: "voice-live" });
  const words = el("span", { class: "voice-words" }, el("span", {}, committed, live));
  const progress = el("progress", { attrs: { "aria-label": "Progress of the download" } });
  const act = el("button", { type: "button", class: "btn sm", id: id + "-act", on: { click: () => act.run() } });
  const languages = el("button", { type: "button", class: "voice-languages", id: id + "-languages", on: { click: () => onLanguages(languages) } },
    el("span", { class: "voice-names" }), el("span", { class: "voice-place" }), icon("chevron"));
  languages.setAttribute("aria-haspopup", "dialog");
  languages.setAttribute("aria-expanded", "false");
  const line = el("div", { class: "voice-line", id: id + "-line", hidden: true, attrs: { role: "group", "aria-label": "Speaking" } },
    level, state, words, progress, act, languages);

  return {
    button, line, languages,
    /**
     * `shown` and `on` are of the microphone. `view` is what the line says, or null: { state, quiet,
     * trouble, level, committed, live, act: { text, run }, done, bytes, names, place }.
     */
    paint({ shown, on, view }) {
      button.hidden = !shown;
      const name = on ? "Stop listening" : "Speak";
      button.title = name + (isMac() ? " (⌘I)" : " (Ctrl+I)");
      button.setAttribute("aria-label", name);
      button.setAttribute("aria-pressed", String(on));
      line.hidden = !view;
      if (!view) return;
      line.classList.toggle("is-trouble", Boolean(view.trouble));
      level.hidden = view.level === undefined;
      level.dataset.level = view.level ?? 0;
      // Written only when it changes, because a screen reader says it each time.
      if (state.textContent !== view.state) state.textContent = view.state;
      state.classList.toggle("sr-only", Boolean(view.quiet));
      words.hidden = !(view.committed || view.live);
      committed.textContent = view.committed || "";
      live.textContent = (view.committed && view.live ? " " : "") + (view.live || "");
      progress.hidden = !view.bytes;
      if (view.bytes) Object.assign(progress, { max: view.bytes, value: view.done });
      act.hidden = !view.act;
      act.run = view.act?.run;
      if (view.act && act.textContent !== view.act.text) act.textContent = view.act.text;
      languages.hidden = !view.names;
      languages.firstChild.textContent = view.names || "";
      languages.children[1].textContent = view.place ? " · " + view.place : "";
      languages.setAttribute("aria-label", "Languages: " + view.names + (view.place ? ". Written down on " + view.place : ""));
    },
  };
}

/**
 * The languages of this person, each with a switch. `read()` gives { languages, mac, knows, missing, place },
 * and `write(languages)` keeps them. `mac` are rows for the languages that this Mac can write down or get,
 * `missing` is the one for what this computer cannot write down yet, `place` the computer that writes: a
 * narrow line has no room for it.
 */
export function showLanguages(trigger, { read, write }) {
  const once = [...read().languages];
  const add = (code) => { if (!once.includes(code)) once.push(code); write([...read().languages, code]); };
  showList("voice-languages", trigger, {
    label: "Languages you speak", side: "right",
    entries: () => {
      const { languages, mac, knows, missing, place, engine } = read();
      const full = languages.length >= MOST;
      const rest = knows.filter((code) => !once.includes(code)).map((code) => ({ id: code, text: languageName(code), pick: () => add(code) }))
        .sort((a, b) => a.text.localeCompare(b.text));
      return [
        ...(engine ? [engine, "-"] : []),
        ...once.map((code) => {
          const on = languages.includes(code), last = on && languages.length === 1;
          return { id: code, text: languageName(code), on, stay: true, disabled: last || (!on && full), reason: last ? "One language has to stay." : "Five are the most.",
            pick: () => write(on ? languages.filter((one) => one !== code) : [...languages, code]) };
        }),
        "-",
        rest.length && { id: "add", icon: "plus", text: "Add a language", disabled: full, reason: "Five are the most.", more: { title: "Add a language", entries: () => rest } },
        ...mac,
        missing && { id: "missing", icon: "notice-info", text: missing.text, line: missing.line, reason: missing.line, disabled: !missing.pick, pick: missing.pick },
        place && { id: "place", icon: "computer", text: "Written down on " + place, disabled: true },
      ];
    },
  });
}

// ---------------------------------------------------------------------------
// Words into a text field
// ---------------------------------------------------------------------------

/** `words` after a text that is not on the screen. */
export const joinWords = (text, words) => (text && !/\s$/.test(text) ? text + " " : text) + words;

/** Set the caret of a field to where it was when the field had the focus, or to its end. */
export function backToText(input, caret, focus) {
  if (document.activeElement === input) return;
  const end = input.value.length;
  const { start, stop } = caret?.text === input.value ? caret : { start: end, stop: end };
  if (focus) input.focus({ preventScroll: true });
  input.setSelectionRange(start, stop);
}

/** Put `words` where the caret is, as one step that Undo takes back. `focus` moves the focus to the field. */
export function typeWords(input, words, caret, focus) {
  backToText(input, caret, focus);
  const before = input.value.slice(0, input.selectionStart), after = input.value.slice(input.selectionEnd);
  const text = joinWords(before, words).slice(before.length) + (after && !/^[\s.,;:!?)]/.test(after) ? " " : "");
  if (document.activeElement === input && document.execCommand("insertText", false, text)) return;
  input.setRangeText(text, input.selectionStart, input.selectionEnd, "end");
  input.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: text }));
}
