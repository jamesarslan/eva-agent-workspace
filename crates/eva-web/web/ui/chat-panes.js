// The panel on the right of a conversation. What the person wants is kept for each window width. What
// fits is worked out again whenever the room changes, and never saved, so a panel that had to go
// comes back by itself. The list on the left belongs to the whole page, see rail.js.
import { readPref, writePref } from "./studio.js";

const TALK = 540; // The conversation keeps at least this much.
const SIDE = 340; // The narrowest right panel.
const PHONE = 719; // Below this the panel covers the page.

/** Whether the panel has its place beside the conversation in `room` pixels. */
export const fits = (room, phone = false) => !phone && room - SIDE >= TALK;

const band = (width = innerWidth) => width <= PHONE ? "phone" : width <= 1030 ? "narrow" : width < 1380 ? "middle" : "wide";
function wanted() {
  // The choice older versions saved for wide windows.
  const before = band() === "wide" ? readPref("overviewOpen", null) : null;
  return readPref("panes", {})?.[band()]?.overview ?? before ?? innerWidth >= 1780;
}
function want(on) {
  const saved = readPref("panes", {}) || {};
  writePref("panes", { ...saved, [band()]: { ...saved[band()], overview: on } });
}

/** `changed` runs after the panel was shown or hidden. `busy` tells when it must stay. */
export function makePanes(viewHost, { changed, busy }) {
  let now = "";
  let over = false; // It lies over the conversation because it does not fit.
  const beside = () => fits(viewHost.clientWidth, innerWidth <= PHONE);

  function place() {
    if (!viewHost.clientWidth) return;
    const room = beside(), wants = wanted();
    if (room) over = false;
    // A screen or a terminal somebody is following never closes because a window got smaller.
    if (!over && now === "inline" && !room && wants && busy()) over = true;
    const next = room && wants ? "inline" : over ? "over" : "hidden";
    if (next === now) return;
    viewHost.dataset.overview = now = next;
    changed();
  }
  const isOpen = () => now === "inline" || now === "over";
  function set(on) {
    over = false;
    if (beside()) want(on);
    else over = on;
    place();
  }
  // A terminal or a shared screen keeps the keys for itself.
  const onKey = event => {
    if (event.code !== "KeyB" || !(event.ctrlKey || event.metaKey) || !event.altKey || event.shiftKey || event.defaultPrevented) return;
    if (event.target.closest?.(".agent-terminal,.terminal-view,.screen-frame,dialog[open]")) return;
    event.preventDefault();
    set(!isOpen());
  };
  const watcher = new ResizeObserver(place);
  watcher.observe(viewHost);
  document.addEventListener("keydown", onKey);
  return {
    place, set, isOpen,
    close() {
      watcher.disconnect();
      document.removeEventListener("keydown", onKey);
      delete viewHost.dataset.overview;
    },
  };
}
export const paneKeys = () => /Mac|iPhone|iPad/.test(navigator.platform) ? "⌥⌘B" : "Ctrl+Alt+B";
