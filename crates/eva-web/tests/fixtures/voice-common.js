// Shared by the checks of speaking. The microphone is a tone that the page makes itself: no browser is
// ever asked for a real one. The preview writes one word for each 400 ms of loud sound.
const RealAudioContext = window.AudioContext;
window.AudioContext = class extends RealAudioContext {
  constructor(...options) {
    super(...options);
    voiceKit.contexts.push(this);
  }
};
const voiceKit = {
  opened: 0,
  // What the page itself made for the sound.
  contexts: [],
  asked: null,
  tracks: [],
  // `refuses` is the name of the error that a browser would give, `waits` how long it takes to answer.
  microphone({ refuses = "", waits = 0, silent = false } = {}) {
    Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: { getUserMedia: async (asked) => {
      voiceKit.opened++;
      voiceKit.asked = asked.audio;
      if (waits) await new Promise((done) => setTimeout(done, waits));
      if (refuses) throw new DOMException("no", refuses);
      const context = voiceKit.context ||= new RealAudioContext({ sinkId: { type: "none" } });
      context.resume();
      const tone = context.createOscillator(), volume = context.createGain(), out = context.createMediaStreamDestination();
      volume.gain.value = silent ? 0 : 0.3;
      tone.connect(volume).connect(out);
      tone.start();
      voiceKit.volume = volume;
      voiceKit.tracks.push(...out.stream.getAudioTracks());
      return out.stream;
    } } });
  },
  listening: () => voiceKit.tracks.some((track) => track.readyState === "live"),
  async until(probe, why, most = 9000) {
    const end = performance.now() + most;
    while (!(await probe())) {
      if (performance.now() > end) throw new Error(why + " | line: " + voiceKit.line()?.textContent);
      await new Promise((done) => setTimeout(done, 20));
    }
  },
  wait: (ms) => new Promise((done) => setTimeout(done, ms)),
  must(good, why) { if (!good) throw new Error(why + " | line: " + voiceKit.line()?.textContent); },
  button: () => document.querySelector(".box-pick.is-voice"),
  shown: () => Boolean(voiceKit.button()) && !voiceKit.button().hidden,
  line: () => document.querySelector(".voice-line"),
  state: () => (voiceKit.line()?.hidden === false ? voiceKit.line().querySelector(".voice-state").textContent : ""),
  words: () => voiceKit.line().querySelector(".voice-words").textContent.trim(),
  act: () => voiceKit.line().querySelector(".btn"),
  input: () => document.querySelector("#chat-input, #work-composer-input"),
  down() { voiceKit.pressed = performance.now(); voiceKit.button().dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0 })); },
  up() { voiceKit.button().dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0 })); },
  tap() { voiceKit.down(); voiceKit.up(); },
  pressed: 0,
  // Nobody presses twice within half a second, except with a double click.
  async press() {
    const rest = 450 - (performance.now() - voiceKit.pressed);
    if (rest > 0) await voiceKit.wait(rest);
    voiceKit.tap();
  },
  key(key, more = {}, on = document.activeElement) {
    const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...more });
    on.dispatchEvent(event);
    return event;
  },
  type(text) {
    const input = voiceKit.input();
    input.focus();
    input.setSelectionRange(input.value.length, input.value.length);
    document.execCommand("insertText", false, text);
  },
  // Look at the server again with another state of speech.
  async server(name, languages) {
    await fetch("/api/preview/voice", { method: "POST", body: JSON.stringify({ case: name }) });
    if (languages) await fetch("/api/voice/languages", { method: "PUT", body: JSON.stringify({ languages }) });
    const { voiceOff } = await import("/ui/voice.js");
    voiceOff();
    dispatchEvent(new Event("focus"));
  },
  // The same, but nobody tells the page.
  quietly: (name) => fetch("/api/preview/voice", { method: "POST", body: JSON.stringify({ case: name }) }),
  takes: () => fetch("/api/preview/voice").then((answer) => answer.json()),
  async spoken(words = 3) {
    await voiceKit.until(() => voiceKit.words().split(/\s+/).filter(Boolean).length >= words, "no words are heard");
  },
};
