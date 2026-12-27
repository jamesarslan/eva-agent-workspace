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
  const button = (label, root = document) => [...root.querySelectorAll("button")].find((b) => b.textContent.trim() === label);
  const item = (title) => q(`#one-list .chat-thread-row[data-chat-title="${title}"] .chat-thread-item`);
  const open = async (title) => {
    item(title).click();
    await wait(() => item(title)?.classList.contains("is-active") && q(".chat-thread .chat-msg"), title);
  };

  await wait(() => item("Morning check-in"), "chats");
  await open("Morning check-in");
  const picture = async (name, side = 8) => {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = side;
    canvas.getContext("2d").fillRect(0, 0, side / 2, side);
    return new File([await new Promise((done) => canvas.toBlob(done))], name, { type: "image/png" });
  };
  const carrying = (...files) => {
    const data = new DataTransfer();
    for (const file of files) data.items.add(file);
    return data;
  };
  const names = () => all("#chat-files .chat-file-name").map((n) => n.textContent).join();
  const choose = (...files) => {
    const field = q("#chat-file-chooser");
    field.files = carrying(...files).files;
    field.dispatchEvent(new Event("change"));
  };

  // Choose, paste and drop. A file that Chat cannot use says why, and the others go without it.
  choose(await picture("chart.png"), new File(["plain words"], "notes.txt", { type: "text/plain" }));
  await wait(() => names() === "chart.png,notes.txt", "chosen files");
  check(q("#chat-files img").src.startsWith("data:image/png") && !q("#chat-send-btn").disabled, "thumbnail");
  q("#chat-input").dispatchEvent(new ClipboardEvent("paste", { clipboardData: carrying(await picture("shot.png")), bubbles: true, cancelable: true }));
  await wait(() => names() === "chart.png,notes.txt,shot.png", "pasted image");
  q(".chat-view").dispatchEvent(new DragEvent("drop", {
    dataTransfer: carrying(new File([new Uint8Array([80, 75, 3, 4, 0, 1])], "report.xlsx"), new File(["%PDF-1.7"], "plan.pdf")), bubbles: true, cancelable: true,
  }));
  await wait(() => names() === "chart.png,notes.txt,shot.png,report.xlsx,plan.pdf", "dropped files");
  const refused = all("#chat-files .is-refused");
  check(refused.length === 1 && refused[0].textContent.includes("Chat reads pictures, PDFs, videos and text files. This is something else.")
    && button("Open this in a Work session", refused[0]), "plain reason at the file");
  q('[aria-label="Remove shot.png"]').click();
  await wait(() => names() === "chart.png,notes.txt,report.xlsx,plan.pdf", "removed");

  // The files belong to this chat's draft.
  q("#nav-new").click();
  await wait(() => !q("#chat-files") && !q(".chat-thread .chat-msg"), "new chat without the files");
  await open("Morning check-in");
  check(names() === "chart.png,notes.txt,report.xlsx,plan.pdf", "the files wait in their chat");

  // An image needs no words. It is sent with the message and shown from Eva after a reload.
  q("#chat-send-btn").click();
  await wait(() => !q("#chat-files") && q("#chat-send-btn") && all(".chat-thread [data-message-id]").length === 4, "answer");
  const message = all(".chat-thread .chat-msg.is-user").at(-1);
  const others = [...message.querySelectorAll(".chat-file.is-text")].map((n) => n.textContent.replace(/\s+/g, " "));
  check(others.length === 2 && others[0].includes("notes.txt") && others[1].includes("plan.pdf2 pages"), "the other files on the message: " + others);
  q("#nav-new").click();
  await wait(() => !q(".chat-thread .chat-msg"), "another chat");
  item("Morning check-in").click();
  await wait(() => q(".chat-msg-files img[data-artifact-src]")?.src.startsWith("data:image/png"), "image read from Eva");
  q(".chat-msg-files .chat-artifact-img-btn").click();
  await wait(() => q("#chat-lightbox-img")?.src.startsWith("data:image/png"), "larger image");
  return "ok";
})()
