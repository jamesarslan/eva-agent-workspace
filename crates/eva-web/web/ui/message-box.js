// The message box of Chat and Work: the row under the text, the list behind "+", the lists behind
// the project and the mode, and the panel with the level of the model. A page passes in what it has.
//
// Lists and panels live outside the page that opened them. When that page is drawn again, the new
// button takes the open one over, with its place, its search and the focus.
import { announce, el } from "./dom.js";
import { icon } from "./components.js";
import { effortLabel } from "./chat-model-picker.js";

const PHONE = 640;
const GAP = 10;
const EDGE = 12;
// A list with more entries than this gets a search field.
const SEARCH_FROM = 8;
// Moving the slider with the keys sets every level on the way. Eva waits this long for the last one.
const SETTLE = 450;
const ORDER = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

let open = null;

// ---------------------------------------------------------------------------
// The row
// ---------------------------------------------------------------------------

/** plus, project, mode, space, the model, `words` (buttons that keep a visible word), the microphone, the round button. */
export function boxRow({ plus, project, mode, words = [], model, voice = null, send, id }) {
  return el("div", { class: "box-row", id }, plus, project, mode, el("span", { class: "box-gap" }), model, words, voice, send);
}

// Changing where a draft goes never submits it.
export function conversationSwitch(id, work, change, hint) {
  const option = (text, here) => el("button", {
    class: "seg-btn", type: "button", text, title: here ? text : hint,
    attrs: { "aria-pressed": String(here) },
    on: { click: () => { if (!here) change(); } },
  });
  return el("div", { class: "segmented composer-switch", id, attrs: { role: "group", "aria-label": "Where to continue" } },
    option("Chat", !work), option("Work session", work));
}

/**
 * The button at the end of the row: an arrow, a square for Stop, or a word where the message does
 * something else. `say({ word, sign, name, title, disabled })` changes it in place.
 */
export function roundButton({ id, type = "button", attrs = {}, on = {}, ...first }) {
  const button = el("button", { type, id, attrs, on });
  let shown = "";
  button.say = ({ word = "", sign = "up", name = word, title = name, disabled = false }) => {
    const key = word + "\n" + sign;
    if (key !== shown) button.replaceChildren(word ? word : icon(sign));
    shown = key;
    button.className = "box-send" + (word ? " has-word" : "") + (sign === "stop" ? " is-stop" : "");
    button.disabled = Boolean(disabled);
    button.setAttribute("aria-label", name);
    button.title = title;
  };
  button.say(first);
  return button;
}

/**
 * A button of the row that opens a list. `list`: { label, entries, onOpen }, see `showList`.
 * `text` is empty for "+". A page that keeps its button calls `button.update` with what changed.
 */
export function listButton(first) {
  let now = first;
  const button = el("button", { type: "button", id: first.id,
    on: { click: () => (open?.id === now.id ? close(true) : showList(now.id, button, now.list)) } });
  const paint = () => {
    button.className = "box-pick " + (now.kind || "") + (now.tone ? " is-" + now.tone : "");
    button.disabled = Boolean(now.disabled);
    button.replaceChildren(icon(now.icon), ...(now.text ? [el("span", { class: "box-pick-text", text: now.text })] : []));
    button.title = now.title || now.name;
    button.setAttribute("aria-label", now.name);
    button.setAttribute("aria-haspopup", "dialog");
    if (now.value !== undefined) button.dataset.value = now.value;
  };
  button.setAttribute("aria-expanded", "false");
  paint();
  button.update = (changes) => {
    now = { ...now, ...changes };
    paint();
    if (open?.trigger !== button) return;
    if (now.disabled) return close(false);
    open.list = now.list;
    open.draw();
  };
  if (open?.id === first.id) adopt(button, first.disabled, () => { open.list = first.list; });
  return button;
}

/**
 * The attached files above the text: { name, facts, kind, picture, bar } each, with the picture and
 * the bar as nodes. `facts` is the length and the size, `kind` marks a video with a play sign. A
 * file that cannot go along has a sentence in `problem` and may have a button in `fix`.
 */
export const boxFiles = (files, onRemove, id = "") => el("ul", { class: "box-files", id: id || null, attrs: { "aria-label": "Attached files" } },
  files.map((file) => el("li", { class: "box-file chat-file is-" + file.kind },
    el("span", { class: "box-file-picture", attrs: { "aria-hidden": "true" } }, file.picture || icon(file.problem ? "notice-info" : "templates")),
    el("span", { class: "box-file-text" }, el("span", { class: "chat-file-name", text: file.name, title: file.name }),
      file.problem ? el("span", { class: "box-file-problem" }, el("span", { text: file.problem }), file.fix && " ", file.fix)
        : file.facts ? el("span", { class: "chat-file-size", text: file.facts }) : null),
    file.bar,
    onRemove ? el("button", { type: "button", class: "box-file-remove", attrs: { "aria-label": "Remove " + file.name, title: "Remove" },
      on: { click: () => onRemove(file) } }, icon("close")) : null)));

// ---------------------------------------------------------------------------
// What lists and panels share: the place above the box, and when they close
// ---------------------------------------------------------------------------

export const closeBox = () => close(false);
export const boxIsOpen = (id) => open?.id === id;

function raise(id, trigger, { side = "left", label, className, draw, keys, onClose }) {
  close(false);
  const root = el("div", { class: "box-card " + className, id: id + "-card", tabIndex: -1,
    attrs: { role: "dialog", "aria-label": label, popover: "manual" }, on: { keydown: (event) => keys(event) } });
  open = { id, trigger, root, side, draw, onClose };
  // A modal makes the rest of the document inert, including a language picker in the body.
  const dialog = trigger.closest("dialog[open]");
  (dialog || document.body).append(root);
  if (dialog) {
    const closeMenu = () => { if (open?.root === root) close(false); };
    dialog.addEventListener("close", closeMenu, { once: true });
    open.onClose = () => { dialog.removeEventListener("close", closeMenu); onClose?.(); };
  }
  root.showPopover?.();
  trigger.setAttribute("aria-expanded", "true");
  document.addEventListener("pointerdown", onOutside, true);
  document.addEventListener("focusin", onOutside);
  addEventListener("hashchange", closeBox);
  addEventListener("resize", place);
  addEventListener("scroll", onScroll, true);
  return root;
}

function close(focus) {
  if (!open) return;
  const { root, trigger, onClose } = open;
  open = null;
  document.removeEventListener("pointerdown", onOutside, true);
  document.removeEventListener("focusin", onOutside);
  removeEventListener("hashchange", closeBox);
  removeEventListener("resize", place);
  removeEventListener("scroll", onScroll, true);
  root.remove();
  trigger.setAttribute("aria-expanded", "false");
  if (focus && trigger.isConnected) trigger.focus({ preventScroll: true });
  onClose?.();
}

function adopt(trigger, disabled, change) {
  if (disabled) return close(false);
  open.trigger = trigger;
  change();
  trigger.setAttribute("aria-expanded", "true");
  requestAnimationFrame(() => {
    if (open?.trigger !== trigger) return;
    if (!trigger.isConnected) return close(false);
    open.draw();
    place();
  });
}

const onOutside = ({ target }) => {
  if (open && !open.root.contains(target) && !open.trigger.contains(target) &&
      target.closest?.("dialog") === open.trigger.closest("dialog")) close(false);
};
const onScroll = ({ target }) => { if (open && !open.root.contains(target)) place(); };

// The page allows no inline styles, so a place is an animation that has already ended.
const spots = new WeakMap();
function put(node, spot, duration = 0) {
  const old = spots.get(node);
  spots.set(node, node.animate(spot, { duration, fill: "forwards" }));
  old?.cancel();
}

function place() {
  if (!open) return;
  const { root, trigger, side } = open;
  if (!trigger.isConnected) return;
  const phone = innerWidth <= PHONE;
  root.classList.toggle("is-sheet", phone);
  if (phone) {
    spots.get(root)?.cancel();
    spots.delete(root);
    return;
  }
  const box = (trigger.closest(".message-box") || trigger).getBoundingClientRect();
  const width = root.offsetWidth;
  const above = box.top - GAP - EDGE, below = innerHeight - box.bottom - GAP - EDGE;
  const up = above >= 260 || above >= below;
  const from = side === "right" ? box.right - width : side === "trigger" ? trigger.getBoundingClientRect().left - EDGE : box.left;
  put(root, {
    left: Math.max(EDGE, Math.min(from, box.right - width, innerWidth - width - EDGE)) + "px",
    maxHeight: Math.max(160, up ? above : below) + "px",
    bottom: up ? innerHeight - box.top + GAP + "px" : "auto",
    top: up ? "auto" : box.bottom + GAP + "px",
  });
}

// ---------------------------------------------------------------------------
// Lists
// ---------------------------------------------------------------------------

/**
 * `entries()` gives "-" for a line, nothing, or
 * { id, icon, text, line, note, tone, disabled, reason, checked, on, boxes, stay, href, dom, pick, more }.
 * Instead of a list it may give null while it is not known yet.
 * `line` stands below the text and `note` at the right. `checked` marks one of several choices, `on`
 * makes a switch, and `boxes` are { id, text, on, pick } below a choice. `pick` runs after the list
 * has closed, or before that with `stay`. `more` is a second list in the same place:
 * { title, entries, load, empty }. `load()` reads it when it opens, and until then `entries()` may
 * give null.
 */
export function showList(id, trigger, list, at = "") {
  const root = raise(id, trigger, { side: list.side || "left", label: list.label, className: "box-list", draw: drawList, keys: listKeys, onClose: list.onClose });
  Object.assign(open, { list, at, query: "", loading: null, root, typed: "", typedAt: 0 });
  drawList();
  place();
  focusFirst();
  list.onOpen?.(() => { if (open?.root === root) { drawList(); place(); } });
}

const shownEntries = (entries) => entries.filter(Boolean)
  .filter((entry, i, all) => entry !== "-" || (i && all[i - 1] !== "-" && i < all.length - 1));

// The entries of the level on screen: null while they load.
function level() {
  const all = open.list.entries();
  if (!all) return { entries: null, more: null };
  const first = shownEntries(all);
  const parent = open.at && first.find((entry) => entry.id === open.at && entry.more);
  if (!parent) {
    open.at = "";
    return { entries: first, more: null };
  }
  const { more } = parent;
  if (more.load && !open.loading) {
    const mine = open.loading = {};
    more.load().then(() => "", (error) => error?.message || "This list could not be read.").then((problem) => {
      if (open?.loading !== mine) return;
      const here = !mine.done && open.root.contains(document.activeElement);
      Object.assign(mine, { done: true, problem });
      const waited = !open.root.querySelector(".box-list-row");
      drawList();
      place();
      if (here && waited) focusFirst();
    });
  }
  const found = more.entries();
  const { done, problem } = open.loading || { done: true };
  return { entries: found ? shownEntries(found) : done ? [] : null, more, problem };
}

function drawList() {
  const { root, list } = open;
  const active = root.contains(document.activeElement) ? document.activeElement : null;
  const held = active?.dataset.entry || (active?.closest(".box-list-find") ? "search" : active?.closest(".box-list-back") ? "back" : "");
  const scroll = root.querySelector(".box-list-rows")?.scrollTop || 0;
  const { entries, more, problem } = level();
  const search = Boolean(more) && (entries || []).filter((entry) => entry !== "-").length > SEARCH_FROM;
  const wanted = open.query.toLowerCase().split(/\s+/).filter(Boolean);
  const fits = (entry) => !wanted.length || (entry !== "-" && wanted.every((word) => (entry.text + " " + (entry.line || "") + " " + (entry.note || "")).toLowerCase().includes(word)));
  const rows = (entries || []).filter(fits).flatMap(rowsOf);
  let field = root.querySelector(".box-list-find");
  if (!search) field = null;
  else if (!field) {
    field = el("label", { class: "box-list-find" }, icon("search"), el("input", { type: "search", placeholder: "Search", autocomplete: "off",
      attrs: { "aria-label": "Search " + more.title, spellcheck: "false" }, on: { input: (event) => { open.query = event.target.value.trim(); drawList(); place(); } } }));
  }
  const note = !entries ? "Loading…" : problem || (rows.length ? "" : wanted.length ? "Nothing fits." : more?.empty || "");
  const parts = [
    more && el("div", { class: "box-list-head" }, el("button", { type: "button", class: "box-list-back", attrs: { "aria-label": "Back", title: "Back" }, on: { click: back } }, icon("chevron")),
      el("strong", { text: more.title })),
    field,
    el("div", { class: "box-list-rows", attrs: { role: "menu", "aria-label": more?.title || list.label } }, rows),
    note && el("p", { class: "box-list-note" + (problem ? " is-problem" : ""), text: note, attrs: { role: "status" } }),
  ].filter(Boolean);
  // The search field stays where it is, so that it keeps the focus and the caret.
  if (field?.isConnected) {
    for (const node of [...root.children]) if (node !== field) node.remove();
    field.before(...parts.slice(0, parts.indexOf(field)));
    field.after(...parts.slice(parts.indexOf(field) + 1));
  } else root.replaceChildren(...parts);
  root.querySelector(".box-list-rows").scrollTop = scroll;
  if (held && held !== "search") (root.querySelector(`[data-entry="${CSS.escape(held)}"]`) || root.querySelector(".box-list-back") || root).focus({ preventScroll: true });
}

function rowsOf(entry) {
  if (entry === "-") return [el("div", { class: "box-list-line", attrs: { role: "separator" } })];
  const choice = entry.checked !== undefined, toggle = entry.on !== undefined;
  const row = el(entry.href && !entry.disabled ? "a" : "button", {
    ...(entry.href && !entry.disabled ? { href: entry.href } : { type: "button" }),
    id: entry.dom, class: "box-list-row" + (entry.tone ? " is-" + entry.tone : ""), tabIndex: -1,
    attrs: {
      role: choice ? "menuitemradio" : toggle ? "menuitemcheckbox" : "menuitem", "data-entry": entry.id,
      "aria-checked": choice ? String(Boolean(entry.checked)) : toggle ? String(Boolean(entry.on)) : null,
      "aria-disabled": entry.disabled ? "true" : null, "aria-haspopup": entry.more ? "menu" : null,
      title: entry.title || null,
    },
    on: { click: (event) => take(entry, event) },
  },
  entry.icon ? icon(entry.icon) : null,
  el("span", { class: "box-list-text" }, el("span", { text: entry.text }),
    entry.disabled && entry.reason ? el("small", { text: entry.reason }) : entry.line ? el("small", { text: entry.line }) : null),
  entry.note ? el("span", { class: "box-list-side", text: entry.note }) : null,
  entry.checked ? el("span", { class: "box-list-check", attrs: { "aria-hidden": "true" } }, icon("check")) : null,
  toggle ? el("span", { class: "model-switch", attrs: { "aria-hidden": "true" } }) : null,
  entry.more ? el("span", { class: "box-list-more", attrs: { "aria-hidden": "true" } }, icon("chevron")) : null);
  return [row, ...(entry.boxes || []).map((box) => el("button", {
    type: "button", class: "box-list-row is-box", tabIndex: -1, disabled: Boolean(box.disabled),
    attrs: { role: "menuitemcheckbox", "data-entry": box.id, "aria-checked": String(Boolean(box.on)) },
    on: { click: () => { box.pick(!box.on); drawList(); } },
  }, el("span", { class: "box-list-box", attrs: { "aria-hidden": "true" } }, box.on ? icon("check") : null), el("span", { class: "box-list-text", text: box.text })))];
}

function take(entry, event) {
  if (entry.disabled) return event.preventDefault();
  if (entry.href && (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button > 0)) return;
  if (entry.more) {
    event.preventDefault();
    Object.assign(open, { at: entry.id, query: "", loading: null });
    drawList();
    place();
    return focusFirst();
  }
  if (entry.stay) {
    event.preventDefault();
    entry.pick();
    // The page may have closed or replaced the list.
    if (open) drawList();
    return;
  }
  if (!entry.pick) return close(false);
  event.preventDefault();
  close(true);
  entry.pick();
}

function back() {
  const from = open.at;
  Object.assign(open, { at: "", query: "", loading: null });
  drawList();
  place();
  open.root.querySelector(`[data-entry="${CSS.escape(from)}"]`)?.focus({ preventScroll: true });
}

const rowNodes = () => [...open.root.querySelectorAll(".box-list-row:not([disabled])")];

// A touch screen keeps its keyboard away until the person taps the search.
function focusFirst() {
  const { root } = open;
  const field = matchMedia("(hover: hover)").matches && root.querySelector(".box-list-find input");
  (field || root.querySelector('.box-list-row[aria-checked="true"]') || rowNodes()[0] || root).focus({ preventScroll: true });
}

function listKeys(event) {
  if (event.isComposing) return;
  const { key, target } = event;
  const rows = rowNodes(), here = rows.indexOf(target), typing = target.matches("input");
  const go = (index) => { rows[(index + rows.length) % rows.length]?.focus(); };
  const plain = !event.ctrlKey && !event.metaKey && !event.altKey;
  if (key === "Escape") open.at ? back() : close(true);
  else if (key === "Tab") return close(true);
  else if (key === "ArrowDown") go(here + 1);
  else if (key === "ArrowUp") go(here < 0 ? rows.length - 1 : here - 1);
  else if (key === "Home" && !typing) go(0);
  else if (key === "End" && !typing) go(rows.length - 1);
  else if (key === "Enter" && typing) rows[0]?.click();
  else if (key === "ArrowRight" && !typing && target.getAttribute("aria-haspopup")) target.click();
  else if (open.at && !typing && ["ArrowLeft", "Backspace"].includes(key)) back();
  else if (key.length === 1 && /\S/.test(key) && plain && !typing) return find(event, rows, here);
  else return;
  event.preventDefault();
  event.stopPropagation();
}

// Typing goes to the search field, or to the next entry that starts with the letters.
function find(event, rows, here) {
  const field = open.root.querySelector(".box-list-find input");
  if (field) return field.focus();
  event.preventDefault();
  const now = Date.now();
  open.typed = (now - open.typedAt < 700 ? open.typed : "") + event.key.toLowerCase();
  open.typedAt = now;
  const from = open.typed.length > 1 ? here : here + 1;
  [...rows.slice(Math.max(0, from)), ...rows.slice(0, Math.max(0, from))]
    .find((row) => row.querySelector(".box-list-text").textContent.trim().toLowerCase().startsWith(open.typed))?.focus();
}

// ---------------------------------------------------------------------------
// The level of the model
// ---------------------------------------------------------------------------

/** The levels of a model that stand in an order. "Model's own" of an own server stays in the menu. */
export const levelsOf = (row) => ORDER.filter((name) => row?.efforts?.includes(name));

/**
 * The panel behind the model button.
 *
 * `read()` gives { name, levels, now, usual } for the model in use: `now` is the level that counts,
 * `usual` the one it has by itself. `set(level)` uses another one, "" for the usual one, and may give
 * a promise. `models()` opens the menu of models. `late` sets the level only when the panel closes,
 * for a program that asks first.
 *
 * `persistent()` is the place for the round button beside the slider and the line below it: it gives
 * { button, line }, both nodes, or nothing.
 */
export function showLevels(id, trigger, given) {
  const root = raise(id, trigger, { side: "right", label: "Level", className: "box-level", draw: drawLevel, keys: levelKeys, onClose: () => settle(state, true) });
  const state = Object.assign(open, { given, wanted: null, saving: false, timer: 0 });
  const slider = el("input", { type: "range", class: "box-slider-input", min: "0", step: "1", attrs: { "aria-label": "Level" }, on: {
    input: () => { state.wanted = state.levels[slider.valueAsNumber]; drawLevel(); },
    change: () => { if (!given().late) { clearTimeout(state.timer); state.timer = setTimeout(() => settle(state), SETTLE); } },
  } });
  Object.assign(state, {
    slider, track: el("div", { class: "box-slider" }),
    title: el("strong", { class: "box-level-name", attrs: { "aria-live": "off" } }),
    model: el("button", { type: "button", class: "box-level-model", on: { click: () => { const { models } = state.given(); close(false); models(); } } }),
    reset: el("button", { type: "button", class: "box-level-reset", on: { click: () => {
      state.wanted = "";
      drawLevel();
      slider.focus({ preventScroll: true });
      if (!given().late) settle(state);
    } } }, icon("reset")),
    fill: el("span", { class: "box-slider-fill" }), dots: el("span", { class: "box-slider-dots" }), extra: el("div", { class: "box-level-extra" }),
    beside: el("div", { class: "box-level-beside" }),
  });
  root.append(
    el("div", { class: "box-level-top" }, el("div", {}, state.title, state.model), state.reset),
    el("div", { class: "box-level-line" }, state.track, state.beside),
    state.extra);
  state.track.append(state.fill, state.dots, slider);
  drawLevel();
  place();
  (given().levels.length ? slider : state.model).focus({ preventScroll: true });
}

/** The new button of the model takes the open panel over. */
export function keepLevels(id, trigger, given) {
  if (open?.id === id && open.slider) adopt(trigger, false, () => { open.given = given; });
}

function drawLevel() {
  const state = open;
  const { name, levels, now, usual, persistent } = state.given();
  if (!levels.length && !persistent) return close(false);
  // A model without levels keeps only its name and what stands beside the slider.
  state.track.hidden = state.title.hidden = !levels.length;
  if (levels.join() !== state.levels?.join()) {
    state.levels = levels;
    state.slider.max = String(levels.length - 1);
    state.dots.replaceChildren(...levels.map(() => el("i")));
  }
  const level = state.wanted === null ? now : state.wanted || usual;
  const at = levels.indexOf(level);
  const text = at < 0 ? "Its own level" : effortLabel(level);
  // A model that does not say its usual level leaves the knob in the middle, without a filled part.
  const spot = at < 0 ? Math.max(0, Math.floor((levels.length - 1) / 2)) : at;
  if (state.slider.valueAsNumber !== spot) state.slider.value = String(spot);
  state.slider.setAttribute("aria-valuetext", text);
  state.slider.classList.toggle("is-unset", at < 0);
  state.title.textContent = text;
  if (state.model.dataset.name !== name) {
    state.model.dataset.name = name;
    state.model.replaceChildren(el("span", { text: name }), icon("chevron"));
    state.model.setAttribute("aria-label", "Model: " + name + ". Choose another one");
  }
  const back = level && level !== usual;
  const said = "Back to " + (usual ? "the usual level, " + effortLabel(usual) : "the model’s own level");
  if (!back && document.activeElement === state.reset) state.slider.focus({ preventScroll: true });
  state.reset.hidden = !back;
  state.reset.title = said;
  state.reset.setAttribute("aria-label", said);
  const share = levels.length > 1 ? spot / (levels.length - 1) : 1;
  const full = at < 0 ? "0%" : "calc(var(--knob) + (100% - var(--knob)) * " + share + ")";
  if (state.full !== full) put(state.fill, { width: full });
  state.full = full;
  const { button = null, line = null } = persistent?.() || {};
  if (state.beside.firstChild !== button) state.beside.replaceChildren(...(button ? [button] : []));
  if (state.extra.firstChild !== line) state.extra.replaceChildren(...(line ? [line] : []));
}

// Only the last level is saved. One that is chosen while another is saved waits for it.
async function settle(state, closing = false) {
  clearTimeout(state.timer);
  if (state.saving || state.wanted === null) return;
  const { now, usual, set } = state.given();
  const level = state.wanted;
  if ((level || usual) === now && !(level === "" && now !== usual)) {
    state.wanted = null;
    return;
  }
  state.saving = true;
  try {
    await set(level);
    announce("Level: " + (level ? effortLabel(level) : usual ? effortLabel(usual) : "the model’s own"));
  } catch (error) {
    announce(error?.message || "The level could not be changed.");
  }
  state.saving = false;
  if (state.wanted !== level) return settle(state, closing);
  state.wanted = null;
  if (open === state) drawLevel();
}

function levelKeys(event) {
  const { key, target, shiftKey } = event, { root, slider } = open;
  if (key === "Tab") {
    // Tab stays in the panel: the slider, the model, the way back to the usual level.
    const stops = [...root.querySelectorAll("button:not([disabled]), input, select")].filter((node) => node.checkVisibility());
    stops[(stops.indexOf(target) + (shiftKey ? stops.length - 1 : 1)) % stops.length].focus();
  } else if (key === "Escape" || (key === "Enter" && target === slider)) close(true);
  else return;
  event.preventDefault();
  event.stopPropagation();
}
