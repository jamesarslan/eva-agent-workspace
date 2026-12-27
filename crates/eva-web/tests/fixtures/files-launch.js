// Files go with the first message of a new session. When they do not arrive, the session opens with
// the words and the files in its box. "Run as a Work session" in Chat brings its files along.
(async () => {
  const { one, all, check, wait, text, bytes, carrying, drag, sheet, type, names } = filesKit;
  const real = window.fetch;
  const created = [], inputs = [];
  window.fetch = async (input, init = {}) => {
    const { pathname } = new URL(input?.url || input, location.href);
    if (pathname === "/api/local/presets") {
      const report = await (await real(input, init)).json();
      const own = { harness: "eva", name: "lane:local", label: "Demo model", ready: true };
      return Response.json({ ...report, native_work_tools: true, native_default_tools: true,
        presets: [own, ...report.presets.filter((preset) => preset.harness !== "eva")] });
    }
    if (pathname === "/api/local/work-sessions" && init.method === "POST") created.push(JSON.parse(init.body));
    if (/\/work-sessions\/[^/]+\/input$/.test(pathname)) inputs.push(JSON.parse(init.body));
    return real(input, init);
  };
  const submit = () => one("[data-launcher-submit]");
  const task = () => one("dialog[open] #work-launch-prompt");
  const launcher = async () => {
    location.hash = "#/work";
    (await wait(() => one("[data-work-new-session]"), "Work")).click();
    await wait(() => task() && submit()?.getAttribute("aria-busy") !== "true", "the dialog");
    const project = one("#work-launch-project");
    project.value = "p_notes";
    project.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const agent = (name) => one('[data-harness="' + name + '"]').click();

  // Only Eva Native takes files. The dialog says so before anything is sent, and keeps the task.
  await launcher();
  agent("claude");
  type(task(), "Read the plan");
  const dialog = task().closest("dialog");
  drag("dragover", carrying(text("plan.txt")), dialog);
  check(sheet()?.classList.contains("is-no") && dialog.contains(task()), "what Claude Code takes");
  drag("drop", carrying(text("plan.txt")), dialog);
  check(dialog.textContent.includes("Claude Code takes no files with its first message.") && !one("#work-launch-files"), "the reason in the dialog");
  agent("eva");
  await wait(() => !submit().disabled, "Eva Native is ready");
  drag("drop", carrying(text("plan.txt"), bytes("sheet.xlsx", 80, 75, 3, 4)), dialog);
  await wait(() => names("work-launch-files") === "plan.txt,sheet.xlsx", "dropped files");
  filesKit.fits();

  // The dialog can be left and taken up again with its files.
  one('[aria-label="Close"]', dialog).click();
  (await wait(() => one("#draft-resume"), "the kept draft")).click();
  await wait(() => task()?.value === "Read the plan" && names("work-launch-files") === "plan.txt,sheet.xlsx", "the draft with its files");
  await wait(() => !submit().disabled, "ready again");
  submit().click();
  await wait(() => inputs.length === 1 && one("#work-composer-input"), "the session");
  check(created.length === 1 && !("prompt" in created[0]) && created[0].native_tools, "created: " + JSON.stringify(created));
  check(inputs[0].message === "Read the plan" && inputs[0].files.length === 2, "first message: " + JSON.stringify(inputs));
  const sent = await wait(() => all('[data-event-kind="user_message"]').at(-1), "the first message");
  check(sent.textContent.includes("plan.txt") && !one("#work-files") && !one("#work-composer-input").value, "the files of the first message");

  // The files do not arrive: nothing is lost, and the reason stands at the box.
  await launcher();
  agent("eva");
  type(task(), "Try this");
  await wait(() => !submit().disabled, "ready once more");
  drag("drop", carrying(text("again.txt")), task());
  await wait(() => names("work-launch-files") === "again.txt", "one file");
  const { send } = XMLHttpRequest.prototype;
  XMLHttpRequest.prototype.send = function () { this.dispatchEvent(new ProgressEvent("error")); };
  submit().click();
  await wait(() => one("#work-composer-input")?.value === "Try this" && names("work-files") === "again.txt", "words and file wait in the session");
  check(one(".work-composer-error").textContent.includes("Could not reach Eva to send again.txt."), "the reason: " + one(".work-composer-error").textContent);
  XMLHttpRequest.prototype.send = send;
  await wait(() => !one("[data-composer-send]").disabled, "can be sent again");
  one("[data-composer-send]").click();
  await wait(() => inputs.length === 2 && !one("#work-files"), "the second try");
  check(inputs[1].message === "Try this" && inputs[1].files.length === 1, "second try: " + JSON.stringify(inputs[1]));

  // Chat cannot use every file. Work can, and the draft goes along with all of them.
  location.hash = "#/chat";
  await wait(() => one("#chat-input:enabled"), "chat");
  type(one("#chat-input"), "Compare these");
  drag("drop", carrying(text("notes.txt"), bytes("numbers.xlsx", 80, 75, 3, 4)), one(".chat-view"));
  await wait(() => names("chat-files") === "notes.txt,numbers.xlsx", "files in Chat");
  one("#chat-files .is-refused .btn").click();
  (await wait(() => one('.task-folder[data-project="p_notes"]'), "which project")).click();
  await wait(() => task()?.value === "Compare these", "the task");
  await wait(() => names("work-launch-files") === "notes.txt,numbers.xlsx" && !filesKit.refused("work-launch-files"), "both files: " + names("work-launch-files"));
  return "ok";
})()
