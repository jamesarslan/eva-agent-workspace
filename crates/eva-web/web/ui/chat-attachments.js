// Files that go with a message in Chat and Work: checking, sending and showing them. A file is sent
// to Eva together with its message, never before.
//
// A waiting file is { name, kind, size, blob, source } with a small picture in `dataUrl`. One that
// cannot go along has the reason in `problem`. It stays visible, and the message goes without it.

import { fetchWorkSessionTakes, workPlace } from "./api.js";
import { icon } from "./components.js";
import { announce, el, formatSize } from "./dom.js";
import { isFolder } from "./file-drop.js";
import { boxFiles } from "./message-box.js";
import { videoFix, videoProblem } from "./video-watch.js";

const MAX_FILES = 8;
const KB = 1024, MB = KB * KB;
const IMAGE_BYTES = 10 * MB;
const VIDEO_BYTES = 500 * MB;
const PDF_BYTES = 50 * MB;
const CHAT_TEXT_BYTES = 256 * KB;
const WORK_TEXT_BYTES = 20 * MB;
const OTHER_BYTES = 100 * MB;
const MESSAGE_BYTES = 500 * MB;
// Models look at a smaller picture anyway, so a phone photo is made smaller before it is sent.
const LONGEST_SIDE = 2048;
const IMAGE_TYPES = ["image/png", "image/jpeg", "image/webp", "image/gif"];

const starts = (head, word) => String.fromCharCode(...head.slice(0, word.length)) === word;

// Pictures by their first bytes, since a pasted or renamed file may say nothing or something else.
function imageType(head) {
  if (starts(head, "\x89PNG")) return "image/png";
  if (starts(head, "\xff\xd8\xff")) return "image/jpeg";
  if (starts(head, "GIF8")) return "image/gif";
  return starts(head, "RIFF") && starts(head.slice(8), "WEBP") ? "image/webp" : "";
}

function readImage(blob) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(new Error("Could not read the picture."));
    reader.readAsDataURL(blob);
  });
}

// An image Eva accepts, or null when this browser cannot open it.
async function fitImage(file, type) {
  if (type === "image/gif") return file;
  let picture;
  try {
    picture = await createImageBitmap(file);
  } catch {
    return type ? file : null;
  }
  const scale = Math.min(1, LONGEST_SIDE / Math.max(picture.width, picture.height));
  if (type && scale === 1 && file.size <= IMAGE_BYTES) return file;
  const canvas = el("canvas", {
    width: Math.max(1, Math.round(picture.width * scale)),
    height: Math.max(1, Math.round(picture.height * scale)),
  });
  canvas.getContext("2d").drawImage(picture, 0, 0, canvas.width, canvas.height);
  picture.close();
  return new Promise((resolve) => canvas.toBlob(resolve, type === "image/png" ? type : "image/jpeg", 0.9));
}

function isText(bytes) {
  if (bytes.includes(0)) return false;
  try {
    new TextDecoder("utf-8", { fatal: true }).decode(bytes, { stream: true });
    return true;
  } catch {
    return false;
  }
}

// MP4, MOV and WebM by their first bytes. Music and photos can come in the same wrapping.
function isVideo(head) {
  const word = String.fromCharCode(...head);
  if (word.startsWith("\x1a\x45\xdf\xa3")) return word.includes("webm");
  return word.slice(4, 8) === "ftyp" && !/^(M4A |M4B |hei|mif1|msf1|avi)/.test(word.slice(8));
}

// Its length and one picture, when this browser can play it. Nothing leaves the page for this.
async function lookInside(file) {
  const video = el("video", { muted: true, preload: "auto" });
  const next = (name) => new Promise((done, failed) => {
    video.addEventListener(name, done, { once: true });
    video.addEventListener("error", failed, { once: true });
    setTimeout(failed, 4000);
  });
  const found = {};
  const address = URL.createObjectURL(file);
  try {
    const ready = next("loadeddata");
    video.src = address;
    await ready;
    if (Number.isFinite(video.duration)) found.seconds = Math.round(video.duration);
    const there = next("seeked");
    video.currentTime = Math.min(1, (found.seconds || 0) / 10);
    await there;
    const scale = Math.min(1, 640 / Math.max(video.videoWidth, video.videoHeight));
    const canvas = el("canvas", { width: Math.max(1, Math.round(video.videoWidth * scale)), height: Math.max(1, Math.round(video.videoHeight * scale)) });
    canvas.getContext("2d").drawImage(video, 0, 0, canvas.width, canvas.height);
    found.dataUrl = canvas.toDataURL("image/jpeg", 0.8);
  } catch { /* It is sent without a picture. */ }
  video.removeAttribute("src");
  video.load();
  URL.revokeObjectURL(address);
  return found;
}

const no = (problem, fix = "") => ({ problem, fix });

// What this file is and whether it can go along. Chat takes less than Work.
async function look(file, work) {
  if (isFolder(file)) return no("This is a folder. Choose the folder as a project instead.");
  let head;
  try {
    head = new Uint8Array(await file.slice(0, 64).arrayBuffer());
  } catch {
    return no("Eva could not read this. If it is a folder, choose the folder as a project instead.");
  }
  if (!file.size) return no("This file is empty.");
  const type = imageType(head);
  if (type || (file.type.startsWith("image/") && file.type !== "image/svg+xml")) {
    const blob = await fitImage(file, type);
    if (blob && blob.size <= IMAGE_BYTES) return { kind: "image", size: blob.size, blob, dataUrl: await readImage(blob) };
    if (blob) return no("This picture is larger than 10 MB. Choose a smaller one.");
    if (!work) return no("This browser cannot open the picture. Save it as PNG or JPEG and add it again.");
  }
  if (isVideo(head)) {
    if (file.size > VIDEO_BYTES) return no("This video is larger than 500 MB. Add a shorter or smaller one.");
    return { kind: "video", ...await lookInside(file) };
  }
  if (starts(head, "%PDF-")) return file.size > PDF_BYTES ? no("This PDF is larger than 50 MB. Add a part of it.") : { kind: "pdf" };
  if (isText(new Uint8Array(await file.slice(0, CHAT_TEXT_BYTES).arrayBuffer()))) {
    if (!work && file.size > CHAT_TEXT_BYTES) return no("This text is larger than 256 KB, the most that Chat reads.", "work");
    if (file.size > WORK_TEXT_BYTES) return no("This text is larger than 20 MB. Add a part of it.");
    return { kind: "text" };
  }
  if (!work) return no("Chat reads pictures, PDFs, videos and text files. This is something else.", "work");
  return file.size > OTHER_BYTES ? no("This file is larger than 100 MB. Put it into the project folder instead.") : { kind: "file" };
}

/** The files of a message that can go along. */
export const goodFiles = (files) => files.filter((file) => !file.problem && !file.removed);

/** Whether two lists carry the same files. What was refused or taken out does not count. */
export function sameFiles(one, other) {
  const [a, b] = [goodFiles(one), goodFiles(other)];
  return a.length === b.length && a.every((file, at) => file === b[at]);
}

/** Look at chosen files, to go with those that `wait` already. One that cannot go along says why. */
export async function prepareFiles(list, wait, { work = false } = {}) {
  const added = [];
  const kept = () => goodFiles([...wait, ...added]);
  for (const [at, source] of list.entries()) {
    const file = { name: source.name || "Pasted picture.png", kind: "file", size: source.size, blob: source, source };
    added.push(file);
    if (kept().length > MAX_FILES || at >= 2 * MAX_FILES) {
      const rest = list.length - at;
      Object.assign(file, no("One message can carry " + MAX_FILES + " files."), rest > 1 && { name: rest + " more files", size: 0 });
      break;
    }
    Object.assign(file, await look(source, work));
    if (file.kind === "image" && file.blob !== source && file.blob.type === "image/jpeg") file.name = file.name.replace(/\.[^.]*$/, "") + ".jpg";
    if (kept().reduce((sum, one) => sum + (one.size || 0), 0) > MESSAGE_BYTES) {
      Object.assign(file, no("The files of one message can be 500 MB together. Send this one with the next message."));
    }
  }
  return added;
}

/** Keep the files of one kind out. Another model or setting may take them, so they can be tried again. */
export function keepOut(files, kind, problem) {
  if (problem) goodFiles(files).filter((file) => file.kind === kind).forEach((file) => Object.assign(file, no(problem, "again")));
}

/** Say what was added, for people who do not see it. */
export function announceFiles(files) {
  const good = goodFiles(files);
  if (files.length) announce([good.length && good.map((file) => file.name).join(", ") + " added.",
    ...files.filter((file) => file.problem).map((file) => file.name + ": " + file.problem)].filter(Boolean).join(" "));
}

/** The files of a saved question, to send with it again. Each file stays with its own message. */
export function copiesOf(files) {
  return (files || []).map((file) => ({ ...file, id: "", copyOf: file.id }));
}

async function savedBytes(place, file) {
  try {
    return await place.read(file.copyOf);
  } catch (err) {
    throw new Error("Could not read " + file.name + " again. " + (err.status === 404
      ? "It is no longer saved. Cancel the retry and attach the file yourself." : "Check the connection and send again."));
  }
}

// The bar of each file that is on its way. The page may be drawn again while it moves.
const bars = new WeakMap();

function sentBar(file) {
  const bar = el("progress", { class: "chat-file-progress", max: 1, value: file.sent || 0, hidden: file.sent === undefined,
    attrs: { "aria-label": "Sending " + file.name } });
  bars.set(file, bar);
  return bar;
}

/** Take a file out of its message, also while it is on its way. */
export function takeOut(place, file) {
  file.removed = true;
  file.stop?.abort();
  if (file.id && place.work) place.remove(file.id).catch(() => { /* Eva clears up what was never sent. */ });
}

/**
 * Send the files Eva does not have yet, and give the ones that go with the message. A second try
 * after a failure sends only the rest. A file that Eva refuses says so itself.
 */
export async function sendFiles(place, files) {
  for (const file of goodFiles(files)) {
    if (file.id || file.removed) continue;
    const moved = (part) => {
      file.sent = part;
      const bar = bars.get(file);
      if (bar) Object.assign(bar, { value: part, hidden: false });
    };
    file.stop = new AbortController();
    try {
      const saved = file.copyOf && file.kind === "video" ? await place.copy(file.copyOf)
        : await place.send(file.name, file.blob || await savedBytes(place, file), moved, file.stop.signal);
      // Two files of one session never have the same name, so Eva may have changed it.
      Object.assign(file, { id: saved.id, name: saved.name || file.name, seconds: saved.seconds ?? file.seconds, pages: saved.pages });
      if (file.removed) takeOut(place, file);
    } catch (err) {
      if (file.removed) continue;
      if (![400, 413, 415].includes(err.status)) throw err;
      Object.assign(file, no(err.message));
      throw new Error("Your message was not sent, because " + file.name + " cannot go along.");
    } finally {
      delete file.sent;
      delete file.stop;
    }
  }
  return goodFiles(files);
}

function facts(file) {
  const two = (n) => String(n).padStart(2, "0");
  const s = file.kind === "video" ? file.seconds : undefined;
  const long = s === undefined ? "" : (s >= 3600 ? Math.floor(s / 3600) + ":" + two(Math.floor(s / 60) % 60) : Math.floor(s / 60)) + ":" + two(s % 60);
  return [long, file.pages && file.pages + (file.pages === 1 ? " page" : " pages"), file.size ? formatSize(file.size) : ""].filter(Boolean).join(" · ");
}

function picture(place, file, className) {
  const id = file.id || file.copyOf;
  return el("img", {
    class: className,
    src: file.dataUrl,
    alt: file.name,
    attrs: { "data-artifact-src": file.dataUrl ? undefined : file.kind === "video" ? place.preview(id) : place.address(id) },
  });
}

/** The files waiting in the message box, each with a button that takes it out again. */
export function waitingFiles(place, files, onRemove, { id = "chat-files", toWork = null, add = null } = {}) {
  if (!files.length) return null;
  const button = (text, click) => el("button", { type: "button", class: "btn link sm", text, on: { click } });
  const fix = (file) => {
    if (file.fix === "work") return toWork && button("Open this in a Work session", toWork);
    if (file.fix !== "again" || !onRemove || !add) return null;
    const again = () => { onRemove(file); add([file.source]); };
    return videoFix(file.problem, again) || button("Try again", again);
  };
  return boxFiles(files.map((file) => ({
    name: file.name, kind: file.problem ? "refused" : file.kind, file, facts: facts(file), problem: file.problem,
    fix: file.problem && fix(file),
    picture: !file.problem && (file.dataUrl || (["image", "video"].includes(file.kind) && (file.id || file.copyOf))) ? picture(place, file, "chat-file-image") : null,
    bar: file.problem ? null : sentBar(file),
  })), onRemove && (({ file }) => onRemove(file)), id);
}

// The whole video comes over the signed-in connection, so it plays only when all of it is here.
function playVideo(place, file) {
  const status = el("p", { class: "chat-lightbox-status", text: "Loading the video…", attrs: { role: "status" } });
  const body = el("div", { class: "dialog-body chat-lightbox-body" }, status);
  const dialog = el("dialog", { class: "dialog chat-lightbox", id: "video-lightbox", attrs: { "aria-labelledby": "video-lightbox-name" },
    on: { click: (ev) => { if (ev.target === dialog) dialog.close(); } } },
  el("div", { class: "dialog-head chat-lightbox-head" },
    el("h2", { class: "dialog-title chat-lightbox-caption", id: "video-lightbox-name", text: file.name }),
    el("button", { class: "btn icon sm quiet", type: "button", attrs: { "aria-label": "Close the video" }, on: { click: () => dialog.close() } }, icon("close"))),
  body);
  let address = "";
  dialog.addEventListener("close", () => { URL.revokeObjectURL(address); dialog.remove(); }, { once: true });
  document.body.append(dialog);
  dialog.showModal();
  place.read(file.id).then((blob) => {
    if (!dialog.open) return;
    address = URL.createObjectURL(blob);
    const video = el("video", { class: "chat-lightbox-img", src: address, controls: true, autoplay: true, playsInline: true, attrs: { "aria-label": file.name } });
    video.addEventListener("error", () => { status.textContent = "This browser cannot play the video."; video.replaceWith(status); }, { once: true });
    status.replaceWith(video);
  }, () => { status.textContent = "Could not load the video."; });
}

/** The files of a sent message. A picture and a video open larger, every other file is downloaded. */
export function sentFiles(place, files) {
  if (!files?.length) return null;
  const words = (file) => [el("span", { class: "chat-file-name", text: file.name, title: file.name }), el("span", { class: "chat-file-size", text: facts(file) })];
  return el("div", { class: "chat-msg-files" }, files.map((file) => {
    if (file.kind === "video") {
      return el("button", { class: "chat-file is-video", type: "button", disabled: !file.id, attrs: { "aria-label": "Play " + file.name },
        on: { click: () => playVideo(place, file) } }, picture(place, file, "chat-video-image"), words(file));
    }
    if (file.kind !== "image") {
      return el("button", {
        class: "chat-file is-text", type: "button",
        disabled: !file.id,
        attrs: { "data-artifact-download": file.id ? place.address(file.id) : undefined,
          "data-artifact-filename": file.name, title: "Download " + file.name },
      }, icon("templates"), words(file));
    }
    return el("figure", { class: "chat-artifact-figure chat-msg-image", attrs: { "data-artifact-state": file.dataUrl ? "ready" : undefined } },
      el("button", { class: "chat-artifact-img-btn", type: "button",
        attrs: { "aria-label": "Open " + file.name, "data-artifact-filename": file.name } },
        picture(place, file, "chat-artifact-img")),
      el("span", { class: "chat-artifact-status", attrs: { role: "status" } }));
  }));
}

/** The hidden field that opens the file dialog, or on a phone its photos and its camera: `choose()`. */
export function fileInput(id, onFiles) {
  const chooser = el("input", {
    type: "file", id, multiple: true, hidden: true, tabindex: -1,
    attrs: { "aria-label": "Add files, pictures or a video" },
    on: { change: () => {
      if (chooser.files.length) onFiles([...chooser.files]);
      chooser.value = "";
    } },
  });
  chooser.choose = () => chooser.click();
  return chooser;
}

// ---------------------------------------------------------------------------
// The files of a message box in Work
// ---------------------------------------------------------------------------

const PICTURES_OK = { files: true, pictures: true, note: "" };
const boxes = new Map();

/** The files that wait in a message box of Work. They stay until they are sent or this page of Eva is closed. */
function waitingIn(key) {
  if (!boxes.has(key)) boxes.set(key, { files: [], reading: 0, redraw() {} });
  return boxes.get(key);
}

/**
 * The files above the text of a Work session, or of the box that starts one. `key` is the session,
 * and without it the caller keeps the list. `changed(edited)` hears about every change, with `true`
 * when the person added or took out a file.
 */
export function workFiles({ key = "", id, changed }) {
  const held = key ? waitingIn(key) : { files: [], reading: 0, redraw() {} };
  const row = el("div", { class: "box-file-row", hidden: true });
  let takes = null;

  function draw() {
    const list = waitingFiles(workPlace(key), held.files, remove, { id, add });
    row.hidden = !list;
    row.replaceChildren(...(list ? [list] : []));
    changed(false);
  }
  held.redraw = draw;
  function remove(file) {
    takeOut(workPlace(key), file);
    held.files = held.files.filter((one) => one !== file);
    held.redraw();
    changed(true);
  }
  async function add(list) {
    held.reading += 1;
    changed(false);
    const files = await prepareFiles(list, held.files, { work: true });
    const noVideo = await videoProblem(files, "harness");
    const about = key && files.some((file) => file.kind === "image") ? await (takes ??= fetchWorkSessionTakes(key).catch(() => PICTURES_OK)) : PICTURES_OK;
    keepOut(files, "video", noVideo);
    if (!about.pictures) keepOut(files, "image", about.note);
    held.reading -= 1;
    held.files = [...held.files, ...files];
    held.redraw();
    changed(true);
    announceFiles(files);
  }
  const chooser = fileInput(id + "-chooser", add);
  return {
    row, chooser, add, draw,
    list: () => held.files,
    ready: () => goodFiles(held.files).length,
    reading: () => held.reading > 0,
    /** The model of the session changed, so what it takes may have too. */
    forget: () => { takes = null; },
    /** Send what Eva does not have yet. Gives the IDs for the message. */
    async send() {
      try {
        return (await sendFiles(workPlace(key), held.files)).map((file) => file.id);
      } finally {
        held.redraw();
      }
    },
    /** The message is on its way with these files. */
    sent(ids) {
      held.files = held.files.filter((file) => !ids.includes(file.id) && !file.problem);
      held.redraw();
    },
    set(files) {
      held.files = files;
      held.redraw();
    },
  };
}

/** Send the files of a session that was just started, before its first message. */
export async function sendWithSession(session, files) {
  const box = waitingIn(session);
  box.files = files;
  const sent = await sendFiles(workPlace(session), files);
  return sent.map((file) => file.id);
}

/** The first message went out, so nothing waits in the box of that session. */
export const filesWent = (session) => { boxes.delete(session); };
