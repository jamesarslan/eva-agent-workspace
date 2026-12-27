// Another chat beside the open one, only to read. It stays while the open chat goes on.
import { el } from "./dom.js";
import { fetchMessages } from "./api.js";
import { renderMarkdown } from "./markdown.js";
import { chatHref, mentionNodes, referTo } from "./chat-references.js";
import { withHiddenKeys } from "./secrets.js";
import { action, failure, head, link, loading, note, row, stack } from "./studio.js";

export function besidePane({ agent, id, title }, nameOf) {
  let closed = false;
  const said = stack();
  const box = el("div", { class: "chat-beside" });
  async function read() {
    said.replaceChildren(loading("Reading the chat…"));
    try {
      const { messages } = await fetchMessages(agent, id);
      if (closed) return;
      const lines = (messages || []).filter(m => m.content?.trim()).map(m => {
        const mine = m.sender === "user";
        const text = el("div", { class: "chat-bubble" + (mine ? "" : " md-body") });
        text.append(...(mine ? withHiddenKeys(m.content, mentionNodes) : [renderMarkdown(m.content, { breaks: true })]));
        return el("article", { class: "chat-msg " + (mine ? "is-user" : "is-assistant") },
          el("span", { class: "chat-msg-label", text: mine ? "You" : nameOf(agent) }), text);
      });
      said.replaceChildren(...(lines.length ? lines : [note("There are no messages in this chat.")]));
      const scroller = box.closest(".agent-dock-body");
      if (scroller) scroller.scrollTop = scroller.scrollHeight;
    } catch (error) {
      if (!closed) said.replaceChildren(note(failure(error), "error"), action("Try again", read));
    }
  }
  box.append(head(title), row(link("Open", chatHref(agent, id)),
    action("Use in the open chat", () => referTo({ kind: "chat", agent, id, title })),
    action("Read again", read, "quiet", "refresh")), said);
  void read();
  return { box, dispose() { closed = true; } };
}
