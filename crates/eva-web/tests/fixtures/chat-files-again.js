// A question without an answer is sent again together with its files.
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
  const chat = (title) => q(`#one-list [data-chat-title="${title}"] .chat-thread-item`);
  const names = () => all("#chat-files .chat-file-name").map((n) => n.textContent).join();
  const attach = (...files) => {
    const data = new DataTransfer();
    for (const file of files) data.items.add(file);
    q("#chat-file-chooser").files = data.files;
    q("#chat-file-chooser").dispatchEvent(new Event("change"));
  };
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 8;
  const picture = new File([await new Promise((done) => canvas.toBlob(done))], "chart.png", { type: "image/png" });

  // Every question of this chat stays without an answer, and Eva knows how it ended.
  const real = window.fetch;
  const sent = [], uploads = [];
  const send = XMLHttpRequest.prototype.send, open = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = function (method, address) { this.to = new URL(address, location.href); open.call(this, method, address); };
  XMLHttpRequest.prototype.send = function (body) { uploads.push({ name: this.to.searchParams.get("name"), size: body.size }); send.call(this, body); };
  let missing = "";
  window.fetch = async (input, init) => {
    const url = new URL(input, location.href);
    if (url.pathname.endsWith("/stream")) sent.push(JSON.parse(init.body));
    if (missing && url.pathname.endsWith("/chat/files/" + missing)) return Response.json({ error: "This file is no longer saved." }, { status: 404 });
    const response = await real(input, init);
    if (!url.pathname.endsWith("/messages") || url.searchParams.get("thread_id") !== "th-main") return response;
    const body = await response.json();
    body.messages = body.messages.filter((m) => m.sender === "user")
      .map((m) => ({ ...m, turn_id: "turn-" + m.id, turn_outcome: "failed" }));
    return Response.json(body);
  };
  const reopen = async () => {
    q("#nav-new").click();
    await wait(() => !q(".chat-thread .chat-msg"), "new chat");
    chat("General").click();
    await wait(() => all(".chat-review-retry").length && !all(".chat-review-retry").at(-1).disabled, "question without an answer");
  };

  await wait(() => chat("General"), "chats");
  attach(picture, new File(["plain words"], "notes.txt", { type: "text/plain" }));
  await wait(() => names() === "chart.png,notes.txt", "attached");
  await wait(() => q("#chat-send-btn:enabled"), "the page knows the agent");
  q("#chat-send-btn").click();
  await wait(() => sent.length === 1 && q("#chat-send-btn") && !q("#chat-files"), "first try");
  await reopen();

  // An edit has the message box to itself, and shows the picture too.
  const button = (label) => [...document.querySelectorAll(".chat-view button")].find((b) => b.textContent.trim() === label);
  button("Edit").click();
  await wait(() => q("#chat-files img")?.src.startsWith("data:image/png"), "picture in the edit");
  check(all(".chat-review-retry").every((b) => b.disabled), "a retry can start inside an edit");
  q("#chat-edit-cancel").click();
  await wait(() => !q("#chat-editing"), "edit cancelled");

  // The files show in the review. Cancel brings back what was attached before.
  attach(new File(["other words"], "other.txt", { type: "text/plain" }));
  await wait(() => names() === "other.txt", "a new draft");
  all(".chat-review-retry").at(-1).click();
  check(names() === "chart.png,notes.txt", "the review shows no files: " + names());
  await wait(() => q("#chat-files img")?.src.startsWith("data:image/png"), "picture in the review");
  button("Cancel retry").click();
  check(names() === "other.txt", "cancel lost the new files: " + names());

  // A file that is gone stops the message, with the reason.
  all(".chat-review-retry").at(-1).click();
  missing = sent[0].files[1];
  await wait(() => q("#chat-send-btn:enabled"), "ready to send again");
  q("#chat-send-btn").click();
  await wait(() => q(".chat-send-issue")?.textContent.includes("notes.txt"), "the missing file is named");
  check(sent.length === 1, "sent without the file");
  missing = "";

  // Sent again with the same files. The first question keeps its own.
  await wait(() => q("#chat-send-btn:enabled"), "ready once more");
  q("#chat-send-btn").click();
  await wait(() => sent.length === 2, "second try");
  check(sent[1].message === "" && sent[1].files.length === 2 && !sent[1].files.some((id) => sent[0].files.includes(id)),
    "files of the second try: " + JSON.stringify(sent));
  check(uploads.length === 4 && uploads.filter((u) => u.name === "notes.txt").every((u) => u.size === 11), "uploads: " + JSON.stringify(uploads));
  await wait(() => names() === "other.txt", "the new draft is back");
  window.fetch = real;
  return "ok";
})()
