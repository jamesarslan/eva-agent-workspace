// Speaking into a message box. What is going on lives here and not in the page, because Chat draws its
// box again and again. Spoken words are only ever text in a box: nothing here sends, allows or
// changes anything by itself.
import { voiceRequest } from "./api.js";
import { announce, formatSize } from "./dom.js";
import { baseOf, choose, evaEar, fromApp, inVoiceApp, languagesOf, macCanFetch, macEar, macHas, resolvers, tellApp } from "./voice-ears.js";
import { backToText, isMac, languageName, showLanguages, typeWords, voiceNodes } from "./voice-line.js";
import { canListen, loudness, loudSteps, openMicrophone, speechFinder } from "./voice-sound.js";

// Held longer than this, the microphone listens until it is let go.
const HOLD = 300;
// Nobody presses twice so soon. It is a double click.
const TWICE = 400;
// A press may still open the microphone after a question to Eva that took this long.
const FRESH = 2000;
// A little less than the ten minutes that Eva takes.
const MOST = 595_000;
const PAUSE = 60_000;
const NO_SOUND = 6000;
const HIDDEN = 30_000;
const SLEPT = 10_000;
const BRING_BACK = 10_000;
// "Bring back" is offered after this much speech.
const WORTH_KEEPING = 5000;

const places = new Map();
// What Eva and the app said about speech here, null as long as there is nothing. `fetches` are the
// downloads of the Mac: what the app said last about each language.
let eva = null, app = null;
const fetches = new Map();
let asked = 0, questions = 0, chosen = null, saving = Promise.resolve();
// The take on the screen: one microphone, one owner. `apart` are the ones whose words are still
// written down after the person began to speak again, or for a draft that the person has left.
let take = null, hold = null, timer = 0, lastTick = 0;
const apart = new Set();
let otherTabs = null;
// The page sends words that were spoken before. It does not end what is spoken now.
let sending = false;
let pressedAt = 0;

const NOBODY = "Nobody can write this down now.";
// Kept in the browser: the better speech model for English was offered.
const TOLD = "eva.voice.better";
const now = () => Date.now();
// When the person did it, also when the page was too busy to notice at once: opening the sound takes a moment.
const when = (event) => now() - Math.max(0, performance.now() - event.timeStamp);
const isPhone = () => matchMedia("(hover: none) and (pointer: coarse)").matches;
const listens = (one) => one?.phase === "starting" || one?.phase === "listening";

// ---------------------------------------------------------------------------
// What a page uses
// ---------------------------------------------------------------------------

/**
 * The microphone of a message box, hidden as long as nobody can write words down, or null where the
 * browser gives a page no microphone. `input` is the text field, `draft()` the chat or session it
 * belongs to now. `late(draft, words)` keeps words for a draft that is no longer on the screen,
 * `send(mode)` sends the message of this box, `hints()` gives names that may be spoken here, and
 * `changed()` is told when listening begins or ends.
 */
export function voiceButton({ id, ...page }) {
  if (!canListen()) return null;
  const place = placeOf(id);
  const { input } = place;
  Object.assign(place, page);
  if (input !== place.input) {
    place.watch.disconnect();
    place.watch.observe(place.input, { attributes: true, attributeFilter: ["disabled", "readonly", "hidden"] });
  }
  learn();
  queueMicrotask(paint);
  return place.nodes.button;
}

/** The line above the text of the message box with this microphone. */
export const voiceLine = (id) => (canListen() ? placeOf(id).nodes.line : null);

/** Whether somebody speaks into this box, so that it will have a text. */
export const voiceListens = (id) => take?.place.id === id && (listens(take) || take.phase === "finishing");

// A launcher may close before permission or recognition returns. Its next opening owns a new draft.
export function releaseVoice(id, input) {
  const place = places.get(id);
  if (place?.input !== input) return;
  for (const one of [take, ...apart]) if (one?.place === place) drop(one);
  place.watch.disconnect();
  Object.assign(place, { input: null, caret: null, changed: null, draft: null, late: null, hints: null, send: null });
}

/**
 * Send was pressed. True when somebody was speaking: the words go in first, and then `send(mode)` of
 * the page is called once.
 */
export function voiceSends(id, mode) {
  if (sending || take?.place.id !== id) return false;
  if (take.phase === "trouble") settle(take);
  // Nobody has to answer this offer.
  else if (take.setup === "better") drop(take);
  else if (listens(take) && !take.microphone) drop(take);
  // Now it may be the turn of words from before that are still written down.
  if (!voiceListens(id)) return false;
  take.waits = { mode };
  if (take.phase !== "finishing") finish(take);
  return true;
}

/** The person leaves this draft. What was said goes into it, and nothing is sent. */
export function voiceLeaves() {
  const mine = take;
  for (const one of [mine, ...apart]) {
    if (one && !one.left) Object.assign(one, { waits: null, left: { draft: one.place.draft(), late: one.place.late } });
  }
  if (!mine) return;
  if (mine.phase === "trouble") settle(mine);
  else if (!voiceListens(mine.place.id) || !mine.microphone) drop(mine);
  else {
    take = null;
    apart.add(mine);
    if (mine.phase !== "finishing") finish(mine);
  }
  paint();
}

/** Signed out: the microphone goes off and nothing is kept. */
export function voiceOff() {
  for (const one of [take, ...apart]) if (one) drop(one);
  eva = chosen = null;
  asked = 0;
  questions += 1;
  paint();
}

function placeOf(id) {
  let place = places.get(id);
  if (!place) {
    if (!places.size) watchPage();
    const nodes = voiceNodes(id, { onLanguages: openLanguages });
    place = { id, nodes, input: null, watch: new MutationObserver(() => paint()), caret: null, let: 0 };
    places.set(id, place);
    wire(place);
  }
  return place;
}

// ---------------------------------------------------------------------------
// Who can listen
// ---------------------------------------------------------------------------

// Asked when a box is drawn or its window comes to the front, and again as long as nobody can listen.
function learn() {
  if (now() - asked < 60_000 || eva?.ready) return;
  if (!asked && inVoiceApp()) tellApp({ do: "hello" });
  look().then(() => { if (!eva?.ready && !eva?.setup) setTimeout(look, 3000); });
}

// An answer counts only as long as nothing newer was asked.
async function look() {
  const mine = questions += 1;
  asked = now();
  try {
    const answer = await voiceRequest(forPage());
    if (mine === questions) eva = answer;
  } catch (error) {
    if (mine === questions && error.status === 404) eva = null;
  }
  // The press on the microphone was a moment ago, and now somebody can listen.
  const { eager, place, pressed } = take || {};
  if (eager && take.phase === "setup" && pick()?.ear && now() - pressed < FRESH) {
    drop(take);
    begin(place);
  }
  paint();
}

const ofBrowser = () => languagesOf(app?.languages?.length ? app.languages : navigator.languages);
// What Eva needs for a person who chose no languages.
const forPage = () => "?for=" + ofBrowser().join();
const hasChosen = () => Boolean(chosen || eva?.languages?.length);
const languages = () => (hasChosen() ? chosen || eva.languages : ofBrowser());
let preferTiny = false;
try { preferTiny = localStorage.getItem("eva.voice.tiny") === "yes"; } catch { /* This tab only. */ }
const offersTiny = () => eva?.tiny_installed && languages().length && languages().every(code => ["en","sv","tr"].includes(code));
function pick() {
  const choice = choose({ languages: languages(), mac: app, eva });
  if (offersTiny() && (preferTiny || (eva.tiny_default && choice?.ear === "eva"))) {
    return { ear: "eva", tiny: true, language: "", languages: languages(), missing: [] };
  }
  return choice;
}

function writeLanguages(list) {
  const others = list.join() !== languages().join();
  chosen = list;
  paint();
  if (others && listens(take) && take.ear) hearWith(take, pick());
  // One after the other, so that the last choice is the one that stays.
  if (eva) saving = saving.then(() => voiceRequest("/languages", { method: "PUT", body: { languages: list } })).catch((error) => announce(error.message));
}

/** Nobody said yet which languages are spoken. A browser in English says little about its person. */
const askLanguages = ({ nodes }) => !hasChosen() && eva && { text: "Which languages do you speak to Eva?", run: () => {
  // Whoever looks at the list and leaves it as it is has answered too.
  writeLanguages(languages());
  openLanguages(nodes.languages);
} };

function openLanguages(trigger) {
  showLanguages(trigger, {
    write: writeLanguages,
    read: () => {
      const choice = take?.choice || pick(), others = pick()?.missing || [], setup = eva?.setup;
      const missing = others.filter((language) => !macHas(app, language) && (setup || !macCanFetch(app, language))).map(languageName).join(", ");
      return {
        languages: languages(), mac: languagesOnMac(),
        engine: offersTiny() && { id: "tinyasr", text: "Prefer TinyASR", on: preferTiny, stay: true,
          line: "On this browser, starting with the next recording. Stop to see the transcript.",
          pick: () => {
            preferTiny = !preferTiny;
            try { localStorage.setItem("eva.voice.tiny", preferTiny ? "yes" : "no"); } catch { /* This tab only. */ }
            paint();
          } },
        place: choice?.ear && placeName(choice),
        knows: eva?.knows?.length ? eva.knows : [...new Set([...(app?.ready || []), ...(app?.can_fetch || [])].map(baseOf))],
        missing: (missing || (others.length && setup)) && { text: missing ? "Not written down yet: " + missing : "Write down all of them at once",
          line: setup ? setupWords(setup) : "This needs a speech model on the computer Eva runs on.", pick: setup && (() => offer(take?.place, { what: "eva" })) }
          || (betterEnglish() && { text: "Hear English better", line: setupWords(setup, true), pick: () => offer(take?.place, { what: "better" }) }),
      };
    },
  });
}

// What the Mac can do about the languages that it does not write down now. A speech model that is
// ready writes several down in one take, and the Mac only one.
function languagesOnMac() {
  const all = languages(), choice = pick();
  if (eva?.ready && all.length > 1) return [];
  const first = (language) => [language, ...all.filter((one) => one !== language)];
  return all.filter((language) => !(choice?.ear === "mac" && choice.language === language)).flatMap((language) => {
    const name = languageName(language);
    if (macHas(app, language)) {
      return { id: "use-" + language, icon: "mic", text: "Write down " + name + " instead", line: "This Mac writes down one language at a time.", pick: () => writeLanguages(first(language)) };
    }
    if (!macCanFetch(app, language)) return [];
    return { id: "get-" + language, icon: "mic", text: "Get " + name + " for this Mac", line: "From Apple, once.", pick: () => {
      offer(take?.place, { what: language });
      if (all.length > 1) writeLanguages(first(language));
    } };
  });
}

// ---------------------------------------------------------------------------
// One take
// ---------------------------------------------------------------------------

function newTake(place, phase) {
  return { place, phase, setup: "", after: null, over: resolvers(), choice: null, ear: null, microphone: null, sound: [], committed: "", live: "", waits: null, left: null,
    said: null, trouble: null, level: 0, cut: false, tried: false, eager: false, isSpeech: speechFinder(), pressed: now(), opened: 0, heard: 0, first: 0, last: 0, hidden: 0, until: 0 };
}

function begin(place) {
  const before = take, mine = take = newTake(place, "starting");
  // The words before these are not written down yet. They go in first.
  if (before) {
    apart.add(before);
    mine.after = before;
  }
  otherTabs?.postMessage("listening");
  takeFocus(place);
  run();
  paint();
  openMicrophone({
    wanted: () => mine.phase !== "over",
    onSound: (piece, alive) => hear(mine, piece, alive),
    onGone: () => { if (listens(mine)) finish(mine); },
  }).then((microphone) => {
    if (mine.phase === "over") return microphone.stop();
    mine.microphone = microphone;
    mine.opened = now();
    // Only now, so that macOS never has two questions at once.
    hearWith(mine, pick());
  }, (error) => { if (mine.phase !== "over") noMicrophone(mine, error); });
}

/**
 * From now on Enter sends and letters go into the text, whatever had the focus before. Above all, it
 * no longer presses the Allow button of a question. On a phone the text would open the keyboard.
 */
function takeFocus({ input, caret, nodes: { button } }) {
  if ([input, button].includes(document.activeElement)) return;
  if (isPhone()) button.focus({ preventScroll: true });
  else backToText(input, caret, true);
}

/** Another ear, or the first one. It gets the whole sound. */
function hearWith(mine, choice) {
  if (!choice?.ear) return trouble(mine, { text: NOBODY, again: true });
  mine.ear?.cancel();
  Object.assign(mine, { choice, committed: "", live: "" });
  const ear = mine.ear = choice.ear === "mac" ? macEar() : evaEar();
  const names = (mine.place.hints?.() || []).filter(Boolean).map((name) => String(name).slice(0, 40));
  ear.start({
    languages: choice.languages, language: choice.language, tiny: choice.tiny, hints: [...new Set(names)].slice(0, 60),
    onWords: ({ committed, live, final }) => {
      if (mine.ear !== ear || mine.phase === "over") return;
      Object.assign(mine, { committed, live });
      if (final && listens(mine)) finish(mine);
      paint();
    },
    onTrouble: (error) => { if (mine.ear === ear && listens(mine) && !hearElsewhere(mine, error)) noWords(mine, error); },
  });
  mine.sound.forEach((piece) => ear.sound(piece));
  paint();
}

/** The Mac could not do it, so the Eva of this page gets the same sound. */
function hearElsewhere(mine, error) {
  if (mine.choice.ear !== "mac") return false;
  if (error.why === "not_allowed") app = { ...app, speech: "off" };
  if (!eva?.ready) return false;
  hearWith(mine, choose({ languages: languages(), mac: null, eva }));
  return true;
}

function hear(mine, piece, alive) {
  if (mine.phase === "over") return;
  mine.sound.push(piece);
  mine.ear?.sound(piece);
  const loud = loudness(piece);
  mine.level = loudSteps(loud);
  if (alive) {
    mine.heard = now();
    if (mine.phase === "starting") mine.phase = "listening";
  }
  if (mine.isSpeech(loud)) {
    mine.first ||= now();
    mine.last = now();
  }
  paint();
}

/** The person has spoken. The words go into the box when the ear is done with the sound. */
async function finish(mine) {
  if (!mine.microphone && !mine.sound.length) return drop(mine);
  const told = mine.phase;
  mine.phase = "finishing";
  if (told !== "finishing") paint();
  let said;
  try {
    await mine.microphone?.close();
    await mine.after?.over.promise;
    if (mine.phase === "finishing") takeAlong(mine);
    if (mine.phase !== "finishing") return;
    said = await (mine.said ||= wordsOf(mine));
  } catch (error) {
    if (mine.phase === "finishing") noWords(mine, error);
    return;
  }
  if (mine.phase === "finishing") land(mine, String(said.text || "").trim());
}

async function wordsOf(mine) {
  for (;;) {
    try {
      return await mine.ear.end();
    } catch (error) {
      if (mine.phase === "over" || !hearElsewhere(mine, error)) throw error;
    }
  }
}

function land(mine, words) {
  const { waits, place } = mine;
  if (!words && mine.first) return trouble(mine, {
    text: mine.choice?.tiny && mine.choice.languages.length > 1
      ? "No words understood. Choose one language and try again." : "No words understood.", again: true,
  });
  drop(mine);
  if (words) {
    write(mine, words);
    announce(words);
  }
  if (!waits) {
    if (words && !mine.left) offerBetter(place);
    return;
  }
  sending = true;
  try {
    place.send(waits.mode);
  } finally {
    sending = false;
  }
}

function write({ place, left }, words) {
  if (left && !(place.input.isConnected && place.draft() === left.draft)) return left.late(left.draft, words);
  // The focus stays with whoever has it.
  const active = document.activeElement;
  const free = !active || active === document.body || place.input.closest(".message-box")?.contains(active);
  typeWords(place.input, words, place.caret, free && !isPhone());
}

function drop(mine) {
  mine.phase = "over";
  mine.microphone?.stop();
  mine.ear?.cancel();
  mine.sound = [];
  apart.delete(mine);
  mine.over.resolve();
  if (take === mine) {
    // Words of before that are not in the box yet get their line back.
    take = [...apart].reverse().find((one) => !one.left) || null;
    apart.delete(take);
  }
  const before = mine.after;
  if (before?.phase === "trouble" && before.left) settle(before);
  paint();
}

/** What was understood before the trouble goes in once, and the sound is dropped. */
function settle(mine) {
  const { committed } = mine;
  drop(mine);
  if (committed) write(mine, committed);
}

function bringBackLater(mine) {
  const worth = mine.last - mine.first > WORTH_KEEPING;
  if (!worth) return drop(mine);
  mine.microphone.stop();
  Object.assign(mine, { phase: "back", waits: null, until: now() + BRING_BACK });
  paint();
}

// ---------------------------------------------------------------------------
// When it does not work
// ---------------------------------------------------------------------------

/** Nothing goes into the box by itself, and a waiting Send is called off. */
function trouble(mine, what) {
  mine.microphone?.close();
  mine.ear?.cancel();
  const cut = mine.cut || (listens(mine) && mine.sound.length > 0 && what.again);
  Object.assign(mine, { phase: "trouble", trouble: what, waits: null, live: "", cut });
  if (take !== mine) {
    // The next words take these along, or give them their line back when they are called off. Without
    // any the draft was left, and nobody sees its line.
    if ([take, ...apart].some((one) => one?.after === mine)) mine.over.resolve();
    else settle(mine);
  }
  paint();
}

/** Words of before that had trouble go along with these, so that nothing is lost. */
function takeAlong(mine) {
  const before = mine.after;
  if (before?.phase !== "trouble") return;
  mine.sound.unshift(...before.sound);
  mine.first = before.first || mine.first;
  drop(before);
  hearWith(mine, pick());
}

function noWords(mine, error) {
  // Speech was there when this page asked, and is not any more.
  if (error.code === "not_ready") {
    look();
    return trouble(mine, { text: NOBODY, again: true });
  }
  if (error.why === "language") tellApp({ do: "hello" });
  if (error.why === "not_allowed") {
    return trouble(mine, { text: "Eva may not use speech recognition.", settings: "speech" });
  }
  trouble(mine, { text: "The words did not come. (" + (error.serverError || error.message) + ")", again: true });
}

function noMicrophone(mine, error) {
  const refused = error.name === "NotAllowedError" || error.name === "SecurityError";
  trouble(mine, refused && inVoiceApp()
    // The app lets a page listen only right after a press in its window.
    ? app?.microphone === "on" ? { text: "Press the microphone once more.", again: true } : { text: "Eva may not use the microphone.", settings: "microphone" }
    : refused ? { text: "This page may not use the microphone. Allow it in the address bar." }
      : error.name === "NotFoundError" || error.name === "OverconstrainedError" ? { text: "No microphone found." }
        : error.name === "NotReadableError" || error.name === "AbortError" ? { text: "Another program is using the microphone.", again: true }
          : { text: "The microphone did not start.", again: true });
}

async function tryAgain(mine) {
  if (!mine.sound.length) {
    drop(mine);
    return pick()?.ear ? begin(mine.place) : offer(mine.place, { pressed: true });
  }
  Object.assign(mine, { phase: "finishing", trouble: null, said: null, tried: true });
  if (!pick()?.ear) {
    paint();
    await look();
    if (mine.phase !== "finishing") return;
  }
  hearWith(mine, pick());
  if (mine.phase === "finishing") finish(mine);
}

function openSettings(of) {
  tellApp({ do: "settings", of });
}

// ---------------------------------------------------------------------------
// Setting speech up
// ---------------------------------------------------------------------------

/**
 * Speech is not here yet. The first press only says what it needs, unless a speech server has started
 * since this page asked. Then a `pressed` microphone listens at once. `what` is a language that the Mac
 * can get, "eva" for the speech model, "better" for the one that hears English better than what is here,
 * or nothing for the one that fits best.
 */
function offer(place, { pressed = false, what = "" } = {}) {
  if (!place) return;
  const mine = take;
  take = Object.assign(newTake(place, "setup"), { setup: what });
  if (mine?.phase === "finishing") apart.add(mine);
  else if (mine?.microphone && listens(mine)) {
    apart.add(mine);
    finish(mine);
  } else if (mine) drop(mine);
  run();
  take.eager = pressed;
  look();
  paint();
}

/** What would make Eva better at English, or null. */
const betterEnglish = () => {
  const list = languages(), what = eva?.setup;
  return what && list.includes("en") && (what.better || (list.length === 1 && pick()?.ear === "mac")) ? what : null;
};

/** Said once in a browser, after words that were understood with what is here. */
function offerBetter(place) {
  const what = betterEnglish();
  if (take || !what?.may || what.state !== "offer") return;
  try {
    if (localStorage.getItem(TOLD)) return;
    localStorage.setItem(TOLD, "1");
  } catch { return; }
  offer(place, { what: "better" });
}

async function setup(method) {
  const mine = take;
  if (mine) Object.assign(mine, { trouble: null, eager: false });
  const question = questions += 1;
  try {
    const answer = await voiceRequest("/setup" + forPage(), { method, body: method === "POST" ? {} : undefined });
    if (question === questions) eva = answer;
  } catch (error) {
    if (mine) mine.trouble = { text: error.serverError || error.message };
  }
  paint();
}

const placeName = (choice) => choice?.tiny ? "TinyASR · " + eva.computer : (choice?.ear === "mac" ? "this Mac" : eva?.computer);
const setupWords = (what, better) => (better ? "Eva hears English better with another speech model on " : "Speaking needs a speech model on ")
  + eva.computer + ": " + formatSize(what.bytes).replace(/\.\d+ MB/, " MB") + ", once.";

function setupView(mine) {
  if (mine.trouble) return { state: mine.trouble.text };
  const choice = pick(), what = eva?.setup, better = mine.setup === "better", bySpeechModel = better || mine.setup === "eva";
  if (better ? !betterEnglish() : bySpeechModel ? eva?.ready : mine.setup ? macHas(app, mine.setup) : choice?.ear) return { state: "Ready. Press and speak." };
  const language = bySpeechModel ? "" : mine.setup || choice?.fetch, state = fetches.get(language)?.state;
  // Without Apple there may still be the speech model.
  const refused = state === "failed" && what?.may;
  if (language && !(refused || what?.state === "running")) return fetchView(language);
  if (refused && what.state !== "running" && what.state !== "failed") {
    return { state: noLanguage(language) + " " + setupWords(what), act: { text: "Get it", run: () => setup("POST") } };
  }
  if (!what) return { state: "Speaking is not set up here." };
  if (what.state === "running") {
    return { state: "Getting the speech model…", done: what.done, bytes: what.bytes, act: what.may && { text: "Cancel", run: () => setup("DELETE") } };
  }
  const failed = what.state === "failed", needs = ((failed ? "" : what.why + " ") + setupWords(what, better)).trim();
  if (!what.may) return { state: needs + " Open Eva on " + eva.computer + " to set this up." };
  return { state: failed ? what.why : needs, act: { text: failed ? "Try again" : "Get it", run: () => setup("POST") } };
}

const noLanguage = (language) => languageName(language) + " did not come from Apple.";

/** macOS downloads a language after this press, and not before. */
function fetchView(language) {
  const { state, percent } = fetches.get(language) || {}, name = languageName(language);
  if (state === "running") return { state: "Getting " + name + "…", done: percent, bytes: 100, act: { text: "Cancel", run: () => tellApp({ do: "stop_fetch", language }) } };
  const failed = state === "failed";
  // Another language may be on this Mac already, so the list is there too.
  return { names: name, state: failed ? noLanguage(language) : "Speaking needs " + name + " from Apple on this Mac, once.",
    act: { text: failed ? "Try again" : "Get it", run: () => {
      if (take) take.eager = false;
      tellApp({ do: "fetch", language });
    } } };
}

// ---------------------------------------------------------------------------
// The buttons, the keys and the clock
// ---------------------------------------------------------------------------

function press(place, at) {
  hold = null;
  // The second half of a double click neither ends what the first began nor begins it again.
  if (at - pressedAt < TWICE) return;
  pressedAt = at;
  if (listens(take)) return finish(take);
  const choice = pick();
  if (take?.phase === "finishing" && !choice?.ear) return;
  // The trouble came in the middle of a sentence. This press was meant to end it, not to drop it.
  // When nobody can write, the next one shows what is missing.
  if (take?.phase === "trouble" && take.cut && (choice?.ear || !take.tried)) return tryAgain(take);
  while (take?.phase === "trouble") settle(take);
  // While words are still written down, the person may already speak on.
  if (take && take.phase !== "finishing" && !(take.phase === "setup" && !choice?.ear)) drop(take);
  if (!choice) return;
  if (!choice.ear) return offer(place, { pressed: true });
  begin(place);
  hold = { mine: take, at };
}

function letGo(at) {
  const held = hold;
  hold = null;
  // A question of macOS takes the mouse away. Then it listens until the next press.
  if (held && at - held.at >= HOLD && listens(held.mine) && held.mine.microphone) finish(held.mine);
}

function wire(place) {
  const { button } = place.nodes;
  button.addEventListener("pointerdown", (event) => {
    if (event.button) return;
    event.preventDefault();
    place.down = true;
    press(place, when(event));
  });
  // The caret stays in the text.
  button.addEventListener("mousedown", (event) => event.preventDefault());
  // A keyboard or a screen reader clicks without a pointer.
  button.addEventListener("click", (event) => {
    if (place.down || now() - place.let < 500) return;
    press(place, when(event));
    hold = null;
  });
}

const onPage = () => {
  const modal = document.querySelector("dialog[open]");
  return [...places.values()].find(({ nodes }) => nodes.button.isConnected &&
    (!modal || modal.contains(nodes.button)) && !nodes.button.parentElement?.closest("[hidden]"));
};
const onScreen = () => (onPage()?.nodes.button.hidden ? null : onPage());
const covered = () => Boolean(document.querySelector(".box-card, dialog[open]:not([data-work-dialog='launcher'])"));
// Where somebody types something else, the key is not ours.
const TYPES = "input, textarea, select, [contenteditable], iframe";
// The letter of the key, also on a Turkish keyboard.
const LETTER = ["i", "ı", "I", "İ"];

// Once, with the first message box.
function watchPage() {
  for (const name of ["pointerup", "pointercancel"]) {
    addEventListener(name, (event) => {
      letGo(when(event));
      for (const place of places.values()) if (place.down) Object.assign(place, { down: false, let: now() });
    }, true);
  }
  addEventListener("keydown", (event) => {
    if (!LETTER.includes(event.key) || event.altKey || event.shiftKey || event.metaKey === event.ctrlKey || event.metaKey !== isMac()) return;
    const place = onScreen(), active = document.activeElement;
    if (!place || covered() || (active !== place.input && active?.closest(TYPES))) return;
    event.preventDefault();
    if (!event.repeat) press(place, when(event));
  });
  // A Mac tells nothing about the letter while Cmd is down.
  addEventListener("keyup", (event) => { if ([...LETTER, "Meta", "Control"].includes(event.key)) letGo(when(event)); });
  // Before all others, because Escape stops the agent in Work.
  addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || event.isComposing || !take || take.phase === "back" || covered() || !take.place.nodes.line.isConnected) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (event.repeat) return;
    // Whoever presses again after this means it.
    pressedAt = 0;
    if (voiceListens(take.place.id) && take.microphone) bringBackLater(take);
    else drop(take);
  }, true);
  document.addEventListener("selectionchange", () => {
    const place = [...places.values()].find(({ input }) => input && input === document.activeElement);
    if (place) place.caret = { text: place.input.value, start: place.input.selectionStart, stop: place.input.selectionEnd };
  });
  document.addEventListener("visibilitychange", () => {
    if (!listens(take)) return;
    take.hidden = document.hidden ? now() : 0;
    if (document.hidden && isPhone()) finish(take);
  });
  addEventListener("pagehide", () => { for (const one of [take, ...apart]) if (one) drop(one); });
  // Something may have changed in the settings of the Mac or on the computer Eva runs on.
  addEventListener("focus", () => {
    if (!onPage()) return;
    if (asked && inVoiceApp()) tellApp({ do: "hello" });
    learn();
  });
  if (globalThis.BroadcastChannel) {
    otherTabs = new BroadcastChannel("eva-voice");
    otherTabs.onmessage = () => { if (listens(take)) finish(take); };
  }
  fromApp((said) => {
    if (said.is === "hello") app = said;
    else if (said.is === "fetch") fetches.set(said.language, said);
    else return;
    paint();
  });
}

function run() {
  if (timer) return;
  lastTick = now();
  timer = setInterval(tick, 250);
}

function tick() {
  const at = now(), slept = at - lastTick > SLEPT;
  lastTick = at;
  if (!take) {
    clearInterval(timer);
    timer = 0;
    return;
  }
  const { phase, opened, last, hidden, until } = take;
  if (phase === "setup" && (take.setup === "better" ? betterEnglish() : !eva?.ready) && at - asked > (eva?.setup?.state === "running" ? 1000 : 5000)) look();
  if (phase === "back" && at > until) return drop(take);
  if (listens(take) && opened && (slept || at - opened > MOST || at - (last || opened) > PAUSE || (hidden && at - hidden > HIDDEN))) return finish(take);
  paint();
}

// ---------------------------------------------------------------------------
// What the person sees
// ---------------------------------------------------------------------------

let told = "";
function paint() {
  const choice = pick();
  for (const place of places.values()) {
    if (!place.input) continue;
    const mine = take?.place === place ? take : null;
    const locked = place.input.disabled || place.input.readOnly || place.input.hidden;
    place.nodes.paint({ shown: Boolean(mine || (choice && !locked)), on: listens(mine), view: mine && viewOf(mine) });
  }
  const state = take ? take.place.id + " " + voiceListens(take.place.id) : "";
  if (state === told) return;
  told = state;
  for (const place of places.values()) place.changed?.();
}

function viewOf(mine) {
  const { phase, committed, live } = mine;
  if (phase === "setup") return setupView(mine);
  if (phase === "back") return { state: "Stopped. Nothing was written.", act: { text: "Bring back", run: () => finish(mine) } };
  const choice = mine.choice || pick();
  const list = (choice?.ear === "mac" ? [choice.language] : languages()).map(languageName);
  const view = { committed, live, names: list.length > 2 ? list[0] + " +" + (list.length - 1) : list.join(", "), place: placeName(choice) };
  if (phase === "trouble") {
    const { text, again, settings } = mine.trouble;
    // The languages have nothing to do with a microphone that did not open.
    if (!mine.sound.length) view.names = "";
    return { ...view, trouble: true, state: text, act: settings ? { text: "Open settings", run: () => openSettings(settings) } : again && { text: "Try again", run: () => tryAgain(mine) } };
  }
  if (phase === "finishing") return { ...view, state: "Finishing…" };
  const mute = mine.opened && now() - (mine.heard || mine.opened) > NO_SOUND;
  return {
    ...view, act: askLanguages(mine.place), level: mine.level, quiet: Boolean(!mute && phase === "listening" && (committed || live)),
    state: mute ? "No sound arrives. Check the microphone."
      : phase === "listening" ? "Listening…"
        : !mine.opened && now() - mine.pressed > 1000 ? "Your computer may be asking for permission." : "Starting…",
  };
}
