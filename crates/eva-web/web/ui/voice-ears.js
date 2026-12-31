// Who writes the words down: the recogniser of the Mac through the app, or the Eva of this page. Both
// take the same sound and answer in the same way:
//   start({ languages, language, hints, onWords, onTrouble }), sound(int16), end() -> { text, language }, cancel()
// `onWords({ committed, live, final })` gives what is understood so far. `final` means that the ear
// stopped by itself.
import { voiceRequest } from "./api.js";

const PIECE_BYTES = 48_000;
// A take may wait this long for its words after the last sound.
const END_MS = 70_000;
// One language under two names.
const SAME = { nb: "no", iw: "he", fil: "tl" };

/** "en-SE" is English, whatever the place. */
export const baseOf = (code) => {
  const base = String(code).toLowerCase().split(/[-_]/)[0];
  return SAME[base] || base;
};

/** The languages of a person, each once and at most five. */
export const languagesOf = (codes) => [...new Set([...codes].filter(Boolean).map(baseOf))].slice(0, 5);

/**
 * Who listens. `mac` is what the app said about this Mac and `eva` what Eva said, each null when it is
 * not there. The answer is { ear, language, languages, missing }, or null when nobody can listen. Before
 * anybody can, it is { ear: "", fetch } for a language that the Mac can get, or { ear: "", setup }.
 */
export function choose({ languages, mac, eva }) {
  const has = languages.filter((language) => macHas(mac, language));
  const byMac = () => ({ ear: "mac", language: has[0], languages, missing: languages.filter((language) => language !== has[0]) });
  // Of 100 English words the Mac got nine wrong, and the speech models of Eva three to five.
  const better = eva?.ready && eva.words === "live" && languages[0] === "en";
  if (languages.length === 1 && has.length && !better) return byMac();
  if (eva?.ready) {
    const known = eva.knows?.length ? languages.filter((language) => eva.knows.includes(language)) : languages;
    return { ear: "eva", language: "", languages: known.length ? known : languages, missing: [] };
  }
  if (has.length) return byMac();
  const fetch = languages.find((language) => macCanFetch(mac, language)), setup = eva?.setup;
  // The Mac writes one language down in a take, a speech model all of them.
  if (fetch && (languages.length === 1 || !setup?.may)) return { ear: "", fetch };
  return setup ? { ear: "", setup } : null;
}

const isAmong = (locales, language) => Boolean(locales?.some((locale) => baseOf(locale) === language));
/** Whether the Mac writes a language down now, and whether it can get the language from Apple. */
export const macHas = (mac, language) => mac?.speech !== "off" && isAmong(mac?.ready, language);
export const macCanFetch = (mac, language) => isAmong(mac?.can_fetch, language);

// ---------------------------------------------------------------------------
// Eva
// ---------------------------------------------------------------------------

/** The Eva that served this page. The sound goes there in pieces while the person speaks. */
export function evaEar() {
  const stop = new AbortController();
  const sound = [];
  let options = null, id = "", have = 0, sent = 0, waits = 0, timer = 0, busy = null, begun = false;

  const drop = () => {
    if (id) voiceRequest("/takes/" + id, { method: "DELETE", keepalive: true }).catch(() => {});
    id = "";
  };
  // Send all that waits, one piece after the other.
  async function push() {
    if (!id) {
      const take = await voiceRequest(options.tiny ? "/takes?engine=tiny" : "/takes", { method: "POST", body: { languages: options.languages, hints: options.hints } });
      id = take.id;
      begun = true;
      if (stop.signal.aborted) return drop();
    }
    while (sent < have) {
      let said;
      try {
        said = await voiceRequest("/takes/" + id + "/sound?from=" + sent, { method: "POST", body: bytesOf(sound, sent), signal: stop.signal });
      } catch (error) {
        if (error.code !== "gap" || !(error.next < sent)) throw error;
        sent = error.next;
        continue;
      }
      sent = said.next;
      if (!stop.signal.aborted) options.onWords({ committed: said.committed, live: said.live, final: false });
    }
  }
  // Eva forgot this take, for example because she started again. A new one gets all of the sound.
  const forgotten = (error) => {
    if (error.code !== "no_take") return false;
    id = "";
    sent = 0;
    return true;
  };

  return {
    start(given) {
      options = given;
      // While the person speaks, trouble only means another try. What is left of it at the end counts.
      // Only when it cannot even begin and does not get better by itself, the person hears it at once.
      // Later the microphone stays on, because nobody looks at the line in the middle of a dictation.
      timer = setInterval(() => {
        if (busy || Date.now() < waits) return;
        busy = push().catch((error) => {
          if (!begun && (error.code === "not_ready" || error.code === "signed_out" || error.status === 403)) options.onTrouble(error);
          else if (!forgotten(error)) waits = Date.now() + 1000;
        }).finally(() => { busy = null; });
      }, 300);
    },
    sound(piece) {
      sound.push(piece);
      have += piece.byteLength;
    },
    async end() {
      clearInterval(timer);
      await busy;
      const late = setTimeout(() => stop.abort(), END_MS);
      try {
        for (let again = false; ; again = true) {
          try {
            await push();
            const said = await voiceRequest("/takes/" + id + "/end", { method: "POST", body: {}, signal: stop.signal });
            id = "";
            return said;
          } catch (error) {
            if (error.name === "AbortError") throw new Error("Eva took too long.");
            if (again || !forgotten(error)) throw error;
          }
        }
      } finally {
        clearTimeout(late);
      }
    },
    cancel() {
      clearInterval(timer);
      stop.abort();
      drop();
    },
  };
}

/** Up to one request of sound, beginning at a byte. */
function bytesOf(pieces, from) {
  const parts = [];
  let at = 0, size = 0;
  for (const piece of pieces) {
    const skip = Math.max(0, from - at);
    at += piece.byteLength;
    if (skip >= piece.byteLength) continue;
    const part = new Uint8Array(piece.buffer, piece.byteOffset + skip, Math.min(piece.byteLength - skip, PIECE_BYTES - size));
    parts.push(part);
    size += part.length;
    if (size === PIECE_BYTES) break;
  }
  const bytes = new Uint8Array(size);
  size = 0;
  for (const part of parts) {
    bytes.set(part, size);
    size += part.length;
  }
  return bytes;
}

// ---------------------------------------------------------------------------
// The Mac, through the Eva app
// ---------------------------------------------------------------------------

const app = () => globalThis.webkit?.messageHandlers?.evaVoice;
export const inVoiceApp = () => Boolean(app());
export const tellApp = (what) => app()?.postMessage(JSON.stringify(what));

/** `hear` gets every message of the app. The answer ends that. */
export function fromApp(hear) {
  const listener = ({ detail }) => hear(detail || {});
  addEventListener("eva-voice", listener);
  return () => removeEventListener("eva-voice", listener);
}

export function macEar() {
  const take = "take-" + Math.random().toString(36).slice(2);
  const waiting = [];
  let options = null, started = false, sent = 0, words = { committed: "", live: "" }, problem = null, over = false;
  let ending = null, timer = 0, silence = () => {};

  const send = (piece) => {
    tellApp({ do: "sound", take, from: sent, pcm: btoa(String.fromCharCode(...new Uint8Array(piece.buffer, piece.byteOffset, piece.byteLength))) });
    sent += piece.byteLength;
  };
  const finished = () => {
    over = true;
    silence();
    clearTimeout(timer);
    if (problem) ending?.reject(problem);
    else ending?.resolve({ text: words.committed, language: options.language });
  };
  const fail = (why) => {
    if (over) return;
    problem = Object.assign(new Error(why === "language" ? "This Mac cannot write down this language." : "This Mac stopped listening."), { why });
    finished();
    if (!ending) options.onTrouble(problem);
  };
  // The app writes on after `end`, up to minutes when the whole sound came at once. It counts as gone only
  // when nothing more is heard of it. Before it has started, macOS may still be asking the person.
  const waitOn = () => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      tellApp({ do: "cancel", take });
      fail("away");
    }, 15_000);
  };
  const askEnd = () => {
    tellApp({ do: "end", take });
    waitOn();
  };

  return {
    start(given) {
      options = given;
      silence = fromApp((said) => {
        if (said.take !== take) return;
        if (said.is === "started") {
          started = true;
          waiting.splice(0).forEach(send);
          if (ending) askEnd();
        } else if (said.is === "trouble") {
          fail(said.why);
        } else if (said.is === "words") {
          words = { committed: said.committed, live: said.live };
          if (said.final) finished();
          else if (ending) waitOn();
          // A person who waits for the end of a long sound sees how far it is.
          if (!ending || !said.final) options.onWords({ ...words, final: Boolean(said.final) });
        }
      });
      tellApp({ do: "start", take, language: options.language, hints: options.hints });
    },
    sound(piece) {
      if (over) return;
      if (started) send(piece);
      else waiting.push(piece);
    },
    end() {
      if (!ending) {
        ending = resolvers();
        if (over) finished();
        else if (started) askEnd();
      }
      return ending.promise;
    },
    cancel() {
      if (over) return;
      over = true;
      silence();
      clearTimeout(timer);
      tellApp({ do: "cancel", take });
    },
  };
}

export function resolvers() {
  const made = {};
  made.promise = new Promise((resolve, reject) => Object.assign(made, { resolve, reject }));
  return made;
}
