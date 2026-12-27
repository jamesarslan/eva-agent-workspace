// Actions on one chat message or code block: copy, answer again, edit the question.

import { announce, el } from "./dom.js";
import { copyText, icon } from "./components.js";
import { openMenuOf } from "./menu.js";

async function copyFrom(button, text, done) {
  const ok = await copyText(text);
  const before = button.textContent;
  button.textContent = ok ? "Copied" : "Copy failed";
  announce(ok ? done : "Could not copy. Select the text and copy it yourself.");
  window.setTimeout(() => {
    button.textContent = before;
  }, 1600);
}

// What can be done with a message, for the menu of the message.
const offered = new WeakMap();
export const offeredActions = (article) => offered.get(article.querySelector(":scope > .chat-msg-actions"));

/** Copies this text. */
export const copyButton = text => el("button", {
  class: "btn link sm chat-copy", type: "button", text: "Copy", attrs: { title: "Copy this message" },
  on: { click: (ev) => {
    if (ev.currentTarget.textContent === "Copy") void copyFrom(ev.currentTarget, text, "Message copied.");
  } },
});

/** The buttons under a message. Answering again and editing exist for the last exchange only. */
export function messageActions(message, { busy = false, onRegenerate = null, onEdit = null } = {}) {
  const text = String(message.content || "");
  const button = (label, title, click) => el("button", {
    class: "btn link sm", type: "button", text: label, disabled: busy, attrs: { title }, on: { click },
  });
  // A message with nothing but files can still be edited.
  if (!text.trim() && !onRegenerate && !onEdit) return null;
  const more = el("button", { class: "btn link sm chat-msg-more", type: "button",
    attrs: { title: "More", "aria-label": "More for this message", "aria-haspopup": "menu", "aria-expanded": "false" },
    on: { click: () => openMenuOf(more) } }, icon("more"));
  const box = el("div", { class: "chat-msg-actions" },
    text.trim() && copyButton(text),
    onRegenerate && button("Regenerate", "Answer again. The new answer replaces this one.", onRegenerate),
    onEdit && button("Edit", "Change your message. The new answer replaces what follows it.", onEdit),
    more);
  offered.set(box, { message, busy, onRegenerate, onEdit });
  return box;
}

// Code blocks are drawn again with every new piece of an answer, so one listener serves them all.
export function wireCodeCopy() {
  document.addEventListener("click", (ev) => {
    const button = ev.target instanceof Element ? ev.target.closest("[data-copy-code]") : null;
    const code = button?.closest(".md-code")?.querySelector("code");
    if (code && button.textContent === "Copy") void copyFrom(button, code.textContent, "Code copied.");
  });
}
