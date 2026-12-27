// The question before a step of a connected app, the same in Chat and in Work: the app, what will happen and
// the values that matter. The exact call is under Details.
import { el } from "./dom.js";
import { notice } from "./components.js";
import { ALLOW_ONCE, answerKey, keysHint } from "./approval-session.js";

const ALLOW_SESSION = "Allow for this session";
const ALWAYS = "Always allow this tool";

/** `kind` says that a yes can count for the rest of the session. `answer` hears once, kind, reads, always or deny. */
export function appQuestion(app, { id, cls, attrs, why, note, kind, busy, error, everything, notAll, answer }) {
  const title = "app-question-" + id.replace(/[^\w-]/g, "");
  const chat = kind && typeof kind === "object";
  const reads = app.read_scope && (chat ? kind.key === "scoped" && kind.label === app.read_scope : kind === "plugin_reads");
  const duration = chat ? "this chat" : "this session";
  const scope = reads && ("Only " + app.read_scope + " in " + duration + ". " +
    (chat ? "Reset it from Review in this chat." : "Changing mode or ending the session clears it."));
  const sessionTitle = scope || (chat && kind.label
    ? "Allow " + kind.label + " in this chat until you reset it or change projects."
    : kind
      ? "Allow " + app.name + ": " + app.title + " for this live session until it ends or the mode changes."
      : "");
  const button = (pick, text, look = "", title = "") => el("button", { type: "button", class: "btn sm" + look, text, disabled: busy,
    attrs: { "data-app-answer": pick, ...(title ? { title } : {}) }, on: { click: () => answer(pick) } });
  return el("section", { class: cls + " app-question", tabIndex: 0, id: "approval-" + id,
    attrs: { "aria-labelledby": title, "data-approval-id": id, ...attrs },
    on: { keydown: (ev) => {
      const pick = busy ? "" : ev.key === "Escape" && !ev.repeat ? "deny" : answerKey(ev);
      if (!pick || (pick === "kind" && !kind)) return;
      ev.preventDefault();
      ev.stopPropagation();
      answer(reads && pick === "kind" ? "reads" : pick);
    } } },
    el("div", { class: "app-question-head" },
      el("span", { class: "app-letter", text: app.name.charAt(0).toUpperCase(), attrs: { "aria-hidden": "true" } }),
      el("div", {}, el("p", { text: ["Needs your OK", app.name, note].filter(Boolean).join(" · ") }), el("h3", { id: title, text: app.title }))),
    app.values.length > 0 && el("dl", { class: "app-question-values" }, app.values.map(([name, value]) =>
      el("div", {}, el("dt", { text: name }), el("dd", { text: value })))),
    why && el("p", { class: "ask-why", text: why }),
    el("details", { class: "app-question-details" },
      el("summary", { text: "Details" + (app.more ? ", " + app.more + " more" : app.short ? ", with all of the text" : "") }),
      el("code", { text: app.tool }),
      app.arguments && el("pre", { class: "ask-command", tabIndex: 0, text: app.arguments, attrs: { "aria-label": "The exact call" } })),
    scope && el("p", { class: "hint chat-allow-note", text: scope }),
    error && notice("danger", error),
    el("div", { class: "approval-card-actions" },
      button("once", busy ? "Saving…" : ALLOW_ONCE, " primary"),
      kind && (reads ? button("reads", "Allow reads in " + duration, " quiet", sessionTitle) : button("kind", ALLOW_SESSION, " quiet", sessionTitle)),
      app.always && button("always", ALWAYS, " quiet"), everything, button("deny", "Deny", " quiet"), keysHint(kind)),
    notAll);
}
