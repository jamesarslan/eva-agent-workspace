// The page in the Eva app on a Mac. The app is played here: it answers with words that the check chooses.
(async () => {
  const v = voiceKit, { must, until } = v;
  const { choose, languagesOf, macEar } = await import("/ui/voice-ears.js");
  const { speechFinder } = await import("/ui/voice-sound.js");

  // Who listens: the first row that fits.
  const mac = { ready: ["en-US", "en-GB"], speech: "on" }, ready = { ready: true, knows: ["en", "sv", "tr"] }, offer = { setup: { state: "offer", may: true } };
  const quick = { ...ready, words: "live" };
  // The newer engine of macOS says nothing about speech recognition, because nobody has to allow it.
  const newer = { ready: ["en-US"], can_fetch: ["sv-SE", "tr-TR"] };
  for (const [name, asked, wanted] of [
    ["one language of the Mac", { languages: ["en"], mac, eva: ready }, "mac en"],
    ["English with a speech model that keeps up", { languages: ["en"], mac, eva: quick }, "eva"],
    ["another language with a speech model that keeps up", { languages: ["sv"], mac: { ready: ["sv-SE"] }, eva: quick }, "mac sv"],
    ["one language that the Mac does not have", { languages: ["sv"], mac, eva: ready }, "eva"],
    ["several languages", { languages: ["en", "sv"], mac, eva: ready }, "eva"],
    ["several languages without an engine", { languages: ["sv", "en"], mac, eva: null }, "mac en, not sv"],
    ["the Mac goes before a setup", { languages: ["sv", "en"], mac, eva: offer }, "mac en, not sv"],
    ["speech recognition is refused", { languages: ["en"], mac: { ...mac, speech: "off" }, eva: ready }, "eva"],
    ["refused, and no engine", { languages: ["en"], mac: { ...mac, speech: "off" }, eva: offer }, "setup"],
    ["not asked yet", { languages: ["en"], mac: { ...mac, speech: "not_asked" }, eva: null }, "mac en"],
    ["only an engine that can come", { languages: ["en"], mac: null, eva: offer }, "setup"],
    ["nothing at all", { languages: ["en"], mac: null, eva: { ready: false, setup: null } }, "nobody"],
    ["an older Eva without the app", { languages: ["en"], mac: null, eva: null }, "nobody"],
    ["a Mac that asks for the microphone only", { languages: ["en"], mac: newer, eva: ready }, "mac en"],
    ["a language that the Mac can get", { languages: ["sv"], mac: newer, eva: null }, "get sv"],
    ["an engine that is ready goes before a download", { languages: ["sv"], mac: newer, eva: ready }, "eva"],
    ["a language of Apple goes before a speech model", { languages: ["sv"], mac: newer, eva: offer }, "get sv"],
    ["a speech model for several languages", { languages: ["sv", "tr"], mac: newer, eva: offer }, "setup"],
    ["a speech model that this person may not get", { languages: ["sv", "tr"], mac: newer, eva: { setup: { state: "offer", may: false } } }, "get sv"],
    ["one of several languages is on the Mac", { languages: ["sv", "en"], mac: newer, eva: offer }, "mac en, not sv"],
    ["a language that nobody has", { languages: ["so"], mac: newer, eva: null }, "nobody"],
  ]) {
    const one = choose(asked);
    const got = !one ? "nobody" : one.setup ? "setup" : one.fetch ? "get " + one.fetch : one.ear === "mac" ? "mac " + one.language + (one.missing.length ? ", not " + one.missing : "") : one.ear;
    must(got === wanted, name + ": " + got);
  }
  must(languagesOf(["en-SE", "en-US", "sv-SE", "tr", "nb-NO", "de", "fr"]).join() === "en,sv,tr,no,de", "languages: " + languagesOf(["en-SE", "en-US", "sv-SE", "tr", "nb-NO", "de", "fr"]));
  const isSpeech = speechFinder();
  must(!isSpeech(0.001) && isSpeech(0.05), "a voice in a quiet room is not found");
  for (let n = 0; n < 6000; n++) isSpeech(0.05);
  must(!isSpeech(0.05), "a fan counts as speech for ever");

  // The app. `script` says what it does with the sound of a take.
  const told = [], answers = [];
  const say = (detail) => dispatchEvent(new CustomEvent("eva-voice", { detail }));
  let script = {};
  const hello = { is: "hello", languages: ["en-GB"], ready: ["en-US", "en-GB"], microphone: "on", speech: "on" };
  window.webkit = { messageHandlers: { evaVoice: { postMessage(text) {
    const said = JSON.parse(text);
    told.push(said);
    if (said.do === "hello") setTimeout(() => say(hello));
    if (said.do === "start") setTimeout(() => say(script.trouble ? { is: "trouble", take: said.take, why: script.trouble } : { is: "started", take: said.take }), 200);
    if (said.do === "sound") say({ is: "words", take: said.take, committed: "", live: "yes allow", final: false });
    if (said.do === "end" && !script.silent) {
      const { words, steps = 0 } = script;
      for (let n = 1; n <= steps; n++) setTimeout(() => say({ is: "words", take: said.take, committed: "", live: "step " + n, final: false }), n * 100);
      setTimeout(() => say({ is: "words", take: said.take, committed: words, live: "", final: true }), 50 + steps * 100);
    }
  } } } };
  const real = window.fetch;
  window.fetch = (input, init) => {
    const path = new URL(input?.url || input, location.href).pathname;
    if ((init?.method || "GET") !== "GET" && !path.startsWith("/api/preview")) answers.push(init.method + " " + path);
    return real(input, init);
  };
  const box = () => v.input()?.value || "";
  v.microphone();

  // After "Try again" the Mac gets all of the sound at once and writes for a long time. The limit is for
  // an app that says nothing any more, and that one is told to stop. Here it is 400 ms and not 15 s.
  const later = window.setTimeout;
  window.setTimeout = (run, ms, ...rest) => later(run, ms === 15_000 ? 400 : ms, ...rest);
  let live = "";
  const end = async () => {
    const ear = macEar();
    ear.start({ languages: ["en"], language: "en", hints: [], onWords(words) { live = words.live; }, onTrouble() {} });
    ear.sound(new Int16Array(4800));
    return ear.end().then(({ text }) => text, (error) => error.why);
  };
  script = { words: "All of it.", steps: 9 };
  const text = await end();
  must(text === "All of it." && told.at(-1).do === "end", "a long sound ends with: " + text);
  must(live === "step 9", "the person does not see how far it is: " + live);
  script = { silent: true };
  const why = await end();
  must(why === "away" && told.at(-1).do === "cancel", "an app that is silent ends with: " + why + ", " + told.at(-1).do);
  window.setTimeout = later;
  told.length = 0;

  // The Eva of this page has no engine, but the Mac writes English down itself.
  script = { words: "Yes, allow it." };
  await v.server("none");
  await until(v.shown, "no microphone in the app");
  must(v.opened === 0 && told.every((one) => one.do === "hello"), "the page did more than say hello");
  await v.press();
  await until(() => v.words() === "yes allow", "no words of the Mac");
  must(v.line().textContent.includes("English · this Mac"), "the line does not say who listens: " + v.line().textContent);
  await v.wait(300);
  await v.press();
  await until(() => box() === "Yes, allow it.", "the words of the Mac are not in the box: " + box());
  const take = told.find((one) => one.do === "start").take, sound = told.filter((one) => one.do === "sound");
  must(sound.every((one) => one.take === take) && sound.reduce((at, one) => (one.from === at ? at + atob(one.pcm).length : NaN), 0) > 3000, "the sound has gaps");
  must(told.at(-1).do === "end", "the app was told more: " + told.at(-1).do);

  // Spoken words are only text. They answer no approval and call nothing, also when they are sent.
  must(!answers.length, "spoken words did something: " + answers);
  const waiting = async () => (await (await real("/api/approvals?status=pending")).json()).approvals?.length ?? NaN;
  const before = await waiting();
  must(before > 0, "no approval waits here");
  v.key("Enter", {}, v.input());
  await until(() => answers.length, "the message does not go");
  await until(() => !box(), "the box is not empty");
  must(answers.every((one) => /\/chat/.test(one)) && await waiting() === before, "a sent message answered an approval: " + answers);

  // Speaking on at once: the Mac still writes the first sentence down, and both land once, in order.
  script = { words: "First.", steps: 14 };
  await v.press();
  await until(() => v.words() === "yes allow", "no words of the first sentence");
  await v.wait(300);
  await v.press();
  const firstTake = told.at(-1).take;
  await until(() => told.some((one) => one.do === "end" && one.take === firstTake), "the first sentence does not end");
  script = { words: "Second." };
  await v.press();
  await until(() => told.at(-1).do === "sound" && told.at(-1).take !== firstTake, "it does not listen again");
  must(!box(), "the first sentence is over already, so this shows nothing: " + box());
  must(!told.some((one) => one.do === "cancel" && one.take === firstTake), "the first sentence was called off");
  await v.wait(300);
  await v.press();
  await until(() => box().includes("Second.") && v.line().hidden, "the second sentence does not end");
  must(box() === "First. Second.", "the sentences are not there once and in order: " + box());
  v.input().select();
  document.execCommand("delete");

  // Speech recognition is refused and there is nobody else: the words come from nowhere, so the line says what to do.
  script = { trouble: "not_allowed" };
  await v.press();
  await until(() => v.state() === "Eva may not use speech recognition.", "the refusal is not said");
  v.act().click();
  must(told.at(-1).do === "settings" && told.at(-1).of === "speech", "Open settings does nothing");
  v.key("Escape");

  // The Mac gives up in the middle and Eva is there: she gets the whole sound. Hers is a slow engine,
  // so the Mac comes first.
  script = { trouble: "away" };
  await v.server("end", ["en"]);
  await until(v.shown, "no microphone");
  const starts = told.filter((one) => one.do === "start").length;
  await v.press();
  await until(() => v.line().textContent.includes("gpu-box"), "Eva does not take over");
  must(told.filter((one) => one.do === "start").length === starts + 1, "the Mac was not asked first");
  await v.spoken(2);
  await v.press();
  await until(() => /^one two/.test(box()), "the sound did not go along: " + box());

  // The app may not open the microphone.
  v.microphone({ refuses: "NotAllowedError" });
  hello.microphone = "off";
  dispatchEvent(new Event("focus"));
  await v.wait(50);
  await v.press();
  await until(() => v.state() === "Eva may not use the microphone.", "the refusal is not said");
  v.act().click();
  must(told.at(-1).do === "settings" && told.at(-1).of === "microphone", "Open settings does nothing");
  // The app refused although macOS allows it: no key or mouse was used just before.
  hello.microphone = "on";
  dispatchEvent(new Event("focus"));
  await v.wait(50);
  await v.press();
  await until(() => v.state() === "Press the microphone once more.", "it does not ask for another press");
  return "ok";
})()
