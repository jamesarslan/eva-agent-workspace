// A chat from another program: it opens as a chat here, with one press on Bring along.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const button = (root, text) => [...root.querySelectorAll("button")].find(b => b.textContent.trim() === text && b.getClientRects().length);
  let there, asked, shown = "";
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href);
    check(target.origin === location.origin, "external contact");
    if (target.pathname === "/api/local/other-evas") {
      // Bring a chat along is offered while the list has fewer than 6 rows.
      const mark = there ? there.id : "few";
      if (target.searchParams.get("mine") === mark) {
        return new Promise((_, stop) => opts.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError"))));
      }
      const rows = there ? [{ kind: "chat", agent: "eva", id: there.id, title: there.title, project: "", updated: there.updated_at, said: there.updated_at, state: "idle" }] : [];
      return Response.json({ version: 1, computers: [], ask_again_seconds: 180, here: { mark, rows, more: 0, asks: [], archived: false, used: {} } });
    }
    if (target.pathname === "/api/local/sessions/carry") {
      asked = JSON.parse(opts.body);
      return Response.json({ id: "carry-1", source_tool: "Claude Code", source_title: "Fix the build", message_count: 5,
        continue_command: "eva chat --session carry-1", ...(there && { thread: there }) });
    }
    if (target.pathname === "/api/local/sessions" && target.searchParams.get("folder") === "~/nothing") {
      return Response.json({ folder: "/home/user/nothing", folder_missing: true, sessions: [] });
    }
    if (target.pathname === "/api/dots/eva/messages" && there && target.searchParams.get("thread_id") === there.id) {
      shown = there.id;
      const said = (id, sender, content, model_used = "") => ({ id, dot_id: "eva", thread_id: shown, sender, content, model_used,
        created_at: "2026-12-04T10:00:00Z", notices: [], tools_used: [] });
      return Response.json({ dot_id: "eva", thread_id: shown, messages: [said(901, "user", "Why does it fail?"), said(902, "assistant", "A file is missing.", "Claude Code")] });
    }
    if (target.pathname === "/api/dots/eva/threads" && there) {
      const list = await (await original(url, opts)).json();
      return Response.json({ ...list, threads: [there, ...list.threads] });
    }
    if (target.pathname === "/api/local/model-connections") {
      const report = await (await original(url, opts)).json();
      return Response.json({ ...report, native_default_configured: false, default_harnesses: { eva: { connection_id: "shared:own" } }, model_connections: [
        { id: "shared:own", label: "My server", model: "demo", provider: "OpenAI-compatible", category: "local", ready: true, shared: true, chat_agents: ["harness"] }] });
    }
    return original(url, opts);
  };
  (await import("/ui/other-evas.js")).forgetMine();
  const open = async () => {
    if (document.body.dataset.rail === "away") $("#chat-threads-btn").click();
    await wait(() => button(document, "Bring a chat along"), "no way to bring a chat along");
    button(document, "Bring a chat along").click();
    await wait(() => $("#bring-chat-dialog[open]"), "the dialog did not open");
    const dialog = $("#bring-chat-dialog");
    check(dialog.scrollWidth <= dialog.clientWidth, "the dialog is wider than the screen");
    check(!$("#bring-chat-folder").checkValidity() || $("#bring-chat-folder").value, "an empty folder can be asked for");
    const find = folder => {
      $("#bring-chat-folder").value = folder;
      $("#bring-chat-folder").dispatchEvent(new Event("input", { bubbles: true }));
      button(dialog, "Find chats").click();
    };
    find("~/nothing");
    await wait(() => dialog.textContent.includes("There is no such folder on this computer."), "a wrong folder reads like one without chats");
    find("/home/user/demo-repo");
    await wait(() => button(dialog, "Bring along"), "no chat was found");
    button(dialog, "Bring along").click();
    return dialog;
  };
  try {
    location.hash = "#/chat";
    await wait(() => $("#composer") || $("textarea"), "Chat did not open");
    // An older Eva makes no chat of it, so the command for the terminal stays.
    const dialog = await open();
    await wait(() => dialog.textContent.includes("eva chat --session carry-1"), "nothing says how to go on");
    $("#bring-chat-close").click();
    await wait(() => !$("#bring-chat-dialog[open]"), "the dialog did not close");

    there = { id: "brought-1", dot_id: "eva", title: "Fix the build", created_at: "2026-12-04T10:00:00Z", updated_at: "2026-12-04T10:00:00Z", project_id: null };
    await open();
    await wait(() => !$("#bring-chat-dialog[open]") && shown === there.id, "the chat did not open");
    check(asked.agent === "eva" && asked.folder === "/home/user/demo-repo", "wrong agent or folder");
    // It uses the default model like a new chat, and says once that the model reads all of it.
    await wait(() => $("#main-content").innerText.includes("A file is missing."), "the earlier answer is not there");
    await wait(() => !$("#main-content").innerText.includes("Choose an account to send."), "the default model is not used");
    const box = $("#chat-input");
    box.value = "Which file?";
    box.dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => button(document, "Review switch"), "nothing says that the model reads this chat");
    button(document, "Review switch").click();
    await wait(() => $("#chat-handoff[open]"), "no question before the chat is sent");
    check($("#chat-handoff").innerText.startsWith("Send this chat to Eva Native · My server · OpenAI-compatible · demo?") && $("#chat-handoff").innerText.includes("It will read all questions and replies"),
      "unclear question: " + $("#chat-handoff").innerText);
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
