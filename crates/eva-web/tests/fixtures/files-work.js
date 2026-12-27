// Files in a Work session of Eva Native: dropped, waiting, sent, in the first message, and in the
// Files list beside it. Other agents say what they take.
(async () => {
  const { one, all, check, wait, text, bytes, carrying, drag, paste, sheet, type, names, picture } = filesKit;
  const real = window.fetch;
  // The folder of the project. A new file appears when the agent worked.
  let entries = Array.from({ length: 60 }, (_, n) => ({ name: "part-" + String(n).padStart(2, "0") + ".md", folder: false, bytes: 12 }));
  let asked = 0;
  const inputs = [], removed = [];
  window.fetch = async (input, init = {}) => {
    const { pathname } = new URL(input?.url || input, location.href);
    if (pathname === "/api/agents/project-files") {
      const body = JSON.parse(init.body);
      asked += 1;
      return Response.json(body.file ? { text: "# Chart", bytes: 7 } : { entries: body.path.length ? [] : entries, more: false });
    }
    if (/\/work-sessions\/[^/]+\/input$/.test(pathname)) inputs.push(JSON.parse(init.body));
    if (init.method === "DELETE" && pathname.includes("/files/")) removed.push(pathname);
    return real(input, init);
  };
  const start = async (body) => {
    const made = await (await real("/api/local/work-sessions", { method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ project_id: "p_notes", session_only: true, ...body }) })).json();
    const before = input();
    location.hash = "#/work/s/" + made.session.id;
    await wait(() => input() !== before && one("#work-composer-input:enabled") && one("[data-work-now]")?.innerText.includes("Ready"), "session " + made.session.id);
    return made.session.id;
  };
  const input = () => one("#work-composer-input");
  const send = () => one("[data-composer-send]");
  const steer = () => one("[data-composer-steer]");
  const press = async () => (await wait(() => !send()?.disabled && send(), "ready to send")).click();
  const page = () => one("[data-work-timeline]");
  const button = (words, root = document) => all("button", root).find((b) => b.textContent.trim() === words);

  // Drop anywhere on the session. Eva takes every kind of file here, and says what it cannot take.
  const native = await start({ harness: "eva", native_tools: true });
  drag("dragover", carrying(text("a.csv")), page());
  check(filesKit.said() === "Drop to add it to your message", "no sheet over a session");
  drag("drop", carrying(await picture("shot.png"), text("sales.csv", "day,sum\n"), bytes("report.xlsx", 80, 75, 3, 4), new File([], "nothing.txt")), page());
  await wait(() => names("work-files") === "shot.png,sales.csv,report.xlsx,nothing.txt", "dropped files");
  check(filesKit.refused("work-files") === "nothing.txtThis file is empty.", "refused: " + filesKit.refused("work-files"));
  check(one("#work-files img").src.startsWith("data:image/png") && !send().disabled, "files alone are a message");
  filesKit.fits();
  check(paste(input(), carrying(await picture("image.png"))), "a screenshot is not taken from the clipboard");
  await wait(() => names("work-files").endsWith("image.png"), "pasted screenshot");
  filesKit.remove("nothing.txt");

  // Another page and back keeps them with the words.
  type(input(), "What is in these?");
  location.hash = "#/settings";
  await wait(() => !input(), "another page");
  location.hash = "#/work/s/" + native;
  await wait(() => input()?.value === "What is in these?" && names("work-files") === "shot.png,sales.csv,report.xlsx,image.png", "the draft with its files");

  // One is taken out while it is on its way, and one after it arrived.
  const held = filesKit.hold();
  await press();
  await wait(() => one("#work-files .chat-file-progress:not([hidden])")?.value === 0.5, "progress");
  held.go[0]();
  await wait(() => held.sending.length === 2, "the second file");
  filesKit.remove("shot.png");
  filesKit.remove("sales.csv");
  await wait(() => held.sending.length === 3 && removed.length === 1, "one stopped, one taken back");
  held.go[2]();
  await wait(() => held.sending.length === 4, "the last file");
  held.go[3]();
  await wait(() => inputs.length === 1 && !one("#work-files"), "the message");
  held.end();
  check(held.stopped.join() === "sales.csv" && inputs[0].message === "What is in these?" && inputs[0].files.length === 2, "sent: " + JSON.stringify(inputs));
  const message = await wait(() => all('[data-event-kind="user_message"]').at(-1), "the message in the conversation");
  await wait(() => one(".chat-msg-image img", message)?.src.startsWith("data:image/png"), "its picture comes from Eva");
  check(message.textContent.includes("report.xlsx") && !message.textContent.includes("sales.csv"), "its files: " + message.textContent);
  one(".chat-msg-image button", message).click();
  await wait(() => one("#chat-lightbox-img")?.src.startsWith("data:image/png"), "a picture opens large");
  one("dialog[open] [aria-label^='Close']").click();

  // While a turn runs the message waits, with its files.
  await wait(() => one("[data-work-now]").innerText.includes("Ready"), "first turn");
  type(input(), "Work on this");
  await press();
  await wait(() => inputs.length === 2 && one("[data-work-now]").innerText.includes("Working"), "second turn");
  drag("drop", carrying(text("later.md", "# Later")), page());
  await wait(() => names("work-files") === "later.md", "a file during a turn");
  await wait(() => !steer()?.disabled && steer()?.title.includes("with its files"), "files wait for a full turn");
  steer().click();
  await wait(() => one(".work-queue-chip-files")?.textContent.includes("later.md"), "the waiting message shows its file");
  check(inputs[2].mode === "queue" && inputs[2].files.length === 1 && !one("[data-queue-interrupt]"), "file lost or sent without a turn");
  one(".work-queue-chip button:last-of-type").click();
  await wait(() => !one(".work-queue-chip") && one("[data-work-now]").innerText.includes("Ready"), "it was taken back");

  // The Files list looks again by itself, and nothing the person did gets lost.
  button("Details")?.click();
  const folder = await wait(() => one('[data-side-section="folder"]:not([hidden])'), "folder panels");
  button("Files", folder).click();
  const list = await wait(() => one(".agent-folder-list", folder), "file list");
  list.scrollTop = 300;
  const place = list.scrollTop;
  all(".agent-file-row", list).at(-1).focus({ preventScroll: true });
  const before = asked;
  window.dispatchEvent(new Event("focus"));
  window.dispatchEvent(new Event("focus"));
  await filesKit.pause(300);
  check(asked <= before + 1, "the disk is asked each time");
  entries = [...entries, { name: "chart.md", folder: false, bytes: 7 }];
  type(input(), "Write `chart.md`");
  all(".agent-file-row", folder).at(-1).focus({ preventScroll: true });
  await press();
  await wait(() => folder.textContent.includes("chart.md"), "the new file shows by itself");
  check(one(".agent-folder-list", folder).scrollTop === place, "the list jumped");

  // The answer names the file, and a press opens it there.
  const link = await wait(() => button("chart.md", page()), "the file as a link");
  link.click();
  await wait(() => one(".agent-file-text", folder)?.textContent === "# Chart", "the file is open");
  button("Close", one(".work-side"))?.click();

  // Alt+Enter should guide the active Native turn, keeping the step that is still running.
  await start({ harness: "eva", native_tools: true });
  type(input(), "Read the notes");
  await press();
  await wait(() => one("[data-work-now]").innerText.includes("Working") && !input().disabled, "busy Native turn");
  type(input(), "Read the second page too");
  check(!steer().disabled && steer().title.includes("without stopping"), "missing guidance control");
  input().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", altKey: true, bubbles: true, cancelable: true }));
  await wait(() => one('[data-queue-mode="next"]')?.textContent.includes("Read the second page too"), "guidance queued");
  check(inputs.at(-1).mode === "guide" && !one("[data-queue-interrupt]"), "guidance interrupted or repeated");

  // Another program says what it takes, and the drop costs nothing.
  await start({ harness: "claude" });
  type(input(), "Keep this");
  drag("dragover", carrying(text("a.txt")), page());
  check(sheet()?.classList.contains("is-no") && filesKit.said() === "Claude Code takes only text here. To send files, choose Eva Native.", "said: " + filesKit.said());
  drag("drop", carrying(text("a.txt")), page());
  await wait(() => one(".work-composer-error")?.textContent.includes("takes only text"), "the reason stays");
  check(!one("#work-files") && input().value === "Keep this", "the file was taken");
  return "ok";
})()
