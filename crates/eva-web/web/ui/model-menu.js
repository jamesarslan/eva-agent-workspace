// The one menu of models. A button shows the model and its level; the list behind it holds the
// models of every account that are switched on, with search, filters and a side menu for the level.
//
// The list lives outside the page that opened it. When that page is drawn again, the new button
// takes the open list over, with its search and its place in the list.
import { announce, el, formatDateTime } from "./dom.js";
import { icon } from "./components.js";
import { effortLabel, effortText } from "./chat-model-picker.js";
import { boxIsOpen, closeBox, keepLevels, levelsOf, showLevels } from "./message-box.js";
import { openAddModel, openEditModels } from "./model-edit.js";
import {
  changeMenu, findRow, isNitro, loadMenu, menuProblem, menuRefreshing, menuView, NITRO_WARNING,
  refreshMenu, rowName, searchMenu, takeRow, watchMenu,
} from "./model-store.js";
import { takeoverQuestion } from "./takeover-question.js";

const FILTERS = {
  favourite: ["Favourites", (row) => row.favourite],
  plans: ["Subscriptions", (row, account) => ["chatgpt", "claude", "antigravity", "plan"].includes(account.kind)],
  ready: ["No known issue", (row, account) => account.state === "ready" && !account.found && !account.fix && !account.problem],
  free: ["Free", (row) => row.free],
  local: ["On your computers", (row, account) => account.local],
  images: ["Can see pictures", (row) => row.images === true],
  video: ["Can watch video", (row) => row.video === true],
  tools: ["Can use tools", (row) => row.tools === true],
};
// Programs that Eva starts for Chat only.
const NOT_IN_WORK = new Set(["agy", "pi"]);
const PROVIDERS_KEY = "eva.models.providers";
const PHONE = 640;
const GAP = 6;

const localFilters = new Set();
let open = null;

export const fill = (node, ...parts) => {
  node.replaceChildren(...parts.flat().filter(Boolean));
  return node;
};

function savedProviders() {
  if (open?.config.peer) return open.providers;
  try {
    const ids = JSON.parse(localStorage.getItem(PROVIDERS_KEY) || "[]");
    return new Set(Array.isArray(ids) ? ids.filter(id => typeof id === "string") : []);
  } catch {
    return new Set();
  }
}

function saveProviders(ids) {
  if (open?.config.peer) { open.providers = new Set(ids); return; }
  try {
    localStorage.setItem(PROVIDERS_KEY, JSON.stringify([...ids]));
  } catch { /* The choice then lasts until the page is closed. */ }
}

// The facts a person chooses by. What a provider did not say is left out.
export function modelFacts(row, account) {
  const price = row.price;
  const money = (n) => "$" + (n >= 10 ? n.toFixed(0) : n.toFixed(2).replace(/\.?0+$/, ""));
  return [
    row.context ? contextSize(row.context) + " context" : "",
    row.images ? "sees pictures" : "",
    row.video ? "watches video" : "",
    row.tools ? "uses tools" : "",
    isNitro(account, row) ? NITRO_WARNING : row.free ? "free" : price && price.input != null && price.output != null
      ? money(price.input) + " in, " + money(price.output) + " out per 1M tokens" : "",
  ].filter(Boolean);
}

export function contextSize(tokens) {
  if (tokens >= 1_000_000) return (tokens / 1_000_000).toFixed(1).replace(/\.0$/, "") + "M";
  return Math.round(tokens / 1000) + "K";
}

// Whether a place can use a row. An API model without a route yet gets one when it is chosen.
function usable(config, account, row) {
  const works = config.place !== "work" || !row.route || Boolean(row.route.work.harness);
  return works && (!config.allow || config.allow(account, row));
}

// A peer supplies a read-only menu. Its row is resolved there on send, never
// through this computer's model store, provider list or sign-in.
const picked = (config, account, row, effort, program) => config.peer
  ? { account: account.id, model: row.id, effort: effort || "" }
  : takeRow(account, row, effort, program);

// The level on the button. One that nobody chose says so, in a second part that a narrow button
// leaves out. `used` is what the last answer was told.
function levelParts(level, row, used) {
  if (level) return [effortLabel(level)];
  if (used) return used.split(/(?=, )/);
  if (!row.default_effort) return row.own_effort && row.efforts?.length ? ["The model's own"] : [];
  return [effortLabel(row.default_effort), row.own_effort && ", the model's own"].filter(Boolean);
}

/**
 * The button that opens the menu.
 *
 * `allow(account, row)`: leave out what a place cannot use; `row` is null for an account whose
 * models are not known yet. `note(row)`: what the page itself knows about a model, shown beside
 * its name and found by the search.
 *
 * `id`: the ID of the button. `value`: what is used now, see `findRow`. `fallback`: { name, effort,
 * title } to show while the menu does not know it, with `default_effort`, `own_effort` and `efforts`
 * as in a row. `used`: the level of the last answer in words, when nobody chose one. `place`: "chat" or "work". `extra`: rows of the
 * page itself above the models, { name, detail, active, shown, onPick }, where `shown` is the text
 * of the button while the row is active. `programs`: the agents { id, label } that a person can fix
 * for one model. `program`: the agent { id, label } that stays the same here. `onPick` gets a finished choice. A page that keeps its
 * button calls `trigger.update` with what changed.
 *
 * `levels`: in the message box a press opens the panel with the level first, and the menu behind the
 * model's name. A model without levels opens the menu, unless there is `persistent(row)`: it gives what
 * `showLevels` puts beside the slider for this model, and whether it is `on`. `late`: see `showLevels`. A row
 * of `extra` that stands for a model names it in `uses` and takes a level in `onLevel`. `accountsHref`:
 * the page where a person adds an account, for a page that keeps its draft meanwhile. `thisChat`: a
 * choice counts for the open chat, so the menu says so and offers the default for new chats beside it.
 * `programsBelow`: the rows of `extra` are programs without models in the menu, so they stand last.
 */
export function modelMenu(config) {
  const trigger = el("button", {
    type: "button", id: config.id, class: "model-trigger" + (config.wide ? " is-wide" : ""), disabled: Boolean(config.disabled),
    attrs: { "aria-haspopup": "dialog", "aria-expanded": "false" },
    on: { click: () => {
      if (open?.config.id === config.id) return close(true);
      if (boxIsOpen(config.id)) return closeBox();
      if (config.levels && (given().levels.length || config.persistent)) return showLevels(config.id, trigger, given);
      show(config, trigger);
    } },
  });
  const given = () => {
    const own = config.extra?.find(row => row.active);
    const found = findRow(own ? own.uses : config.value, config.peer);
    const usual = levelsOf(found?.row).find(name => name === found.row.default_effort) || "";
    return {
      name: found ? rowName(found.row) : "", levels: levelsOf(found?.row), usual,
      now: (own ? own.shown?.effort : found?.effort) || usual, late: config.late,
      persistent: config.persistent && (() => config.persistent(found?.row)),
      models: () => show(config, trigger),
      // The program that runs this model stays the same.
      set: async (name) => own ? own.onLevel(name)
        : config.onPick(await picked(config, found.account, found.row, name, config.program?.id ?? config.value.engine)),
    };
  };
  const paint = () => {
    const found = findRow(config.value, config.peer);
    const active = config.extra?.find(row => row.active);
    const own = active?.shown || (active ? { name: active.name } : config.fallback || {});
    const known = found && !active;
    const name = known ? rowName(found.row) : own.name || "Choose a model";
    const parts = levelParts(known ? found.effort : own.effort, known ? found.row : own, config.used);
    const shown = parts.join("");
    const persists = Boolean(config.persistent?.(found?.row).on);
    const title = known ? found.row.model || name : own.title || name;
    fill(trigger, el("span", { class: "model-trigger-name", text: name }),
      shown && el("span", { class: "model-trigger-effort" }, parts[0], parts[1] && el("span", { text: parts[1] })),
      persists && icon("infinite"),
      el("span", { class: "custom-select-chevron" }, icon("chevron")));
    trigger.title = title + (known ? " · " + found.account.name : "") + (parts[1] ? " · " + shown : "");
    trigger.setAttribute("aria-label", (config.label || "Model and effort") + ": " + [name, shown, persists && "Persistent"].filter(Boolean).join(" · "));
  };
  paint();
  let placed = false;
  const stop = !config.peer && watchMenu(() => {
    placed ||= trigger.isConnected;
    if (placed && !trigger.isConnected) return stop();
    paint();
  });
  trigger.update = (changes) => {
    Object.assign(config, changes);
    trigger.disabled = Boolean(config.disabled);
    paint();
    if (open?.trigger === trigger) draw();
    if (config.levels) keepLevels(config.id, trigger, given);
  };
  // Straight to the menu, for "/model".
  trigger.openMenu = () => { if (!trigger.disabled) show(config, trigger); };
  if (!config.peer && !menuView()) loadMenu();
  if (open?.config.id === config.id) adopt(config, trigger);
  if (config.levels) keepLevels(config.id, trigger, given);
  return trigger;
}

export const closeModelMenu = () => close(false);

function adopt(config, trigger) {
  if (config.disabled) return close(false);
  open.config = config;
  open.trigger = trigger;
  trigger.setAttribute("aria-expanded", "true");
  requestAnimationFrame(() => {
    if (open?.trigger !== trigger) return;
    if (!trigger.isConnected) return close(false);
    draw();
    position();
  });
}

function show(config, trigger) {
  close(false);
  const search = el("input", {
    type: "search", class: "model-menu-search", id: config.id + "-search", autocomplete: "off",
    placeholder: config.peer ? "Models on " + config.peer.name : config.thisChat ? "Model for this chat" : "Search models",
    attrs: { role: "combobox", "aria-label": "Search models", "aria-expanded": "true", "aria-controls": config.id + "-list",
      "aria-autocomplete": "list", spellcheck: "false" },
    on: { input: () => { open.query = search.value.trim(); open.active = null; lookFurther(); draw(); } },
  });
  const tool = (name, text) => el("button", {
    type: "button", class: "model-menu-tool", attrs: { "data-tool": name, "aria-expanded": "false" },
    on: { click: () => { open.panel = open.panel === name ? "" : name; draw(); } },
  }, el("span", { text }), name === "providers" ? icon("chevron") : null);
  const list = el("div", { class: "model-menu-list", id: config.id + "-list", attrs: { role: "listbox", "aria-label": "Models" },
    on: { click: onListClick, mouseover: onListOver, scroll: () => { if (open?.side) position(); } } });
  const root = el("div", { class: "model-menu", id: config.id + "-menu", tabIndex: -1,
    attrs: { role: "dialog", "aria-label": config.label || "Choose a model", popover: "manual" }, on: { keydown: onKey } });
  open = { config, trigger, root, search, list, query: "", active: null, panel: "", side: null, further: [], stopSearch: null,
    filters: config.peer ? new Set() : localFilters, providers: new Set(),
    filterTool: tool("filters", "Filter"), providerTool: tool("providers", "All providers"),
    panelBox: el("div", { class: "model-menu-panel", hidden: true }),
    foot: el("div", { class: "model-menu-foot" }), sideBox: el("div", { class: "model-menu-side", hidden: true }) };
  root.append(
    el("div", { class: "model-menu-main" },
      el("div", { class: "model-menu-top" }, el("label", { class: "model-menu-field" }, icon("search"), search), open.filterTool, open.providerTool),
      open.panelBox, list, open.foot),
    open.sideBox,
  );
  // Inside an open dialog, so that the list is not behind it.
  (trigger.closest("dialog") || document.body).append(root);
  root.showPopover?.();
  trigger.setAttribute("aria-expanded", "true");
  if (!config.peer) open.stop = watchMenu(() => { if (open?.root === root) { lookFurther(); draw(); position(); } });
  draw();
  position();
  list.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "center" });
  document.addEventListener("pointerdown", onOutside, true);
  document.addEventListener("focusin", onOutside);
  addEventListener("hashchange", onLeave);
  addEventListener("resize", position);
  addEventListener("scroll", onScroll, true);
  // A touch screen keeps its keyboard away until the person taps the search.
  (matchMedia("(hover: hover)").matches ? search : root).focus({ preventScroll: true });
  config.onOpen?.();
  if (config.peer) return;
  if (!menuView() || menuProblem()) loadMenu({ force: true });
  else loadMenu({ force: true }).then(view => { if (view?.stale) refreshMenu({ stale: true }); });
}

function close(focus) {
  if (!open) return;
  const { root, trigger, stop, stopSearch } = open;
  stopSearch?.();
  stop?.();
  open = null;
  document.removeEventListener("pointerdown", onOutside, true);
  document.removeEventListener("focusin", onOutside);
  removeEventListener("hashchange", onLeave);
  removeEventListener("resize", position);
  removeEventListener("scroll", onScroll, true);
  root.remove();
  trigger.setAttribute("aria-expanded", "false");
  if (focus && trigger.isConnected) trigger.focus({ preventScroll: true });
}

const onLeave = () => close(false);
const onOutside = (event) => {
  if (open && !open.root.contains(event.target) && !open.trigger.contains(event.target)) close(false);
};
const onScroll = (event) => { if (open && !open.root.contains(event.target)) position(); };

// The page allows no inline styles, so a place is an animation that has already ended.
const spots = new WeakMap();
function put(node, place) {
  spots.get(node)?.cancel();
  spots.delete(node);
  if (place) spots.set(node, node.animate(place, { duration: 0, fill: "forwards" }));
}

function position() {
  if (!open) return;
  if (!open.trigger.isConnected) return close(false);
  const { root, trigger, sideBox } = open;
  const phone = innerWidth <= PHONE;
  root.classList.toggle("is-sheet", phone);
  if (phone) {
    put(root);
    put(sideBox);
    return;
  }
  // In the message box the list stands above the box, never over the text.
  const around = trigger.closest(".message-box");
  const at = (around || trigger).getBoundingClientRect();
  const width = Math.min(400, innerWidth - 24);
  const above = at.top - GAP - 12, below = innerHeight - at.bottom - GAP - 12;
  const up = below < 440 && above > below;
  const left = Math.max(12, Math.min(around ? at.right - width : at.left, innerWidth - width - 12));
  put(root, {
    width: width + "px", left: left + "px",
    maxHeight: Math.max(220, Math.min(560, up ? above : below)) + "px",
    bottom: up ? innerHeight - at.top + GAP + "px" : "auto",
    top: up ? "auto" : at.bottom + GAP + "px",
  });
  if (!open.side) return;
  // The side menu goes where there is room: right, left, or over the list.
  const box = root.getBoundingClientRect(), side = 232;
  const place = box.right + GAP + side <= innerWidth - 8 ? "right" : box.left - GAP - side >= 8 ? "left" : "over";
  root.classList.toggle("side-over", place === "over");
  if (place === "over") {
    put(sideBox);
    return;
  }
  put(sideBox, { width: side + "px" });
  const row = open.rows?.get(open.side)?.getBoundingClientRect();
  const height = Math.min(sideBox.scrollHeight + 2, innerHeight - 16);
  const top = Math.max(8, Math.min(row ? row.top - 4 : box.top, innerHeight - height - 8));
  put(sideBox, {
    width: side + "px", left: (place === "right" ? box.width + GAP - 1 : -side - GAP - 1) + "px",
    top: top - box.top - 1 + "px", maxHeight: innerHeight - 16 + "px",
  });
}

const words = (text) => text.toLowerCase().split(/\s+/).filter(Boolean);
const keyOf = (account, row) => account.id + "\n" + row.id;

// The rows to show, by account. The tool's own choice of a model shows only when it is the one in
// use or when the account has nothing else to offer.
function groups() {
  const { config, query, filters } = open;
  const providers = savedProviders();
  const wanted = words(query);
  const now = findRow(config.value, config.peer);
  const asked = [...filters].map(name => FILTERS[name][1]);
  // An account without a list yet stays in sight only where its models could be used.
  const accounts = ((config.peer || menuView())?.accounts || []).filter(account => account.models.some(row => row.route && usable(config, account, row)) ||
    (config.allow ? config.allow(account, null) : config.place !== "work" || !NOT_IN_WORK.has(account.engine)));
  const all = accounts.map(account => {
    const rows = account.models.filter(row => {
      if (!usable(config, account, row)) return false;
      if (!row.id && account.models.length > 1 && !(now?.account.id === account.id && now.row.id === "")) return false;
      if (!asked.every(fits => fits(row, account))) return false;
      const text = [rowName(row), row.id, row.model, account.name, account.kind, config.note?.(row)].join(" ").toLowerCase();
      return wanted.every(word => text.includes(word));
    });
    rows.sort((a, b) => Number(b.favourite) - Number(a.favourite));
    return { account, rows };
  });
  const shown = all.filter(({ account }) => !providers.size || providers.has(account.id));
  return { shown: shown.length ? shown : all, now };
}

const canStar = (account, row) => !open.config.peer && row.id && (row.route || !isNitro(account, row));

function rowNode(account, row, current, further) {
  const { config } = open;
  const name = rowName(row);
  const level = current ? current.effort : row.effort;
  const key = keyOf(account, row);
  const label = el("span", { class: "model-row-name", text: name });
  const note = further ? account.name : config.note?.(row) || (row.detail !== name && row.detail);
  const node = el("div", {
    class: "model-row" + (row.favourite ? " is-favourite" : ""), id: config.id + "-row-" + open.rows.size,
    attrs: { role: "option", "aria-selected": String(Boolean(current)), "data-account": account.id, "data-model": row.id, title: row.model || name },
  },
  canStar(account, row) ? el("span", { class: "model-row-star", attrs: { "data-act": "star", "aria-hidden": "true" } }, icon("star")) : el("span", { class: "model-row-star is-empty" }),
  isNitro(account, row) ? el("span", { class: "model-row-nitro" }, label, el("small", { text: "Nitro may cost more." })) : label,
  note ? el("span", { class: "model-row-note", text: note }) : null,
  level ? el("span", { class: "model-row-level", text: effortLabel(level) }) : null,
  current ? el("span", { class: "model-row-check", attrs: { "aria-hidden": "true" } }, icon("check")) : null,
  el("span", { class: "model-row-more", attrs: { "data-act": "side", "aria-hidden": "true" } }, icon("chevron")));
  open.rows.set(key, node);
  open.data.set(key, { account, row });
  return node;
}

function draw() {
  if (!open) return;
  const { config, list, query, filters } = open;
  const scroll = list.scrollTop;
  const view = config.peer || menuView();
  open.rows = new Map();
  open.data = new Map();
  const { shown, now } = groups();
  const active = config.extra?.some(row => row.active);
  const nodes = [];
  const wanted = words(query);
  const extras = (config.extra || []).filter(row => wanted.every(word => (row.name + " " + (row.detail || "")).toLowerCase().includes(word)));
  const ownRows = () => (filters.size || savedProviders().size ? [] : extras).map(row => {
    const key = "extra\n" + row.name;
    const node = el("div", { class: "model-row is-own", id: config.id + "-row-" + open.rows.size,
      attrs: { role: "option", "aria-selected": String(Boolean(row.active)) } },
    el("span", { class: "model-row-star is-empty" }), el("span", { class: "model-row-name", text: row.name }),
    row.detail ? el("span", { class: "model-row-note", text: row.detail }) : null,
    row.active ? el("span", { class: "model-row-check", attrs: { "aria-hidden": "true" } }, icon("check")) : null);
    open.rows.set(key, node);
    open.data.set(key, { extra: row });
    return node;
  });
  if (!config.programsBelow) nodes.push(...ownRows());
  const narrowed = Boolean(wanted.length || filters.size);
  for (const { account, rows } of shown) {
    const note = groupNote(account, rows);
    if (!rows.length && (narrowed || !note)) continue;
    nodes.push(el("div", { class: "model-group", attrs: { role: "presentation" } },
      el("span", { class: "model-group-name", text: account.name }),
      el("span", { class: "model-group-note", text: runsIn(account) ? "runs in " + runsIn(account) : "" })));
    if (note) nodes.push(note);
    for (const row of rows) nodes.push(rowNode(account, row, !active && now?.account.id === account.id && now.row.id === row.id ? now : null));
  }
  const extra = [];
  for (const account of open.further) {
    const current = shown.find(group => group.account.id === account.id);
    if (!current) continue;
    let warned = current.rows.length > 0;
    for (const row of account.models) {
      if (open.rows.has(keyOf(account, row)) || !usable(config, account, row)) continue;
      if (![...filters].every(name => FILTERS[name][1](row, current.account))) continue;
      if (!warned) {
        const note = groupNote(current.account, [row]);
        if (note) extra.push(note);
        warned = true;
      }
      extra.push(rowNode(account, row, null, true));
    }
  }
  if (extra.length) nodes.push(el("div", { class: "model-group", attrs: { role: "presentation" } },
    el("span", { class: "model-group-name", text: "Not in your menu yet" }), el("span", { class: "model-group-note", text: "choosing one adds it" })), ...extra);
  const programs = config.programsBelow ? ownRows() : [];
  if (programs.length) nodes.push(el("div", { class: "model-group", attrs: { role: "presentation" } },
    el("span", { class: "model-group-name", text: "Other programs" })), ...programs);
  if (!open.rows.size && !nodes.length) nodes.push(emptyNote(view, narrowed));
  fill(list, nodes);
  list.scrollTop = scroll;
  drawTools();
  drawFoot();
  if (open.active && !open.rows.has(open.active)) open.active = null;
  if (query && !open.active) open.active = open.rows.keys().next().value || null;
  mark();
  if (open.side && !open.data.has(open.side)) open.side = null;
  drawSide();
}

const runsIn = (account) => open.config.program?.label || account.engine_label;
const button = (text, onClick, name = "check") => el("button", { type: "button", class: "model-menu-item", on: { click: onClick } }, icon(name), el("span", { text }));

// Keep sign-in and service problems visible even with cached models or a search.
function groupNote(account, rows) {
  if (open.config.peer) return null;
  const repair = "#/models?repair=" + encodeURIComponent(account.id);
  if (account.problem && (rows.length || account.fix)) {
    const action = account.fix === "key" ? "Replace key" : account.fix === "sign_in" ? "Sign in" : "View account";
    return el("p", { class: "model-menu-note" }, account.problem, " ", el("a", { class:"link", href:repair, text:action }));
  }
  if (account.state === "sign_in") {
    const again = account.can_refresh ? el("button", { type: "button", class: "link", text: menuRefreshing() ? "Checking…" : "Check again",
      disabled: menuRefreshing(), on: { click: () => ask({ account: account.id }) } }) : null;
    return el("p", { class: "model-menu-note" }, account.detail || "This account needs a new sign-in.", " ",
      el("a", { class: "link", href: open.config.signInHref?.(account) || repair, text: "Sign in" }), again && " · ", again);
  }
  if (rows.length) return null;
  if (account.state === "checking" || (account.can_refresh && account.models.every(row => !row.id))) {
    return el("p", { class: "model-menu-note" }, account.problem || "Eva has not asked for these models yet.", " ",
      el("button", { type: "button", class: "link", text: menuRefreshing() ? "Asking…" : "Load the models", disabled: menuRefreshing(),
        on: { click: () => ask({ account: account.id }) } }));
  }
  return null;
}

function emptyNote(view, narrowed) {
  if (open.config.peer) return el("p", { class: "model-menu-note", attrs: { role: "status" },
    text: narrowed ? "No model matches." : "No models are available on " + open.config.peer.name + "." });
  if (!view) return el("p", { class: "model-menu-note", text: menuProblem() || "Loading the models…", attrs: { role: "status" } });
  if (!narrowed) return el("p", { class: "model-menu-note" }, "No account is connected yet. ", el("a", { class: "link", href: "#/models", text: "Add an account" }));
  return el("p", { class: "model-menu-note", text: "No model fits. Add it below when you know its ID.", attrs: { role: "status" } });
}

function drawTools() {
  const { filters } = open;
  const providers = savedProviders();
  const accounts = (open.config.peer || menuView())?.accounts || [];
  const chosen = accounts.filter(a => providers.has(a.id));
  const set = (tool, text, used) => {
    tool.firstChild.textContent = text;
    tool.classList.toggle("is-used", used);
    tool.setAttribute("aria-expanded", String(open.panel === tool.dataset.tool));
  };
  set(open.filterTool, filters.size ? "Filter · " + filters.size : "Filter", filters.size > 0);
  set(open.providerTool, !chosen.length ? "All providers" : chosen.length === 1 ? chosen[0].name : chosen.length + " providers", chosen.length > 0);
  const box = fill(open.panelBox);
  box.hidden = !open.panel;
  if (open.panel === "filters") {
    // Connected computers do not send account health or a repair action.
    box.append(...Object.entries(FILTERS).filter(([name]) => !open.config.peer || name !== "ready").map(([name, [text]]) => el("button", {
      type: "button", class: "model-menu-chip", text, attrs: { "aria-pressed": String(filters.has(name)), "data-filter": name },
      on: { click: () => { if (!filters.delete(name)) filters.add(name); draw(); box.querySelector(`[data-filter="${name}"]`)?.focus(); } },
    })));
  } else if (open.panel === "providers") {
    const line = (id, text, note, on, act) => el("label", { class: "model-menu-check" },
      el("input", { type: "checkbox", checked: on, attrs: { "data-provider": id }, on: { change: () => {
        act();
        lookFurther();
        draw();
        [...box.querySelectorAll("[data-provider]")].find(node => node.dataset.provider === id)?.focus();
      } } }), el("span", { text }), note ? el("span", { class: "model-row-note", text: note }) : null);
    box.append(line("", "All providers", "", !chosen.length, () => saveProviders([])),
      ...accounts.map(a => line(a.id, a.name, a.total ? a.on + " of " + a.total : "", providers.has(a.id), () => {
        if (!providers.delete(a.id)) providers.add(a.id);
        saveProviders(providers);
      })));
  }
}

function drawFoot() {
  if (open.config.peer) {
    const { reload } = open.config.peer;
    return fill(open.foot, button("Refresh models", () => { close(true); reload(); }, "refresh"));
  }
  const view = menuView();
  const at = view?.refreshed_at ? formatDateTime(view.refreshed_at * 1000) : "";
  const leave = (act) => () => { const { config } = open; close(true); act(config); };
  const refresh = button(menuRefreshing() ? "Refreshing models…" : "Refresh models", () => ask({}), "refresh");
  refresh.disabled = menuRefreshing();
  if (at) refresh.append(el("span", { class: "model-row-note", text: "last " + at.replace(/^(Just|Today|Yesterday)/, w => w.toLowerCase()) }));
  fill(open.foot, refresh,
    button("Add custom model…", leave((config) => openAddModel(findRow(config.value)?.account.id)), "plus"),
    button("Edit models…", leave((config) => openEditModels(findRow(config.value)?.account.id)), "settings"),
    open.config.accountsHref && el("a", { class: "model-menu-item", href: open.config.accountsHref }, icon("forward"), el("span", { text: "Add an account…" })));
}

async function ask(what) {
  const problem = await refreshMenu(what);
  if (problem) announce(problem);
}

// Filter at the server before its result limit when looking in one account.
function lookFurther() {
  if (open.config.peer) return;
  open.stopSearch?.();
  open.further = [];
  if (open.query.length < 2) return;
  const providers = savedProviders();
  const chosen = menuView()?.accounts.filter(a => providers.has(a.id)) || [];
  open.stopSearch = searchMenu(open.query, accounts => {
    open.further = accounts;
    draw();
  }, chosen.length === 1 ? chosen[0].id : undefined);
}

function mark() {
  for (const [key, node] of open.rows) node.classList.toggle("is-active", key === open.active);
  const node = open.rows.get(open.active);
  if (node) open.search.setAttribute("aria-activedescendant", node.id);
  else open.search.removeAttribute("aria-activedescendant");
}

const keyAt = (target) => {
  const node = target.closest?.(".model-row");
  return node && [...open.rows].find(([, row]) => row === node)?.[0];
};

function onListClick(event) {
  const key = keyAt(event.target);
  if (!key) return;
  const act = event.target.closest("[data-act]")?.dataset.act;
  if (act === "star") return star(open.data.get(key));
  if (act === "side") return openSide(key, false);
  choose(open.data.get(key));
}

function onListOver(event) {
  if (!matchMedia("(hover: hover)").matches || innerWidth <= PHONE || !event.target.closest?.('[data-act="side"]')) return;
  const key = keyAt(event.target);
  if (key && key !== open.side) openSide(key, false);
}

async function star({ account, row }) {
  row.favourite = !row.favourite;
  draw();
  try {
    await changeMenu({ action: "favourite", account: account.id, model: row.id, on: row.favourite });
  } catch (error) {
    announce(error?.message || "The star could not be saved.");
    loadMenu({ force: true });
  }
}

async function choose({ account, row, extra }, effort, program) {
  const { config } = open;
  if (extra) {
    close(true);
    return extra.onPick();
  }
  if (open.busy) return;
  open.busy = true;
  open.root.setAttribute("aria-busy", "true");
  try {
    // Re-selecting the checked row must keep its session level and program. The
    // row's remembered level may have changed in another chat.
    const now = findRow(config.value, config.peer);
    const same = now?.account.id === account.id && now.row.id === row.id && !config.extra?.some(x => x.active);
    const level = effort ?? (same ? now.effort : row.effort);
    // An API profile can also match a route for another program. Only
    // preserve a program this row still offers.
    const current = same && row.engines?.includes(config.value.engine) ? config.value.engine : undefined;
    const agent = program ?? config.program?.id ?? current;
    const pick = await picked(config, account, row, level, agent);
    if (open?.config.id === config.id) close(true);
    await config.onPick(pick);
  } catch (error) {
    announce(error?.message || "This model could not be chosen.");
    if (open) {
      open.busy = false;
      open.root.removeAttribute("aria-busy");
      open.list.prepend(el("p", { class: "model-menu-note is-problem", attrs: { role: "alert" }, text: error?.message || "This model could not be chosen." }));
      open.list.scrollTop = 0;
    }
  }
}

function openSide(key, focus) {
  if (!open.data.get(key)?.row) return;
  open.side = key;
  open.active = key;
  mark();
  drawSide();
  position();
  if (focus || innerWidth <= PHONE) (open.sideBox.querySelector('[role="radio"][aria-checked="true"]') || sideButtons()[0])?.focus({ preventScroll: true });
}

// The first one leads back to the list. It shows only when the side menu covers it.
const sideButtons = () => [...open.sideBox.querySelectorAll("button:not([disabled])")].filter(node => node.offsetParent);

function closeSide() {
  open.side = null;
  drawSide();
  position();
  (matchMedia("(hover: hover)").matches ? open.search : open.root).focus({ preventScroll: true });
}

function drawSide() {
  const { sideBox, root, config } = open;
  const item = open.side && open.data.get(open.side);
  root.classList.toggle("has-side", Boolean(item));
  sideBox.hidden = !item;
  if (!item) return void fill(sideBox);
  const held = sideBox.contains(document.activeElement) ? document.activeElement.dataset.side : "";
  const { account, row } = item;
  const now = findRow(config.value, config.peer);
  const current = now?.account.id === account.id && now.row.id === row.id && !config.extra?.some(x => x.active) ? now : null;
  const effort = current ? current.effort : row.effort;
  const levels = row.efforts.filter(level => level !== "off");
  const option = (level) => el("button", {
    type: "button", class: "model-side-item", attrs: { role: "radio", "aria-checked": String(level === effort || (!effort && level === row.default_effort)), "data-side": "level-" + level },
    on: { click: () => choose(item, level) },
  }, el("span", { class: "model-side-text" }, el("span", { text: effortLabel(level) }), effortText(level) ? el("small", { text: effortText(level) }) : null),
  level === row.default_effort ? el("span", { class: "model-row-note", text: "default" }) : null,
  level === effort || (!effort && level === row.default_effort) ? el("span", { class: "model-row-check", attrs: { "aria-hidden": "true" } }, icon("check")) : null);
  const facts = modelFacts(row, account);
  const programs = (config.programs || []).filter(agent => row.engines.includes(agent.id));
  const running = current && config.value.engine || account.engine;
  fill(sideBox,
    el("div", { class: "model-side-head" },
      el("button", { type: "button", class: "btn icon sm quiet model-side-back", attrs: { "aria-label": "Back to the models", "data-side": "back" }, on: { click: closeSide } }, icon("chevron")),
      el("div", {}, el("strong", { text: rowName(row) }), el("small", { text: account.name + (runsIn(account) ? " · runs in " + runsIn(account) : "") }))),
    facts.length ? el("p", { class: "model-side-facts", text: facts.join(" · ") }) : null,
    row.efforts.includes("off") ? el("div", { class: "model-side-group", text: "Options" }) : null,
    row.efforts.includes("off") ? el("button", {
      type: "button", class: "model-side-item", attrs: { role: "switch", "aria-checked": String(effort !== "off"), "data-side": "thinking" },
      on: { click: () => choose(item, effort === "off" ? "" : "off") },
    }, el("span", { class: "model-side-text", text: "Thinking" }), el("span", { class: "model-switch", attrs: { "aria-hidden": "true" } })) : null,
    levels.length ? el("div", { class: "model-side-group", text: "Effort" }) : null,
    levels.length ? el("div", { attrs: { role: "radiogroup", "aria-label": "Effort" } }, levels.map(option))
      : el("p", { class: "model-side-facts", text: "This model has no levels to choose." }),
    programs.length > 1 ? el("div", { class: "model-side-group", text: "Runs in" }) : null,
    programs.length > 1 ? el("div", { attrs: { role: "group", "aria-label": "Runs in" } }, programs.map(agent => el("button", {
      type: "button", class: "model-side-item", attrs: { "aria-pressed": String(agent.id === running), "data-side": "runs-" + agent.id },
      on: { click: () => choose(item, effort, agent.id) },
    }, el("span", { class: "model-side-text", text: agent.label }),
    agent.id === account.engine ? el("span", { class: "model-row-note", text: "default" }) : null,
    agent.id === running ? el("span", { class: "model-row-check", attrs: { "aria-hidden": "true" } }, icon("check")) : null))) : null,
    el("div", { class: "model-side-end" },
      config.thisChat ? defaultRow(item, effort) : null,
      innerWidth <= PHONE || !levels.length ? el("button", { type: "button", class: "model-side-item", attrs: { "data-side": "use" }, on: { click: () => choose(item) } }, icon("check"), el("span", { class: "model-side-text", text: config.thisChat ? "Use in this chat" : "Use this model" })) : null,
      canStar(account, row) ? el("button", { type: "button", class: "model-side-item", attrs: { "data-side": "star" }, on: { click: () => star(item) } },
        icon("star"), el("span", { class: "model-side-text", text: row.favourite ? "Remove from favourites" : "Add to favourites" })) : null,
      !config.peer && row.id && row.on && !current ? el("button", { type: "button", class: "model-side-item", attrs: { "data-side": "hide" }, on: { click: () => hide(item) } },
        icon("close"), el("span", { class: "model-side-text", text: "Leave out of the menu" })) : null));
  if (held) sideBox.querySelector(`[data-side="${held}"]`)?.focus({ preventScroll: true });
}

// A choice here counts for this chat. The default for new chats is one press away.
function defaultRow({ account, row }, effort) {
  const now = menuView()?.current?.chat;
  if (now?.account === account.id && now.model === row.id && (now.effort || row.default_effort) === (effort || row.default_effort)) {
    return el("div", {}, el("p", { class: "model-side-facts", text: "New chats start with it." }), takeoverQuestion());
  }
  return el("button", { type: "button", class: "model-side-item", attrs: { "data-side": "default" }, on: { click: async () => {
    try {
      await changeMenu({ action: "default", place: "chat", account: account.id, model: row.id, effort: effort || "" });
      announce("New chats start with " + rowName(row) + ".");
    } catch (error) {
      announce(error?.message || "The default could not be saved.");
    }
    (open?.sideBox.querySelector("[data-takeover-yes]") || sideButtons()[0])?.focus({ preventScroll: true });
  } } }, icon("chat"), el("span", { class: "model-side-text", text: "Make default for new chats" }));
}

async function hide({ account, row }) {
  open.side = null;
  try {
    if (row.favourite) await changeMenu({ action: "favourite", account: account.id, model: row.id, on: false });
    await changeMenu({ action: "show", account: account.id, models: [row.id], on: false });
    announce(rowName(row) + " is no longer in the menu. Edit models brings it back.");
  } catch (error) {
    announce(error?.message || "The change could not be saved.");
  }
}

function step(by) {
  const keys = [...open.rows.keys()];
  if (!keys.length) return;
  const at = keys.indexOf(open.active);
  open.active = keys[at < 0 ? (by > 0 ? 0 : keys.length - 1) : (at + by + keys.length) % keys.length];
  mark();
  open.rows.get(open.active).scrollIntoView({ block: "nearest" });
  if (open.side) { open.side = null; drawSide(); position(); }
}

function onKey(event) {
  if (event.isComposing) return;
  const { key, target } = event;
  const stop = () => { event.preventDefault(); event.stopPropagation(); };
  const inSide = open.sideBox.contains(target);
  if (key === "Escape") {
    stop();
    if (open.side) return closeSide();
    if (open.panel) {
      (open.panel === "filters" ? open.filterTool : open.providerTool).focus();
      open.panel = "";
      return draw();
    }
    return close(true);
  }
  if (inSide) {
    const items = sideButtons();
    const at = items.indexOf(target);
    if (key === "ArrowDown" || key === "ArrowUp") { stop(); items[(at + (key === "ArrowDown" ? 1 : -1) + items.length) % items.length]?.focus(); }
    else if (key === "ArrowLeft") { stop(); closeSide(); }
    return;
  }
  if (open.panelBox.contains(target) || target.closest("button, a")) return;
  if (key === "ArrowDown") { stop(); step(1); }
  else if (key === "ArrowUp") { stop(); step(-1); }
  else if (key === "Enter") { stop(); if (open.active) choose(open.data.get(open.active)); }
  else if (key === "ArrowRight" && open.active && (target !== open.search || open.search.selectionStart === open.search.value.length)) {
    stop();
    openSide(open.active, true);
  }
}
