// "Let Gemini 4 Neon take over": the one press that lets another provider answer for an account. It
// stands wherever a person makes an account the default, for as long as nobody chose.
import { announce, el } from "./dom.js";
import { changeMenu, findRow, menuView, nextName, rowName } from "./model-store.js";

const confirmed = model => "If it does not answer, " + nextName(model) + " takes over.";

// A chat can repaint while a save is in flight. Recover the answer from the
// current menu, and never attach a new default's controls to an old notice.
export function chatTakeover(data, text) {
  const view = menuView(), chat = view?.current?.chat, next = view?.next;
  if (!chat || !next?.can) return null;
  if (data.account || data.model) {
    if (chat.account !== data.account || chat.model !== data.model) return null;
  } else {
    // Older notices have just the display name.
    const found = findRow(chat, view);
    if (!found) return null;
    const name = rowName(found.row);
    if (text !== "New chats start with " + name + "." &&
        text !== "New chats start with " + name + " (" + found.account.name + ").") return null;
  }
  if (next.undecided) return takeoverQuestion();
  const first = next.on && next.models.find(model => model.on && model.ready);
  return first ? el("p", { class: "takeover-question", text: confirmed(first) }) : null;
}

/** The question, or null once somebody chose. `failed(text)` says why the choice was not saved, if the
 * line itself should not. */
export function takeoverQuestion(failed) {
  const next = menuView()?.next;
  const first = next?.undecided && next.models.find(model => model.on && model.ready);
  if (!first) return null;
  const button = el("button", { type: "button", class: "btn sm", text: "Let " + nextName(first) + " take over", attrs: { "data-takeover-yes": "" }, on: { click: async () => {
    button.disabled = true;
    try {
      await changeMenu({ action: "next", on: true });
      const done = confirmed(first);
      announce(done);
      // The Models page has drawn itself anew. In a chat the question becomes its answer.
      line.replaceChildren(done);
    } catch (error) {
      button.disabled = false;
      const why = error?.message || "The change could not be saved.";
      if (failed) return failed(why);
      line.firstChild.textContent = why;
      announce(why);
    }
  } } });
  const line = el("p", { class: "takeover-question" }, el("span", { text: "If it does not answer, nothing takes over yet." }), button);
  return line;
}
