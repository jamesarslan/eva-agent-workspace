// The side bar with the one list. On a wide window it stands beside the page, unless the person put
// it away. On a narrow one it opens over the page, from the button "Chats" in the top line. That
// button is there whenever the list is not, and says what waits.
import { $ } from "./dom.js";

const NARROW = "(max-width: 860px)";
const KEY = "eva.rail.collapsed";
const WIDTH = "eva.chat.sidebarWidth";
const LEAST = 224, MOST = 480;
let over = false;

const narrow = window.matchMedia(NARROW);
const keep = (key, value) => {
  try {
    if (value) localStorage.setItem(key, value);
    else localStorage.removeItem(key);
  } catch { /* storage disabled */ }
};
const kept = key => {
  try { return localStorage.getItem(key); } catch { return null; }
};
const shown = () => document.body.dataset.rail !== "away";

function draw() {
  document.body.dataset.rail = over ? "over" : narrow.matches || kept(KEY) === "1" ? "away" : "in";
  const button = $("chat-threads-btn"), covered = over && narrow.matches;
  button.hidden = shown() && !over;
  button.setAttribute("aria-expanded", String(over));
  $("rail").inert = !shown();
  // Below a list that covers the page nothing can be reached.
  $("main").inert = covered;
}

/** Open the list, or put it away. `focus` goes back to the button. */
export function showRail(on, { focus = false } = {}) {
  if (on === shown()) return;
  const beside = !narrow.matches;
  over = on && !beside;
  if (beside) keep(KEY, on ? "" : "1");
  draw();
  if (on && focus) ($("one-list").querySelector('[aria-current="page"],[aria-current="true"],a') || $("nav-new")).focus({ preventScroll: true });
  if (!on && focus) $("chat-threads-btn").focus({ preventScroll: true });
}

/** Something was chosen, so a list that lies over the page has done its job. */
export function railDone() { if (over) showRail(false); }

/** What the button says besides "Chats": the person sees it while the list is away. */
export function railSays({ waits = 0, works = 0 }) {
  const badge = $("chat-threads-badge"), text = waits ? waits + (waits === 1 ? " needs you" : " need you") : works ? works + " working" : "";
  if (badge.textContent === text) return;
  badge.hidden = !text;
  badge.textContent = text;
  badge.classList.toggle("is-asks", waits > 0);
}

// The width that the person dragged. It belongs to this window size, so it is held in every other one.
function divider() {
  const rail = $("rail"), bar = $("rail-divider");
  const fluid = CSS.supports("width", "attr(data-pane px, 280px)");
  const width = () => Math.round(rail.getBoundingClientRect().width);
  const set = (value, save) => {
    const next = Math.max(LEAST, Math.min(MOST, fluid ? Math.round(value) : Math.round(value / 32) * 32));
    if (value) rail.setAttribute("data-pane", String(next));
    else rail.removeAttribute("data-pane");
    bar.setAttribute("aria-valuenow", String(value ? next : width()));
    if (save) keep(WIDTH, value ? String(next) : "");
  };
  const saved = Number(kept(WIDTH));
  if (Number.isFinite(saved) && saved > 0) set(saved, false);
  let dragging = false;
  bar.addEventListener("pointerdown", event => {
    if (event.button !== 0 || !event.isPrimary) return;
    dragging = true;
    bar.setPointerCapture(event.pointerId);
    bar.classList.add("is-dragging");
    event.preventDefault();
  });
  bar.addEventListener("pointermove", event => {
    if (dragging && bar.hasPointerCapture(event.pointerId)) set(event.clientX - rail.getBoundingClientRect().left, false);
  });
  bar.addEventListener("lostpointercapture", () => {
    if (dragging) set(width(), true);
    dragging = false;
    bar.classList.remove("is-dragging");
  });
  bar.addEventListener("dblclick", () => set(0, true));
  bar.addEventListener("keydown", event => {
    const change = event.shiftKey ? 64 : fluid ? 12 : 32;
    const target = { ArrowLeft: width() - change, ArrowRight: width() + change, Home: LEAST, End: MOST, Enter: 0 }[event.key];
    if (target === undefined) return;
    event.preventDefault();
    set(target, true);
  });
}

export function wireRail() {
  draw();
  divider();
  narrow.addEventListener("change", () => {
    over = false;
    draw();
  });
  $("chat-threads-btn").addEventListener("click", () => showRail(true, { focus: true }));
  $("rail-collapse-btn").addEventListener("click", () => showRail(false, { focus: true }));
  // Whatever is chosen in it: a chat, a page. A menu or a fold stays.
  $("rail").addEventListener("click", event => {
    if (event.target.closest("a[href]") && !event.metaKey && !event.ctrlKey) railDone();
  });
  document.addEventListener("pointerdown", event => {
    if (over && !event.target.closest?.("#rail,#chat-threads-btn,#studio-flash,dialog,[popover]")) showRail(false);
  });
  document.addEventListener("keydown", event => {
    if (event.key === "Escape" && over && !event.defaultPrevented && !document.querySelector("dialog[open]")) return showRail(false, { focus: true });
    // The usual key of an editor. A terminal or a shared screen keeps it for itself.
    if (event.code !== "KeyB" || !(event.ctrlKey || event.metaKey) || event.shiftKey || event.altKey || event.defaultPrevented) return;
    if (!$("signin-view").hidden || event.target.closest?.(".agent-terminal,.terminal-view,.screen-frame,dialog[open]")) return;
    event.preventDefault();
    showRail(!shown(), { focus: true });
  });
}
