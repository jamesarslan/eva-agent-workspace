// The quiet lines about what a person wrote in their own message: the level that Eva took from it,
// and another model that it names.
import { el } from "./dom.js";
import { findRow, loadMenu, takeRow } from "./model-store.js";

function button(text, act) {
  const node = el("button", { class: "btn link sm chat-notice-link", type: "button", text, on: { click: async () => {
    node.disabled = true;
    try {
      await act();
    } catch (error) {
      node.replaceWith(el("span", { text: error?.message || "This model could not be chosen.", attrs: { role: "status" } }));
    }
  } } });
  return node;
}

// The finished choice for the row that a message names, as the model menu makes it.
async function choice({ account, model, effort }) {
  await loadMenu();
  const found = findRow({ account, model });
  if (!found) throw new Error("This model is not connected any more.");
  return takeRow(found.account, found.row, effort || found.row.effort);
}

/** `undo` takes the earlier choice back. `onPick` gets the choice of the model `switchTo`. */
export function ownWords(text, { undo, switchTo, onPick }) {
  return [text,
    ...(undo ? [" ", button("Undo", undo)] : []),
    ...(switchTo && onPick ? [" ", button("Switch to " + switchTo.name, async () => onPick(await choice(switchTo)))] : []),
  ];
}
