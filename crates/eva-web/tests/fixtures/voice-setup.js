(async () => {
  const v = voiceKit, { must, until } = v;
  v.microphone();
  await v.server("offer");
  await until(v.shown, "no microphone");
  await v.press();
  must(v.state() === "Speaking needs a speech model on gpu-box: 584 MB, once.", "the offer says: " + v.state());
  must(v.act().textContent === "Get it" && v.button().getAttribute("aria-label") === "Speak", "the offer has no button");
  v.act().click();
  await until(() => v.act().textContent === "Cancel" && v.line().querySelector("progress").max === 584454903, "no progress");
  v.act().click();
  await until(() => v.act().textContent === "Get it", "it cannot be cancelled");
  v.act().click();
  await until(() => v.state() === "Ready. Press and speak.", "it does not get ready");
  must(v.opened === 0, "the setup opened the microphone");
  await v.press();
  await v.spoken(1);
  v.key("Escape");

  await v.server("failed");
  await until(v.shown, "no microphone");
  await v.press();
  must(v.state().startsWith("The download stopped.") && v.act().textContent === "Try again", "a stopped download says: " + v.state());

  // A speech server started after the page had asked: a press finds it instead of offering a download.
  await v.server("offer");
  await until(v.shown, "no microphone");
  await v.press();
  must(v.act().textContent === "Get it", "nothing is offered");
  await v.quietly("ready");
  await v.press();
  await v.spoken(1);
  must(v.opened === 2, "one press is not enough");
  v.key("Escape");
  // And one that is gone for good leads to the offer.
  await v.quietly("offer");
  await v.press();
  await until(() => v.state() === "Nobody can write this down now.", "a server that is gone says: " + v.state());
  await until(async () => {
    await v.press();
    await v.wait(150);
    return v.act().textContent === "Get it";
  }, "a press does not offer the setup");
  await until(() => !v.listening(), "the microphone stays on");
  v.key("Escape");

  // On a phone nothing can be installed, but it hears that the speech server is away.
  const eva = window.fetch;
  window.fetch = async (input, init) => {
    const answer = await eva(input, init);
    if (!String(input).startsWith("/api/voice?")) return answer;
    const now = await answer.json();
    return Response.json({ ...now, setup: { ...now.setup, may: false, why: "The speech server at gpu-box:4330 does not answer." } });
  };
  await v.server("offer");
  await until(v.shown, "no microphone");
  await v.press();
  must(v.state() === "The speech server at gpu-box:4330 does not answer. Speaking needs a speech model on gpu-box: 584 MB, once. Open Eva on gpu-box to set this up.", "the phone says: " + v.state());
  must(v.act().hidden, "a phone can install");
  window.fetch = eva;
  v.key("Escape");

  // Languages: chosen at the end of the line, and kept by Eva.
  await v.server("ready");
  await until(v.shown, "no microphone");
  await v.press();
  await v.spoken(1);
  const trigger = document.querySelector(".voice-languages");
  const row = (id) => document.querySelector(`#voice-languages-card [data-entry="${id}"]`);
  trigger.click();
  await until(() => row("sv"), "no list of languages");
  must(row("place")?.textContent.trim() === "Written down on gpu-box", "the list does not say where words are written down");
  row("sv").click();
  await until(() => trigger.textContent.startsWith("English ·"), "Swedish stays: " + trigger.textContent);
  must(row("en").getAttribute("aria-disabled") === "true", "the last language can go");
  row("add").click();
  await until(() => row("tr"), "no languages to add");
  const { languageName } = await import("/ui/voice-line.js");
  must(["ba", "bo", "haw", "yue", "jv"].every((code) => languageName(code).length > 3), "a language is shown as a code");
  row("tr").click();
  await until(() => trigger.textContent.startsWith("English, Turkish"), "Turkish is not added: " + trigger.textContent);
  await until(async () => (await (await fetch("/api/voice")).json()).languages.join() === "en,tr", "Eva does not keep the languages");
  // The sound so far went along to the take with the new languages.
  await v.spoken(2);
  await v.press();
  await until(() => v.line().hidden, "it does not end");
  const last = (await v.takes()).at(-1);
  must(/^one two/.test(v.input().value) && last.state === "ended" && last.asked.languages.join() === "en,tr", "the take: " + JSON.stringify(last));
  return "ok";
})()
