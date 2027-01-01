// The card under a reply that would work in a folder: the folder, the task, the model and what may
// run without asking. Eva does nothing until Start is pressed. The same card then follows the Work
// session, and its result comes into the chat.
import { request } from "./api.js";
import { ALLOW_ALL, allowAllTerms } from "./approval-session.js";
import { chatModes } from "./box-mode.js";
import { announce, el } from "./dom.js";
import { renderMarkdown } from "./markdown.js";
import { modelMenu } from "./model-menu.js";
import { keepEnd } from "./setup-card.js";
import { action, chip, failure, link, loading, note, row, send, sub } from "./studio.js";

export const FOLDER_CARD = "open_folder:";
const LOOK_AGAIN = 3000;
const does = (label) => chatModes("").find((mode) => mode.label === label)?.description || "";
// What each state of the session says, and its colour.
const STATES = {
  working: ["Working"], ready: ["Ready"], needs_you: ["Needs you", "warn"], finished: ["Finished", "ok"],
  problem: ["Stopped with a problem", "warn"], stopped: ["Stopped"], gone: ["Session deleted"],
};

const along = (files) => !files ? "" : files === 1 ? " and the file in it" : " and its newest " + files + " files";

// Chat redraws often. Keep each card, with its edits, between redraws.
const cards = new Map();
export function folderCard(id) {
  if (!cards.has(id)) {
    if (cards.size > 30) cards.delete(cards.keys().next().value);
    cards.set(id, build(id));
  }
  const card = cards.get(id);
  // Not on the screen until now: the session may have gone on since.
  if (!card.box.isConnected) card.follow(true);
  return card.box;
}

function build(id) {
  const box = el("section", { class: "studio setup-card folder-card", attrs: { "aria-label": "Work in a folder" } });
  const url = "/api/open-folder/" + encodeURIComponent(id);
  let item, task = "", model = null, everything = false, busy = false, problem = "", timer = 0, terms = null, seen = 0;

  const line = (label, ...value) => el("div", { class: "setup-line" }, el("span", { text: label }), el("div", {}, ...value));
  const button = (text, fn, kind) => {
    const b = action(text, fn, kind);
    b.disabled = busy;
    return b;
  };

  // A card that shows something new keeps the edits of the person.
  function take(next) {
    const before = item?.session?.state;
    if (!item) { task = next.task; everything = Boolean(next.full_access && next.everything.offered); }
    if (!next.everything.offered) everything = false;
    item = next;
    // The result is a new message of this chat.
    if (before && before !== "finished" && item.session?.state === "finished") window.dispatchEvent(new CustomEvent("eva:chat-result"));
  }

  const look = () => {
    seen = Date.now();
    return request(url, { headers: { "X-Eva-Agent": "active" } });
  };
  async function read() {
    if (!item) box.replaceChildren(loading("Reading the card…"));
    try {
      take(await look());
      keepEnd(draw);
      follow();
    } catch (e) {
      if (!item) box.replaceChildren(e?.status === 404 ? sub(failure(e)) : note(failure(e), "error"), row(action("Try again", read)));
    }
  }

  async function update() {
    const old = JSON.stringify(item.session);
    try { take(await look()); } catch { return; }
    if (JSON.stringify(item.session) !== old) draw();
  }

  // Look again while the session of a card on the screen works, and once when the card comes back
  // to the screen. A hidden page only waits.
  function follow(back = false) {
    if (timer || !(back ? item?.session : ["working", "needs_you", "ready"].includes(item?.session?.state))) return;
    timer = setTimeout(async () => {
      timer = 0;
      if (!box.isConnected) return;
      if (!document.hidden) await update();
      follow();
    }, back ? Math.max(0, seen + LOOK_AGAIN - Date.now()) : LOOK_AGAIN);
  }

  function draw() {
    const open = item.state === "open", state = item.session?.state;
    box.classList.toggle("done", state === "finished");
    box.classList.toggle("todo", state === "needs_you");
    box.replaceChildren(...(open ? plan() : item.state === "dismissed" ? [sub("Not started. Ask again when you need it.")] : started()),
      ...(problem ? [note(problem, "error")] : []));
  }

  function plan() {
    const text = el("textarea", { class: "studio-input folder-task", rows: Math.min(8, Math.max(3, Math.ceil(task.length / 80) + 1)),
      maxLength: 16000, attrs: { "aria-label": "Task" }, on: { input: () => { task = text.value; } } });
    text.value = task;
    text.disabled = busy;
    return [
      el("header", {}, el("strong", { text: "Work in " + item.name }), chip("Not started yet")),
      line("Folder", el("strong", { text: item.folder }), sub(item.exists ? item.holds : "Eva will create it.")),
      sub("Start opens a separate session. Its result comes back here."),
      line("Task", text, sub("Eva also gets what this chat already says" + along(item.files) + ".")),
      line("Model", modelButton()),
      line("Access", access()),
      item.note && note(item.note),
      row(button(busy ? "Starting…" : everything ? "Start with everything allowed" : "Start", start, everything ? "danger" : "primary"),
        button("Not now", dismiss, "quiet")),
    ].filter(Boolean);
  }

  function modelButton() {
    const chosen = model || (item.model.account ? item.model : null);
    return modelMenu({
      id: "folder-model-" + id, place: "work", wide: true, disabled: busy, value: chosen && { account: chosen.account, model: chosen.model, effort: chosen.effort },
      fallback: { name: item.model.name, effort: item.model.level },
      allow: (account, entry) => (entry?.route ? entry.route.work.harness === "eva" : account.engine === "harness"),
      onPick: (pick) => { model = { account: pick.account, model: pick.model, effort: pick.effort || "" }; draw(); },
    });
  }

  function access() {
    const all = item.everything;
    terms ||= allowAllTerms(all);
    const choice = (value, label, detail, disabled = false) => {
      const input = el("input", { type: "radio", name: "folder-access-" + id, checked: everything === value, disabled: busy || disabled,
        on: { change: () => { everything = value; draw(); } } });
      return el("label", { class: "studio-check" }, input, el("span", {}, el("span", { text: label }), sub(detail)));
    };
    return el("div", { class: "folder-access", attrs: { role: "radiogroup", "aria-label": "What Eva does without asking" } },
      choice(false, item.access, does(item.access)),
      choice(true, ALLOW_ALL, all.offered ? "No questions, except for the two groups you leave ticked." : all.reason, !all.offered),
      everything && el("div", { class: "folder-warning" }, terms.parts,
        sub("It covers only this session. You turn it off next to its message box.")));
  }

  function started() {
    const { state, text, id: session } = item.session || { state: "working", text: "" };
    const [word, kind] = STATES[state] || STATES.stopped;
    const href = "#/work/s/" + encodeURIComponent(session || "");
    return [
      el("header", {}, el("strong", { text: "Work in " + item.name }), chip(word, kind)),
      sub(item.folder),
      text && el("div", { class: "folder-result" }, renderMarkdown(text)),
      state === "needs_you" && sub("The session waits for your answer."),
      session && state !== "gone" && row(link(state === "needs_you" ? "Answer in the session" : "Open session", href, state === "needs_you" ? "primary" : "")),
    ].filter(Boolean);
  }

  const act = async (body) => {
    if (busy) return false;
    busy = true; problem = ""; draw();
    let done = false;
    try {
      take(await send(url, body));
      done = true;
    } catch (e) {
      problem = failure(e);
      // The folder may look different now. The next press is about what the card then shows.
      if (e?.code === "folder_changed") take(await look().catch(() => item));
    }
    busy = false; draw(); follow();
    return done;
  };
  const dismiss = () => act({ op: "dismiss" });
  const start = async () => {
    if (!await act({ op: "start", task, everything: everything && terms.ticks(), ...(model ? { model } : {}) }) || !item.session) return;
    announce("Started a session in " + item.name);
    if (box.isConnected) location.hash = "#/work/s/" + encodeURIComponent(item.session.id);
  };

  void read();
  return { box, follow };
}
