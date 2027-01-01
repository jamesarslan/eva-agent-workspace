// What the menu offers on a chat, a message, an agent and a project. The same items open with a
// right click, a long press and the … button beside each of them.
import { THREADS_LIMIT, branchThread, deleteThread, fetchMessages, fetchThreads, patchThread, restoreThread } from "./api.js";
import { announce } from "./dom.js";
import { copyText } from "./components.js";
import { download } from "./agent-transfer.js";
import { offeredActions } from "./chat-actions.js";
import { agentHref } from "./router.js";
import { copyItem } from "./hub.js";
import { chatHref, referTo } from "./chat-references.js";
import { menuFor } from "./menu.js";
import { writeSkill } from "./view-market.js";
import { failure, flash } from "./studio.js";

const PAGE = () => location.origin + location.pathname;

async function copy(text, done) {
  flash(await copyText(text) ? done : "Could not copy. This is it: " + text);
}
/** Copy link and Copy ID, for everything that has an address in Eva. */
export const addressItems = (href, id) => [
  { label: "Copy link", mark: "connections", run: () => copy(PAGE() + href, "Link copied.") },
  { label: "Copy ID", run: () => copy(id, "ID copied.") },
];
/** Put the thing into the message box of the open chat, or of a new one. */
export const referItems = (ref, here = true) => [
  here && { label: "Use in the open chat", mark: "chat", run: () => referTo(ref) },
  { label: "Use in a new chat", mark: here ? "" : "chat", run: () => referTo(ref, { fresh: true }) },
];
const tried = (run) => async (...given) => {
  try { await run(...given); } catch (error) { flash(failure(error)); }
};

/** Its title, its ID, and what was said. */
function chatMarkdown(title, id, messages, agent) {
  const said = messages.filter(m => m.content?.trim()).map(m => {
    const when = m.created_at ? " · " + new Date(m.created_at).toLocaleString() : "";
    const files = (m.files || []).map(f => "\n\nAttached: " + f.name).join("");
    return "## " + (m.sender === "user" ? "You" : agent) + when + "\n\n" + m.content.trim() + files;
  });
  return ["# " + title, "Chat " + id + " with " + agent, ...said].join("\n\n") + "\n";
}

/** Save a conversation as a file: { title, id, agent, read }, where read() answers its messages. */
export const saveChat = tried(async ({ title, id, agent, read }) => {
  const name = title.replace(/[^\p{L}\p{N}]+/gu, "-").replace(/^-|-$/g, "").slice(0, 60).toLowerCase() || "chat";
  download(name + ".md", chatMarkdown(title, id, await read(), agent));
  announce("Saved as a Markdown file.");
});

/**
 * `host` is what the page can do: inChat(), dot() and thread() that are open, threads(), messages(),
 * agent(id), open(agent, thread), beside(chat), newChat(agent, project), pinned(id), pin(id),
 * options(thread, part), remove(agent, thread, how), changed(), quote(text), busy(), project(id),
 * projectOptions(project), agentPinned(id), pinAgent(id), archiveAgent(id).
 */
export function wireChatMenus(host) {
  // Chats of other agents are not on the page yet, so they are read when somebody needs one.
  async function chat(agent, id) {
    const known = agent === host.dot() && host.threads().find(t => t.id === id);
    const found = known || (await fetchThreads(agent, { limit: THREADS_LIMIT })).threads?.find(t => t.id === id);
    if (!found) throw new Error("This chat is not in the list any more.");
    return found;
  }
  const inItsAgent = (agent, id, run) => tried(async () => {
    if (agent !== host.dot()) await host.open(agent, id);
    await run(await chat(agent, id));
  });
  async function remove(agent, id, how) {
    const thread = await chat(agent, id);
    if (agent === host.dot()) return host.remove(agent, thread, how);
    // The Undo above the message box belongs to the open agent. This one is in the message.
    if (how === "delete") await deleteThread(agent, id);
    else await patchThread(agent, id, { archived: true });
    host.changed();
    flash((how === "delete" ? "Deleted “" : "Archived “") + (thread.title || "Conversation") + "”.", {
      label: "Undo", run: tried(async () => {
        if (how === "delete") await restoreThread(agent, id);
        else await patchThread(agent, id, { archived: false });
        host.changed();
      }),
    });
  }

  function chatItems(agent, id, title) {
    const inChat = host.inChat();
    const same = agent === host.dot() && id === host.thread();
    const here = inChat && same;
    const notebook = here && host.notebook();
    const ref = { kind: "chat", agent, id, title }, pinned = host.pinned(id), busy = host.busy();
    return { name: "Options for " + title, detail: "Session ID " + id, items: [
      !here && { label: "Open", mark: "forward", run: () => host.open(agent, id) },
      notebook && { label: "Bot memory…", mark: "edit", run: notebook },
      inChat && { label: "Open beside", mark: "inspect", run: () => host.beside({ agent, id, title }) },
      "-",
      ...referItems(ref, !same),
      inChat && host.localTask && { label: "New local agent…", mark: "agents", disabled: busy, run: () => host.localTask(ref) },
      "-",
      { label: "Rename…", disabled: busy, run: inItsAgent(agent, id, thread => host.options(thread, "name")) },
      { label: pinned ? "Unpin" : "Pin", mark: "pin", run: () => host.pin(id) },
      { label: "Move to a project…", mark: "folder", disabled: busy, run: tried(async () => {
        // A chat moves while it is open, so its folder is never changed out of sight.
        if (!here) await host.open(agent, id);
        await host.options(await chat(agent, id), "project");
      }) },
      "-",
      ...addressItems(chatHref(agent, id), id),
      { label: "Export as Markdown", mark: "library", run: () => saveChat({
        title, id, agent: host.agent(agent)?.name || agent, read: async () => (await fetchMessages(agent, id)).messages || [] }) },
      "-",
      { label: "Archive", run: tried(() => remove(agent, id, "archive")) },
      { label: "Delete", danger: true, run: tried(() => remove(agent, id, "delete")) },
    ] };
  }
  menuFor("[data-chat-id]", node => chatItems(node.dataset.chatAgent || host.dot(), node.dataset.chatId, node.dataset.chatTitle || "Conversation"));
  // The bar above the conversation stands for the open chat.
  menuFor(".chat-space-title .chat-proj-bar", () => {
    const thread = host.threads().find(t => t.id === host.thread());
    return thread ? chatItems(host.dot(), thread.id, thread.title || "Conversation") : null;
  });
  menuFor("#chat-link-btn", () => {
    const id = host.thread();
    return id && { name: "Chat link and ID", detail: "Session ID " + id, items: addressItems(chatHref(host.dot(), id), id) };
  });

  menuFor(".chat-msg[data-message-id]", node => {
    const { message, busy, onRegenerate, onEdit } = offeredActions(node) || {};
    if (!message) return null;
    const text = String(message.content || "").trim();
    const saved = Number.isInteger(message.id), mine = message.sender === "user";
    const picked = getSelection()?.containsNode(node, true) ? getSelection().toString().trim() : "";
    const bubble = node.querySelector(".chat-bubble");
    const remember = saved && mine && text && host.notebook(message);
    return { name: "Options for this message", items: [
      text && { label: picked ? "Copy selection" : "Copy", mark: "library", run: () => copy(picked || text, "Message copied.") },
      text && { label: picked ? "Quote selection" : "Quote", mark: "chat", run: () => host.quote(picked || text) },
      remember && { label: "Remember this message…", mark: "edit", run: remember },
      text && { label: "Select text", run: () => {
        node.classList.add("is-selecting");
        getSelection().selectAllChildren(bubble);
      } },
      "-",
      onRegenerate && { label: "Answer again", mark: "refresh", disabled: busy, run: onRegenerate },
      onEdit && { label: "Edit…", disabled: busy, run: onEdit },
      saved && host.thread() && { label: "Branch from here", mark: "forward", disabled: busy,
        hint: "Start a new chat with everything up to this message.", run: tried(async () => {
          const agent = host.dot();
          const { thread } = await branchThread(agent, host.thread(), message.id);
          await host.open(agent, thread.id);
          announce("This is a new chat with everything up to that " + (mine ? "message." : "answer."));
        }) },
      saved && !mine && text && { label: "Create a skill from this answer…", mark: "library", run: () => writeSkill(message.content, undefined, "", { key: "answer " + message.id }) },
    ] };
  });

  menuFor(".agent-card[data-agent]", node => {
    const id = node.dataset.agent, agent = host.agent(id);
    if (!agent) return null;
    const here = id === host.dot(), pinned = host.agentPinned(id);
    return { name: "Options for " + agent.name, items: [
      !here && { label: "Open", mark: "forward", run: () => host.open(id, "") },
      { label: "New chat", mark: "plus", run: () => host.newChat(id) },
      ...referItems({ kind: "agent", id, title: agent.name }),
      "-",
      pinned !== null && { label: pinned ? "Unpin" : "Pin", mark: "pin", run: tried(() => host.pinAgent(id)) },
      { label: "Rename or change…", mark: "settings", run: () => { location.hash = agentHref(id); } },
      copyItem(agent),
      ...addressItems(agentHref(id), id),
      "-",
      pinned !== null && { label: "Archive…", run: () => host.archiveAgent(id) },
    ] };
  });

  menuFor("#one-list .proj-group[data-group]", node => {
    const project = host.project(node.dataset.group);
    return project ? { name: "Options for " + project.name, items: [
      { label: "New chat here", mark: "plus", run: () => host.newChat(host.dot(), project.id) },
      ...projectItems(project, () => host.projectOptions(project)),
    ] } : null;
  });
}

/** The items that a project has in Chat and in Work. */
export const projectItems = (project, options) => {
  const href = "#/work/p/" + encodeURIComponent(project.id);
  return [
    location.hash !== href && { label: "Open in Work", mark: "work", run: () => { location.hash = href; } },
    ...referItems({ kind: "project", id: project.id, title: project.name }, !location.hash.startsWith("#/work")),
    "-",
    { label: "Rename or change…", mark: "settings", run: options },
    ...addressItems(href, project.id),
    project.folder && { label: "Copy folder path", mark: "folder", run: () => copy(project.folder, "Folder path copied.") },
  ];
};
