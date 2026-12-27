// Unfinished forms outlive a visit to another page, a dismissed dialog and a reload.
//
// A form describes itself once with openDraft(). Leaving its page parks it, and the bar under
// the header links back. The page that owns the form reopens it through onResume(). Copies stay
// in this tab: memory first, sessionStorage for reloads. Password, key and code fields never go to
// storage. From other text, the secrets Eva recognizes are cut out. She cannot recognize every one.
// A copy that is too large is not stored, and one that is a day old is not used.
import { $, announce, el } from "./dom.js";
import { icon } from "./components.js";
import { detectTypedSecrets } from "./secrets.js";
import { flash } from "./studio.js";

const PREFIX = "eva.draft.v1.";
const MESSAGE = "eva.message.v1.";
const LIFETIME = 24 * 60 * 60 * 1000;
const MAX_STORED = 120_000;
const MAX_DRAFTS = 24;
const REMOVED = "[secret not kept]";

// Each draft: {id, kind, key, parent, returnTo, label, state, data, held, busy, scroll, order, at}.
// state is "open" (on screen), "left" (its page was left) or "closed" (dismissed here).
// data can be stored; held (functions, private notes) stays in memory.
const drafts = new Map();
const forms = [];
const openers = new Map();
const views = new Map();
let order = 0;
let loaded = false;

const here = () => window.location.hash || "#/";
const idOf = (kind, key, parent) => (parent ? parent + ">" : "") + kind + ":" + key;
const childrenOf = (id) => [...drafts.values()].filter(d => d.parent === id);
const newest = (list) => list.reduce((best, item) => (!best || item.order > best.order ? item : best), null);

// Puts a scroll position back. Content can arrive later, so it tries again until the person moves.
export function restoreScroll(node, top) {
  if (!node || !top) return;
  const watch = new MutationObserver(() => apply());
  const moves = ["wheel", "touchstart", "pointerdown", "keydown"];
  const stop = () => {
    watch.disconnect();
    for (const name of moves) node.removeEventListener(name, stop);
  };
  const apply = () => {
    node.scrollTop = top;
    if (!node.isConnected || node.scrollTop >= top - 2) stop();
  };
  watch.observe(node, { childList: true, subtree: true });
  for (const name of moves) node.addEventListener(name, stop, { passive: true });
  apply();
}

// Search text, tab and filters of a page, for this tab only.
export function viewState(page) {
  if (!views.has(page)) views.set(page, {});
  return views.get(page);
}

function storage() {
  try { return window.sessionStorage; } catch { return null; }
}

// Drops the whole word around a detected secret, so no tail of a long key remains. Placeholders
// for a pasted secret point into this page's memory and mean nothing after a reload.
function withoutSecrets(text) {
  const found = detectTypedSecrets(text), spans = found.map(({ start, end }) => [start, end]);
  // The part to drop is the group, or the whole match without one. Both reach the end of the match.
  const drop = pattern => {
    for (const match of text.matchAll(pattern)) {
      const end = match.index + match[0].length;
      spans.push([end - (match[1] ?? match[0]).length, end]);
    }
  };
  drop(/\$\$[A-Z0-9_]+:L\$\$/g);
  // A password can be several words, so nothing after its name stays on that line.
  drop(/(?:password|passwd|passphrase)[ \t]*[=:][ \t]*([^\s"'][^\r\n]*)/gi);
  // The secret half of an AWS key has no mark of its own. It is usually pasted beside the first half.
  if (found.some(({ kind }) => kind === "AWS_KEY")) drop(/[A-Za-z0-9/+]{40}/g);
  if (!spans.length) return text;
  let out = "", cursor = 0;
  for (let [start, end] of spans.sort((a, b) => a[0] - b[0] || b[1] - a[1])) {
    while (start > cursor && !/\s/.test(text[start - 1])) start--;
    while (end < text.length && !/\s/.test(text[end])) end++;
    if (end <= cursor) continue;
    out += text.slice(cursor, Math.max(start, cursor)) + REMOVED;
    cursor = end;
  }
  out += text.slice(cursor);
  return out.trim() === REMOVED ? "" : out;
}

function storable(value) {
  if (typeof value === "string") return withoutSecrets(value);
  if (Array.isArray(value)) return value.map(storable);
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, storable(item)]));
  }
  return value;
}

function store(draft) {
  try {
    const { held, busy, ...copy } = draft;
    const text = JSON.stringify({ ...copy, state: busy ? "closed" : draft.state, data: storable(draft.data) });
    if (text.length > MAX_STORED) storage()?.removeItem(PREFIX + draft.id);
    else storage()?.setItem(PREFIX + draft.id, text);
  } catch { /* The copy in memory still works in this page. */ }
}

// A nested form cannot open without its outer one, so they go together. Returns what it removed.
function remove(id) {
  const removed = childrenOf(id).flatMap(d => remove(d.id));
  if (drafts.has(id)) removed.unshift(drafts.get(id));
  drafts.delete(id);
  try { storage()?.removeItem(PREFIX + id); } catch { /* Nothing was stored. */ }
  return removed;
}

function keep(draft) {
  drafts.set(draft.id, draft);
  store(draft);
  while (drafts.size > MAX_DRAFTS) remove([...drafts.values()].reduce((a, b) => (a.order < b.order ? a : b)).id);
}

function valid(draft, id) {
  return draft && typeof draft === "object" && draft.id === id && draft.data && typeof draft.data === "object" &&
    [draft.kind, draft.key, draft.parent, draft.label, draft.returnTo].every(v => typeof v === "string") &&
    draft.returnTo.startsWith("#") && ["left", "closed"].includes(draft.state) &&
    Number.isFinite(draft.order) && Date.now() - draft.at < LIFETIME;
}

// Read stored copies once per page, and only after sign-in: showSignIn() clears them first.
function load() {
  if (loaded) return;
  loaded = true;
  const box = storage();
  if (!box) return;
  for (const name of Object.keys(box).filter(k => k.startsWith(PREFIX))) {
    const id = name.slice(PREFIX.length);
    let draft = null;
    try { draft = JSON.parse(box.getItem(name)); } catch { /* Removed below. */ }
    if (!valid(draft, id)) { box.removeItem(name); continue; }
    drafts.set(id, draft);
    order = Math.max(order, draft.order);
  }
}

// `snapshot` returns the plain values worth keeping, never a secret. `compare` returns the part
// that counts as a change. `held` returns values that must stay in memory. `root` is the form's
// element: following a link inside it keeps even an untouched form, because the person means to
// come back. `restored` marks a form that was filled from a draft.
export function openDraft(kind, { key = "new", label, returnTo = here(), snapshot, compare = snapshot, held,
  root = null, parent = "", restored = false }) {
  const id = idOf(kind, key, parent);
  const form = { id, parent, openedOn: here(), busy: false };
  const reading = () => JSON.stringify(compare());
  let base = reading(), followed = false, ended = false;
  const follow = (event) => { if (event.target.closest?.("a[href^='#']")) followed = true; };
  root?.addEventListener("click", follow, true);

  const dirty = () => restored || childrenOf(id).length > 0 || reading() !== base;
  form.dirty = dirty;
  form.live = () => !ended;
  // A dialog that was just closed is finished, even before its close event arrives.
  const shown = () => !(root instanceof HTMLDialogElement) || root.open;
  form.changed = () => form.busy || (shown() && (followed || dirty()));
  // Defaults that arrive after opening are not the person's change.
  form.rebase = () => { base = reading(); };
  form.capture = (state) => ({
    id, kind, key, parent, returnTo, state, label: typeof label === "function" ? label() : label,
    data: structuredClone(snapshot()), held: held?.() || null, busy: form.busy,
    scroll: $("view-host")?.scrollTop || 0, order: ++order, at: Date.now(),
  });
  // Ends the form without judging its contents. What was parked before stays parked.
  form.end = () => {
    if (ended) return;
    ended = true;
    root?.removeEventListener("click", follow, true);
    forms.splice(forms.indexOf(form), 1);
    if ((drafts.get(id)?.state || "open") === "open") remove(id);
    drawDraftBar();
  };
  // Escape, the close button or a click outside: keep changes and offer them again.
  form.park = () => {
    if (ended) return;
    if (form.busy || dirty()) {
      keep(form.capture("closed"));
      if (!form.busy && !parent) announce("Draft kept. Choose Resume at the top of the page to continue.");
    } else remove(id);
    form.end();
  };
  form.done = () => { remove(id); form.end(); drawDraftBar(); };
  // Cancel means discard. Undo covers a wrong click.
  form.discard = () => {
    const draft = !ended && dirty() ? form.capture("closed") : null;
    const nested = childrenOf(id);
    form.done();
    if (draft) offerUndo([draft, ...nested], draft);
  };
  // While a save is on its way the draft waits, so a returning person cannot send it twice.
  // `complete` says whether the answer finished the whole form.
  form.submit = async (run, complete = () => true) => {
    form.busy = true;
    try {
      const result = await run();
      if (complete()) form.done();
      return result;
    } finally {
      form.busy = false;
      const waiting = drafts.get(id);
      if (waiting?.busy) {
        keep({ ...waiting, busy: false, data: structuredClone(snapshot()) });
        resumeHere(kind, parent);
      }
    }
  };
  // A late answer from the server can change what a parked draft still has to keep.
  form.update = () => {
    const parked = drafts.get(id);
    if (!ended || !parked || parked.state === "open") return;
    if (reading() === base) remove(id);
    else keep({ ...parked, data: structuredClone(snapshot()) });
    drawDraftBar();
  };
  if (drafts.has(id)) drafts.get(id).state = "open";
  forms.push(form);
  drawDraftBar();
  return form;
}

function offerUndo(removed, reopen = null) {
  flash("Draft discarded.", { label: "Undo", run: () => {
    removed.forEach(keep);
    if (!reopen || !resume(reopen)) drawDraftBar();
  } });
}

function changedForms(open) {
  const kept = new Set();
  for (const form of [...open].reverse()) {
    if (!kept.has(form.id) && !form.changed()) continue;
    kept.add(form.id);
    if (form.parent) kept.add(form.parent);
  }
  return open.filter(form => kept.has(form.id));
}

// The first step of every route change, before a page or dialog is taken down.
export function parkOpenDrafts() {
  load();
  const leaving = forms.filter(form => form.openedOn !== here());
  // Outer forms first, so the innermost one is the newest and names the way back.
  for (const form of changedForms(leaving)) keep(form.capture("left"));
  for (const form of leaving) form.end();
}

// A reload or a closed tab gives no other chance to write.
function storeOpenForms() {
  for (const form of changedForms(forms)) store(form.capture("left"));
}
if (typeof window !== "undefined") {
  window.addEventListener("pagehide", storeOpenForms);
  document.addEventListener("visibilitychange", () => { if (document.visibilityState === "hidden") storeOpenForms(); });
}

// A form that was left on this page and should open again, or null.
export function draftHere(kind) {
  load();
  return newest([...drafts.values()].filter(d => d.kind === kind && !d.parent && d.state === "left" && d.returnTo === here()));
}

// The saved values for a form that is about to open, or null.
export function takeDraft(kind, key = "new", parent = "") {
  load();
  const draft = drafts.get(idOf(kind, key, parent));
  return draft && !draft.busy ? draft : null;
}

// What this draft belonged to was deleted.
export function dropDraft(kind, key) {
  remove(idOf(kind, key, ""));
  drawDraftBar();
}

// The owner of a form says how to open it again. `owner` limits that to while its page is shown.
// `parent` names the open form that a nested one belongs to. An opener that cannot continue the
// draft right now returns the reason instead.
export function setOpener(kind, open, { owner = document.body, parent = "" } = {}) {
  openers.set(kind + "|" + parent, { open, owner });
}

// Call this once the page can show the form. Returns whether one opened.
export function onResume(kind, open, where = {}) {
  setOpener(kind, open, where);
  return resumeHere(kind, where.parent);
}

function opener(draft) {
  const known = openers.get(draft.kind + "|" + draft.parent);
  return known?.owner.isConnected ? known.open : null;
}

function resume(draft, asked = false) {
  const open = opener(draft);
  if (!open || draft.busy) return false;
  const problem = open(draft);
  if (typeof problem === "string") {
    if (asked) flash(problem);
    return false;
  }
  if (!draft.parent) restoreScroll($("view-host"), draft.scroll);
  return true;
}

// Back on the page of a form that was left: open it without another click.
export function resumeHere(kind = "", parent = "") {
  load();
  const draft = newest([...drafts.values()].filter(d => d.state === "left" && d.parent === parent && !d.busy &&
    d.returnTo === here() && (!kind || d.kind === kind) && opener(d)));
  const opened = Boolean(draft && resume(draft));
  drawDraftBar();
  return opened;
}

// The form to go back to from another page, or null.
export function pendingReturn() {
  load();
  return newest([...drafts.values()].filter(d => d.state === "left" && d.returnTo !== here()));
}

// The unsent message of a Work session, so a reload does not lose it. Text with a secret is not kept.
export function keepMessage(id, text) {
  try {
    if (text.trim() && text.length <= MAX_STORED && withoutSecrets(text) === text) storage()?.setItem(MESSAGE + id, text);
    else storage()?.removeItem(MESSAGE + id);
  } catch { /* The page still holds the text. */ }
}

export function keptMessage(id) {
  try { return storage()?.getItem(MESSAGE + id) || ""; } catch { return ""; }
}

/** Something short about such a message that is no text of a person, or nothing to forget it. */
export function markMessage(id, mark) {
  try {
    if (mark) storage()?.setItem(MESSAGE + id + ":mark", JSON.stringify(mark));
    else storage()?.removeItem(MESSAGE + id + ":mark");
  } catch { /* The page still knows it. */ }
}
export function markOf(id) {
  try { return JSON.parse(storage()?.getItem(MESSAGE + id + ":mark")); } catch { return null; }
}

// Another person may sign in next.
export function clearDrafts() {
  loaded = true;
  for (const form of [...forms]) form.end();
  drafts.clear();
  views.clear();
  const box = storage();
  if (box) for (const name of Object.keys(box).filter(k => k.startsWith(PREFIX) || k.startsWith(MESSAGE))) box.removeItem(name);
  drawDraftBar();
}

function discardButton(draft, id, ...content) {
  let outer = draft;
  while (drafts.has(outer.parent)) outer = drafts.get(outer.parent);
  return el("button", { class: "btn sm quiet", type: "button", id, title: "Discard this draft",
    attrs: { "aria-label": "Discard draft: " + draft.label },
    on: { click: () => { offerUndo(remove(outer.id)); drawDraftBar(); } } }, ...content);
}

// A form that was dismissed on this page comes first. One left on another page stays beside it.
export function drawDraftBar() {
  const bar = $("draft-bar");
  if (!bar) return;
  const kept = newest([...drafts.values()].filter(d => d.state !== "open" && !d.parent && d.returnTo === here()));
  const back = pendingReturn();
  bar.hidden = !kept && !back;
  bar.replaceChildren(
    !kept ? "" : kept.busy ? el("div", {}, el("span", { text: "Still saving: " + kept.label })) :
      el("div", {}, el("span", { text: "Draft kept: " + kept.label }),
        opener(kept) ? el("button", { class: "btn sm", type: "button", id: "draft-resume", text: "Resume",
          on: { click: () => resume(kept, true) } }) : "", discardButton(kept, "draft-discard", "Discard")),
    !back ? "" : el("div", {}, el("a", { class: "btn sm", id: "draft-return", href: back.returnTo },
      icon("forward"), "Back to " + back.label), discardButton(back, "draft-return-discard", icon("close"))));
}
