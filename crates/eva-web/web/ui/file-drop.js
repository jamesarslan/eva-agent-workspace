// Dropping and pasting files anywhere on a page of Eva, with one calm sheet that says what happens.
//
// A page says with takeFiles() where its files go. An open dialog that takes files goes before the
// page behind it. A page that takes none keeps the browser from leaving Eva for the dropped file.
import { icon } from "./components.js";
import { el } from "./dom.js";

const SAY = "Drop to add it to your message";
// While files are over the page the browser says so all the time, a few times a second at least.
const QUIET = 900;
const LEFT = 120;

const takers = new Map();
const folders = new WeakSet();
let listening = false, sheet = null, gone = 0;
// `own` is a picture or a link of this page that is dragged. `waved` is a drag the person sent away.
let own = false, waved = false;

/** A dropped folder comes as a file that nobody can read. */
export const isFolder = (file) => folders.has(file);

/**
 * `area` is what must be on the page, `input` the text field that also takes a paste, and
 * `onFiles(files)` gets them. `why()` is a sentence when nothing can be added now, and
 * `onRefused(sentence)` hears about files that came anyway.
 */
export function takeFiles(name, { area, input, onFiles, why = () => "", onRefused = null }) {
  takers.delete(name);
  takers.set(name, { area, input, onFiles, why, onRefused });
  if (!listening) listen();
}

function taker() {
  const dialog = [...document.querySelectorAll("dialog:modal")].at(-1);
  return [...takers.values()].reverse().find(({ area }) => area.isConnected && (!dialog || dialog.contains(area)));
}

function give(to, files) {
  const why = to.why();
  if (!why) to.onFiles(files);
  else to.onRefused?.(why);
}

function show(text, no) {
  if (!sheet) {
    sheet = el("div", { class: "drop-sheet", attrs: { popover: "manual" } },
      el("div", { class: "drop-sheet-card" }, icon("attach"), el("p", { attrs: { role: "status" } })));
    document.body.append(sheet);
    // Above an open dialog as well.
    sheet.showPopover?.();
  }
  sheet.classList.toggle("is-no", no);
  const line = sheet.querySelector("p");
  if (line.textContent !== text) line.textContent = text;
}

function hide() {
  sheet?.remove();
  sheet = null;
}

function over() {
  clearTimeout(gone);
  waved = false;
  hide();
}

function listen() {
  listening = true;
  const carries = (ev) => !ev.defaultPrevented && !own && [...(ev.dataTransfer?.types || [])].includes("Files");
  addEventListener("dragstart", () => { own = true; }, true);
  addEventListener("dragend", () => { own = false; }, true);
  addEventListener("dragover", (ev) => {
    if (!carries(ev)) return;
    ev.preventDefault();
    const to = taker(), why = to?.why() || "";
    ev.dataTransfer.dropEffect = to && !why ? "copy" : "none";
    clearTimeout(gone);
    gone = setTimeout(over, QUIET);
    if (to && !waved) show(why || SAY, Boolean(why));
  });
  addEventListener("dragleave", (ev) => {
    if (ev.relatedTarget || !sheet) return;
    clearTimeout(gone);
    gone = setTimeout(over, LEFT);
  });
  addEventListener("drop", (ev) => {
    if (!carries(ev)) return;
    ev.preventDefault();
    over();
    const files = [...ev.dataTransfer.files];
    // What was dropped can only be asked now, before anything waits.
    [...(ev.dataTransfer.items || [])].filter((item) => item.kind === "file").forEach((item, at) => {
      if (files[at] && item.webkitGetAsEntry?.()?.isDirectory) folders.add(files[at]);
    });
    const to = taker();
    if (to && files.length) give(to, files);
  });
  addEventListener("keydown", (ev) => {
    if (ev.key !== "Escape" || !sheet) return;
    // Escape also stops the turn of a session. Here it only sends the sheet away.
    ev.preventDefault();
    ev.stopImmediatePropagation();
    waved = true;
    hide();
  }, true);
  addEventListener("paste", (ev) => {
    const to = taker(), data = ev.clipboardData;
    const files = [...(data?.files || [])];
    if (ev.defaultPrevented || !to || !files.length) return;
    const field = ev.target instanceof Element && ev.target.closest("input, textarea, [contenteditable]");
    if (field && field !== to.input) return;
    // A copied file brings its name along. A copied table brings its text and a picture of it, and
    // there the text is what was meant.
    const text = data.getData("text/plain").trim();
    const names = text.split(/\r?\n/).every((line) => files.some((file) => line === file.name || line.endsWith("/" + file.name)));
    if (text && !names) return;
    ev.preventDefault();
    give(to, files);
  });
}
