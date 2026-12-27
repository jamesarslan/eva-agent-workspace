// The question about a folder that brings programs, before an agent starts there. The same card in Chat
// and in Work: what the folder brings, and what each answer means.
import { notice } from "./components.js";
import { el } from "./dom.js";

const FEW = 6;

/** `answer` hears yes, no or later. Later keeps nothing, and so does Escape. */
export function folderQuestion(trust, { id, cls, attrs, busy, error, answer }) {
  const title = "folder-question-" + id.replace(/[^\w-]/g, "");
  const way = (pick, text, means, look = "") => el("div", { class: "folder-question-way" },
    el("button", { type: "button", class: "btn" + look, text, disabled: busy,
      attrs: { "data-approval-action": pick, "aria-describedby": title + "-" + pick }, on: { click: () => answer(pick) } }),
    el("p", { id: title + "-" + pick, text: means }));
  const list = (rows) => el("ul", {}, rows.map((row) => el("li", { text: row })));
  return el("section", { class: cls + " folder-question", tabIndex: 0, id: "approval-" + id,
    attrs: { "aria-labelledby": title, "data-approval-id": id, ...attrs },
    on: { keydown: (ev) => {
      if (busy || ev.key !== "Escape" || ev.repeat || ev.isComposing) return;
      ev.preventDefault();
      ev.stopPropagation();
      answer("later");
    } } },
    el("h3", { id: title, text: "Do you trust this folder?" }),
    el("code", { text: trust.folder }),
    el("p", { text: trust.brings }),
    trust.rows.length > 0 && list(trust.rows.slice(0, FEW)),
    trust.rows.length > FEW && el("details", {}, el("summary", { text: (trust.rows.length - FEW) + " more" }), list(trust.rows.slice(FEW))),
    error && notice("danger", error),
    way("yes", busy ? "Saving…" : trust.yes, trust.yes_means, " primary"),
    way("no", trust.no, trust.no_means),
    way("later", trust.later, trust.later_means, " quiet"));
}
