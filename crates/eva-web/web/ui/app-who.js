// Who may use a connected app: the line that says it, and the question in a window.
import { el } from "./dom.js";
import { request } from "./api.js";
import { action, check, failure, flash, list, note, sheet, stack, sub } from "./studio.js";

const path = account => "/api/local/plugins/" + encodeURIComponent(account) + "/who";
export const saveWho = (account, who) => request(path(account), { method: "POST", body: { who } });

/** `only` is the saved choice, `agents` names the agents and says which of them may use the app now. */
export function whoText(only, agents, using) {
  if (only?.chat) return "One chat";
  if (only?.agents) return list(only.agents.map(id => agents.find(a => a.id === id)?.name || id));
  if (!using.length) return "Nobody";
  return using.length === agents.filter(a => a.enabled !== false).length ? "All agents" : using.length > 4 ? using.length + " agents" : list(using.map(a => a.name));
}

// `now` is the saved choice, `chat` the chat the person came from.
function whoPicker(agents, now, chat) {
  const able = agents.filter(a => a.can_use);
  const chosen = new Set(now?.agents || []);
  const own = now?.chat && (chat?.thread === now.chat.thread ? chat : { ...now.chat, title: "" });
  // A Work session is not a chat, so only the agent counts there.
  if (!chat?.thread) chat = null;
  const here = own || chat;
  let kind = now?.agents ? "agents" : now?.chat ? "chat" : "everyone";
  const names = el("div", { class: "connect-agents", hidden: kind !== "agents" }, able.map(a =>
    check(a.name, chosen.has(a.id), on => on ? chosen.add(a.id) : chosen.delete(a.id))));
  const option = (key, label, hint) => {
    const box = el("input", { type: "radio", name: "app-who", value: key, checked: key === kind });
    box.addEventListener("change", () => { kind = key; names.hidden = key !== "agents"; });
    return el("label", { class: "studio-check" }, box, el("span", {}, el("span", { text: label }), hint && sub(hint)));
  };
  const left = agents.filter(a => !a.can_use).map(a => a.name);
  const node = el("fieldset", { class: "connect-who" }, el("legend", { class: "sr-only", text: "Who may use it?" }),
    option("everyone", "All agents", left.length ? "Without " + list(left) + ". Their settings allow no apps." : ""),
    option("agents", "Only some agents"), names,
    here && option("chat", chat ? "Only this chat" : "Only the chat it was connected in", "No other chat, agent or routine can use it."));
  return {
    node,
    value() {
      if (kind === "agents") {
        if (!chosen.size) throw new Error("Choose at least one agent.");
        return { agents: [...chosen] };
      }
      return kind === "chat" ? { chat: { agent: here.agent, thread: here.thread } } : "everyone";
    },
  };
}

/** The question in a window. `done` hears the new choice. */
export async function chooseWho({ id, label }, done, chat = null) {
  const now = await request(path(id));
  const picker = whoPicker(now.agents, now.only_for, chat);
  const ui = sheet("Who may use " + label + "?", { center: true });
  const status = stack();
  const save = action("Save", async () => {
    save.disabled = true;
    try {
      const chosen = picker.value();
      await saveWho(id, chosen);
      ui.close();
      flash("Saved.");
      done(chosen);
    } catch (e) { save.disabled = false; status.replaceChildren(note(failure(e), "error")); }
  }, "primary");
  ui.body.append(picker.node, sub("A choice of some agents or one chat also ends sharing with projects and other programs. All agents keeps it as it is."), status);
  ui.foot.append(action("Cancel", ui.close, "quiet"), save);
}
