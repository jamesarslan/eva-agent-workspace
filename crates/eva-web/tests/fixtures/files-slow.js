// A slow computer: what a person presses while the page still loads is kept, not lost.
(async () => {
  const { one, check, wait, pause, text, bytes, carrying, drag, type, names } = filesKit;
  const real = window.fetch;
  const held = new Map();
  // Hold the answers of one address until it is let go.
  const hold = (path) => { held.set(path, []); };
  const go = (path) => { const calls = held.get(path); held.delete(path); calls.forEach((run) => run()); };
  window.fetch = async (input, init = {}) => {
    const { pathname } = new URL(input?.url || input, location.href);
    if (held.has(pathname) && (init.method || "GET") === "GET") await new Promise((run) => held.get(pathname).push(run));
    const answer = await real(input, init);
    if (pathname !== "/api/local/presets") return answer;
    const report = await answer.json();
    const own = { harness: "eva", name: "lane:local", label: "Demo model", ready: true };
    return Response.json({ ...report, native_work_tools: true, native_default_tools: true,
      presets: [own, ...report.presets.filter((preset) => preset.harness !== "eva")] });
  };
  const start = () => one("[data-work-new-session]");
  const submit = () => one("dialog[open] [data-launcher-submit]");

  // Work: the button stands there from the beginning. A press opens the dialog when the projects are here.
  const sessions = "/api/local/work-sessions";
  hold(sessions);
  location.hash = "#/work";
  await wait(start, "Work");
  check(!start().hidden && !start().disabled, "the button while the projects load");
  start().click();
  start().click();
  check(start().getAttribute("aria-busy") === "true" && !one("dialog[open]"), "the press waits");
  go(sessions);
  await wait(() => submit() && submit().getAttribute("aria-busy") !== "true", "the dialog after the projects");
  check(one("#work-launch-project").value && !start().hasAttribute("aria-busy"), "a project is chosen");

  // A file that is still read holds the start, and the button says so.
  one('[data-harness="eva"]').click();
  await wait(() => !submit().disabled, "Eva Native is ready");
  const { arrayBuffer } = Blob.prototype;
  let read;
  const reading = new Promise((run) => { read = run; });
  Blob.prototype.arrayBuffer = async function () { await reading; return arrayBuffer.call(this); };
  drag("drop", carrying(text("plan.txt")), one("#work-launch-prompt"));
  check(submit().disabled && submit().textContent === "Reading files…", "while a file is read: " + submit().textContent);
  read();
  await wait(() => names("work-launch-files") === "plan.txt" && !submit().disabled, "the file is read");
  check(submit().textContent === "Start session", "ready: " + submit().textContent);
  Blob.prototype.arrayBuffer = arrayBuffer;
  one('dialog[open] [aria-label="Close"]').click();

  // Chat: "Open this in a Work session" while the agent and its account are still checked.
  const accounts = "/api/local/model-connections";
  hold(accounts);
  location.hash = "#/chat";
  await wait(() => one("#chat-input:enabled"), "chat");
  type(one("#chat-input"), "Compare these");
  drag("drop", carrying(bytes("numbers.xlsx", 80, 75, 3, 4)), one(".chat-view"));
  (await wait(() => one("#chat-files .is-refused .btn"), "the file in Chat")).click();
  await wait(() => one("#main").textContent.includes("Checking the default agent and account…"), "what Eva waits for");
  await pause(150);
  check(!one(".task-folder"), "nothing opens before the account is known");
  go(accounts);
  await wait(() => one('.task-folder[data-project="p_notes"]'), "the press goes on");
  check(!one("#main").textContent.includes("Checking the default agent"), "the reason is gone");
  one("#project-dialog").close();

  // Back in Chat, Send waits for the check from the first drawing on, and the draft stays.
  filesKit.all('#chat-files [aria-label^="Remove"]').forEach((button) => button.click());
  type(one("#chat-input"), "Good morning");
  location.hash = "#/settings";
  await wait(() => !one("#chat-input"), "another page");
  hold(accounts);
  const first = new Promise((run) => addEventListener("hashchange", () => run(one("#chat-send-btn").disabled), { once: true }));
  location.hash = "#/chat";
  check(await first, "Send looks ready before the check");
  go(accounts);
  await wait(() => one("#chat-send-btn:enabled"), "checked");
  one("#chat-send-btn").click();
  await wait(() => !one("#chat-input").value && one("#main").textContent.includes("Good morning"), "the message goes out");
  return "ok";
})()
