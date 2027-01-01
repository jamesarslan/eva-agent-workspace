// A blocked read offers help on the last answer. Only a person can select the files or move the chat.
(async () => {
  const q = selector => document.querySelector(selector);
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = boxKit.until;
  const original = window.fetch;
  const messages = [
    { id: 1, sender: "user", turn_id: "one", turn_outcome: "done", route_engine: "harness",
      content: "Make an inventory from the attached list and the extra receipts." },
    { id: 2, sender: "assistant", turn_id: "one", content: "The list has three items. I couldn’t include the extra receipts.",
      tools_used: [{ name: "read_file", summary: "File outside this workspace.", failed: true }],
      notices: [{ kind: "file_outside_workspace", text: "This chat couldn’t read files outside its folder. Attach the files or choose the folder that contains them." }] },
  ];
  let sent = 0, opened = 0;
  window.fetch = (url, opts = {}) => {
    const target = new URL(url, location.href);
    check(target.origin === location.origin, "external request");
    if (target.pathname.endsWith("/messages")) return Response.json({ messages });
    if (/\/chat\/(routed\/)?stream$/.test(target.pathname) || target.pathname.endsWith("/files") && opts.method === "POST") sent++;
    return original(url, opts);
  };
  const route = "#/chat/eva/th-main", folder = "chat-recover-folder";
  try {
    for (let visit = 0; visit < 2; visit++) {
      location.hash = route;
      await wait(() => q("#chat-recover-attach") && boxKit.button(folder), "file actions missing");
      const actions = document.querySelectorAll(".chat-file-actions button");
      check(actions.length === 2 && !q(".chat-steps[open]"), "actions repeated or steps opened");
      for (const button of actions) {
        const rect = button.getBoundingClientRect();
        check(rect.height >= 44 && rect.left >= 0 && rect.right <= innerWidth + 1, "unreachable " + button.id);
      }
      const label = q("#chat-recover-folder .box-pick-text");
      check(label.clientWidth > 0 && label.scrollWidth <= label.clientWidth, "folder label clipped");
      if (!visit) {
        location.hash = "#/settings";
        await wait(() => q("#settings-guide-open"), "leave chat");
      }
    }
    const input = q("#chat-input");
    input.value = "Include these as well.";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await boxKit.open(folder);
    check(boxKit.row(folder, "p_notes") && boxKit.on(folder, "none"), "missing project choice");
    await boxKit.close(folder);
    check(!boxKit.value("chat-composer-project"), "cancel changed the project");
    const chooser = q("#chat-file-chooser");
    chooser.addEventListener("click", e => { e.preventDefault(); opened++; });
    q("#chat-recover-attach").click();
    check(opened === 1, "did not use the attachment picker");
    const transfer = new DataTransfer();
    transfer.items.add(new File(["two pens"], "receipt.txt", { type: "text/plain" }));
    chooser.files = transfer.files;
    chooser.dispatchEvent(new Event("change"));
    await wait(() => q(".box-file")?.textContent.includes("receipt.txt"), "file absent from draft");
    check(!sent && q("#chat-input").value === "Include these as well.", "draft sent or lost");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "chat overflow");
    return "ok";
  } finally { window.fetch = original; }
})()
