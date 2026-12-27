// "When it is done" in the routine editor: the whole answer can go to the person's phone chat too.
import { el } from "./dom.js";
import { screensHere } from "./agent-screen.js";

/** The tick for it. `saved` is what the routine has now, `connected` whether there is a chat, or
 *  undefined for an older Eva, which cannot send anything. */
export function phoneChoice({ on, saved, connected, disabled, onChange }) {
  if (connected === undefined) return null;
  const may = on || saved || (screensHere && connected);
  const hint = !connected ? ["Connect Telegram first, under Messaging in ", el("a", { class: "link", href: "#/settings", text: "Settings" }), "."]
    : [may ? "The whole answer goes through Telegram, also what it read in your apps." : "Only you, at the computer that runs Eva, can turn this on."];
  return el("fieldset", { class: "field routine-plugins-fieldset" },
    el("legend", { class: "field-label", text: "When it is done" }),
    el("label", { class: "routine-plugin-option" },
      el("input", { id: "routine-field-phone", type: "checkbox", checked: on, disabled: disabled || !may,
        on: { change: (ev) => onChange(ev.target.checked) } }),
      el("span", { class: "routine-plugin-option-text" },
        el("span", { class: "routine-plugin-option-name", text: "Also send the answer to my phone chat" }),
        el("span", { class: "routine-plugin-option-note" }, hint))));
}
