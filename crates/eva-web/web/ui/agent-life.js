// What an agent did last and does next, in words. Used by Agents and Today.
import { formatDateTime, formatNextTime } from "./dom.js";

const count = (n, word) => n + " " + word + (n === 1 ? "" : "s");

// One to three facts, most useful first. An agent without any gets an invitation instead.
export function lifeFacts(agent, life = {}) {
  const facts = [];
  if (life.waiting) facts.push({ kind: "waiting", text: "Needs your OK on " + count(life.waiting, "thing") });
  if (life.routine) facts.push({ kind: "routine", id: life.routine.id, text: "Next: " + life.routine.name + ", " + formatNextTime(life.routine.at) });
  if (life.chat) facts.push({ kind: "chat", id: life.chat.thread_id, text: "Last chat: " + life.chat.title, when: formatDateTime(life.chat.at) });
  return facts.length ? facts : [{ kind: "new", text: "No chats yet. Say hello to " + agent.name + "." }];
}

// Agents that need the owner come first, then the ones that act soon, then the last ones used.
export function byAttention(life) {
  const time = value => Date.parse(value || "") || 0;
  return (a, b) => {
    const [x, y] = [life[a.id] || {}, life[b.id] || {}];
    return Number(!!y.waiting) - Number(!!x.waiting)
      || Number(!!y.routine) - Number(!!x.routine)
      || time(x.routine?.at) - time(y.routine?.at)
      || time(y.chat?.at) - time(x.chat?.at);
  };
}
