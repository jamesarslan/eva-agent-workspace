// Saved notices show once when a chat is opened again, and a note that a look
// back leaves minutes later appears without a reload.
(async () => {
  const original = window.fetch;
  const $ = selector => document.querySelector(selector);
  const transcript = () => $(".chat-thread")?.innerText || "";
  const times = text => transcript().split(text).length - 1;
  const check = (ok, why) => { if (!ok) throw new Error(innerWidth + "px: " + why); };
  const wait = async (probe, why, ms = 5500) => {
    const end = performance.now() + ms;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
  };
  const leave = async () => { location.hash = "#/settings"; await wait(() => $("#settings-guide-open"), "leave chat"); };
  const saved = "Saved a note to memory.", drafted = "Eva looked back at this work and drafted a suggestion.";
  const answer = { id: 2, dot_id: "eva", sender: "assistant", turn_id: "one", content: "Noted for later.",
    created_at: new Date().toISOString(), notices: [{ kind: "memory_saved", text: saved, undo: "7" }] };
  const rows = [{ id: 1, dot_id: "eva", sender: "user", turn_id: "one", turn_outcome: "done", content: "Keep answers short." }, answer];
  let undone = 0, reads = 0;
  window.fetch = async (url, opts = {}) => {
    const at = new URL(url, location.href);
    if (at.pathname === "/api/dots/eva/messages" && at.searchParams.get("thread_id") === "th-main") {
      reads++;
      // The daemon adds notices to the text for clients that do not ask for them apart.
      const text = m => m.notices && at.searchParams.get("notices") !== "separate"
        ? m.content + "\n\n" + m.notices.map(n => n.text).join("\n") : m.content;
      return Response.json({ dot_id: "eva", thread_id: "th-main", messages: rows.map(m => ({ ...m, content: text(m) })) });
    }
    if (at.pathname === "/api/local/memory/core/undo") {
      undone++;
      delete answer.notices[0].undo;
      return Response.json({ ok: true });
    }
    return original.call(window, url, opts);
  };
  const undo = () => [...document.querySelectorAll(".chat-msg-notices button")].find(b => b.textContent === "Undo");
  try {
    for (let visit = 0; visit < 2; visit++) {
      location.hash = "#/";
      await wait(() => times("Noted for later.") && $("#chat-composer-mode:not(.is-loading)"), "the chat did not open");
      check(times(saved) === 1, "a saved notice shows " + times(saved) + " times on visit " + (visit + 1));
      if (!visit) {
        await wait(undo, "no Undo for a saved note");
        undo().click();
        await wait(() => times("Undone."), "Undo did not finish");
        check(undone === 1 && !undo(), "Undo stays on offer");
      } else check(!undo(), "a used Undo is offered again");
      if (visit) break;
      await leave();
    }
    if (innerWidth !== 390) return "ok";
    const input = $("#chat-input");
    input.focus();
    input.value = "An unsent draft";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    const before = reads;
    answer.notices.push({ kind: "agent_suggestions", text: drafted });
    await wait(() => times(drafted), "the note from a look back did not appear in the open chat", 14000);
    check(times(drafted) === 1 && times(saved) === 1 && reads > before, "a notice is doubled");
    check($("#chat-input").value === "An unsent draft" && document.activeElement === $("#chat-input"), "the draft or focus was lost");
    check([...document.querySelectorAll(".chat-msg-notices button")].some(b => b.textContent === "Review suggestions"), "no way to review");
    return "ok";
  } finally {
    window.fetch = original;
    location.hash = "#/settings";
  }
})()
