// The names of the other computers in a message. This Eva finds them (other_evas/names.rs). Here
// they stand as chips above the text, and in the message that is sent as links.
import { el } from "./dom.js";
import { icon } from "./components.js";
import { stateOf } from "./hub.js";
import { known } from "./other-evas.js";
import { request } from "./api.js";
import { failure, flash, send } from "./studio.js";

const PAUSE = 160;
// Sending does not wait longer than this for the links.
const LONGEST = 1500;

// About the text in the message box: what was pasted, and the names whose mark was taken away.
let pasted = [], without = new Set(), last = { key: "", found: null };

function places(text) {
  const found = [];
  for (const part of pasted) for (let at = text.indexOf(part); at >= 0; at = text.indexOf(part, at + part.length)) found.push([at, at + part.length]);
  return found;
}

/** Whether a computer can be named in this text. */
export function namesComputers(text) {
  const low = text.toLowerCase();
  return known().some(eva => [eva.name, ...eva.nicknames || []].some(name => low.includes(name.toLowerCase())));
}

/** What Eva finds in this text. */
async function look(text, { agent, native }, signal) {
  if (!namesComputers(text)) return null;
  const body = { text, agent, native: Boolean(native), pasted: places(text), without: [...without] }, key = JSON.stringify(body);
  if (last.key !== key) last = { key, found: await send("/api/local/hub/names", body, signal) };
  return last.found;
}

/** The text with a link for every computer that it names for sure. Without an answer it stays. */
export async function withComputers(text, agent) {
  try { return (await look(text, agent, AbortSignal.timeout(LONGEST)))?.linked ?? text; } catch { return text; }
}

const may = { work: "This agent may work there. Risky steps ask you first.", look: "This agent may look there and change nothing." };

/** What the owner calls a computer: { nicknames } are all of them, and { always } makes a plain word sure. */
export const setNames = (name, names) => request("/api/local/other-evas/" + encodeURIComponent(name) + "/names", { method: "PUT", body: names });

/** Chips for the names in `input`. `change(from, to, ref)` puts a mention, or
 * nothing, in the place of a part of its text. `drawn` runs when chips came or went. */
export function computerChips(input, agent, change, drawn) {
  const row = el("div", { class: "ref-computers", hidden: true });
  let timer = 0, reading = null;
  const chips = mark => {
    const eva = known().find(one => one.mention === mark.id), state = eva && stateOf(eva);
    const plain = input.value.slice(mark.at, mark.at + mark.word.length);
    if (!mark.sure) {
      const asked = el("span", { class: "ref-chip is-offered" },
        el("button", { type: "button", text: mark.word + "?", title: "Do you mean the computer " + mark.name + "?", on: { click: () => change(mark.at, mark.at + plain.length, { kind: "computer", id: mark.id, title: plain }) } }),
        el("button", { type: "button", text: "Always", title: "“" + mark.word + "” always means the computer " + mark.name, on: { click: async () => {
          try {
            await setNames(mark.name, { always: mark.word });
            last.key = "";
            void draw();
          } catch (error) { flash(failure(error)); }
        } } }));
      return asked;
    }
    const cannot = mark.reach === "off", away = state?.away;
    return el("span", { class: "ref-chip" + (cannot || away ? " is-warn" : ""), title: cannot ? "Only Eva Native reaches other computers, with an agent that may." : may[mark.reach] },
      icon("computer"), el("span", { text: mark.name + (cannot ? ": this agent cannot reach it" : away ? ": " + state.word.toLowerCase() : "") }),
      el("button", { type: "button", class: "ref-remove", text: "×", attrs: { "aria-label": "Do not mean the computer " + mark.name }, on: { click: () => {
        without.add(mark.word);
        if (input.value[mark.at - 1] === "@") return change(mark.at - 1, mark.at, null);
        void draw();
        input.focus({ preventScroll: true });
      } } }));
  };
  async function draw() {
    if (!input.value) { pasted = []; without = new Set(); }
    reading?.abort();
    const mine = reading = new AbortController(), text = input.value;
    const found = text ? await look(text, agent, mine.signal).catch(() => null) : null;
    if (mine.signal.aborted || input.value !== text) return;
    row.replaceChildren(...(found?.marks || []).map(chips));
    row.hidden = !row.childElementCount;
    drawn();
  }
  input.addEventListener("input", () => {
    clearTimeout(timer);
    timer = setTimeout(() => void draw(), input.value ? PAUSE : 0);
  });
  input.addEventListener("paste", event => {
    const text = event.clipboardData?.getData("text/plain").replace(/\r\n?/g, "\n") || "";
    // A name alone is as good as typed.
    const name = known().some(eva => [eva.name, ...eva.nicknames || []].some(one => one.toLowerCase() === text.trim().toLowerCase()));
    if (text.trim() && !name) pasted.push(text);
  });
  if (input.value) void draw();
  return row;
}
