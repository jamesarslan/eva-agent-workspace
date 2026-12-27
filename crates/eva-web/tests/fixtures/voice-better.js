// What a page does so that words are heard right: it asks which languages are spoken, and it offers the
// speech model that is better at English.
(async () => {
  const v = voiceKit, { must, until } = v;
  const row = (id) => document.querySelector(`#voice-languages-card [data-entry="${id}"]`);
  const kept = async () => (await (await fetch("/api/voice")).json()).languages.join();
  v.microphone();

  // A browser with two languages, and a person who chose none.
  const asked = [], eva = window.fetch;
  window.fetch = (input, init) => { asked.push(String(input)); return eva(input, init); };
  Object.defineProperty(navigator, "languages", { configurable: true, value: ["en-US", "en", "sv-SE"] });
  await v.server("end");
  await until(v.shown, "no microphone");
  await until(() => asked.includes("/api/voice?for=en,sv"), "Eva does not hear which languages the browser has: " + asked);
  await v.press();
  await until(() => v.state() === "Listening…", "it does not listen");
  must(!v.act().hidden && v.act().textContent === "Which languages do you speak to Eva?", "it does not ask: " + v.act().textContent);
  must(v.line().scrollWidth <= v.line().clientWidth + 1, "the question does not fit");
  await v.spoken(1);
  must(v.line().querySelector(".voice-words").clientWidth > 180, "the question leaves the words no room");
  const before = (await v.takes()).length;
  v.act().click();
  await until(() => row("sv") && row("en"), "no list of languages");
  must([row("en"), row("sv")].every((one) => one.getAttribute("aria-checked") === "true"), "the languages of the browser are not on");
  await until(async () => await kept() === "en,sv", "looking at the list is no answer");
  must(v.act().hidden, "it asks again");
  must((await v.takes()).length === before && v.listening(), "the words began again");
  row("sv").click();
  await until(async () => await kept() === "en", "Swedish stays");
  v.key("Escape");
  v.key("Escape");
  await v.press();
  await v.press();
  await v.server("ready", ["en"]);
  await until(v.shown, "no microphone");
  v.type("");
  v.input().select();
  document.execCommand("delete");

  // Whisper is here, and something better can come. It is offered after words, once.
  await v.server("better");
  await until(v.shown, "no microphone");
  const speak = async () => {
    await v.press();
    await v.spoken(1);
    must(v.act().hidden, "something is offered while somebody speaks: " + v.act().textContent);
    await v.press();
  };
  const offer = "Eva hears English better with another speech model on gpu-box: 1.7 GB, once.";
  await speak();
  await until(() => v.state() === offer, "nothing better is offered: " + v.state());
  must(/^one/.test(v.input().value) && v.act().textContent === "Get it", "the words or the button are missing");
  v.act().click();
  await until(() => v.act().textContent === "Cancel" && v.line().querySelector("progress").max === 1662846879, "no progress");
  v.act().click();
  await until(() => v.act().textContent === "Get it", "it cannot be cancelled");
  // Whoever does not care speaks on or sends, and the offer goes.
  await v.press();
  await v.spoken(1);
  const trigger = document.querySelector(".voice-languages");
  trigger.click();
  await until(() => row("missing")?.textContent.includes("Hear English better"), "the list does not have it");
  must(row("missing").textContent.includes("1.7 GB"), "the list does not say how much it is");
  v.key("Escape");
  await v.press();
  await until(() => v.line().hidden, "it is offered again");
  await v.wait(300);
  must(v.line().hidden, "it is offered again a little later");

  // The list still leads there.
  await v.press();
  await v.spoken(1);
  trigger.click();
  await until(() => row("missing"), "no way back to it");
  row("missing").click();
  await until(() => v.state() === offer, "the list does not lead to the offer: " + v.state());
  v.act().click();
  await until(() => v.state() === "Ready. Press and speak.", "it does not get ready");
  return "ok";
})()
