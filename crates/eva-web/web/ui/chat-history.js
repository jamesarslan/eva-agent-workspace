// Earlier chats: putting them away, deleting them, and Undo.

import { deleteThread, fetchThreads, patchThread, restoreThread } from "./api.js";
import { announce, el, formatDateTime } from "./dom.js";
import { archivedSessions } from "./work-session.js";
import { refreshMine } from "./other-evas.js";
import { isThere } from "./router.js";
import { flash } from "./studio.js";

/**
 * @param host what the page does:
 *   dots() the ids of all agents, render() draw again, refresh() read the chats again,
 *   open(thread) show a chat, left(agent, threadId) a chat was put away or deleted,
 *   noted(text, undo) say it where no message box is
 */
export function createChatHistory(host) {
  let archive = { open: false, rows: null, error: "" };
  let undo = null;
  let undoTimer = null;

  const readArchive = async () => {
    const opened = archive;
    try {
      const lists = await Promise.all(host.dots().map(async (agent) =>
        ((await fetchThreads(agent, { archived: true })).threads || []).map((thread) => ({ ...thread, agent }))));
      const rows = lists.flat().sort((a, b) => String(b.updated_at).localeCompare(String(a.updated_at)));
      if (archive !== opened) return;
      Object.assign(archive, { rows, error: "" });
    } catch (err) {
      if (archive !== opened) return;
      archive.error = err.message || "Could not read the archive.";
    }
    host.render();
  };
  const bringBack = async (thread) => {
    try {
      await patchThread(thread.agent, thread.id, { archived: false });
      archive.rows = archive.rows?.filter((t) => t.id !== thread.id) || null;
      announce("“" + (thread.title || "Chat") + "” is back in your chats.");
      await host.refresh();
    } catch (err) {
      archive.error = err.message || "Could not bring the chat back.";
      host.render();
    }
  };
  const archiveBox = () => {
    const opens = (open) => {
      if (open === archive.open) return;
      archive.open = open;
      if (open) void readArchive();
    };
    // The press itself counts: "toggle" comes later, when the list may already be drawn again.
    const box = el("details", { class: "chat-archive", open: archive.open },
      el("summary", { class: "chat-project-chats-summary", text: "Archived", attrs: { "data-key": "archive" }, on: { click: () => opens(!box.open) } }));
    box.addEventListener("toggle", () => { if (box.isConnected) opens(box.open); });
    if (!archive.open) return box;
    if (archive.error) box.append(el("p", { class: "chat-threads-empty", text: archive.error }));
    else if (!archive.rows) box.append(el("p", { class: "chat-threads-empty", text: "Loading…" }));
    else if (!archive.rows.length) box.append(el("p", { class: "chat-threads-empty", text: "No archived chats." }));
    else box.append(...archive.rows.map((thread) => el("div", { class: "chat-thread-row" },
      el("button", { class: "chat-thread-item", type: "button", attrs: { title: thread.title, "data-key": "archived " + thread.agent + " " + thread.id }, on: { click: () => host.open(thread) } },
        el("span", { class: "chat-thread-title", text: thread.title || "Conversation" }),
        el("span", { class: "chat-thread-time", text: formatDateTime(thread.updated_at) })),
      el("button", { class: "btn sm quiet", type: "button", text: "Bring back",
        attrs: { "aria-label": "Bring back " + (thread.title || "chat"), "data-key": "restore " + thread.agent + " " + thread.id }, on: { click: () => bringBack(thread) } }))));
    box.append(el("button", { class: "agent-chats-more", type: "button", text: "Archived Work", attrs: { "data-key": "archived work" }, on: { click: () =>
      archivedSessions((session) => session.title || session.project_name || "Work session", refreshMine) } }));
    return box;
  };

  const endUndo = () => {
    window.clearTimeout(undoTimer);
    undo = null;
  };
  /** Archive or delete a chat, and offer to take it back while that is possible. */
  const remove = async (dot, thread, how) => {
    const answer = how === "delete" ? await deleteThread(dot, thread.id) : await patchThread(dot, thread.id, { archived: true });
    endUndo();
    undo = { dot, thread, how, busy: false, error: "" };
    // Stop offering it a little before Eva removes the chat for good.
    undoTimer = window.setTimeout(() => {
      endUndo();
      host.render();
    }, Math.max(10, (answer?.undo_seconds || 60) - 5) * 1000);
    if (archive.rows) archive.rows = how === "archive" ? [{ ...thread, agent: dot }, ...archive.rows] : archive.rows.filter((t) => t.id !== thread.id);
    const said = (how === "delete" ? "Deleted " : "Archived ") + (thread.title || "the chat");
    announce(said + ". Undo is above the message box.");
    if (isThere()) flash(said + ".", { label: "Undo", run: () => takeBack() });
    else host.noted(said + ".", () => takeBack());
    host.left(dot, thread.id);
  };
  const takeBack = async () => {
    const last = undo;
    if (!last || last.busy) return;
    last.busy = true;
    host.render();
    try {
      if (last.how === "delete") await restoreThread(last.dot, last.thread.id);
      else await patchThread(last.dot, last.thread.id, { archived: false });
    } catch (err) {
      Object.assign(last, { busy: false, error: err.message || "Could not undo that. Try again." });
      return host.render();
    }
    if (undo === last) endUndo();
    if (archive.rows) archive.rows = archive.rows.filter((t) => t.id !== last.thread.id);
    await host.refresh();
    host.open({ ...last.thread, agent: last.dot });
  };
  const undoBar = () => undo && el("div", { class: "chat-undo", attrs: { role: "status" } },
    el("span", { text: undo.error || (undo.how === "delete" ? "Deleted" : "Archived") + " “" + (undo.thread.title || "Conversation") + "”." }),
    el("button", { class: "btn sm", id: "chat-undo", type: "button", text: "Undo", disabled: undo.busy, on: { click: takeBack } }));

  /** Another person: nothing of the last one may stay. */
  const reset = () => {
    endUndo();
    archive = { open: false, rows: null, error: "" };
  };
  return { archived: () => archive, archiveBox, remove, undoBar, reset };
}
