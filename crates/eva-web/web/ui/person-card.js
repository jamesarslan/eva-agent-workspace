// A site checks whether a person is here and the agent waits. Only a person can answer that, so
// this card has its own buttons and no permission for later.
import { el } from "./dom.js";

export const needsPerson = payload => typeof payload?.screen?.robot === "string";

export function personActions(card, busy, decide) {
  const button = (text, press, kind = "") =>
    el("button", { class:"btn sm " + kind, type:"button", disabled:busy, text, on:{ click:press } });
  const takeOver = () => {
    // The open screen of this agent takes it from here. Without one, open it first.
    const taken = !window.dispatchEvent(new CustomEvent("eva:help", { cancelable:true, detail:card.id }));
    if (!taken) document.querySelector('.chat-space-title [data-tool="screen"][aria-expanded="false"]')?.click();
  };
  return el("div", { class:"approval-card-actions" },
    button("Take over", takeOver, "primary"),
    button(busy ? "Saving…" : "Continue", () => decide("approve")),
    button("Skip this page", () => decide("decline")));
}
