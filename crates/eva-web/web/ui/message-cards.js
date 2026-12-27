// The cards an answer carries, in Chat and in Work. A tool of the agent leaves a notice with a `kind`, one sentence in
// `text` and what the card shows in `data`. The kind says who draws it: a new card needs one line here.
import { connectCard } from "./plugin-connect.js";
import { keyCard } from "./plugin-key.js";
import { skillCard } from "./find-skill.js";
import { chromeNeeded, screenNeeded } from "./browser-needed.js";

// `place`: { key, agent, name, thread, project }. `key` names the answer, and `thread` or `project` where it stands.
// The last answer of a chat also has `goOn(text)`, and `browser` when the agent's own one can be opened here.
const cards = {
  connect_app: connectCard,
  find_skill: skillCard,
  key_refused: keyCard,
  screen_needed: screenNeeded,
  chrome_needed: chromeNeeded,
};

// An older answer can hold a note of the same kind that has nothing to show.
export const hasCard = notice => Object.hasOwn(cards, notice?.kind || "") && Boolean(notice.data || notice.connect);

// Both pages redraw often. Each card is kept, with what the person typed into it.
const kept = new Map();
export function messageCard(notice, place) {
  const key = [place.key, notice.kind, JSON.stringify(notice.data ?? null), notice.connect || "", place.goOn ? "last" : "", place.browser?.means || ""].join("/");
  if (!kept.has(key)) {
    if (kept.size > 40) kept.delete(kept.keys().next().value);
    kept.set(key, cards[notice.kind](notice, place));
  }
  return kept.get(key);
}
