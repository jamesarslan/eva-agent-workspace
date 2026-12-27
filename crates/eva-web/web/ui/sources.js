// The pages behind an answer, folded: what the tools of Eva found and opened, and the links of the
// model that no tool showed.
import { el } from "./dom.js";

function line(url, title, note) {
  const known = /^https?:\/\//.test(url);
  return el("li", {},
    el("span", { class: "chat-step-main" }, known
      ? el("a", { class: "link", href: url, title: url, target: "_blank", rel: "noopener noreferrer", text: title || url })
      : el("span", { text: title || url })),
    el("span", { class: "chat-step-dur", text: note }));
}

export function sourceList({ key, text, pages = [], rest = [], unseen = [] }, details) {
  return el("details", { class: "chat-steps work-sources", ...details, attrs: { "data-detail-key": key } },
    el("summary", { text }),
    el("ul", { class: "chat-steps-list" },
      ...pages.map(page => line(page.url, page.title, page.opened ? "opened" : "found")),
      rest.length ? el("li", { text: `And ${rest.length} more that a search found.` }) : null,
      ...unseen.map(url => line(url, "", "not opened by Eva"))));
}
