(async () => {
  const q = (s) => document.querySelector(s);
  const all = (s) => [...document.querySelectorAll(s)];
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const wait = async (fn, label) => {
    const end = Date.now() + 8000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label + "\n" + (q(".chat-view")?.innerText || "").slice(0, 600));
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const type = (text) => {
    const input = q("#chat-input");
    input.focus();
    input.value = text;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const item = (title) => q(`#one-list .chat-thread-row[data-chat-title="${title}"] .chat-thread-item`);
  const open = async (title) => {
    item(title).click();
    await wait(() => item(title)?.classList.contains("is-active") && q(".chat-thread .chat-msg"), title);
  };

  await wait(() => item("Morning check-in"), "chats");
  await open("Morning check-in");
  let turns = 0;
  const real = window.fetch;
  window.fetch = (input, init) => {
    if (/\/chat(?:\/routed)?(?:\/stream)?$/.test(String(input))) turns += 1;
    return real(input, init);
  };
  const press = (key) => q("#chat-input").dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  const listed = () => q("#chat-commands")?.hidden ? [] : all("#chat-commands .chat-command strong").map((n) => n.textContent);

  type("/");
  check(listed().includes("/new") && listed().includes("/template") && listed().includes("/remote"), "all commands: " + listed());
  type("/te");
  check(listed().join() === "/template,/team", "matching commands: " + listed());
  press("ArrowDown");
  check(q("#chat-commands .is-active strong").textContent === "/team", "arrow keys");
  press("Enter");
  check(q("#chat-input").value === "/team " && !listed().length, "a command with more to say waits: " + q("#chat-input").value);
  type("/");
  press("Escape");
  check(!listed().length && q("#chat-input").value === "/", "Escape closes the list");

  // A path is a message, not a command.
  type("/home/user/app fails");
  check(!listed().length && q("#chat-send-btn").getAttribute("aria-label") === "Send", "a path is sent as written");
  type("/help");
  press("Enter");
  await wait(() => listed().length > 8 && q("#chat-input").value === "/", "help lists everything");
  type("/new");
  press("Enter");
  await wait(() => !q(".chat-thread .chat-msg") && q("#chat-input").value === "", "new chat");
  type("/model");
  press("Enter");
  await wait(() => q("#chat-model-picker-menu") && q("#chat-input").value === "", "the model list opens");
  q("#chat-model-picker").click();
  check(!q("#chat-model-picker-menu"), "the model list closes");
  type("/desktop");
  press("Enter");
  await wait(() => q("#desktop-review"), "a command typed out in full runs");
  q("#desktop-review [aria-label='Close Computer Use']").click();
  type("/settings");
  press("Enter");
  await wait(() => q("dialog[open]"), "settings guide");
  q("dialog[open]").close();
  check(turns === 0, "no command reached a model");
  return "ok";
})()
