(async () => {
  const v = voiceKit, { must, until, wait } = v;
  const { voiceOff } = await import("/ui/voice.js");
  const box = () => v.input()?.value || "";
  const take = async () => (await v.takes()).at(-1);
  const go = async (hash, there) => { location.hash = hash; await until(there, "no " + hash); };
  const main = "#/chat/eva/th-main";
  const threads = (await (await fetch("/api/dots/eva/threads")).json()).threads;
  const other = "#/chat/eva/" + threads.find((thread) => thread.id !== "th-main").id;
  const listen = async () => {
    await until(v.shown, "no microphone");
    await v.press();
    await v.spoken(1);
  };

  v.microphone();
  await v.server("ready");

  // The page draws its box again while somebody speaks. The take goes on in the new one.
  v.type("Start:");
  await listen();
  const old = v.input();
  dispatchEvent(new HashChangeEvent("hashchange"));
  await until(() => v.input() !== old && v.input(), "the box was not drawn again");
  must(v.listening() && v.state() === "Listening…" && v.button().getAttribute("aria-pressed") === "true", "a new drawing ends the take");

  // Another chat opens: the words go where they were spoken, and nothing is sent.
  await go(other, () => v.input() && box() === "" && v.line().hidden);
  await until(() => !v.listening(), "the microphone stays on in another chat");
  await until(async () => (await take()).state === "ended", "the take does not end");
  must(box() === "", "the words went into the wrong chat");
  await go(main, () => /^Start: one/.test(box()));

  // Another page, and back.
  await listen();
  await go("#/settings", () => !v.input());
  await until(async () => (await take()).state === "ended", "the take does not end on another page");
  await go("#/", () => (box().match(/one/g) || []).length === 2);

  // A new chat gets its place with the first letter. The words stay with it.
  document.querySelector("#chat-new-thread, [data-new-chat]")?.click();
  await listen();
  v.type("Then");
  await wait(100);
  await v.press();
  await until(() => v.line().hidden && /Then/.test(box()) && /one/.test(box()), "typing while speaking loses something: " + box());

  // Somebody speaks into Eva in another tab.
  await listen();
  const before = box();
  new BroadcastChannel("eva-voice").postMessage("listening");
  await until(() => !v.listening() && v.line().hidden && box().length > before.length, "two tabs listen at once");

  // The microphone is taken away: what was said stays.
  await listen();
  const kept = box();
  v.tracks.at(-1).onended();
  await until(() => v.line().hidden && box().length > kept.length, "an unplugged microphone loses the words");

  // The page closes, and signing out: nothing is kept.
  for (const end of [() => dispatchEvent(new PageTransitionEvent("pagehide")), voiceOff]) {
    const text = box();
    await listen();
    end();
    must(!v.listening(), "the microphone stays on");
    await until(async () => (await take()).state === "dropped", "the server keeps the sound");
    must(box() === text, "words went in although the page was left");
  }
  const messages = JSON.stringify(await (await fetch("/api/dots/eva/messages?thread_id=th-main")).json());
  must(!/one two/.test(messages), "words were sent by themselves");
  return "ok";
})()
