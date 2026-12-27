// One menu for the whole page. It opens with a right click, a long press on a touch screen, a …
// button, the menu key or Shift+F10. Selected text, links in answers, pictures and text fields
// keep the browser's own menu, and so does Shift with a right click.
import { el } from "./dom.js";
import { icon } from "./components.js";

const HOLD = 500; // Milliseconds a finger stays down before the menu opens.
const STILL = 10; // A finger that moves further than this scrolls.
const EDGE = 8;
const OWN = "input,textarea,select,img,video,canvas,iframe,[contenteditable],.md-body a[href],.agent-terminal";

const kinds = [];
let open = null;

/** The … button that opens the menu of the thing it is in. */
export function moreButton(label, kind = "") {
  const button = el("button", { type: "button", class: "btn icon sm quiet " + kind,
    attrs: { title: "Options", "aria-label": label, "aria-haspopup": "menu", "aria-expanded": "false" },
    on: { click: () => openMenuOf(button) } }, icon("more"));
  return button;
}

/** `build(node)` answers { name, items } for a node that matches, or nothing when there is no menu. */
export function menuFor(selector, build) {
  kinds.push({ selector, build });
}
// The innermost node wins, so a chat inside a project gets the menu of the chat.
function found(target) {
  let best = null;
  for (const { selector, build } of kinds) {
    const node = target?.closest?.(selector);
    if (node && (!best || best.node.contains(node))) best = { node, build };
  }
  const menu = best?.build(best.node);
  return menu?.items.some(Boolean) ? menu : null;
}

export function closeMenu({ focus = false } = {}) {
  if (!open) return;
  const { node, opener } = open;
  open = null;
  removeEventListener("resize", closeMenu);
  removeEventListener("hashchange", closeMenu);
  removeEventListener("scroll", scrolled, true);
  node.remove();
  // The page may have been drawn again below the menu.
  const back = opener?.isConnected ? opener : opener?.id && document.getElementById(opener.id);
  if (back) {
    if (back.hasAttribute("aria-expanded")) back.setAttribute("aria-expanded", "false");
    if (focus) back.focus({ preventScroll: true });
  }
}
const scrolled = (event) => { if (!open?.node.contains(event.target)) closeMenu(); };

/**
 * `items` are { label, run, mark, hint, danger, disabled }, "-" for a line, or nothing.
 * `at` is { x, y } for a pointer, or { button } to open below a button.
 */
export function openMenu({ name, items, detail }, at) {
  closeMenu();
  const opener = at.button || document.activeElement;
  const node = el("div", { class: "menu", tabIndex: -1, attrs: { role: "menu", "aria-label": name, popover: "manual" } });
  if (detail) node.append(el("div", { class: "menu-detail", text: detail }));
  const shown = items.filter(Boolean).filter((item, i, all) => item !== "-" || (i && all[i - 1] !== "-" && i < all.length - 1));
  for (const item of shown) {
    if (item === "-") {
      node.append(el("div", { class: "menu-line", attrs: { role: "separator" } }));
      continue;
    }
    node.append(el("button", {
      type: "button", tabIndex: -1, class: "menu-item" + (item.danger ? " is-danger" : ""),
      attrs: { role: "menuitem", "aria-disabled": item.disabled ? "true" : null, title: item.hint || null },
      on: { click: () => {
        if (item.disabled) return;
        closeMenu({ focus: true });
        item.run();
      } },
    }, item.mark ? icon(item.mark) : el("span", { class: "menu-gap" }), el("span", { text: item.label })));
  }
  // Everything outside an open dialog is out of reach, so the menu joins the dialog.
  (opener?.closest?.("dialog[open]") || [...document.querySelectorAll("dialog:modal")].pop() || document.body).append(node);
  node.showPopover?.();
  open = { node, opener };
  place(node, at);
  if (at.button?.hasAttribute("aria-haspopup")) at.button.setAttribute("aria-expanded", "true");
  node.addEventListener("keydown", keys);
  node.addEventListener("contextmenu", (event) => event.preventDefault());
  addEventListener("resize", closeMenu);
  addEventListener("hashchange", closeMenu);
  addEventListener("scroll", scrolled, true);
  if (at.keyboard) step(node, 0);
  else node.focus({ preventScroll: true });
}

function place(node, { x = 0, y = 0, button = null }) {
  const size = node.getBoundingClientRect(), box = button?.getBoundingClientRect();
  let left = box ? box.left : x, top = box ? box.bottom + 4 : y;
  if (left + size.width > innerWidth - EDGE) left = (box ? box.right : x) - size.width;
  if (top + size.height > innerHeight - EDGE) top = (box ? box.top - 4 : y) - size.height;
  const inside = (value, length, room) => Math.round(Math.max(EDGE, Math.min(value, room - length - EDGE)));
  node.animate({ left: inside(left, size.width, innerWidth) + "px", top: inside(top, size.height, innerHeight) + "px" },
    { duration: 0, fill: "forwards" });
}

const choices = (node) => [...node.querySelectorAll(".menu-item")];
function step(node, index) {
  const all = choices(node);
  all[(index + all.length) % all.length]?.focus({ preventScroll: false });
}
function keys(event) {
  const node = event.currentTarget, all = choices(node), here = all.indexOf(document.activeElement);
  const next = { ArrowDown: here + 1, ArrowUp: here < 0 ? all.length - 1 : here - 1, Home: 0, End: all.length - 1 }[event.key];
  if (next !== undefined) step(node, next);
  else if (event.key === "Escape") closeMenu({ focus: true });
  else if (event.key === "Tab") return closeMenu({ focus: true });
  else if (event.key.length === 1 && /\S/.test(event.key) && !event.ctrlKey && !event.metaKey && !event.altKey) {
    const starts = (item) => item.textContent.trim().toLowerCase().startsWith(event.key.toLowerCase());
    const match = [...all.slice(here + 1), ...all.slice(0, here + 1)].find(starts);
    match?.focus();
  } else return;
  event.preventDefault();
  event.stopPropagation();
}

/** Open the menu of the thing that `button` belongs to, right below the button. */
export function openMenuOf(button) {
  const menu = found(button);
  if (!menu) return;
  if (open?.opener === button) return closeMenu({ focus: true });
  openMenu(menu, { button, keyboard: button.matches(":focus-visible") });
}

function selectedIn(target) {
  const selection = getSelection();
  return selection && !selection.isCollapsed && selection.toString().trim() && selection.containsNode(target, true);
}

export function wireMenus() {
  let press = null, held = 0;
  const stop = () => { clearTimeout(press?.timer); press = null; };

  document.addEventListener("contextmenu", (event) => {
    if (event.defaultPrevented) return;
    // The finger that already opened the menu, or the key that did.
    if (Date.now() - held < 700) return event.preventDefault();
    if (event.shiftKey || event.target.closest?.(OWN) || selectedIn(event.target)) return;
    const menu = found(event.target);
    if (!menu) return;
    event.preventDefault();
    stop();
    openMenu(menu, { x: event.clientX, y: event.clientY });
  });
  document.addEventListener("keydown", (event) => {
    if (event.key !== "ContextMenu" && !(event.key === "F10" && event.shiftKey)) return;
    const from = document.activeElement;
    if (event.defaultPrevented || !from || from.closest(OWN)) return;
    const menu = found(from);
    if (!menu) return;
    event.preventDefault();
    held = Date.now();
    openMenu(menu, { button: from, keyboard: true });
  });
  document.addEventListener("pointerdown", (event) => {
    if (open && !open.node.contains(event.target)) {
      // A press on the button that opened the menu closes it in its own click.
      if (!open.opener?.contains(event.target) || event.button) closeMenu();
    }
    stop();
    if (event.pointerType !== "touch" || !event.isPrimary || event.target.closest?.(OWN)) return;
    const { clientX: x, clientY: y, target } = event;
    press = { x, y, timer: setTimeout(() => {
      press = null;
      const menu = selectedIn(target) ? null : found(target);
      if (!menu) return;
      held = Date.now();
      openMenu(menu, { x, y });
      // Lifting the finger is not a click on what was below it.
      const swallow = (click) => { click.preventDefault(); click.stopPropagation(); };
      addEventListener("click", swallow, { capture: true, once: true });
      addEventListener("pointerdown", () => removeEventListener("click", swallow, true), { capture: true, once: true });
    }, HOLD) };
  }, true);
  document.addEventListener("pointermove", (event) => {
    if (press && Math.hypot(event.clientX - press.x, event.clientY - press.y) > STILL) stop();
  }, true);
  for (const end of ["pointerup", "pointercancel", "scroll"]) document.addEventListener(end, stop, true);
}
