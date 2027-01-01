// A chat or a session on another computer, in the middle of the page like a chat of this Eva: read
// it, write into it, answer what it asks and stop it. While it is open and visible, Eva waits for
// news on that computer. Text from there is only shown. No link, picture or command in it does
// anything here.
import { voiceButton, voiceLeaves, voiceLine, voiceListens, voiceSends } from "./voice.js";
import { joinWords } from "./voice-line.js";
import { announce, el } from "./dom.js";
import { copyButton } from "./chat-actions.js";
import { renderMarkdown } from "./markdown.js";
import { wholeText, writtenFile } from "./approval-session.js";
import { icon } from "./components.js";
import { withoutLinks } from "./chat-references.js";
import { keepMessage, keptMessage, markMessage, markOf } from "./drafts.js";
import { signed, stateOf } from "./hub.js";
import { boxRow, listButton, roundButton } from "./message-box.js";
import { modelMenu } from "./model-menu.js";
import { ask, can, evaAt, missing, pathOf, rowsOf, thereHref, view } from "./other-evas.js";
import { action, chip, failure, field, loading, note, row, select, send, sub } from "./studio.js";

// Events before the end that a session starts with, and seconds that one question waits for news. A
// session tells of its text only between two questions, so it is asked more often while it works.
const TAIL = 600, WAIT = 25, WAIT_SESSION = 5;
// A connection that broke is tried again after this many seconds, as long as somebody looks, and a
// computer that is away is asked for after AWAY.
const AGAIN = 5, AWAY = 20;
// Milliseconds between two questions without news. Clicking through chats leaves no long question behind.
const REST = 1000;
// Seconds until a message that has no answer yet says so.
const SLOW = 6;
const UNFINISHED = "The answer is not finished. Your message stays here: send it afterwards, or press Stop first.";
const UNANSWERED = "This waits for your answer above. Your message stays here: send it afterwards.";
const states = { starting: ["Starting", ""], running: ["Working", ""], needs_you: ["Needs you", "warn"], idle: ["", ""], ended: ["Ended", ""] };
const works = state => state === "starting" || state === "running";
// How the other Eva marks a question whose answer must not travel.
const secret = text => text.startsWith("This asks for a password or a key.");

// A page is about a computer (`there`, its id) and not about a name, which can move to another one.
const work = (there, body, signal) => send(pathOf(there) + "/work", body, signal);
const look = (there, body, signal) => send(pathOf(there) + "/look", body, signal);
const refresh = there => { const eva = evaAt(there); return eva ? ask(eva.name) : Promise.resolve(); };
const names = new Map();
/** What the computer is called now, or was called last. */
function called(there) {
  const eva = evaAt(there);
  if (eva) names.set(there, eva.name);
  return names.get(there) || "that computer";
}
const pause = (ms, signal) => new Promise(done => {
  const timer = setTimeout(done, ms);
  signal.addEventListener("abort", () => { clearTimeout(timer); done(); }, { once: true });
});

/** New for each thing that is started. The other Eva does the same ticket only once, so it is kept
 * until there is an answer. */
const ticket = () => [...crypto.getRandomValues(new Uint8Array(16))].map(b => b.toString(16).padStart(2, "0")).join("");

const DAY = 24 * 3600 * 1000;

/** Whether a result from another computer may still come into this chat by itself. Eva looks for a
 * day, and a later message of the chat brings it. */
export function waitsForResult(messages) {
  const last = messages.findLastIndex(m => m.notices?.some(n => n?.kind === "computer_result"));
  return messages.slice(last + 1).some(m => Date.now() - Date.parse(m.created_at) < DAY
    && m.tools_used?.some(tool => tool?.name === "work_on_computer"));
}

// ---------------------------------------------------------------------------
// The place in the page
// ---------------------------------------------------------------------------

let pane = null;

/** Show what the address names in place of the open chat, which stays below as it is. The page around
 * is drawn again and again, and this part keeps its texts, its place and the focus. */
export function placeThere(viewHost, { there = "", kind = "", id = "", agent = "" } = {}) {
  const key = there && JSON.stringify([there, kind, id, agent]);
  const chat = viewHost?.querySelector(".chat-view:not(.there)");
  if ((pane?.key || "") !== key || (pane && !chat)) voiceLeaves();
  if (pane && (pane.key !== key || !chat)) {
    pane.stop.abort();
    pane.node.remove();
    pane = null;
  }
  viewHost?.classList.toggle("is-there", Boolean(key));
  if (!key || !chat) return;
  const first = !pane, focus = pane?.focus;
  if (first) {
    const stop = new AbortController(), node = el("section", { class: "chat-view there", attrs: { "aria-label": "On " + called(there) } });
    pane = { key, stop, node, focus: null, scroll: null };
    const mine = pane;
    node.addEventListener("focusin", event => { mine.focus = event.target; });
    // Taking the node out for a moment is no reason to forget the focus, moving on to another field is.
    node.addEventListener("focusout", event => { if (event.relatedTarget) mine.focus = null; });
    document.addEventListener("pointerdown", event => { if (!node.contains(event.target)) mine.focus = null; }, { signal: stop.signal });
    viewHost.addEventListener("scroll", () => { if (node.isConnected && viewHost.scrollHeight > viewHost.clientHeight) mine.scroll = atEnd(viewHost) ? null : viewHost.scrollTop; }, { signal: stop.signal, passive: true });
    const address = location.hash;
    const page = { there, id, agent, node, signal: stop.signal, scroller: viewHost, atEnd: () => mine.scroll === null, get name() { return called(there); },
      // Something that was started slowly takes nobody back who is somewhere else by now.
      go: (one) => { if (!stop.signal.aborted && location.hash === address) location.hash = thereHref(there, one); } };
    if (!kind) fresh(page);
    else if (kind === "earlier") void history(page);
    else follow(page, ways[kind] || ways.session);
  }
  chat.hidden = true;
  chat.after(pane.node);
  viewHost.scrollTop = pane.scroll ?? viewHost.scrollHeight;
  if (first) pane.node.querySelector("textarea")?.focus({ preventScroll: true });
  else if (focus?.isConnected && document.activeElement !== focus) focus.focus({ preventScroll: true });
}
const atEnd = node => node.scrollHeight - node.scrollTop - node.clientHeight < 80;

/** The line above: the computer, what it is, and how the way there is when something is wrong. `draw`
 * runs when something about the computer changes. */
function top({ there, node }, title, buttons = [], draw = () => {}) {
  const word = el("span", { class: "hub-state" }), badge = chip(""), name = el("strong");
  const heading = el("h1", { class: "there-title", text: title });
  const place = el("span", { class: "there-project", hidden: true });
  badge.hidden = true;
  view(word, () => {
    const eva = evaAt(there), state = wayTo(there);
    name.textContent = called(there);
    word.className = "hub-state" + (state?.away ? " is-" + state.kind : "");
    word.replaceChildren(...state?.away ? signed(state) : []);
    word.title = eva?.problem?.text || "";
    draw(state);
  });
  node.append(el("div", { class: "studio chat-space-title there-top" },
    el("span", { class: "there-where" }, icon("computer"), name, word), heading, place, badge, ...buttons));
  return {
    heading,
    place(text) { place.hidden = !text; place.textContent = text || ""; },
    say([text, kind = ""]) { badge.hidden = !text; badge.textContent = text; badge.className = "studio-chip " + kind; },
  };
}

/** How the way to this computer is, or nothing as long as nobody knows. */
function wayTo(there) {
  if (missing(there)) return { sign: "!", word: "Not in your list any more", kind: "warn", away: true };
  const eva = evaAt(there);
  return eva && stateOf(eva);
}
const away = there => Boolean(wayTo(there)?.away);
const whyOff = there => called(there) + (missing(there) ? " is not in your list of computers any more." : " is away.") + " Your text stays here.";

// What is on its way, for each message box: { text, all, ticket, after, going, since, lost, failed }. It
// outlives its page, because somebody can look at another chat before there is an answer. A reload
// keeps the ticket and `after`, beside the draft.
const outbox = new Map();
// The box that shows it now.
const boxes = new Map();

async function deliver(key, out, run) {
  Object.assign(out, { going: true, since: Date.now(), lost: false, failed: "" });
  outbox.set(key, out);
  markMessage(key, { ticket: out.ticket, after: out.after });
  try {
    out.where = await run();
    settle(key, out);
  } catch (e) {
    // Nobody knows whether it arrived. The next look at the chat tells.
    if (e?.code === "not_reachable" && out.looks) out.lost = true;
    else out.failed = failure(e);
  }
  out.going = false;
  boxes.get(key)?.(out);
}
/** It arrived. What was typed meanwhile is the next message. */
function settle(key, out) {
  if (outbox.get(key) !== out) return;
  outbox.delete(key);
  markMessage(key);
  if (keptMessage(key).trim() === out.text) keepMessage(key, "");
}
const plain = text => text.replace(/\s+/g, " ").trim().slice(0, 300);

// This list belongs to one Eva. Only an opaque row and its effort go back to it.
// Changing computers, agents or programs must not carry a pending choice along.
function peerModels(page, slot, context, position, paint) {
  const { there, id, signal } = page;
  const notice = el("div", { class: "there-choice", attrs: { "aria-live": "polite" } });
  const address = location.hash;
  let scope, item, name = "", sending = false;
  const here = one => one === item && !signal.aborted && address === location.hash;
  function choose(one, value) {
    if (!here(one) || sending) return;
    one.choice = value;
    one.reviewed = null;
    markMessage(one.key, value);
    if (!value && !can(evaAt(there), "model_choice")) item = null;
    draw();
    context().changed?.();
    paint();
  }
  function draw() {
    const one = item;
    notice.replaceChildren();
    if (!one) {
      slot.hidden = !name;
      slot.textContent = name;
      slot.title = "The model of this chat. Change it on " + page.name + ".";
      return;
    }
    slot.hidden = false;
    slot.title = "";
    const { accounts, current, choice, program } = one;
    const reset = () => choose(one, null);
    const usual = id ? "Keep the last model" : "Use the usual model";
    if (!accounts) {
      slot.textContent = "Loading models…";
      if (one.error) {
        slot.replaceChildren(action("Retry models", reload));
        notice.append(note(one.error, "warn"));
        if (choice) notice.append(action(usual, reset));
      }
      return;
    }
    const value = choice || current;
    const account = accounts.find(a => a.id === value?.account);
    const row = account?.models.find(m => m.id === value.model);
    one.stale = choice && (!row || (choice.effort && !row.efforts.includes(choice.effort)));
    one.review = id && choice && choice.model !== current?.model && !one.stale;
    const options = {
      id: "there-model", label: "Model and effort on " + page.name, levels: true,
      place: program ? "work" : "chat", value: one.stale ? null : value,
      peer: { accounts, name: page.name, reload }, disabled: sending,
      fallback: { name: one.stale ? "Choose again" : name || (program ? "Agent default" : "Choose a model") },
      extra: choice ? [{ name: usual, onPick: reset }] : [],
      onPick: next => choose(one, next),
    };
    if (one.button) one.button.update(options);
    else slot.replaceChildren(one.button = modelMenu(options));
    if (one.stale) notice.append(note("This model or effort is no longer available on " + page.name + ". Choose again.", "warn"));
    if (one.review) {
      const yes = el("input", { type: "checkbox", checked: one.reviewed === position(), on: {
        change: () => { one.reviewed = yes.checked ? position() : null; paint(); },
      } });
      notice.append(el("label", {}, yes, "Share earlier messages with " + row.name + " through " + account.name + "."));
    }
  }
  function reload() {
    scope = "";
    sync();
    paint();
  }
  function sync() {
    const { agent, program = "" } = context();
    const key = "there-model " + JSON.stringify([there, id, agent, program]);
    const capable = program !== "pending" && can(evaAt(there), "model_choice");
    const next = key + capable;
    if (scope === next) return;
    scope = next;
    const choice = markOf(key);
    item = capable || choice ? { key, choice, program } : null;
    const one = item;
    if (one && !capable) one.error = "Update Eva on " + page.name + " to choose a model.";
    draw();
    if (!capable) return;
    work(there, { do: "model_menu", agent, id: id || null }, signal).then(menu => {
      if (!here(one)) return;
      // "This computer" is relative to the sender. Even a service using
      // that name must never look like an account on the viewer's computer.
      const accounts = menu.accounts.map(a => {
        if (!/^this\s+computer$/i.test(a.name.trim())) return a;
        const name = a.local && a.kind === "local" ? page.name : "Account on " + page.name;
        return { ...a, name };
      });
      one.accounts = program ? accounts.map(a => ({ ...a, engine_label: "", models: a.models.filter(m => m.harness === program || m.own_harness === program) }))
        .filter(a => a.models.length) : accounts;
      const account = !program && menu.current && one.accounts.find(a => a.models.some(m => m.id === menu.current.key));
      if (account) one.current = { account: account.id, model: menu.current.key, effort: menu.current.effort };
      draw();
      if (one.choice) context().changed?.();
      paint();
    }).catch(e => {
      if (!here(one)) return;
      one.error = failure(e);
      draw();
      paint();
    });
  }
  return {
    notice, sync,
    show(model) { if (model !== name) { name = model; draw(); } },
    lock(value) {
      sending = value;
      if (item?.button) item.button.disabled = value;
      if (item?.review && item.reviewed != null && item.reviewed !== position()) { item.reviewed = null; draw(); }
    },
    ready: () => !item?.choice || (item.accounts && !item.stale && (!item.review || item.reviewed === position())),
    selected: () => can(evaAt(there), "model_choice") ? item?.choice?.model : undefined,
    native: () => item?.choice && item.accounts
      ? item.accounts.find(a => a.id === item.choice.account)?.models.find(m => m.id === item.choice.model)?.harness === "eva"
      : undefined,
    fields: () => item?.choice ? { model: { key: item.choice.model, effort: item.choice.effort, ...(item.review ? { reviewed: item.reviewed } : {}) } } : {},
    sent(fields) {
      if (!item?.choice || fields?.model?.key !== item.choice.model) return;
      markMessage(item.key);
      item.current = item.choice;
      item.choice = null;
      draw();
    },
  };
}

/** The message box. `put(text, ticket)` sends it and may say what it started, which `then` gets. The
 * draft stays in this tab, for this one chat. `position()` is the number of the last thing said. */
function writer(page, put, { then = () => {}, halt = null, queues = false, extra = [], models = null, about = () => "", position = () => 0, look = null, ready = () => true } = {}) {
  const { there, id, agent, node, signal } = page, key = ["there", there, agent, id].join(" ");
  const said = el("div", { class: "there-said" }), sent = el("div", { class: "there-sent" }), model = el("span", { class: "there-model", hidden: true });
  const box = el("textarea", { class: "chat-input", id: "there-input", rows: 1, value: keptMessage(key) || outbox.get(key)?.text || "",
    attrs: { "aria-label": "Message", placeholder: "Message", maxlength: "32000" }, on: { input: () => {
      const out = outbox.get(key);
      // Another text is another message.
      if (out ? !out.going && box.value.trim() !== out.text : markOf(key)) { outbox.delete(key); markMessage(key); tell(); }
      keepMessage(key, box.value);
      paint();
    } } });
  // Before a reload this may have been sent already.
  const kept = !outbox.has(key) && box.value.trim() && markOf(key);
  if (kept?.ticket) outbox.set(key, { text: box.value.trim(), all: "", ticket: kept.ticket, after: kept.after || 0, looks: Boolean(look), lost: Boolean(look) });
  let told = "", busy = "", halting = false, slow = 0;
  const out = () => outbox.get(key);
  const go = roundButton({ type: "button", id: "there-send", name: "Send", on: { click: () => void press() } });
  // A session takes a message while it works, and a chat does not.
  const mic = "there-voice";
  const hasText = () => box.value.trim() || voiceListens(mic);
  const stops = () => busy && halt && !(queues && hasText());
  const paint = () => {
    const off = away(there);
    picker?.lock(Boolean(out()?.going));
    for (const part of extra) part.inert = Boolean(out()?.going);
    if (stops()) return go.say({ sign: "stop", name: "Stop", disabled: off || halting });
    go.say({ name: "Send", title: off ? whyOff(there) : "Send", disabled: off || !ready() || (picker && !picker.ready()) || Boolean(out()?.going) || !hasText() });
  };
  const picker = models ? peerModels(page, model, models, position, paint) : null;
  /** What became of the message that was sent last. */
  function tell() {
    clearTimeout(slow);
    const one = out(), rest = one?.going ? one.since + SLOW * 1000 - Date.now() : 0;
    if (rest > 0) slow = setTimeout(tell, rest);
    const [text, kind] = !one ? [""] : one.going ? [rest > 0 ? "Sending…" : page.name + " has not answered yet. Your message is still on its way.", ""]
      : one.failed ? [one.failed, "error"]
      : one.lost ? [away(there) ? "Eva looks whether your message arrived when " + page.name + " is back." : "Eva looks whether your message arrived…", "warn"]
      : one.absent ? ["Your message is not there yet. Press Send to try again. It cannot arrive twice.", "warn"] : [""];
    // What stays the same is not read out again.
    if (text === told) return;
    told = text;
    sent.replaceChildren(...text ? [kind ? note(text, kind) : sub(text)] : []);
  }
  /** Show in this box what happened to its message, also when an earlier page sent it. */
  function changed(one) {
    if (outbox.get(key) !== one) {
      picker?.sent(one.fields);
      if (box.value.trim() === one.text) box.value = "";
      keepMessage(key, box.value);
    }
    tell();
    paint();
    if (one.lost) look();
    else if (one.failed) void refresh(there);
    else then(one.where);
  }
  boxes.set(key, changed);
  signal.addEventListener("abort", () => {
    clearTimeout(slow);
    if (boxes.get(key) === changed) boxes.delete(key);
  });
  async function press() {
    if (signal.aborted || go.disabled) return;
    said.replaceChildren();
    if (stops()) {
      halting = true;
      paint();
      try { await halt(); } catch (e) {
        said.replaceChildren(note(failure(e), "error"));
        if (e?.code === "not_reachable") void refresh(there);
      }
      halting = false;
      return paint();
    }
    // Resolve the words before issuing a ticket. A changed destination needs another Send.
    if (voiceSends(mic, about()) || !box.value.trim()) return;
    const fields = picker?.fields() || {};
    const text = box.value.trim(), all = text + about() + JSON.stringify(fields), before = out();
    // The other Eva does one ticket once, so the same message keeps it.
    const one = before && before.text === text && (!before.all || before.all === all) ? before : { text, ticket: ticket(), after: position(), looks: Boolean(look) };
    Object.assign(one, { all, fields, absent: false });
    const done = deliver(key, one, () => put(text, one.ticket, fields));
    paint();
    tell();
    await done;
  }
  box.addEventListener("keydown", event => {
    if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
    event.preventDefault();
    if (!stops() && !go.disabled) return void press();
    if (!box.value.trim()) return;
    const why = away(there) ? whyOff(there) : busy === "needs_you" ? UNANSWERED : busy ? UNFINISHED : "";
    if (!why) return;
    said.replaceChildren(note(why, "warn"));
    announce(why);
  });
  const where = el("span");
  const voice = voiceButton({
    id: mic, input: box, draft: () => key,
    late: (draft, words) => keepMessage(draft, joinWords(keptMessage(draft) || "", words)),
    changed: () => { if (!signal.aborted) paint(); },
    send: destination => {
      if (!signal.aborted && !stops() && destination === about() && box.isConnected && !node.hidden) void press();
    },
  });
  const form = el("div", { class: "chat-composer message-box" }, ...extra, picker?.notice, voiceLine(mic), box,
    boxRow({ plus: el("span", { class: "there-chip" }, icon("computer"), where), model, voice, send: go, id: "there-row" }));
  node.append(el("div", { class: "chat-composer-wrap" }, sent, said, form));
  const draw = () => { where.textContent = page.name; where.parentNode.title = "This message goes to " + page.name; picker?.sync(); tell(); paint(); };
  draw();
  return { said, box, form, paint: draw, selected: () => picker?.selected(), native: () => picker?.native(),
    set(now) {
      // Its reason not to send is over.
      if (busy && !now) said.replaceChildren();
      busy = now;
      paint();
    },
    model(name) {
      if (picker) return picker.show(name);
      model.hidden = !name; model.textContent = name; model.title = "The model of this chat. Change it on " + page.name + ".";
    },
    /** What the person said there. A message that nobody answered for is among it, or it did not arrive. */
    check(all) {
      const one = out();
      if (!one || one.failed) return;
      if (all.some(e => e.number > one.after && plain(e.text) === plain(one.text))) {
        settle(key, one);
        one.lost = false;
        changed({ ...one, where: undefined });
      } else if (one.lost && !one.going) {
        Object.assign(one, { lost: false, absent: true });
        tell();
      }
    } };
}

// ---------------------------------------------------------------------------
// What is said
// ---------------------------------------------------------------------------

/** Markdown from there. An address of its Eva means nothing here. */
function theirs(text) {
  const body = el("div", {}, renderMarkdown(text, { breaks: true }));
  for (const a of body.querySelectorAll("a")) if (!/^https?:/i.test(a.getAttribute("href") || "")) a.replaceWith(...a.childNodes);
  for (const picture of body.querySelectorAll("img,video,audio,iframe")) picture.replaceWith(picture.alt || "");
  return [...body.childNodes];
}

/** `whole`: nothing is added to this text any more. */
function entry(kind, text, agent = "Eva", whole = true) {
  if (kind === "step") return el("p", { class: "other-step", text });
  if (kind === "note") return note(text, "warn");
  const mine = kind === "person";
  return el("article", { class: "chat-msg " + (mine ? "is-user" : "is-assistant") }, el("span", { class: "chat-msg-label", text: mine ? "You" : agent }),
    el("div", { class: "chat-bubble" + (mine ? "" : " md-body") }, mine ? withoutLinks(text) : theirs(text)),
    whole ? el("div", { class: "chat-msg-actions" }, copyButton(mine ? withoutLinks(text) : text)) : null);
}

// How a chat and a session of the Eva there are read and written.
const ways = {
  chat: {
    read: ({ there, agent, id }, after, wait, seen) => ({ do: "chat_read", agent, id, after, wait,
      ...(seen ? { seen } : {}), ...(can(evaAt(there), "chat_attach") ? { with_project: true } : {}) }),
    say: ({ agent, id }, ticket, text) => ({ do: "chat_say", ticket, agent, id, text }),
    answer: ({ agent, id }, request, answer) => ({ do: "chat_answer", agent, id, request, answer }),
    stop: ({ agent, id }) => ({ do: "chat_stop", agent, id }),
  },
  session: {
    read: ({ id }, after, wait) => ({ do: "session_read", id, after, wait }),
    say: ({ id }, ticket, text) => ({ do: "session_say", ticket, id, text }),
    answer: ({ id }, request, answer) => ({ do: "session_answer", id, request, answer }),
    stop: ({ id }) => ({ do: "session_interrupt", id }),
    ends: true,
  },
};

const projectItems = places => places.map(p => [p.id, p.folder ? p.name + " (" + p.folder + ")" : p.name]);

/** A plan restricts one message. It stays with the draft until the peer accepts that message.
 * A saved plan must not silently become a request for changes if the model no longer supports it. */
function fileAccess({ there, id, agent }, redraw) {
  const key = "there plan " + JSON.stringify([there, agent, id]);
  let plan = Boolean(markOf(key)), available = false;
  const pick = value => {
    plan = value;
    markMessage(key, value);
    redraw();
  };
  return {
    fields: () => plan ? { plan: true } : {},
    ready: () => !plan || (available && can(evaAt(there), "chat_attach")),
    sent: () => { if (plan) pick(false); },
    control(status, native) {
      available = native && can(evaAt(there), "chat_attach");
      if (!available) return plan
        ? action("Plan first unavailable · Clear plan", () => pick(false), "quiet", "list")
        : el("span", { class: "there-access" }, icon("shield"), status);
      const label = plan ? "Plan first" : status;
      return listButton({
        id: "there-access", kind: "there-access", icon: plan ? "list" : "shield", text: label, name: "Mode: " + label,
        list: { label: "Access for this message", side: "trigger", entries: () => [
          { id: "usual", icon: "shield", text: status, checked: !plan, pick: () => pick(false) },
          { id: "plan", icon: "list", text: "Plan first", line: "Read and make a plan without changing files for this message.", checked: plan, pick: () => pick(true) },
        ] },
      });
    },
  };
}

/** Choosing a folder keeps this chat and its draft. The peer checks the last message the
 * person saw and refuses to replace a project already chosen on another computer. */
function chatProject({ there, agent, id, signal }, getBox, reread) {
  const bar = el("div", { class: "there-choices" });
  const choose = action("Choose project", open, "quiet", "folder");
  const mode = fileAccess({ there, agent, id }, draw);
  let project, number, picking = false, picked, native = false, changes = false;
  function draw() {
    picking = false;
    if (project === undefined) bar.replaceChildren(...(mode.fields().plan ? [mode.control("", false)] : []));
    else {
      const canPlan = getBox().native() ?? native;
      const status = project && (changes || !native) && canPlan ? "Ask before edits" : "Read-only";
      bar.replaceChildren(...(project ? [] : [choose]), mode.control(status, canPlan));
    }
    getBox().paint();
  }
  async function open() {
    const after = number, cancel = action("Cancel", draw, "quiet");
    picking = true;
    getBox().paint();
    bar.replaceChildren(loading("Loading projects…"), cancel);
    try {
      const { places } = await work(there, { do: "chat_places", agent, model: getBox().selected() }, signal);
      if (signal.aborted || !bar.contains(cancel)) return;
      if (!places.length) return bar.replaceChildren(sub("No projects available on " + called(there) + "."), cancel);
      const apply = action("Use project", async () => {
        picked = places.find(p => p.id === list.value);
        bar.replaceChildren(loading("Adding project…"));
        try {
          await work(there, { do: "chat_attach", agent, id, project: picked.id, after }, signal);
          if (!signal.aborted) void refresh(there);
        } catch (e) {
          if (!signal.aborted) getBox().said.replaceChildren(note(failure(e), "error"));
        }
        // Even a lost response may have changed the folder. Check before allowing Send.
        if (!signal.aborted) {
          project = undefined;
          draw();
          reread();
        }
      });
      const list = select("Project", [["", "Choose project", true], ...projectItems(places)], "", value => { apply.disabled = !value; });
      apply.disabled = true;
      bar.replaceChildren(list, apply, cancel, sub("This chat keeps its history and stays in the project. Previous approvals reset."));
      list.focus();
    } catch (e) {
      if (!signal.aborted && bar.contains(cancel)) bar.replaceChildren(note(failure(e), "error"), action("Try again", open), cancel);
    }
  }
  return {
    bar,
    ready: () => !picking && mode.ready() && (project !== undefined || !can(evaAt(there), "chat_attach")),
    fields: mode.fields,
    sent: mode.sent,
    changed: () => { if (!picking) draw(); },
    current: () => project,
    name: () => project && picked?.id === project ? picked.name : "",
    show(news) {
      choose.disabled = !news.number || news.more || news.state !== "idle";
      if (number === undefined || news.project !== project || native !== Boolean(news.plan) || changes !== Boolean(news.changes)
        || (picking && (choose.disabled || number !== news.number))) {
        project = news.project;
        native = Boolean(news.plan);
        changes = Boolean(news.changes);
        draw();
      }
      number = news.number;
    },
  };
}

/** Follow a chat or a session there, and write to it. */
function follow(page, way) {
  const { there, node, signal, scroller } = page;
  const listed = () => rowsOf(evaAt(there) || {}).find(one => one.id === page.id);
  const agentName = () => evaAt(there)?.overview?.agents?.find(a => a.id === page.agent)?.name || (way.ends ? listed()?.agent : "") || "Eva";
  const log = el("div", { class: "chat-thread", attrs: { role: "log", "aria-label": "Conversation on " + page.name } });
  const said = el("div", { class: "there-log" }), now = el("div", { class: "there-now" }), waits = el("div", { class: "other-waits" }), trouble = el("div"), before = el("div");
  let box = null, head = null, after = 0, state = "", news = null, asked = "", last = null, timer = 0, lost = false, gone = false, mark = "", grows = "", mine = [], start = null;
  const project = way.ends ? null : chatProject(page, () => box, again);
  let canAttach = can(evaAt(there), "chat_attach");

  /** Whoever reads the end sees what is added there. */
  const toEnd = () => page.atEnd() ? () => { scroller.scrollTop = scroller.scrollHeight; } : () => {};
  const end = way.ends && action("End session", async () => {
    end.disabled = true;
    try {
      // Only what the last answer of the Eva there names can be stopped, and this one may be newer.
      await send(pathOf(there), {});
      await send(pathOf(there) + "/act", { do: "session_stop", id: page.id });
      await again();
    } catch (e) { box.said.replaceChildren(note(failure(e), "error")); }
    end.disabled = false;
  }, "quiet");
  const syncHead = () => {
    const row = listed();
    if (row?.title) head.heading.textContent = row.title;
    head.place([way.ends && row?.agent, project?.name() || row?.project].filter(Boolean).join(" · "));
  };
  // What was open here while the computer was away goes on when it is back.
  head = top(page, listed()?.title || (way.ends ? "Session" : "Chat"), [end], state => {
    const back = gone && state && !state.away;
    const changed = project && canAttach !== can(evaAt(there), "chat_attach");
    canAttach = can(evaAt(there), "chat_attach");
    if (head) syncHead();
    if (state) gone = Boolean(state.away);
    box?.paint();
    if ((lost && back) || (changed && box && !gone)) void again();
  });
  syncHead();
  log.append(before, said, now, waits, trouble);
  node.append(log);
  // Something arrived there, so it goes on after a broken connection.
  const reached = () => { if (lost) void again(); };
  box = writer(page, async (text, one, fields) => {
    // An ended session goes on as a new one, or as itself.
    if (state === "ended") return work(there, { do: "session_continue", ticket: one, id: page.id, prompt: text });
    const seen = project?.current() === undefined ? {} : { seen_project: project.current(), seen_after: after };
    await work(there, { ...way.say(page, one, text), ...fields, ...seen, ...project?.fields() });
    return null;
  }, { queues: way.ends, models: !way.ends && (() => ({ agent: page.agent, changed: project.changed })), position: () => after, look: () => { void refresh(there); void again(); },
    extra: project ? [project.bar] : [], ready: project?.ready, about: () => JSON.stringify([project?.current(), project?.fields()]),
    halt: async () => { await work(there, way.stop(page)); reached(); },
    then: started => {
      project?.sent();
      if (!started) return reached();
      if (started.session !== page.id) return page.go({ kind: "session", id: started.session });
      // It has the same address, so this page goes on with it.
      state = "starting";
      head.say(states.starting);
      void again();
    } });

  function show(got) {
    const down = toEnd();
    for (const { number, kind, text } of got.events) {
      if (kind === "person") mine.push({ number, text });
      // A long text comes in pieces.
      if (last && last.number === number && last.kind === kind && kind === "answer") {
        last.text += "\n" + text;
        const node = entry(kind, last.text, agentName());
        last.node.replaceWith(node);
        last.node = node;
      } else {
        last = { number, kind, text, node: entry(kind, text, agentName()) };
        said.append(last.node);
      }
      start ??= number;
    }
    if (got.earlier) moreBefore();
    after = got.number;
    mark = got.mark || "";
    // An older Eva does not tell the side bar by itself.
    if (got.state !== (state || listed()?.state) && !evaAt(there)?.chats) void refresh(there);
    state = got.state;
    project?.show(got);
    syncHead();
    head.say(states[state] || [state]);
    if (got.model) box.model(got.model);
    grows = got.now;
    now.replaceChildren(...got.now ? [works(state) || state === "needs_you" ? entry("answer", got.now, agentName(), false) : sub(got.now)]
      : works(state) ? [loading("Working on " + page.name + "…")] : []);
    box.set(works(state) || (state === "needs_you" && !way.ends) ? state : "");
    if (end) end.hidden = state === "ended";
    // What somebody types into an answer stays there as long as the same things wait.
    const waiting = JSON.stringify(got.waiting);
    if (waiting !== asked) {
      asked = waiting;
      waits.replaceChildren(...got.waiting.map(one => question(page, (request, answer) => work(there, way.answer(page, request, answer)), one, box.said, reached)));
      if (got.waiting.length) announce("This waits for you on " + page.name);
    }
    down();
    if (!got.more) box.check(mine);
  }

  const read = (from, wait, cancel) => work(there, way.read(page, from, wait, wait ? mark : ""), cancel);

  /** What was said before the first thing that stands here. */
  function moreBefore() {
    before.replaceChildren(action("Show earlier", async () => {
      const pending = loading("Reading it on " + page.name + "…");
      before.replaceChildren(pending);
      try {
        const { events, more } = await (way.ends ? stepsBefore(start) : messagesBefore(start));
        if (signal.aborted || !before.contains(pending)) return;
        const height = scroller.scrollHeight;
        said.prepend(...together(events).map(({ kind, text }) => entry(kind, text, agentName())));
        scroller.scrollTop += scroller.scrollHeight - height;
        start = events[0]?.number ?? start;
        before.replaceChildren();
        if (more && events.length) moreBefore();
      } catch (e) {
        if (signal.aborted || !before.contains(pending)) return;
        moreBefore();
        before.append(note(failure(e), "error"));
      }
    }, "quiet"));
  }
  async function messagesBefore(number) {
    const got = await work(there, { do: "chat_read", agent: page.agent, id: page.id, after: 0, wait: 0, before: number }, signal);
    return { events: got.events, more: got.earlier };
  }
  async function stepsBefore(number) {
    const from = Math.max(0, number - 1 - TAIL), events = [];
    for (let at = from; at < number - 1;) {
      const got = await read(at, 0, signal);
      events.push(...got.events.filter(e => e.number < number));
      if (!got.more || got.number <= at) break;
      at = got.number;
    }
    return { events, more: from > 0 };
  }

  async function again() {
    news?.abort();
    clearTimeout(timer);
    lost = false;
    const mineNow = news = new AbortController();
    const cancel = AbortSignal.any([signal, mineNow.signal]);
    if (!said.childElementCount) trouble.replaceChildren(loading("Reading it on " + page.name + "…"));
    try {
      if (!said.childElementCount && !after && way.ends) after = Math.max(0, (await read(Number.MAX_SAFE_INTEGER, 0, cancel)).number - TAIL);
      const cut = way.ends && after > 0 && start === null;
      for (let wait = 0; !document.hidden && !cancel.aborted;) {
        const began = performance.now(), known = [state, grows, asked].join("\n");
        const got = await read(after, wait, cancel);
        if (cancel.aborted) return;
        trouble.replaceChildren();
        if (got.number < after) {
          // A session restarted or an edit replaced the messages we saw.
          before.replaceChildren();
          said.replaceChildren();
          waits.replaceChildren();
          now.replaceChildren();
          asked = "";
          [last, start, after, mine, mark] = [null, null, 0, [], ""];
          wait = 0;
          await pause(REST, cancel);
          continue;
        }
        show(got);
        if (cut && start !== null && !before.childElementCount) moreBefore();
        if (state === "ended" && !got.more) break;
        // Without news, or before the first long question, it takes a breath.
        const quiet = !got.events.length && known === [state, grows, asked].join("\n");
        if (!got.more && (!wait || quiet)) await pause(REST - (wait ? performance.now() - began : 0), cancel);
        wait = got.more ? 0 : way.ends && works(state) ? WAIT_SESSION : WAIT;
      }
      if (!said.childElementCount && !now.childElementCount) now.append(sub("Nothing was said yet."));
    } catch (e) {
      if (cancel.aborted) return;
      lost = true;
      const down = toEnd();
      trouble.replaceChildren(note(failure(e), "warn"), action("Try again", () => { void refresh(there); void again(); }));
      down();
      // A line that broke comes back by itself. A computer that is away says so in the side bar.
      if (e?.code === "not_reachable") {
        if (!away(there)) void refresh(there);
        timer = setTimeout(() => { if (lost && !away(there)) void again(); }, AGAIN * 1000);
      }
    }
  }
  const back = () => { if (document.hidden) news?.abort(); else if (state !== "ended") void again(); };
  document.addEventListener("visibilitychange", back, { signal });
  // Whoever waits for a computer that is away hears soon that it is back.
  const asks = setInterval(() => { if (!document.hidden && evaAt(there)?.problem?.code === "not_reachable") void refresh(there); }, AWAY * 1000);
  signal.addEventListener("abort", () => { clearTimeout(timer); clearInterval(asks); });
  void again();
}

/** The pieces of one long text as one. */
function together(events) {
  const all = [];
  for (const one of events) {
    const last = all.at(-1);
    if (last && one.kind === "answer" && last.kind === one.kind && last.number === one.number) last.text += "\n" + one.text;
    else all.push({ ...one });
  }
  return all;
}

/** A step or a question that waits for the person. `then()` runs when an answer has arrived there. */
function question(page, put, { request, approval, title, text, reason, folder, cut, options }, said, then) {
  const card = el("section", { class: "other-question" });
  if (!text || !title.includes(text)) card.append(el("strong", { text: title }));
  const { head, file } = (approval && writtenFile(text)) || { head: [], file: text };
  card.append(...head.map((line) => el("p", { class: "ask-line", text: line })));
  // Of a step that is too long only its beginning comes here.
  // The question about a folder names its own answers and says what each of them means.
  const named = approval && options.length > 1;
  if (named) card.append(el("p", { text: "The folder is on " + page.name + ". Its programs would run there and not on this computer." }),
    el("p", { class: "other-question-all", text }));
  else if (text) card.append(...approval ? wholeText(file, {}, undefined, cut ? "Show its beginning" : undefined) : [el("p", { text })]);
  if (folder) card.append(el("p", { class: "ask-line" }, "Folder ", el("code", { text: folder })));
  if (reason) card.append(el("p", { text: reason }));
  // The Eva there does not take a yes to it either.
  if (cut) card.append(note("Not all of this step can be shown here. To allow it, open it on " + page.name + ".", "warn"));
  const give = async answer => {
    if (!answer.trim()) return;
    said.replaceChildren();
    for (const node of card.querySelectorAll("button")) node.disabled = true;
    try {
      await put(request, answer);
      card.remove();
      then();
    } catch (e) {
      said.replaceChildren(note(failure(e), "error"));
      for (const node of card.querySelectorAll("button")) node.disabled = false;
    }
  };
  const [yes, no, later] = named ? options : ["Allow", "Deny"];
  if (approval) card.append(row(later && action(later, () => void give("later"), "quiet"), action(no, () => void give("deny")),
    !cut && action(yes, () => void give("allow"), "primary")));
  else if (options.length) card.append(row(...options.map(option => action(option, () => void give(option)))));
  // Under choices that are not the only answer, the Eva there gives a reason.
  if (!approval && (!options.length || reason) && !secret(text)) {
    const box = el("input", { class: "studio-input", type: "text", attrs: { "aria-label": title, maxlength: "4000" } });
    card.append(row(box, action("Answer", () => void give(box.value), "primary")));
  }
  return card;
}

const speakers = { user: "person", assistant: "answer", system: "step", tool: "step" };

/** An earlier session of any program: its text, and a message that goes on with it. */
async function history(page) {
  const { there, id, node, signal, scroller } = page;
  const log = el("div", { class: "chat-thread" }), said = el("div", { class: "there-log" }), more = el("div");
  let box = null;
  top(page, "Earlier session", [], () => box?.paint());
  log.append(more, said);
  node.append(log);
  if (!evaAt(there) || can(evaAt(there), "work")) box = writer(page, (text, one) => work(there, { do: "session_continue", ticket: one, id, prompt: text }),
    { then: started => { if (started) page.go({ kind: "session", id: started.session }); } });
  let before = null;
  async function older() {
    more.replaceChildren(loading("Reading it on " + page.name + "…"));
    try {
      const got = await look(there, { do: "session_history", id, before, limit: 40 }, signal);
      const height = scroller.scrollHeight, first = before === null;
      said.prepend(...got.turns.filter(t => t.text.trim()).map(t => entry(speakers[t.who], t.text, "Agent")));
      scroller.scrollTop = first ? scroller.scrollHeight : scroller.scrollTop + scroller.scrollHeight - height;
      before = got.turns[0]?.number ?? null;
      more.replaceChildren(...got.more ? [action("Show earlier", () => void older(), "quiet")] : said.childElementCount ? [] : [sub("There is no text in this session.")]);
    } catch (e) {
      if (!signal.aborted) more.replaceChildren(note(failure(e), "error"), action("Try again", () => void older()));
    }
  }
  await older();
}

// ---------------------------------------------------------------------------
// A new chat or session there
// ---------------------------------------------------------------------------

const FOLDER = "";
const formOf = there => "there form " + there;

function fresh(page) {
  const { there: computer, node, signal } = page, eva = () => evaAt(computer);
  // What was chosen stays in this tab until something is started there.
  const form = { inProject: false, agent: "eva", chatProject: undefined, project: null, program: "", preset: "", folder: "", ...markOf(formOf(computer)) };
  const title = el("h2", { class: "chat-empty-title" }), choices = el("div", { class: "there-choices" }), cannot = sub(""), only = sub("");
  cannot.hidden = only.hidden = true;
  const intro = el("div", { class: "chat-empty there-new" }, title, cannot, only);
  const keep = () => markMessage(formOf(computer), form);
  const placesByAgent = new Map();
  let box = null, there = null, drawn = "", fallbackNote = "", optionsError = "", checking = false;
  const mode = fileAccess(page, () => { drawn = ""; choose(); });
  const placesKey = () => JSON.stringify([form.agent, box?.selected()]);
  const ready = () => {
    if (!form.inProject) return mode.ready() && (!can(eva(), "chat_place") || placesByAgent.get(placesKey())?.state === "ok");
    if (!there?.programs.some(p => p.id === form.program)) return false;
    if (form.project === FOLDER) return Boolean(form.folder.trim());
    const project = there.projects.find(p => p.id === form.project);
    return Boolean(project && !barred(project, form.program));
  };
  const head = top(page, "New chat", [], () => {
    title.textContent = "What should happen on " + page.name + "?";
    cannot.textContent = "The Eva on " + page.name + " cannot do this yet. Update it there, or choose Open its Eva in the menu of " + page.name + ".";
    only.textContent = eva()?.no_work ? "Chat runs on " + page.name + ". " + eva().no_work
      : "Only chats can be started on " + page.name + " from here, no Work sessions.";
    choose();
    box?.paint();
  });
  node.append(el("div", { class: "chat-thread" }, intro));
  box = writer(page, start, { extra: [choices], about: () => JSON.stringify([form, mode.fields()]), then: opened, ready,
    models: () => form.inProject ? { agent: "eva", program: form.program || "pending" } : { agent: form.agent, changed: choose } });
  node.classList.add("is-start");
  node.append(el("div", { class: "chat-prompts" }));
  choose();

  // Why nobody, or not this agent, can work in a project there.
  const barred = (project, program) => !project?.sandbox ? ""
    : there.no_sandbox ? "No agent can work in this project, because it works only in the sandbox and that computer has none. On Linux the sandbox needs Bubblewrap."
    : program === "eva" ? "Eva Native cannot work in this project, because it works only in the sandbox there. Choose another " + (there.programs.some(p => p.id !== "eva") ? "agent." : "project.") : "";

  function choose() {
    if (!box) return;
    const chats = can(eva(), "chat"), sessions = can(eva(), "work"), hasPlaces = can(eva(), "chat_place"), agents = eva()?.overview?.agents || [];
    if (!agents.some(a => a.id === form.agent)) form.agent = agents[0]?.id || "eva";
    if (eva()?.overview && !(chats && sessions)) form.inProject = !chats && sessions;
    head.heading.textContent = form.inProject ? "New Work session" : "New chat";
    box.paint();
    const placeState = placesByAgent.get(placesKey())?.state || "";
    const key = JSON.stringify([chats, sessions, hasPlaces, can(eva(), "model_choice"), can(eva(), "chat_attach"), box.native(),
      eva()?.no_work || "", agents.map(a => [a.id, a.name]), Boolean(there), form.inProject, placesKey(), placeState]);
    // It is not drawn again while somebody types in it.
    if (key === drawn) return;
    drawn = key;
    only.hidden = !chats || sessions;
    box.form.hidden = Boolean(eva()?.overview) && !chats && !sessions;
    cannot.hidden = !box.form.hidden;
    if (box.form.hidden) return;
    if (form.inProject && !there && !optionsError && !checking) void options();
    choices.replaceChildren(...form.inProject ? projectFields() : chatFields(agents, hasPlaces));
    if (chats && sessions) {
      if (form.inProject) choices.append(sub("Starts a separate history for a terminal agent or sandbox."));
      choices.append(action(form.inProject ? "Back to chat" : "Separate Work session", () => {
        form.inProject = !form.inProject;
        keep();
        drawn = "";
        choose();
        box.box.focus();
      }, "quiet there-session-option", form.inProject ? "chat" : "terminal"));
    }
    box.paint();
  }

  async function loadPlaces(agent) {
    const key = placesKey(), model = box.selected();
    placesByAgent.set(key, { state: "loading" });
    box?.paint();
    try {
      const data = await work(computer, { do: "chat_places", agent, model }, signal);
      placesByAgent.set(key, { state: "ok", data });
    } catch (e) {
      if (signal.aborted) return;
      placesByAgent.set(key, { state: "error", error: failure(e) });
    }
    drawn = "";
    choose();
  }

  function chatFields(agents, hasPlaces) {
    const out = [];
    if (agents.length > 1) {
      out.push(select("Agent", agents.map(a => [a.id, a.name]), form.agent, agent => {
        form.agent = agent;
        form.chatProject = undefined;
        fallbackNote = "";
        keep();
        drawn = "";
        choose();
      }));
    }
    if (!hasPlaces) {
      if (eva()?.overview) out.push(note("The Eva on " + page.name + " chooses the folder itself. Update it to choose here."));
      if (mode.fields().plan) out.push(mode.control("", false));
      return out;
    }
    let entry = placesByAgent.get(placesKey());
    if (!entry) { void loadPlaces(form.agent); entry = placesByAgent.get(placesKey()); }
    if (entry.state === "loading") return [...out, loading("Looking at the projects there…")];
    if (entry.state === "error") {
      return [...out, note(entry.error, "error"), action("Try again", () => { placesByAgent.delete(placesKey()); drawn = ""; choose(); })];
    }
    const { places, usual } = entry.data;
    let chosen = form.chatProject;
    if (chosen === undefined || chosen === null) {
      chosen = usual || "";
    } else if (chosen !== "" && !places.some(p => p.id === chosen)) {
      const next = places.find(p => p.id === usual);
      chosen = next ? next.id : "";
      fallbackNote = "The chosen project is no longer on " + page.name + ". Using " + (next ? next.name : "No project") + " instead.";
      form.chatProject = chosen;
      keep();
    }
    const items = [...projectItems(places), ["", "No project"]];
    const picked = places.find(p => p.id === chosen);
    const status = picked?.changes ? "Ask before edits"
      : picked?.why === "only_looks" ? "Read-only from another computer"
      : picked?.why === "sandbox" ? "Read-only outside the sandbox"
      : "Read-only";
    out.push(select("Project", items, chosen, project => {
      form.chatProject = project;
      fallbackNote = "";
      keep();
      drawn = "";
      choose();
    }));
    if (fallbackNote) out.push(note(fallbackNote, "warn"));
    out.push(mode.control(status, box.native() ?? places.some(p => p.changes)));
    return out;
  }

  async function options() {
    checking = true;
    try { there = await work(computer, { do: "work_options", below: null }, signal); }
    catch (e) { optionsError = failure(e); }
    checking = false;
    if (signal.aborted) return;
    drawn = "";
    choose();
  }

  function projectFields() {
    const retry = () => { optionsError = ""; there = null; drawn = ""; choose(); };
    if (optionsError) return [note(optionsError, "error"), action("Try again", retry)];
    if (!there) return [loading("Looking at the projects there…")];
    if (!there.programs.length) return [note("No Work agents are available on " + page.name + ". Set up an agent there, then check again.", "warn"), action("Check again", retry)];
    form.program ||= there.programs[0]?.id || "";
    form.project ??= there.projects.find(project => !barred(project, form.program))?.id ||
      there.projects.find(project => there.programs.some(p => !barred(project, p.id)))?.id || FOLDER;
    const redo = change => { Object.assign(form, change); keep(); drawn = ""; choose(); };
    // Two projects can have one name, and then only the folder tells them apart.
    const projects = there.projects.map(p => [p.id, there.projects.some(q => q !== p && q.name === p.name) ? p.name + " (" + (p.folder || p.id) + ")" : p.name]);
    const programs = there.programs.map(p => [p.id, p.name]);
    if (!programs.some(([id]) => id === form.program)) programs.unshift([form.program, "Agent unavailable", true]);
    if (form.project && !projects.some(([id]) => id === form.project)) projects.unshift([form.project, "Project unavailable", true]);
    const presets = there.presets.filter(p => p.program === form.program).map(p => p.name);
    if (!presets.includes(form.preset)) form.preset = "";
    const folder = el("input", { class: "studio-input", type: "text", value: form.folder, placeholder: "demo-repo",
      attrs: { list: "other-folders", autocomplete: "off", maxlength: "1024" }, on: { input: () => { form.folder = folder.value; keep(); box.paint(); } } });
    const why = barred(there.projects.find(p => p.id === form.project), form.program);
    return [
      field("Project", select("Project", [...projects, [FOLDER, "Another folder"]], form.project, project => redo({ project }))),
      field("Agent", select("Agent", programs, form.program, program => redo({ program, preset: "" }))),
      !can(eva(), "model_choice") && presets.length && field("Model", select("Model", [["", "The usual model there"], ...presets.map(p => [p, p])], form.preset, preset => { form.preset = preset; keep(); })),
      form.project === FOLDER && field("Folder", folder, "Under the home folder there."),
      form.project === FOLDER && el("datalist", { id: "other-folders" }, ...there.folders.map(name => el("option", { value: name }))),
      why && note(why, "warn"),
    ].filter(Boolean);
  }

  async function start(text, one, fields) {
    if (!form.inProject) {
      const req = { do: "chat_say", ticket: one, agent: form.agent, id: null, text, ...fields, ...mode.fields() };
      if (can(eva(), "chat_place")) {
        const entry = placesByAgent.get(placesKey());
        if (entry?.state !== "ok") throw new Error("Wait for the list of projects.");
        req.project = form.chatProject === undefined || form.chatProject === null ? (entry.data.usual || "") : form.chatProject;
      }
      const started = await work(computer, req);
      return { kind: "chat", id: started.session, agent: req.agent };
    }
    const folder = form.project ? null : form.folder.trim().replace(/^~\//, "").replace(/\/+$/, "");
    if (folder === "") throw new Error("Name the folder.");
    const preset = can(eva(), "model_choice") ? null : form.preset || null;
    const started = await work(computer, { do: "session_start", ticket: one, harness: form.program, preset, prompt: text, project: form.project || null, folder, ...fields });
    return { kind: "session", id: started.session };
  }
  function opened(one) {
    if (!one) return;
    mode.sent();
    markMessage(formOf(computer));
    page.go(one);
  }
}
