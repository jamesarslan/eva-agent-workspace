// Files are dropped on a chat, taken out while they are sent, and go on to a Work session.
(async () => {
  const { one, all, check, wait, text, bytes, carrying, drag, paste, sheet, key, type, names } = filesKit;
  await wait(() => one('#one-list [data-chat-title="Morning check-in"] .chat-thread-item') && one("#chat-input:enabled"), "chat");
  const chat = () => one(".chat-view");

  // One calm sheet while files are over the page. Dragged words have nothing to do with it.
  check(!drag("dragover", carrying("only words"), chat()) && !sheet(), "a sheet for dragged words");
  const two = () => carrying(text("notes.txt"), bytes("plan.pdf", ...new TextEncoder().encode("%PDF-1.7")));
  check(drag("dragover", two(), chat()) && filesKit.said() === "Drop to add it to your message", "no sheet: " + filesKit.said());
  check(sheet().querySelector('[role="status"]') && getComputedStyle(sheet()).pointerEvents === "none", "the sheet is in the way");
  drag("dragleave", carrying(), chat());
  await wait(() => !sheet(), "the sheet stays after the files left");
  drag("dragover", two(), chat());
  key("Escape");
  check(!sheet(), "Escape leaves the sheet");
  drag("dragover", two(), chat());
  check(!sheet(), "the sheet comes back during the same drag");
  await filesKit.pause(1000);
  drag("dragover", two(), chat());
  check(sheet(), "no sheet for the next drag");
  check(drag("drop", two(), chat()) && !sheet(), "the sheet stays after the drop");
  await wait(() => names("chat-files") === "notes.txt,plan.pdf", "dropped files");

  // Words from a table stay words, although a picture of it comes along. A copied file is a file.
  const input = () => one("#chat-input");
  check(!paste(input(), carrying("a\tb", await filesKit.picture("table.png"))), "a copied table became a picture");
  check(paste(input(), carrying("shot.png", await filesKit.picture("shot.png"))), "a copied file is not taken");
  await wait(() => names("chat-files") === "notes.txt,plan.pdf,shot.png", "pasted file");
  check(all("#chat-files .chat-file-progress").every((bar) => bar.hidden), "a bar before anything is sent");
  filesKit.fits();

  // What cannot go along says why at its place, and never costs the message.
  const add = async (...files) => { const before = all("#chat-files .box-file").length; drag("drop", carrying(...files), chat()); await wait(() => all("#chat-files .box-file").length > before, "added " + files[0].name); };
  await add(new File([], "nothing.txt"));
  check(filesKit.refused("chat-files").includes("This file is empty."), "an empty file");
  filesKit.remove("nothing.txt");
  await add(text("long.csv", "a,b\n".repeat(70 * 1024)));
  check(filesKit.refused("chat-files").includes("larger than 256 KB") && filesKit.refused("chat-files").includes("Open this in a Work session"), "a long text");
  filesKit.remove("long.csv");
  await add(...Array.from({ length: 7 }, (_, n) => text("more-" + n + ".txt")));
  check(all("#chat-files .box-file:not(.is-refused)").length === 8 && filesKit.refused("chat-files").includes("One message can carry 8 files."), "nine files");
  check(one(".message-box").getBoundingClientRect().height < innerHeight * 0.65, "the box covers the conversation");
  for (const file of all("#chat-files .chat-file-name").map((n) => n.textContent).filter((n) => n.startsWith("more-") || n.includes("more files"))) filesKit.remove(file);
  await wait(() => names("chat-files") === "notes.txt,plan.pdf,shot.png", "only the good ones");
  filesKit.fits();

  // The files wait with their draft while the person is on another page.
  type(input(), "Read these");
  location.hash = "#/settings";
  await wait(() => !input(), "another page");
  location.hash = "#/chat";
  await wait(() => names("chat-files") === "notes.txt,plan.pdf,shot.png" && input().value === "Read these", "the draft with its files");

  // One is taken out while it is on its way. The message goes with the others.
  const held = filesKit.hold();
  (await wait(() => one("#chat-send-btn:enabled"), "ready to send")).click();
  await wait(() => held.sending.length === 1 && one("#chat-files .chat-file-progress:not([hidden])")?.value === 0.5, "the first one is on its way");
  held.go[0]();
  await wait(() => held.sending.length === 2, "the second one is on its way");
  filesKit.remove("plan.pdf");
  await wait(() => held.sending.length === 3, "the third one");
  check(held.stopped.join() === "plan.pdf" && names("chat-files") === "notes.txt,shot.png", "sending went on: " + held.stopped);
  held.go[2]();
  await wait(() => !one("#chat-files") && all(".chat-msg.is-user").at(-1).textContent.includes("Read these"), "the message");
  held.end();
  const sent = all(".chat-msg.is-user").at(-1);
  check(sent.textContent.includes("notes.txt") && !sent.textContent.includes("plan.pdf") && one(".chat-msg-image", sent), "the files of the message");
  return "ok";
})()
