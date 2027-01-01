// Talk, choose a folder, ask for a change, reopen from the project and follow up.
(async () => {
  const q = s => document.querySelector(s);
  const insist = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5500;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why + " at " + location.hash + " " + q("#main").innerText.slice(-400));
      await new Promise(resolve => setTimeout(resolve, 20));
    }
  };
  const route = "#/chat/eva/th-main", turns = [], starts = [];
  const original = window.fetch;
  window.fetch = (url, opts = {}) => {
    const path = new URL(url.url || url, location.href).pathname;
    if (opts.method === "POST") {
      if (/\/chat\/(routed\/)?stream$/.test(path)) turns.push(JSON.parse(opts.body));
      if (/\/(threads|work-sessions)$/.test(path)) starts.push(path);
    }
    return original(url, opts);
  };
  const speak = async message => {
    const before = turns.length;
    const input = q("#chat-input");
    input.value = message;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => q("#chat-send-btn:enabled"), "cannot send");
    q("#chat-send-btn").click();
    await wait(() => turns.length > before && !q("#chat-stop-btn") && !q("#chat-input")?.value &&
      q("#main").innerText.includes(message), "missing turn");
    insist(location.hash === route && turns.at(-1).thread_id === "th-main", "conversation changed");
  };
  try {
    location.hash = route;
    await wait(() => q("#chat-composer-project:enabled") && q("#chat-actions-btn"), "conversation");
    await speak("Remember the word blue.");
    insist(!turns[0].route?.project_tools, "file access without a folder");
    await boxKit.pick("chat-composer-project", "p_notes");
    await wait(() => boxKit.value("chat-composer-project") === "p_notes" && q("#chat-composer-project:enabled"), "folder");
    await speak("Put that word in note.txt.");
    insist(turns[1].route?.project_tools && turns[1].chat_mode === "build", "no project tools");
    location.hash = "#/work";
    const chats = '[data-project-chat="p_notes"]';
    await wait(() => q(chats), "no chats in the project");
    q(chats).click();
    await wait(() => q("dialog[open] .studio-sheet-body button"), "project has no matching conversation");
    q("dialog[open] .studio-sheet-body button").click();
    await wait(() => location.hash === route && q("#chat-input") && q("#main").innerText.includes("Remember the word blue.") &&
      q("#main").innerText.includes("Put that word in note.txt."), "previous context missing");
    await boxKit.pick("chat-plus", "plan");
    await speak("What did we write?");
    insist(turns[2].chat_mode === "plan" && !turns[2].route?.project_tools, "plan kept edits");
    insist(turns.length === 3 && !starts.length, "created a parallel history");
    return "ok";
  } finally { window.fetch = original; }
})()
