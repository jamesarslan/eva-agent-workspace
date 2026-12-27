(async () => {
  // A message written while the page still loads, or after something moved behind its back.
  const q = (s) => document.querySelector(s);
  const seen = () => "\nsent: " + JSON.stringify(daemon.posts) + "\n" + (q(".chat-view")?.innerText || "").slice(-600);
  const check = (ok, message) => { if (!ok) throw Error(message + seen()); };
  const wait = async (fn, label) => {
    const end = Date.now() + 30000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label + seen());
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const box = () => q("#chat-input"), issue = () => q(".chat-send-issue")?.innerText || "";
  const write = (text) => { box().value = text; box().dispatchEvent(new Event("input", { bubbles: true })); };
  const enter = () => box().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
  const count = (text) => q(".chat-thread").innerText.split(text).length - 1;
  const answered = async (text, tries) => {
    await wait(() => q(".chat-thread")?.innerText.includes("Answer to " + text) && !q("#chat-stop-btn"), "the answer to " + text);
    const mine = daemon.posts.filter((post) => post.text === text);
    check(mine.length === tries && mine.at(-1).right, text + " went " + mine.length + " times instead of " + tries);
    check(count(text) === 2 && !box().value && !issue(), "one question, one answer and an empty box for " + text);
  };
  const refused = async (text, why) => {
    await wait(() => issue().includes(why), "the reason: " + why);
    check(box().value === text && daemon.posts.filter((post) => post.text === text).length === 1, "the text was not handed back once");
    check(!count("Answer to " + text), "it was answered");
  };
  const open = async (title) => {
    const item = () => q('#one-list [data-chat-title="' + title + '"] .chat-thread-item');
    await wait(item, title + " in the list");
    item().click();
    await wait(() => item().getAttribute("aria-current") === "true", "open " + title);
  };
  const { usual } = daemon;

  // Enter before anything is known. It is not lost, and names what the daemon has.
  write("First words");
  check(q("#chat-send-btn").disabled, "Send is ready before the page knows the agent");
  enter();
  enter();
  check(!daemon.posts.length && box().value === "First words", "it went before anything was known");
  daemon.held["/api/overview"].go();
  await answered("First words", 1);
  check(daemon.posts[0].revision === 4, "the settings were not read again");

  // A skill or a setup step raised the number of the settings. Nothing that was reviewed is different.
  daemon.eva = { revision: 5, options: usual };
  write("Second words"); enter();
  await answered("Second words", 2);
  daemon.asEvent = true;
  daemon.eva = { revision: 6, options: { ...usual, color: "#224466", internet: true } };
  write("Third words"); enter();
  await answered("Third words", 2);

  // Asking before changes is a real difference: it stops, says so, and the next press goes.
  daemon.eva = { revision: 7, options: { ...usual, ask_changes: true } };
  write("Fourth words"); enter();
  await refused("Fourth words", "This agent’s settings changed. Check the model and access, then send again.");
  enter();
  await answered("Fourth words", 2);

  // Whether the agent may change files stands beside its settings, and counts just as much.
  daemon.capability = "read_only";
  daemon.eva = { revision: 107, options: daemon.eva.options };
  write("Other rights"); enter();
  await refused("Other rights", "This agent’s settings changed.");
  enter();
  await answered("Other rights", 2);

  // So are messages of another window, also when the number moved as well.
  daemon.asEvent = false;
  daemon.eva = { revision: 108, options: daemon.eva.options };
  daemon.add("th-main", "user", "From another window");
  write("Fifth words"); enter();
  await refused("Fifth words", "The conversation changed.");
  await wait(() => count("From another window") === 1, "what the other window wrote");
  enter();
  await answered("Fifth words", 2);

  // The settings changed while another page was open. Coming back reads them, and the message waits for that.
  location.hash = "#/settings";
  await wait(() => !box(), "left Chat");
  daemon.eva = { revision: 109, options: daemon.eva.options };
  daemon.hold("/api/agents");
  location.hash = "#/";
  await wait(() => box() && q(".chat-thread .chat-msg"), "back in Chat");
  write("Sixth words"); enter();
  await new Promise((done) => requestAnimationFrame(() => setTimeout(done)));
  check(!daemon.posts.some((post) => post.text === "Sixth words"), "it did not wait for the settings");
  daemon.held["/api/agents"].go();
  await answered("Sixth words", 1);

  // What changed there for real is shown first. A change that the person makes on this page is not news.
  const later = async (text, screen, tell) => {
    daemon.eva = { revision: daemon.eva.revision + 1, options: { ...daemon.eva.options, screen } };
    daemon.hold("/api/agents");
    tell();
    await wait(() => box() && q(".chat-thread .chat-msg"), "Chat for " + text);
    write(text); enter();
    daemon.held["/api/agents"].go();
  };
  location.hash = "#/settings";
  await wait(() => !box(), "left Chat to look elsewhere");
  await later("Words after a look elsewhere", "browser", () => { location.hash = "#/"; });
  await wait(() => issue().includes("settings changed"), "the change is not named");
  check(box().value && !daemon.posts.some((post) => post.text === "Words after a look elsewhere"), "it went with settings nobody saw");
  enter();
  await answered("Words after a look elsewhere", 1);
  await later("Words after an own change", "off", () => window.dispatchEvent(new CustomEvent("eva:apps-changed")));
  await answered("Words after an own change", 1);

  // Right after Stop, the stopped question is part of the conversation.
  daemon.keepOpen = true;
  write("Seventh words"); enter();
  await wait(() => daemon.live && q("#chat-stop-btn"), "a running answer");
  daemon.hold("messages:th-main");
  q("#chat-stop-btn").click();
  await wait(() => !q("#chat-stop-btn"), "stopped");
  daemon.keepOpen = false;
  write("Eighth words"); enter();
  await wait(() => q("#chat-model-hint"), "the box says what it waits for");
  daemon.held["messages:th-main"].go();
  await answered("Eighth words", 1);

  // An agent without saved settings, and a chat whose messages are still on their way.
  daemon.eva = null;
  location.hash = "#/settings";
  await wait(() => !box(), "left Chat again");
  location.hash = "#/";
  await wait(() => box() && q(".chat-thread .chat-msg") && daemon.told === null, "back in Chat with the settings of today");
  await new Promise((done) => requestAnimationFrame(() => setTimeout(done)));
  daemon.hold("messages:th-pears");
  await open("Pears");
  write("Ninth words"); enter();
  check(!daemon.posts.some((post) => post.text === "Ninth words"), "it went before the messages were read");
  daemon.held["messages:th-pears"].go();
  await answered("Ninth words", 1);
  return "ok";
})()
