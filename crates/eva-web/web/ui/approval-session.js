// What the approval cards of Chat, the agent's screen and Work share: the three ways to say yes,
// the keys, what a step does, and "Allow everything for this session". The warning and its two
// boxes come from Eva.
import { announce, el } from "./dom.js";
import { icon } from "./components.js";
import { askingOffOffer, askingOffRequest, chooseChatMode, request } from "./api.js";

export const ALLOW_ONCE = "Allow once";
// A card of `watch_video` asks a question, and the answer can also count for later videos.
export const isQuestion = (tool) => tool === "watch_video";
export const ALLOW_KIND = "Allow this kind for the session";
export const ALLOW_ALL = "Allow everything for this session";
export const ALLOW_ALL_LABEL = "Allow everything";

const time = (at) => new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

// The two boxes as they stand: { in_my_name, deletes }.
export const boxesFor = (state) => Object.fromEntries((state?.boxes || []).map((box) => [box.id, box.ticked]));

// Follows "Allow everything" in the open chat ({ dot_id, thread_id }) or Work session
// ({ session_id }), or free work between two computers, see free-work.js. A chat without a first
// message is { draft }: the choice waits here until `settle` gets the new chat. `onChange` draws
// again, and `started` is read out when asking stops.
export function followAskingOff(onChange, started = "Eva does not ask in this session.") {
  let target = null, key = "", seq = 0;
  const watch = { state: null, busy: false, error: "", loading: false };
  const draft = (method, boxes) => method === "GET" ? watch.state || askingOffOffer().then(data =>
      data.hosted_chat ? { ...data, ...data.hosted_chat, offered: true, reason: null } : data)
    : { ...watch.state, asking_off: method === "POST", confirmed: true, allowed: [], allowed_count: 0,
      boxes: watch.state.boxes.map((box) => ({ ...box, ticked: boxes?.[box.id] ?? box.ticked })) };
  const run = async (method, boxes, mode) => {
    const mine = ++seq, asked = target, before = JSON.stringify(watch);
    if (method !== "GET") { watch.busy = true; watch.error = ""; onChange(); }
    try {
      // Changing a chat mode also turns off "Allow everything". Share the same
      // sequence so an earlier lookup or a reply for a closed chat cannot undo it.
      if (method === "mode") {
        const reply = await chooseChatMode(asked, mode);
        if (mine !== seq) return false;
        if (reply?.mode !== mode) throw new Error("Eva could not confirm the mode. Try again.");
        if (watch.state) watch.state = { ...watch.state, asking_off: false };
        return true;
      }
      const state = await (asked.draft ? draft(method, boxes) : askingOffRequest(method, asked, boxes));
      if (mine !== seq) return false;
      watch.state = state;
      return true;
    } catch (err) {
      // An older Eva has no such page. Looking never shows an error.
      if (mine === seq && method !== "GET") watch.error = err?.message || "Eva could not save this. Try again.";
      return false;
    } finally {
      if (mine === seq) {
        watch.busy = watch.loading = false;
        if (method !== "GET" || JSON.stringify(watch) !== before) onChange();
      }
    }
  };
  const follow = (next, state = null) => {
    key = JSON.stringify(next); target = next; seq++;
    Object.assign(watch, { state, busy: false, error: "", loading: Boolean(next && !state) });
  };
  watch.follow = (next) => {
    if (JSON.stringify(next) === key) return;
    follow(next);
    if (next) run("GET");
  };
  // A choice that is being saved brings the newest state itself. Looking meanwhile could bring the old one.
  watch.refresh = () => target && !watch.busy ? run("GET") : Promise.resolve(false);
  watch.chooseMode = (mode) => Boolean(target?.dot_id) && !watch.busy && run("mode", null, mode);
  watch.start = async (boxes = boxesFor(watch.state)) => {
    const was = watch.isOff(), done = await run("POST", boxes);
    if (done) announce(was ? "Saved." : started);
    return done;
  };
  watch.end = async () => {
    const done = await run("DELETE");
    if (done) announce("Eva asks again.");
    return done;
  };
  // The first message made the chat, so the choice made before it is saved now.
  watch.settle = async (from, next) => {
    if (!watch.isOff()) return true;
    if (target?.draft !== from) return false;
    const boxes = boxesFor(watch.state);
    // Follow before posting so a render cannot start a competing GET, and a
    // late reply for this thread cannot replace the state of another chat.
    follow(next);
    const done = await run("POST", boxes);
    const saved = boxesFor(watch.state);
    if (done && watch.state?.asking_off === true &&
        Object.keys(boxes).every(id => boxes[id] === saved[id])) return true;
    if (target === next) void watch.refresh();
    return false;
  };
  watch.isFor = (card) => Boolean(target) && card.dot_id === target.dot_id && card.thread_id === target.thread_id;
  watch.scope = () => target;
  watch.place = () => (target?.session_id ? "this Work session" : "this chat");
  watch.offered = () => Boolean(watch.state?.offered && !watch.state.asking_off);
  watch.isOff = () => Boolean(watch.state?.asking_off);
  return watch;
}

// What the warning says, with its two boxes. `ticks()` answers how they stand.
export function allowAllTerms(state) {
  const boxes = state.boxes.map((box) => [box.id, el("input", { type: "checkbox", checked: Boolean(state.confirmed && box.ticked), attrs: { "data-box": box.id } }), box.label]);
  return {
    parts: [
      el("p", { class: "allow-all-warning", text: state.warning }),
      ...boxes.map(([, input, label]) => el("label", { class: "mode-box" }, input, el("span", { text: label }))),
      el("p", { class: "hint", text: state.never }),
    ],
    ticks: () => Object.fromEntries(boxes.map(([id, input]) => [id, input.checked])),
  };
}

// The warning, shown the first time in a chat or session. `onYes` gets the two boxes. `title`,
// `covers` and `yes` are the words for free work between two computers.
export function confirmAllowAll(watch, onYes = watch.start, { title = "Allow everything?", covers = "", yes = ALLOW_ALL_LABEL } = {}) {
  // Back or a link can change the session while its warning is still on screen.
  const scope = watch.scope();
  const terms = allowAllTerms(watch.state);
  const dialog = el("dialog", { class: "dialog allow-all-dialog", id: "allow-all-dialog", attrs: { "aria-labelledby": "allow-all-heading" } },
    el("div", { class: "dialog-head" }, el("h2", { id: "allow-all-heading", class: "dialog-title", text: title })),
    el("div", { class: "dialog-body" }, terms.parts,
      el("p", { class: "hint", text: covers || "It covers only " + (watch.place?.() || "this session") + ", also after Eva restarts. You turn it off next to the message box." })),
    el("div", { class: "dialog-foot allow-all-actions" },
      el("button", { class: "btn", type: "button", text: "Keep asking", attrs: { autofocus: "" }, on: { click: () => dialog.close() } }),
      el("button", { class: "btn danger", type: "button", id: "allow-all-confirm", text: yes, on: { click: () => {
        dialog.close();
        // The close event runs later. A new review can already be opening
        // in another session; don't leave two controls with the same id.
        dialog.remove();
        if (scope === watch.scope()) onYes(terms.ticks());
        else announce("The destination changed. Review access again.");
      } } })));
  dialog.addEventListener("close", () => dialog.remove(), { once: true });
  document.body.append(dialog);
  dialog.showModal();
}

export function allowAllButton(watch, { disabled = false, onYes = watch?.start, cls = "btn sm quiet" } = {}) {
  if (!watch?.offered()) return null;
  const asks = !watch.state.confirmed;
  return el("button", {
    class: cls + " allow-all-btn", type: "button", disabled: disabled || watch.busy, text: ALLOW_ALL,
    attrs: { "data-action": "allow-everything", "aria-haspopup": asks ? "dialog" : null },
    on: { click: () => (asks ? confirmAllowAll(watch, onYes) : onYes(boxesFor(watch.state))) },
  });
}

// Why the button is missing on a card that it would cover, for example at the Safe level.
export function whyNotAll(watch) {
  const state = watch?.state;
  return state && !state.offered && !state.asking_off && state.reason
    ? el("p", { class: "hint allow-all-reason", text: ALLOW_ALL + " is not available. " + state.reason }) : null;
}

const DECIDED = ["approval_decided", "auto_allowed", "policy_auto_approved", "refused", "asking", "access_changed"];

// "Decisions" of a Work session: every answer and every step that a mode let run or refused. It is
// read when it is opened.
export function decisionList(id) {
  const rows = el("ol");
  const load = async () => {
    try {
      const { decisions, total } = await request("/api/local/work-sessions/" + encodeURIComponent(id) + "/decisions");
      rows.replaceChildren(...decisions.reverse().map((row) => el("li", {},
        el("time", { text: time(row.at), attrs: { datetime: row.at } }),
        el("span", {}, row.said, row.step && el("code", { text: row.step })))));
      if (total > decisions.length) rows.append(el("li", { text: "And " + (total - decisions.length) + " earlier ones." }));
      if (!total) rows.append(el("li", { text: "Nothing was decided yet." }));
    } catch (err) {
      rows.replaceChildren(el("li", { text: err?.message || "Eva could not read the decisions. Try again." }));
    }
  };
  const list = el("details", { class: "allowed-list decision-list", on: { toggle: () => list.open && load() } }, el("summary", { text: "Decisions" }), rows);
  // Another answer or step came in.
  list.heard = (state) => {
    if (!list.open || list.wait || !DECIDED.includes(state)) return;
    list.wait = setTimeout(() => { list.wait = 0; if (list.isConnected) load(); }, 1000);
  };
  return list;
}

// The small mark of a step that a person allowed.
export const allowedMark = () => el("span", { class: "allowed-mark", title: "You allowed this" }, icon("check"),
  el("span", { class: "sr-only", text: " You allowed this" }));

const SHORT_LINES = 14, SHORT_CHARS = 1200;

/** The lines of a text as an editor counts them. A line break at the end starts no new one. */
export const lineCount = (text) => text.replace(/\n$/, "").split("\n").length;

/** Whether a text would push the answer buttons far down. */
export const isLong = (text) => lineCount(text) > SHORT_LINES || text.length > SHORT_CHARS;

export const showAll = (text) => { const lines = lineCount(text); return "Show all" + (lines > 1 ? " " + lines + " lines" : ""); };

/** All of a text. A long one starts with its first lines and opens to the whole. `put(text)` gives
 * the content of the box for a text, and `more` are the words that open it. */
export function wholeText(text, attrs = {}, put = (part) => [part], more = showAll(text)) {
  const box = (part) => el("pre", { tabIndex: 0, ...attrs }, ...put(part));
  if (!isLong(text)) return [box(text)];
  const start = text.split("\n").slice(0, 6).join("\n").slice(0, 480);
  return [
    el("div", { class: "ask-start" }, box(start + "\n…")),
    el("details", { class: "ask-all" }, el("summary", { text: more }), box(text)),
  ];
}

/** A step that writes a file, as the lines above the file and the file itself, so that the number of
 * lines is the one of the file. Null when something else stands there. Eva Native writes "File
 * contents, 301 lines (11214 bytes)", in a step of another computer with the path above it. A call
 * of OMP has "Path: notes.md" and other short values, and then "Content:". */
export function writtenFile(text) {
  const own = text.match(/^(?:([^\n]+)\n\n)?(File contents, \d+ lines? \(\d+ bytes\))\n/);
  if (own) return { head: [own[1], own[2]].filter(Boolean), file: text.slice(own[0].length) };
  const omp = text.match(/^((?:[A-Z][\w ]*: [^\n]*\n+)*)Content:\n/);
  return omp && { head: omp[1].split("\n").filter(Boolean), file: text.slice(omp[0].length) };
}

// What a step does and why Eva asks: the full command as a person types it (never shortened), the
// lines of a change, the address of a page, and one sentence with the reason. The folder path stays
// on the title attribute instead of adding another line.
export function stepFacts({ command = "", folder = "", change = "", address = "", why = "" } = {}) {
  return [
    command && el("pre", { tabIndex: 0, class: "ask-command", text: command, attrs: { "aria-label": "Command", ...(folder ? { title: folder } : {}) } }),
    ...(change ? wholeText(change, { class: "ask-change", attrs: { "aria-label": "Change" } }, (part) =>
      part.split("\n").map((line) => el("span", { class: line.startsWith("+") ? "is-new" : line.startsWith("-") ? "is-old" : "", text: line + "\n" }))) : []),
    address && el("p", { class: "ask-line" }, "Address ", el("code", { text: address })),
    why && el("p", { class: "ask-why", text: why }),
  ].filter(Boolean);
}

/** Said on a card that has no Allow because a part of the step is missing in it. */
export const LEFT_OUT = "The agent's program left out a part of this step, so Eva cannot show all of it. Deny it, and ask the agent for a smaller step.";

const PICTURE = /^[\p{Extended_Pictographic}\p{Emoji_Modifier}\p{Regional_Indicator}]$/u;
const JOINS = /^[\p{Script_Extensions=Arabic}\p{Script_Extensions=Syriac}\p{Script_Extensions=Devanagari}\p{Script_Extensions=Bengali}\p{Script_Extensions=Gurmukhi}\p{Script_Extensions=Gujarati}\p{Script_Extensions=Oriya}\p{Script_Extensions=Tamil}\p{Script_Extensions=Telugu}\p{Script_Extensions=Kannada}\p{Script_Extensions=Malayalam}\p{Script_Extensions=Sinhala}\p{Script_Extensions=Myanmar}\p{Script_Extensions=Khmer}\p{Script_Extensions=Mongolian}]$/u;
const MAY_HIDE = /[\p{C}\p{M}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}\u2800\ufffc]/gu;

/** Text with every sign written out that this page would hide or obey, as `visible` of eva-approvals
 * does it for what comes from Eva. Only for text that a page gets as an agent sent it. */
export const writeOut = (said) => String(said).replace(MAY_HIDE, (sign, at, text) => {
  const before = Array.from(text.slice(Math.max(0, at - 2), at)).pop() || " ";
  const next = String.fromCodePoint(text.codePointAt(at + sign.length) || 32);
  const joined = JOINS.test(before) && JOINS.test(next);
  const key = /[0-9#*]/.test(before);
  const stays = sign === "\n" || sign === "\t" ? true
    : sign === "\r" ? next === "\n"
    : sign === "\u200d" ? joined || ((before === "\ufe0f" || PICTURE.test(before)) && PICTURE.test(next))
    : sign === "\u200c" ? joined
    : sign === "\ufe0f" ? PICTURE.test(before) || (key && next === "\u20e3")
    : sign === "\u20e3" && (key || before === "\ufe0f") ? true
    : /^\p{M}$/u.test(sign) && !/^\p{Default_Ignorable_Code_Point}$/u.test(sign) &&
      !/^[\x00-/:-@[-`{-\x7f]$/.test(before) && !/\p{M}{8}$/u.test(text.slice(Math.max(0, at - 16), at));
  const code = sign.codePointAt(0);
  return stays ? sign : code < 160 ? "\\x" + code.toString(16).padStart(2, "0") : "<U+" + code.toString(16).toUpperCase().padStart(4, "0") + ">";
});

export const keysHint = (kind, yes = "allow once") => el("p", { class: "ask-keys", attrs: { "aria-hidden": "true" }, text: "A " + yes + (kind ? " · S for the session" : "") + " · D deny" });

// A, S and D count only while the card itself or one of its buttons has the focus, so nobody
// answers by typing a message.
export function answerKey(ev) {
  if (ev.defaultPrevented || ev.repeat || ev.isComposing || ev.ctrlKey || ev.metaKey || ev.altKey || ev.shiftKey ||
      ev.target.closest("input, textarea, select, dialog, [contenteditable]")) return "";
  if (ev.key === "Enter") return ev.target === ev.currentTarget ? "once" : "";
  return { a: "once", s: "kind", d: "deny" }[ev.key] || "";
}
