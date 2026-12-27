// The chats that the person pinned in this browser, and the name of the chat that has no id.
import { announce } from "./dom.js";

const PINNED_CHATS_KEY = "eva.chat.pinned";
export const DEFAULT_THREAD_ID = "__default__";

export function readPinnedChats() {
  try {
    const raw = globalThis.localStorage ? globalThis.localStorage.getItem(PINNED_CHATS_KEY) : "";
    const parsed = raw ? JSON.parse(raw) : [];
    return new Set(Array.isArray(parsed) ? parsed.map(String) : []);
  } catch (_err) {
    return new Set();
  }
}

export function togglePinnedChat(pins, threadId) {
  const id = String(threadId || "");
  if (!id) return;
  if (pins.has(id)) pins.delete(id);
  else pins.add(id);
  try {
    globalThis.localStorage.setItem(PINNED_CHATS_KEY, JSON.stringify([...pins]));
  } catch {
    announce("Pins will only last until you leave this page.");
  }
}
