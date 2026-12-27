// Eva's companion: a small figure that shows what Eva is really doing. It only uses what the page
// already knows (a running reply, waiting counts, finished jobs) and never reads a message.
import { el, announce, prefersReducedMotion } from "./dom.js";
import { icon } from "./components.js";
import { action, check, field, flash, readPref, row, select, sheet, sub, writePref } from "./studio.js";
import { companions, figure } from "./pet-art.js";

// Personality: seconds before a nap, how often something small happens, what it is, and the order
// of the answers to a pat.
const habits = {
  cat: { about: "Curious. Keeps you company while you work.", nap: 100, pace: [2700, 6000],
    acts: ["blink", "blink", "look", "look", "tail", "ear", "tilt"], pats: ["purr", "boop", "wink", "giggle"] },
  fox: { about: "Eager. Cheers the loudest.", nap: 160, pace: [2300, 5200],
    acts: ["blink", "blink", "look", "tail", "tail", "hop", "ear"], pats: ["giggle", "wink", "purr", "boop"] },
  owl: { about: "Calm. Naps between jobs.", nap: 55, pace: [3800, 7600],
    acts: ["blink", "blink", "blink", "tilt", "tilt", "look"], pats: ["boop", "purr", "wink", "giggle"] },
  bot: { about: "Precise. Stays up the longest.", nap: 240, pace: [3000, 6400],
    acts: ["blink", "look", "look", "antenna", "tilt"], pats: ["wink", "giggle", "boop", "purr"] },
  sprout: { about: "Gentle. Sways when nothing is wrong.", nap: 120, pace: [3000, 6600],
    acts: ["blink", "blink", "sway", "sway", "look", "ear"], pats: ["giggle", "purr", "boop", "wink"] },
};
const moods = {
  think: "Working on a reply", type: "Using a tool", wait: "Waiting for you",
  done: "Finished", worry: "Something went wrong", nap: "Napping",
};
const corners = { br: "Bottom right", bl: "Bottom left", tr: "Top right", tl: "Top left" };
// It never stands on these. A floating companion climbs over them or goes home.
const KEEP_CLEAR = "a,button,input,textarea,select,label,summary,iframe,video,canvas,dialog,[role=button],[role=dialog]," +
  "[role=alert],[contenteditable=true],.chat-composer,.approval-card,.question-batch-card,#work-composer,.work-composer," +
  ".work-approval-card,.work-question-card";

let preference = readPref("pet", {});
let root, home, breath, stage, copy, label, status, bubble, menu, sprite;
let turn = "", moment = "", reaction = "", held = false, asleep = false, tucked = false;
let line = null, drag = null, flying = null, spot = null, pats = 0, lastStir = Date.now();
let typedAt = 0, steps = [], homeUntil = 0;
let beatTimer, momentTimer, reactionTimer, bubbleTimer, laterTimer, arrangeTimer, awakeTimer, glance = null, frame = 0;
const needs = { chat: 0, work: 0 };

const colorOr = (s, fallback) => /^#[0-9a-f]{6}$/i.test(s) ? s : fallback;
const kindOf = p => companions.find(([kind]) => kind === p?.kind) || companions[0];
const nameOf = p => String(p?.name || "").trim().slice(0, 20) || kindOf(p)[1];
// Older versions saved a free position. Keep the corner it was closest to.
const cornerOf = p => corners[p?.corner] ? p.corner : (p?.y < .5 ? "t" : "b") + (p?.x < .5 ? "l" : "r");
const calm = () => preference?.still === true || prefersReducedMotion();
// While the person writes it only breathes: no hops, no looking around, no speech.
const QUIET = 4000;
const typing = () => Date.now() - typedAt < QUIET;
const between = (low, high) => low + Math.random() * (high - low);
const pick = list => list[Math.floor(Math.random() * list.length)];
const part = selector => stage?.querySelector(".pt-" + selector);

const minutes = clock => {
  const found = /^([01]\d|2[0-3]):([0-5]\d)$/.exec(clock || "");
  return found ? found[1] * 60 + +found[2] : null;
};
function quietHours(p = preference) {
  return { from: minutes(p?.from) === null ? "22:00" : p.from, to: minutes(p?.to) === null ? "07:00" : p.to };
}
function quietNow(at = new Date()) {
  if (preference?.quiet !== true) return false;
  const from = minutes(quietHours().from), to = minutes(quietHours().to), now = at.getHours() * 60 + at.getMinutes();
  return from <= to ? now >= from && now < to : now >= from || now < to;
}

// ---- Moods -------------------------------------------------------------------------------------

const waitingCount = () => needs.chat + needs.work;
function pose() {
  if (held) return "held";
  return reaction || moment || (turn ? turn : waitingCount() ? "wait" : asleep ? "nap" : "idle");
}
function show() {
  if (!root) return;
  const next = pose();
  if (sprite.dataset.pose !== next) {
    sprite.dataset.pose = next;
    look(0, 0);
  }
  const text = moods[turn && !moment ? turn : moment || (waitingCount() ? "wait" : asleep ? "nap" : "")] || "";
  if (status.textContent === text && home.title) return;
  status.textContent = text;
  const name = nameOf(preference);
  home.title = name + ". Click to pat, drag to move.";
  home.setAttribute("aria-label", name + ", Eva’s companion." + (text ? " " + text + "." : "") + " Press to pat, use the arrow keys to move.");
}
function react(next, ms) {
  clearTimeout(reactionTimer);
  reaction = next;
  show();
  reactionTimer = setTimeout(() => { reaction = ""; show(); }, ms);
}
function stir() {
  lastStir = Date.now();
  if (!asleep) return;
  asleep = false;
  if (!turn && !moment) react("stretch", 1300);
}

const onChat = () => /^(#\/?(chat.*)?)?$/.test(location.hash);
// The chat calls this at each real step of a reply: think, type, wait, done, worry or "" for a stop.
export function activity(next) {
  const ended = next === "done" || next === "worry";
  turn = ended ? "" : next;
  if (next) { stir(); reaction = ""; }
  if (ended) {
    feel(next);
    if (!onChat() || document.hidden) say(next === "done" ? "Your answer is ready" : "Your last message got no answer", "#/");
  }
  show();
}
function feel(next) {
  clearTimeout(momentTimer);
  moment = next;
  momentTimer = setTimeout(() => { moment = ""; show(); }, next === "done" ? 2600 : 7000);
  show();
}

// The same counts as the badges beside Chat and Work.
export function waiting(kind, count) {
  const before = waitingCount();
  if (needs[kind] === count) return;
  needs[kind] = count;
  const now = waitingCount();
  if (now > before) {
    stir();
    say(...waitingLine(), "waiting");
  } else if (line?.about === "waiting") {
    if (!now) forget();
    else if (bubble.isConnected) say(...waitingLine(), "waiting");
    else line = null;
  }
  show();
}
function waitingLine() {
  const { chat, work } = needs, total = chat + work;
  if (!work) return [total === 1 ? "1 thing needs your OK" : total + " things need your OK", "#/chat?focus=approvals"];
  if (!chat) return [work === 1 ? "1 Work request is waiting for you" : work + " Work requests are waiting for you", "#/work"];
  return [total + " things are waiting for you", "#/today"];
}

// Jobs that ended between two reads of the page's own overview. A list Eva could not read is null.
const seen = {}, unfinished = ["running", "waiting", "needs_you"];
const jobs = data => ({
  run: data.runs?.map(r => [r.id, r.state, "#/runs/" + encodeURIComponent(r.id),
    { done: "A run finished", failed: "A run needs a look" }]),
  work: data.sessions?.map(s => [s.id, s.status, "#/work/s/" + encodeURIComponent(s.id),
    { idle: "The turn in " + (s.project_name || "Work") + " has ended" }]),
  routine: data.routine_runs?.map(r => [r.id, r.outcome, "#/routines",
    { done: "“" + r.name + "” finished, not checked", failed: "“" + r.name + "” did not finish" }]),
});
export function workNews(data) {
  let news = null;
  for (const [kind, rows] of Object.entries(jobs(data))) {
    const last = seen[kind];
    if (!rows) continue;
    seen[kind] = new Map(rows.map(([id, state]) => [id, state]));
    if (!last) continue;
    // Routine runs come newest first, so a new one can start and end between two reads. An older one
    // that moves up because another was deleted is not news.
    const known = rows.findIndex(([id]) => last.has(id)), fresh = kind !== "routine" ? 0 : last.size ? known : rows.length;
    rows.forEach(([id, state, href, lines], place) => {
      const ended = unfinished.includes(last.get(id)) || place < fresh;
      if (ended && lines[state] && (!news || state === "failed")) news = { text: lines[state], href, state };
    });
  }
  if (!news) return;
  stir();
  if (news.state !== "idle") feel(news.state === "failed" ? "worry" : "done");
  say(news.text, news.href);
}

// ---- One speech bubble -------------------------------------------------------------------------

function say(text, href, about = "") {
  line = { text, href, about, unheard: document.hidden };
  if (!root || preference?.place === "off" || quietNow() || document.hidden || held) return;
  hush();
  if (typing()) {
    const waitingLine = line;
    laterTimer = setTimeout(() => { if (line === waitingLine) say(text, href, about); }, QUIET);
    return;
  }
  // The raised paw is enough beside the request itself, and beside the list that names it.
  if (about && (requestInView() || namedInView())) return announce(text);
  const link = el("a", { class: "pet-line", href, text, on: { click: () => forget() } });
  const close = el("button", { type: "button", class: "pet-hush", attrs: { "aria-label": "Dismiss" }, on: { click: said } }, icon("close"));
  bubble.replaceChildren(link, close);
  if (copy.offsetWidth > 90) {
    bubble.removeAttribute("popover");
    copy.append(bubble);
    root.dataset.saying = "true";
  } else {
    bubble.setAttribute("popover", "manual");
    root.append(bubble);
    bubble.showPopover?.();
    if (!beside(bubble, true)) { hush(); return; }
  }
  if (!calm()) bubble.animate([{ opacity: 0, scale: ".9" }, { opacity: 1, scale: "1" }], { duration: 180, easing: "ease-out" });
  announce(text);
  const later = () => {
    if (bubble.matches(":hover,:focus-within")) bubbleTimer = setTimeout(later, 3000);
    else if (document.hidden) { line.unheard = true; hush(); }
    else said();
  };
  bubbleTimer = setTimeout(later, about ? 15000 : 11000);
}
const requestInView = () => [...document.querySelectorAll('.approval-card[data-approval-status="pending"],.question-batch-card:not(.is-answered),' +
  ".work-approval-card,.work-question-card")]
  .some(card => { const r = card.getBoundingClientRect(); return r.height > 0 && r.top < innerHeight - 80 && r.bottom > 80; });
const namedInView = () => [...document.querySelectorAll("#one-list .list-asks,#chat-threads-badge")]
  .some(node => { const r = node.getBoundingClientRect(); return r.width > 0 && r.right > 0 && r.left < innerWidth; });
function hush() {
  clearTimeout(bubbleTimer);
  clearTimeout(laterTimer);
  bubble?.remove();
  if (root) delete root.dataset.saying;
}
function forget() {
  line = null;
  hush();
}
// News is told once. A request stays in the options, and in the raised paw, until it is answered.
function said() {
  if (line?.about === "waiting") hush();
  else forget();
}
const reached = href => href === "#/" ? onChat() : location.hash.split("?")[0] === href;

// Puts a small layer next to the companion. With `clear`, only where it covers nothing you can use,
// and off the words when one of those places is free of them.
function beside(node, clear) {
  const pet = home.getBoundingClientRect(), box = node.getBoundingClientRect();
  const rightSide = pet.left + pet.width / 2 > innerWidth / 2;
  const x = Math.max(8, Math.min(innerWidth - box.width - 8, rightSide ? pet.right - box.width : pet.left));
  const y = Math.max(8, Math.min(innerHeight - box.height - 8, pet.top + pet.height * .3 - box.height / 2));
  const spots = [
    ["above", x, pet.top - box.height - 8], ["below", x, pet.bottom + 8],
    rightSide ? ["left", pet.left - box.width - 8, y] : ["right", pet.right + 8, y],
  ].filter(([, left, top]) => left >= 6 && top >= 6 && left + box.width <= innerWidth - 6 && top + box.height <= innerHeight - 6);
  const free = words => spots.find(([, left, top]) => !blocker(new DOMRect(left, top, box.width, box.height), words));
  const found = clear ? free(true) || free(false) : spots[0];
  if (!found) return false;
  node.dataset.side = found[0];
  node.dataset.edge = rightSide ? "right" : "left";
  node.animate({ translate: found[1] + "px " + found[2] + "px" }, { duration: 0, fill: "forwards" });
  return true;
}

// ---- Where it stands ---------------------------------------------------------------------------

const ownParts = node => root.contains(node) || bubble.contains(node);
function wordsUnder(node, rect) {
  for (const child of node.childNodes) {
    if (child.nodeType !== Node.TEXT_NODE || !child.data.trim()) continue;
    const range = document.createRange();
    range.selectNodeContents(child);
    for (const r of range.getClientRects()) {
      if (r.left < rect.right && r.right > rect.left && r.top < rect.bottom && r.bottom > rect.top) return r;
    }
  }
  return null;
}
// Icons are small and often let the pointer through, so look them up instead of sampling points.
function pictureUnder(rect) {
  for (const picture of document.querySelectorAll("#view-host :is(svg,img,[role=img])")) {
    const r = picture.getBoundingClientRect();
    const left = Math.max(r.left, rect.left), right = Math.min(r.right, rect.right);
    const top = Math.max(r.top, rect.top), bottom = Math.min(r.bottom, rect.bottom);
    if (left >= right || top >= bottom || !picture.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
    // Something else can lie over it, such as a bar the page scrolls under.
    const hit = document.elementsFromPoint((left + right) / 2, (top + bottom) / 2).find(node => !ownParts(node));
    if (hit && (hit.contains(picture) || picture.contains(hit))) return r;
  }
  return null;
}
// The first thing under a rectangle that must stay free: something to use, or (optionally) words
// and pictures. The points are closer together than a small button is wide or a line of words is high.
function blocker(rect, words = false) {
  const across = Math.ceil(rect.width / 20), down = Math.ceil(rect.height / (words ? 13 : 20));
  for (let y = 0; y <= down; y++) {
    for (let x = 0; x <= across; x++) {
      const hit = document.elementsFromPoint(rect.left + 1 + (rect.width - 2) * x / across, rect.top + 1 + (rect.height - 2) * y / down)
        .find(node => !ownParts(node));
      const use = hit?.closest(KEEP_CLEAR);
      if (use) return use.getBoundingClientRect();
      const text = words && hit && wordsUnder(hit, rect);
      if (text) return text;
    }
  }
  return words ? pictureUnder(rect) : null;
}
// From a corner, step along the edge until the companion stands on top of whatever is in the way.
function perch(corner) {
  const area = document.getElementById("view-host").getBoundingClientRect();
  const w = root.offsetWidth, h = root.offsetHeight, up = corner[0] === "b";
  const x = corner[1] === "l" ? area.left + 10 : area.right - w - 12;
  let y = up ? Math.min(area.bottom, innerHeight) - h - 6 : area.top + 8;
  for (let step = 0; step < 9; step++) {
    if (y < area.top + 4 || y + h > area.bottom || Math.abs(y - (up ? area.bottom - h : area.top)) > area.height * .55) return null;
    const found = blocker(new DOMRect(x, y, w, h), true);
    if (!found) return { x, y };
    y = up ? found.top - h - 1 : found.bottom + 2;
  }
  return null;
}
function freeSpot() {
  const [v, h] = cornerOf(preference), other = { t: "b", b: "t", l: "r", r: "l" };
  const order = [v + h, v + other[h], other[v] + h, other[v] + other[h]];
  for (const corner of order) {
    const at = perch(corner);
    if (at) return { ...at, corner };
  }
  return null;
}
const floating = () => preference?.place === "float";
const phone = () => matchMedia("(max-width: 860px)").matches;
// Home is the foot of the side bar, or the top bar where the side bar is away. Both make room for it.
function goHome() {
  const header = document.querySelector("#header .header-space");
  if (phone() && header) header.before(root);
  else document.querySelector("#rail .rail-foot")?.prepend(root);
  root.dataset.place = "dock";
  delete root.dataset.away;
  root.getAnimations().forEach(a => a.cancel());
  spot = null;
}
function goOut() {
  if (root.parentNode !== document.body) document.body.append(root);
  root.dataset.place = "float";
}
let hop = null;
function moveTo(at, ms = 520) {
  const from = spot;
  spot = at;
  const end = at.x + "px " + at.y + "px";
  if (!from || calm() || !ms) {
    root.animate({ translate: end }, { duration: 0, fill: "forwards" });
    return;
  }
  const lift = Math.min(from.y, at.y) - 26;
  // A hop can cross a button. Clicks go to the button.
  root.dataset.hopping = "true";
  const jump = hop = root.animate([
    { translate: from.x + "px " + from.y + "px", easing: "cubic-bezier(.2,.7,.5,1)" },
    { translate: (from.x + at.x) / 2 + "px " + lift + "px", offset: .5, easing: "cubic-bezier(.5,0,.8,.4)" },
    { translate: end },
  ], { duration: ms, fill: "forwards" });
  const landed = () => { if (hop === jump) delete root.dataset.hopping; };
  jump.finished.then(() => { landed(); land(); }, landed);
}
function arrange() {
  if (!root || drag || preference?.place === "off") return;
  if (!floating()) { if (root.dataset.place !== "dock" || !root.isConnected || atWrongHome()) goHome(); return; }
  hush();
  const back = "away" in root.dataset, before = spot;
  goOut();
  const at = Date.now() < homeUntil ? null : freeSpot();
  tucked = !at;
  if (!at) { goHome(); return; }
  if (back) spot = null;
  if (back || !before || Math.hypot(at.x - before.x, at.y - before.y) > 2) moveTo(at);
  delete root.dataset.away;
  if (back) land();
}
// Where it stands once any hop has finished.
const standing = () => new DOMRect(spot.x, spot.y, root.offsetWidth, root.offsetHeight);
// The message box can get smaller. Come down with it, but never climb because words scrolled by.
function sink() {
  const at = perch(spot.corner);
  if (at && (spot.corner[0] === "b" ? at.y - spot.y : spot.y - at.y) > 5) moveTo({ ...at, corner: spot.corner });
}
// Runs before a changed page is drawn. When a control comes up beneath, it follows the edge it stands
// on. When words or pictures do, it steps out of sight at once and recheck finds the next place.
function makeWay() {
  if (frame || !floating() || !spot || drag || "away" in root.dataset) return;
  frame = requestAnimationFrame(() => {
    frame = 0;
    if (!floating() || !spot || drag || !blocker(standing(), true)) return;
    const at = blocker(standing()) && perch(spot.corner);
    if (at && Math.abs(at.y - spot.y) < 130) { hush(); moveTo({ ...at, corner: spot.corner }, 0); return; }
    // Someone is reading down a page. Popping in and out would disturb, so it waits at home for a minute.
    steps = [...steps.filter(at => Date.now() - at < 60000), Date.now()];
    if (steps.length > 3) homeUntil = Date.now() + 60000;
    stepAway();
  });
}
function stepAway() {
  hush();
  root.dataset.away = "true";
}
// A page or a place the person chose gets a fresh look.
function forgetSteps() {
  steps = [];
  homeUntil = 0;
}
const atWrongHome = () => phone() !== Boolean(root.closest("#header"));
// Something on the page moved. It stands on nothing you can use and on no words or pictures.
function recheck(delay = 350) {
  if (!floating() || arrangeTimer) return;
  arrangeTimer = setTimeout(() => {
    arrangeTimer = 0;
    if (!floating() || drag || document.hidden) return;
    if (tucked || !spot || "away" in root.dataset || blocker(standing(), true)) arrange();
    else sink();
  }, tucked ? 2500 : delay);
}
// The room itself changed: the window, a side panel or the page.
function settle(delay) {
  clearTimeout(arrangeTimer);
  arrangeTimer = setTimeout(() => { arrangeTimer = 0; arrange(); }, delay);
}

// ---- Small signs of life -----------------------------------------------------------------------

const glide = (node, to, duration = 240) =>
  node?.animate(to, { duration: calm() ? 0 : duration, easing: "cubic-bezier(.3,1.1,.5,1)", fill: "forwards" });
function look(x, y, ms) {
  glide(part("face"), { translate: x * 3 + "px " + y * 2 + "px" }, ms);
  glide(part("eyes"), { translate: x * 2.6 + "px " + y * 2.2 + "px" }, ms);
  glide(part("head"), { rotate: x * 2.4 + "deg" }, ms);
}
const wag = (node, degrees, duration) => node?.animate(
  { rotate: ["0deg", degrees + "deg", -degrees * .5 + "deg", degrees * .25 + "deg", "0deg"] }, { duration, easing: "ease-in-out" });
const swing = (selector, degrees, duration) => wag(part(selector), degrees, duration);
const acts = {
  blink() {
    const times = Math.random() < .2 ? 2 : 1;
    part("open")?.querySelectorAll(".pt-lid").forEach(lid => lid.animate({ scale: ["1 1", "1 .06", "1 1"] }, { duration: 170, iterations: times }));
  },
  look() {
    look(between(-1, 1), between(-.7, .5), 320);
    setTimeout(() => look(0, 0, 320), between(900, 2200));
  },
  tail: () => swing("tail", 9, 1100),
  ear: () => swing(pick(["ear.pt-left", "ear.pt-right"]), 11, 420),
  antenna: () => swing("antenna", 14, 900),
  tilt: () => swing("head", pick([-8, 8]), 1500),
  sway: () => wag(stage, pick([-3, 3]), 2100),
  hop: () => part("all")?.animate({ translate: ["0 0", "0 -9px", "0 0", "0 -4px", "0 0"] }, { duration: 620, easing: "ease-in-out" }),
};
const patMoves = {
  purr: () => wag(stage, 3, 1300), wink: acts.hop,
  giggle: () => part("all")?.animate({ translate: ["0 0", "-3px 0", "3px 0", "0 0"] }, { duration: 210, iterations: 4 }),
  boop: () => part("all")?.animate({ scale: ["1 1", ".92 1.08", "1.05 .95", "1 1"] }, { duration: 420 }),
};
// In, out and a rest until the next beat. Small steps look the same as sixty frames a second and
// leave the computer idle most of the time.
function breathe(asleep) {
  const step = { easing: "steps(9)" };
  breath.animate([{ transform: "none", ...step }, { transform: "scale(1.012,1.028)", ...step }, { transform: "none" }], asleep ? 3000 : 1900);
}
function land() {
  if (!calm()) breath.animate({ scale: ["1.14 .8", ".94 1.07", "1.03 .97", "1 1"] }, { duration: 460, easing: "ease-out" });
}
// One timer drives every idle movement, and nothing runs while the tab is hidden.
function beat() {
  clearTimeout(beatTimer);
  if (!root || document.hidden || preference?.place === "off") return;
  const habit = habits[kindOf(preference)[0]];
  beatTimer = setTimeout(() => {
    const now = pose(), rested = Date.now() - lastStir > (quietNow() ? 20 : habit.nap) * 1000;
    if (now === "idle" && rested) { asleep = true; show(); }
    else if (!calm()) {
      breathe(now === "nap");
      if (now === "nap" && Math.random() < .35) part("zed")?.animate({ opacity: [0, 1, 1, 0], translate: ["-5px 7px", "0 0", "2px -3px", "5px -8px"] }, 2600);
      else if (typing()) acts.blink();
      else if (now === "idle") acts[pick(habit.acts)]();
      else if (now === "wait" && Math.random() < .4) swing("arm.pt-right", 12, 1100);
      else if (["think", "type", "wait"].includes(now)) acts.blink();
    }
    recheck();
    beat();
  }, between(...habit.pace));
}
function onPointer(event) {
  if (glance || drag || event.pointerType === "touch") return;
  const { clientX, clientY } = event;
  glance = setTimeout(() => {
    glance = null;
    if (!root.isConnected || document.hidden || preference?.place === "off") return;
    const box = home.getBoundingClientRect();
    const dx = clientX - box.left - box.width / 2, dy = clientY - box.top - box.height / 2, far = Math.hypot(dx, dy) || 1;
    if (far < 150) stir();
    const now = pose();
    if (!calm() && !typing() && (now === "idle" || now === "wait")) look(dx / Math.max(far, 90), dy / Math.max(far, 90), 200);
  }, 90);
}
let paused = [];
function onVisibility() {
  if (document.hidden) {
    letGo();
    clearTimeout(beatTimer);
    paused = root.getAnimations({ subtree: true }).filter(a => a.playState === "running");
    paused.forEach(a => a.pause());
    return;
  }
  // One that ended or was replaced meanwhile would start over and carry it back to an old place.
  paused.filter(a => a.playState === "paused").forEach(a => a.play());
  paused = [];
  beat();
  recheck();
  if (line?.unheard && (line.about !== "waiting" || waitingCount())) say(line.text, line.href, line.about);
}

// ---- Patting and moving ------------------------------------------------------------------------

function pat() {
  stir();
  root.dataset.awake = "true";
  clearTimeout(awakeTimer);
  awakeTimer = setTimeout(() => { delete root.dataset.awake; }, 5000);
  const order = habits[kindOf(preference)[0]].pats, next = order[pats++ % order.length];
  react(next, 1700);
  if (!calm()) patMoves[next]();
  if (line) say(line.text, line.href, line.about);
}
function pickUp() {
  hush();
  flying?.remove();
  flying = null;
  held = true;
  root.dataset.held = "true";
  // The button stays where it is and keeps the pointer; only the figure leaves with the hand.
  drag.air = el("div", { class: "pet-air" }, breath);
  document.body.append(drag.air);
  show();
}
function carry(event) {
  if (!drag || event.pointerId !== drag.id) return;
  if (!drag.air) {
    if (Math.hypot(event.clientX - drag.x, event.clientY - drag.y) < 6) return;
    pickUp();
  }
  drag.left = event.clientX - drag.air.offsetWidth / 2;
  drag.top = event.clientY - drag.air.offsetHeight * .3;
  drag.air.animate({ translate: drag.left + "px " + drag.top + "px", rotate: Math.max(-14, Math.min(14, event.movementX * 1.6)) + "deg" },
    { duration: calm() ? 0 : 90, fill: "forwards" });
}
function drop(event) {
  if (!drag) return;
  const { air, left, top } = drag;
  const width = air?.offsetWidth || 0;
  drag = null;
  if (!air) return;
  wasDragged = true;
  setTimeout(() => { wasDragged = false; });
  held = false;
  delete root.dataset.held;
  const over = document.elementsFromPoint(event.clientX, event.clientY).some(n => n.matches?.(phone() ? "#header" : "#rail"));
  const area = document.getElementById("view-host").getBoundingClientRect();
  const corner = (event.clientY < area.top + area.height / 2 ? "t" : "b") + (event.clientX < area.left + area.width / 2 ? "l" : "r");
  keep(over ? { place: "dock" } : { place: "float", corner });
  forgetSteps();
  spot = null;
  arrange();
  const to = home.getBoundingClientRect(), size = to.width / width;
  flying = air;
  const arrive = () => { if (flying === air) { putBack(air); land(); } };
  show();
  if (calm()) { arrive(); return; }
  const ms = Math.min(620, 260 + Math.hypot(to.left - left, to.top - top) * .5);
  // The timer is for a flight the browser never finishes, for example in a tab that was hidden.
  setTimeout(arrive, ms + 400);
  air.animate([
    { translate: left + "px " + top + "px", rotate: "0deg", scale: "1", easing: "cubic-bezier(.3,.6,.5,1)" },
    { translate: to.left + "px " + to.top + "px", rotate: "0deg", scale: String(size) },
  ], { duration: ms, fill: "forwards" }).finished.then(arrive, arrive);
}
function putBack(air) {
  flying = null;
  home.append(breath);
  air.remove();
}
// The browser took the pointer away: another window, a system gesture, a page that changed. That is
// not a choice of place, so it goes back to where it stood.
function letGo() {
  if (!drag) return;
  const { air } = drag;
  drag = null;
  held = false;
  delete root.dataset.held;
  if (air) putBack(air);
  show();
  recheck(0);
}
let wasDragged = false;
function onArrow(event) {
  const step = { ArrowUp: [0, "t"], ArrowDown: [0, "b"], ArrowLeft: [1, "l"], ArrowRight: [1, "r"] }[event.key];
  if (!step) return;
  event.preventDefault();
  const corner = [...cornerOf(preference)];
  corner[step[0]] = step[1];
  keep({ place: "float", corner: corner.join("") });
  forgetSteps();
  arrange();
  home.focus();
  announce(nameOf(preference) + ": " + (spot ? corners[spot.corner] : "no free corner here"));
}

// ---- Choices -----------------------------------------------------------------------------------

function keep(patch) {
  const { x, y, ...rest } = preference || {};
  preference = { ...rest, corner: cornerOf(preference), ...patch };
  writePref("pet", preference);
}
function paint() {
  const accent = preference?.accent;
  document.documentElement.dataset.trim = ["violet", "mint", "blue", "rose", "amber"].includes(accent) ? accent : "";
  if (!root) return;
  const [kind, , hue] = kindOf(preference);
  sprite = figure(kind, colorOr(preference?.color, hue), pose());
  stage.replaceChildren(sprite);
  label.textContent = nameOf(preference);
  home.title = "";
  root.hidden = preference?.place === "off";
  root.dataset.still = String(preference?.still === true);
  if (root.hidden) { hush(); if (!root.isConnected) goHome(); }
  else if (floating()) { spot = null; arrange(); }
  else goHome();
  show();
  beat();
}
function hide() {
  const name = nameOf(preference);
  keep({ place: "off" });
  menu.hidePopover?.();
  paint();
  flash(name + " is hidden. Bring it back in Settings, under Appearance.");
}
function fillMenu() {
  const { from, to } = quietHours(), out = floating() && !tucked;
  menu.replaceChildren(
    line ? el("a", { class: "pet-menu-line", href: line.href, text: line.text, on: { click: () => { menu.hidePopover(); forget(); } } }) : "",
    check("Less movement", preference?.still === true, on => { keep({ still: on }); paint(); }),
    check("Quiet hours", preference?.quiet === true, on => { keep({ quiet: on }); if (quietNow()) hush(); beat(); }, from + " to " + to + ". It rests and says nothing."),
    action(out ? phone() ? "Back to the top bar" : "Back to the side bar" : "Move to a corner", () => { menu.hidePopover(); keep({ place: out ? "dock" : "float" }); forgetSteps(); paint(); }, "quiet"),
    action("Change companion", () => { menu.hidePopover(); petSettings(); }, "quiet"),
    action("Hide", hide, "quiet"));
}

export function installCompanion() {
  if (root || !document.querySelector("#rail .rail-foot")) return;
  stage = el("span", { class: "pet-stage" });
  breath = el("span", { class: "pet-breath" }, stage);
  home = el("button", { type: "button", class: "pet-home" }, breath);
  label = el("span", { class: "pet-label" });
  status = el("span", { class: "pet-status" });
  copy = el("div", { class: "pet-copy" }, label, status);
  bubble = el("div", { class: "pet-says" });
  menu = el("div", { class: "pet-menu studio", id: "pet-menu", attrs: { popover: "auto" } });
  const more = el("button", { type: "button", class: "pet-more", attrs: { popovertarget: "pet-menu", "aria-label": "Companion options" } }, icon("more"));
  root = el("div", { class: "pet", role: "group", attrs: { "aria-label": "Companion" } }, home, copy, more, menu);
  menu.addEventListener("toggle", event => {
    if (event.newState !== "open") { menu.removeAttribute("data-side"); return; }
    fillMenu();
    if (!beside(menu, false)) menu.dataset.side = "none";
  });
  home.addEventListener("click", () => { if (!wasDragged) pat(); });
  home.addEventListener("contextmenu", event => { event.preventDefault(); if (!drag?.air) menu.showPopover?.(); });
  home.addEventListener("keydown", onArrow);
  home.addEventListener("pointerdown", event => {
    if (event.button !== 0) return;
    drag = { id: event.pointerId, x: event.clientX, y: event.clientY };
    home.setPointerCapture(event.pointerId);
  });
  home.addEventListener("pointermove", carry);
  home.addEventListener("pointerup", drop);
  home.addEventListener("pointercancel", letGo);
  home.addEventListener("lostpointercapture", letGo);
  addEventListener("blur", letGo);
  document.addEventListener("pointermove", onPointer, { passive: true });
  document.addEventListener("visibilitychange", onVisibility);
  document.addEventListener("scroll", () => { makeWay(); recheck(260); }, { capture: true, passive: true });
  document.addEventListener("input", () => { typedAt = Date.now(); makeWay(); recheck(); }, { passive: true });
  addEventListener("resize", () => { letGo(); hush(); settle(160); });
  addEventListener("hashchange", () => {
    letGo();
    hush();
    forgetSteps();
    if (line && line.about !== "waiting" && reached(line.href)) forget();
    if (floating() && spot) stepAway();
    settle(420);
  });
  const view = document.getElementById("view-host");
  // A panel can open by adding a node, or only by changing a class or the `hidden` of one that is there.
  new MutationObserver(() => { makeWay(); recheck(300); })
    .observe(view, { childList: true, subtree: true, attributes: true, attributeFilter: ["class", "hidden", "open"] });
  new ResizeObserver(() => { makeWay(); recheck(160); }).observe(view);
  matchMedia("(prefers-reduced-motion: reduce)").addEventListener("change", () => { letGo(); if ("hopping" in root.dataset) hop.finish(); look(0, 0); beat(); });
  paint();
}

// The row in Settings, Appearance: the companion as it is now, and the way to change it.
export function companionSetting() {
  const [kind, , hue] = kindOf(preference);
  return el("div", { class: "pet-setting" },
    el("span", { class: "pet-thumb" }, figure(kind, colorOr(preference?.color, hue))),
    el("span", { class: "pet-setting-copy" }, el("strong", { text: nameOf(preference) }),
      el("span", { class: "hint", text: preference?.place === "off" ? "Hidden on this device" : habits[kind].about })),
    el("button", { class: "btn", type: "button", text: "Companion & color", on: { click: petSettings } }));
}

export function petSettings() {
  const initial = preference;
  let saved = false;
  const panel = sheet("Companion & color", { center: true, onClose: () => { if (!saved) { preference = initial; paint(); } } });
  const preview = el("div", { class: "pet-preview" });
  const tries = el("div", { class: "pet-tries", role: "group", attrs: { "aria-label": "Preview a mood" } });
  const [kind, own, hue] = kindOf(preference);
  const name = el("input", { class: "studio-input", value: preference?.name || "", placeholder: own, maxLength: 20 });
  const color = el("input", { type: "color", class: "pet-color", value: colorOr(preference?.color, hue) });
  const choices = el("div", { class: "pet-choices" });
  let mood = "idle";
  function draw() {
    const [current, variant, tint] = kindOf(preference);
    name.placeholder = variant;
    for (const node of choices.children) node.setAttribute("aria-pressed", String(node.dataset.kind === current));
    for (const node of tries.children) node.setAttribute("aria-pressed", String(node.dataset.mood === mood));
    preview.replaceChildren(el("span", { class: "pet-breath" }, figure(current, colorOr(preference?.color, tint), mood)),
      el("strong", { text: nameOf(preference) }), sub(habits[current].about));
  }
  function update(patch) {
    preference = { ...preference, ...patch };
    draw();
    paint();
  }
  name.oninput = () => update({ name: name.value });
  color.oninput = () => update({ color: color.value });
  for (const [k, n, c] of companions) {
    const option = action(n, () => { color.value = c; update({ kind: k, color: c }); }, "pet-choice");
    option.dataset.kind = k;
    option.prepend(el("span", { class: "pet-thumb" }, figure(k, c)));
    choices.append(option);
  }
  for (const [key, text] of [["idle", "Resting"], ["think", "Thinking"], ["type", "Using a tool"], ["wait", "Needs you"], ["done", "Finished"], ["worry", "Problem"], ["nap", "Napping"]]) {
    const option = action(text, () => { mood = key; draw(); }, "quiet");
    option.dataset.mood = key;
    tries.append(option);
  }
  const place = select("Place", [["dock", "In the side bar (top bar on a phone)"], ...Object.entries(corners), ["off", "Hidden"]],
    preference?.place === "off" ? "off" : preference?.place === "float" ? cornerOf(preference) : "dock",
    v => update(corners[v] ? { place: "float", corner: v } : { place: v }));
  const accents = select("Accent color", [["", "Match my theme"], ["violet", "Violet"], ["mint", "Mint"], ["blue", "Blue"], ["rose", "Rose"], ["amber", "Amber"]],
    preference?.accent || "", v => update({ accent: v }));
  const hours = quietHours();
  const clock = (text, key) => field(text, el("input", { type: "time", class: "studio-input", value: hours[key], on: { change: e => update({ [key]: e.target.value }) } }));
  panel.body.append(preview, tries, choices, row(field("Name", name), field("Coat", color)),
    field("Place", place, "You can also drag it. In a corner it stands clear of words and buttons, and goes home when there is no room."),
    field("Accent color", accents),
    check("Less movement", preference?.still === true, v => update({ still: v })),
    check("Quiet hours", preference?.quiet === true, v => update({ quiet: v }), "It rests and shows no messages between these times."),
    row(clock("From", "from"), clock("Until", "to")),
    sub("Saved on this device. The companion follows replies, requests and jobs in Eva. It never reads your messages."));
  panel.foot.append(action("Cancel", panel.close, "quiet"), action("Save", () => {
    saved = true;
    keep({});
    panel.close();
    paint();
  }, "primary"));
  draw();
}
