// "Let Gemini 4 Neon take over": the one press that lets another provider answer for an account. It
// stands wherever a person makes an account the default, for as long as nobody chose.
import { announce, el } from "./dom.js";
import { changeMenu, menuView, nextName } from "./model-store.js";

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
      const done = "If it does not answer, " + nextName(first) + " takes over.";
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
