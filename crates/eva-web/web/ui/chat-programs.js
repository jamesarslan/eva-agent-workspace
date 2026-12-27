// The programs that answer chats by themselves, such as Codex, for the default on the Models page.
import { fetchHarnessSettings, saveHarnessSettings } from "./api.js";

const CLASSIC = { id: "classic", name: "Classic", detail: "Short answers, without tools" };

/** What can answer new chats besides the models of the menu, from the settings of Chat. */
export function programsOf(data) {
  const agents = Array.isArray(data?.available_agents) ? data.available_agents : [];
  const programs = agents.filter(agent => agent?.id && agent.supports_chat === true && agent.available !== false && agent.id !== "harness")
    .map(agent => ({ id: String(agent.id), name: String(agent.label || agent.id), detail: agent.ready ? "Its own model and tools" : "Needs setup, see Agent programs below" }));
  return programs.some(program => program.id === CLASSIC.id) ? programs : [...programs, CLASSIC];
}

export const chatPrograms = async () => programsOf(await fetchHarnessSettings());

/** New chats start with this program. */
export const startChatsIn = (id) => saveHarnessSettings({ chat_engine: id });
