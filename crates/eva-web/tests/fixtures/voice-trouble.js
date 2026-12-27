(async () => {
  const v = voiceKit, { must, until, wait } = v;
  const box = () => v.input()?.value || "";
  const say = (words) => until(() => v.state().includes(words), "not said: " + words);
  const empty = () => { v.input().focus(); v.input().select(); document.execCommand("delete"); };
  const sent = [];
  const real = window.fetch;
  window.fetch = (input, init) => {
    const path = new URL(input?.url || input, location.href).pathname;
    if (/\/chat/.test(path) && init?.method === "POST") sent.push(init.body);
    return real(input, init);
  };
  await v.server("ready");
  await until(v.shown, "no microphone");

  // The person or the system says no.
  for (const [refuses, words, again] of [
    ["NotAllowedError", "This page may not use the microphone. Allow it in the address bar.", false],
    ["NotFoundError", "No microphone found.", false],
    ["NotReadableError", "Another program is using the microphone.", true],
  ]) {
    v.microphone({ refuses });
    await v.press();
    await say(words);
    must(document.querySelector(".voice-languages").hidden, "the languages stand beside a microphone that did not open");
    must(!v.act().hidden === again && v.button().getAttribute("aria-pressed") === "false", refuses + " offers the wrong thing");
  }
  v.microphone();
  v.act().click();
  await say("Listening…");
  v.key("Escape");

  // The question of the system takes its time. A cancel closes what still comes.
  v.microphone({ waits: 1500 });
  await v.press();
  await say("Your computer may be asking for permission.");
  v.key("Escape");
  must(v.line().hidden, "Escape does not end the wait");
  await wait(900);
  must(!v.listening(), "a microphone that came too late stays on");

  // Letting go before the microphone is open: it listens until the next press.
  v.microphone({ waits: 500 });
  await wait(450);
  v.down();
  await wait(400);
  v.up();
  await say("Listening…");
  v.key("Escape");

  // The engine is away: nothing goes in, nothing goes out, and the sound is kept for another try.
  v.microphone();
  v.type("Before");
  await v.server("away");
  await until(v.shown, "no microphone");
  await v.press();
  await v.spoken(5);
  v.key("Enter", {}, v.input());
  await say("The words did not come. (The speech engine does not answer.)");
  must(box() === "Before" && !sent.length, "trouble writes or sends: " + box());
  must(v.words() === "one two three four", "the line does not keep the sure words: " + v.words());
  await v.server("ready");
  must(!v.line() || v.line().hidden, "signing out keeps the line");
  await until(v.shown, "no microphone");
  await v.quietly("away");
  await v.press();
  await v.spoken(5);
  await v.press();
  await say("did not come");
  await v.quietly("ready");
  v.act().click();
  await until(() => v.line().hidden, "the second try does not end");
  must(/^Before one two three four five( \w+)*$/.test(box()) && !sent.length, "the second try: " + box());

  // The engine is gone and comes back: what was said waits for it.
  empty();
  await v.quietly("away");
  await v.press();
  await v.spoken(3);
  await v.press();
  await say("did not come");
  await v.quietly("none");
  for (let n = 0; n < 2; n++) {
    v.act().click();
    await wait(150);
    await say("Nobody can write this down now.");
  }
  must(v.act().textContent === "Try again" && !v.act().hidden && !box(), "the kept sound has no button");
  await v.quietly("ready");
  v.act().click();
  await until(() => v.line().hidden, "the third try does not end");
  must(/^one two three( \w+)*$/.test(box()) && !sent.length, "the third try: " + box());

  // Speaking on while the words are still written down: both go in, one after the other.
  empty();
  await v.quietly("slow");
  await v.press();
  await v.spoken(2);
  await v.press();
  await say("Finishing…");
  await v.press();
  await v.spoken(2);
  await v.press();
  await until(() => v.line().hidden, "it does not end");
  must(/^one two( \w+)* one two( \w+)*$/.test(box()), "both are not there: " + box());
  // The first of them has trouble. Its sound goes along with the second.
  empty();
  await v.quietly("ready");
  const eva = window.fetch;
  const nextEndFails = () => {
    window.fetch = async (input, init) => {
      if (!String(input).endsWith("/end")) return eva(input, init);
      window.fetch = eva;
      await wait(1200);
      return Response.json({ error: "The speech engine does not answer.", code: "away" }, { status: 502 });
    };
  };
  nextEndFails();
  await v.press();
  await v.spoken(3);
  await v.press();
  await v.press();
  await v.spoken(4);
  await v.press();
  await until(() => v.line().hidden, "it does not end after trouble");
  must(/^one two three four( \w+)*$/.test(box()) && box().split("one").length === 2, "the first words are lost: " + box());

  // The second one is called off, and then the first has trouble. It gets its line back with everything.
  empty();
  nextEndFails();
  await v.press();
  await v.spoken(3);
  await v.press();
  await v.press();
  await say("Listening…");
  v.key("Escape");
  await say("did not come");
  must(!box(), "words went in by themselves: " + box());
  v.act().click();
  await until(() => v.line().hidden, "it does not end after calling the second off");
  must(/^one two three( \w+)*$/.test(box()), "the first words are lost: " + box());

  // A hosted address asks for a new sign-in before the first word. That is said at once.
  const signIn = "The words did not come. (Your sign-in to this address may have ended. Sign in again in another tab.)";
  const signedOut = () => new Response("<h1>Sign in</h1>");
  empty();
  window.fetch = async (input, init) => {
    if (!String(input).startsWith("/api/voice")) return eva(input, init);
    await wait(700);
    return signedOut();
  };
  await v.press();
  await say(signIn);
  // Who has not seen it yet presses to end the speech. Nothing is dropped, however often.
  for (let n = 0; n < 2; n++) {
    await v.press();
    await say(signIn);
  }
  window.fetch = eva;
  v.act().click();
  await until(() => v.line().hidden && /^one/.test(box()), "signing in again does not help");
  // The same in the middle of a dictation: the microphone stays on, and every word is there afterwards.
  empty();
  await v.press();
  await v.spoken(2);
  window.fetch = async (input, init) => (String(input).startsWith("/api/voice") ? signedOut() : eva(input, init));
  await wait(2400);
  must(v.state() === "Listening…" && v.listening(), "the microphone goes off in the middle of a dictation: " + v.state());
  await v.press();
  await say(signIn);
  window.fetch = eva;
  v.act().click();
  await until(() => v.line().hidden, "the kept sound does not help");
  must(/^one two three four five six( \w+)*$/.test(box()), "words of the dictation are lost: " + box());

  // Sending in trouble takes the sure words along, once.
  empty();
  await v.quietly("away");
  await v.press();
  await v.spoken(5);
  await v.press();
  await say("did not come");
  v.key("Enter", {}, v.input());
  await until(() => sent.length, "the message does not go");
  must(sent.length === 1 && sent[0].includes("one two three four") && !sent[0].includes("five"), "sent: " + sent);
  return "ok";
})()
