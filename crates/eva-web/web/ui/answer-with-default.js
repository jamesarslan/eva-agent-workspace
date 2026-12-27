// "Answer with Gemini 4 Neon": the one press for an open chat whose own model did not answer.
import { el } from "./dom.js";
import { otherDefault, watchMenu } from "./model-store.js";

/**
 * A button that shows only while new chats start with another model than `used`
 * ({ engine, profile, model }), also when the default changes later. `send` gets that model.
 */
export function answerWithDefault(used, send) {
  let now = null;
  const button = el("button", { type: "button", class: "btn sm primary", attrs: { "data-answer-default": "" }, on: { click: () => send(now) } });
  const paint = () => {
    now = otherDefault(used);
    button.hidden = !now;
    button.textContent = now ? "Answer with " + now.name : "";
  };
  paint();
  let placed = false;
  const stop = watchMenu(() => {
    placed ||= button.isConnected;
    if (placed && !button.isConnected) return stop();
    paint();
  });
  return button;
}
