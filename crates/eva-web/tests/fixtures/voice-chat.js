(async () => {
  const v = voiceKit, { must, until, wait } = v;
  // What the page asks of the server while somebody speaks.
  const real = window.fetch, asked = [];
  window.fetch = (input, init) => {
    const method = init?.method || "GET", path = new URL(input?.url || input, location.href).pathname;
    if (method !== "GET" && !path.startsWith("/api/preview")) asked.push(method + " " + path + " " + (typeof init.body === "string" ? init.body : ""));
    return real(input, init);
  };
  const others = () => asked.filter((one) => !/ \/api\/voice/.test(one));
  const sent = () => others().filter((one) => one.includes("one two"));
  const clear = async () => {
    v.input().focus();
    v.input().select();
    document.execCommand("delete");
    await until(() => v.input().value === "", "the box is not empty");
  };
  const take = async () => (await v.takes()).at(-1);

  v.microphone();
  must(!v.shown(), "a microphone although nobody can listen");
  await v.server("ready");
  v.type("Look at  please");
  await until(v.shown, "no microphone");
  must(v.button().nextElementSibling.classList.contains("box-send"), "the microphone does not stand beside Send");
  must(v.opened === 0, "the page opened a microphone by itself");
  must(v.button().getAttribute("aria-label") === "Speak" && v.button().getAttribute("aria-pressed") === "false", "the resting button says something else");

  // A press, words while speaking, typing meanwhile, and a second press.
  v.input().setSelectionRange(8, 8);
  await wait(30);
  await v.press();
  must(v.state() === "Starting…", "the start is not said");
  await until(() => v.state() === "Listening…", "it does not listen");
  must(v.asked.noiseSuppression === false, "the browser takes parts of words away as noise");
  must(v.contexts.length && v.contexts.every((one) => one.sinkId?.type === "none"), "a loudspeaker that hangs stops the microphone");
  must(v.button().getAttribute("aria-label") === "Stop listening" && v.button().getAttribute("aria-pressed") === "true", "the button does not say that it listens");
  must(document.activeElement === v.input(), "the press took the focus from the text");
  await v.spoken(3);
  must(/^English/.test(v.line().querySelector(".voice-languages").textContent) && v.line().textContent.includes("gpu-box"), "the line does not name language and place");
  must(v.input().value === "Look at  please", "live words went into the box");
  document.execCommand("insertText", false, "this:");
  await v.press();
  await until(() => v.line().hidden, "it does not end");
  must(/^Look at this: one two three( \w+)* please$/.test(v.input().value), "the words are not at the caret: " + v.input().value);
  must(!v.listening(), "the microphone stays on");
  must((await take()).state === "ended", "the take did not end");
  document.execCommand("undo");
  must(v.input().value === "Look at this: please", "undo does not take the words back in one step: " + v.input().value);

  // Holding: it ends when it is let go.
  await clear();
  v.input().blur();
  await wait(450);
  v.down();
  await until(() => v.state() === "Listening…", "it does not listen while held");
  await v.spoken(1);
  v.up();
  await until(() => v.line().hidden, "letting go does not end it");
  must(/^one/.test(v.input().value) && document.activeElement === v.input(), "no words after holding, or no focus");

  // A question of an agent has the focus. The press takes it away, so that Enter cannot allow anything.
  const allow = document.body.appendChild(document.createElement("button"));
  const media = window.matchMedia;
  for (const [phone, place] of [[false, v.input()], [true, v.button()]]) {
    window.matchMedia = (query) => (query.includes("pointer: coarse") ? { matches: phone } : media.call(window, query));
    allow.focus();
    await v.press();
    const late = new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0 });
    must(document.activeElement === place, "the focus stays on the question, phone: " + phone);
    // The second press of a double click ends nothing.
    v.tap();
    await until(() => v.state() === "Listening…", "a double click does not listen");
    // Nor when the page was too busy to notice it at once.
    await wait(450);
    v.button().dispatchEvent(late);
    v.up();
    await wait(50);
    must(v.state() === "Listening…", "a double click that came late ended it");
    v.key("Escape");
  }
  window.matchMedia = media;
  // A double click at the end does not begin again: the text stands there once and nobody listens.
  await clear();
  await v.press();
  await v.spoken(2);
  const opened = v.opened;
  await v.press();
  v.tap();
  await until(() => v.line().hidden, "a double click does not end it");
  await wait(500);
  must(/^one two( \w+)*$/.test(v.input().value) && v.input().value.split("one").length === 2, "after a double click: " + v.input().value);
  must(v.opened === opened && !v.listening() && v.line().hidden, "a double click at the end listens again");
  await clear();
  allow.remove();

  // The keys, and only where they belong.
  await clear();
  const mac = /Mac|iPhone|iPad/.test(navigator.platform), combo = mac ? { metaKey: true } : { ctrlKey: true };
  must(v.key("i", combo).defaultPrevented, "the key does nothing");
  v.key("i", { ...combo, repeat: true });
  window.dispatchEvent(new KeyboardEvent("keyup", { key: mac ? "Meta" : "Control" }));
  await until(() => v.state() === "Listening…", "the key does not listen");
  // Escape: nothing goes in and nothing is kept.
  await v.spoken(1);
  must(v.key("Escape").defaultPrevented, "Escape went on to the page");
  await until(async () => (await take()).state === "dropped", "the server keeps the take");
  must(v.line().hidden && !v.input().value && !v.listening(), "Escape does not end it");
  const search = document.body.appendChild(document.createElement("input"));
  search.focus();
  must(!v.key("i", combo).defaultPrevented, "the key works in another field");
  search.remove();
  // After a click in the list of chats the focus is there, and the key still speaks.
  const row = document.body.appendChild(document.createElement("button"));
  row.focus();
  must(v.key("i", combo).defaultPrevented && document.activeElement === v.input(), "the key does nothing after a click elsewhere");
  v.key("Escape");
  row.remove();

  // Enter with nothing but spoken words: they go in, and the message goes once.
  v.input().focus();
  must(!sent().length, "words were sent without a press on Send: " + others());
  await v.press();
  await v.spoken(2);
  v.key("Enter", {}, v.input());
  v.key("Enter", {}, v.input());
  await until(() => sent().length, "the message does not go");
  await until(() => !v.input().value && v.line().hidden, "the box is not empty after sending");
  await wait(300);
  must(sent().length === 1, "the message went more than once: " + sent());
  return "ok";
})()
