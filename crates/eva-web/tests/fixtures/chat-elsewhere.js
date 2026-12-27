// Somebody writes into the open chat from another computer. This page shows it, and the next message
// from here is not refused.
(async () => {
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("waiting for " + why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const at = minute => new Date(Date.UTC(2026, 11, 4, 9, minute)).toISOString(), original = window.fetch;
  const said = (id, sender, content) => ({ id, dot_id: "eva", thread_id: "shared", sender, content, created_at: at(id) });
  let messages = [said(1, "user", "What can I sow?"), said(2, "assistant", "Peas.")], running = false, reads = 0, lists = 0;
  const thread = () => ({ id: "shared", title: "Plan the garden", created_at: at(0), updated_at: at(messages.at(-1).id), running, project_id: null });
  window.fetch = async (input, opts = {}) => {
    const { pathname, searchParams } = new URL(input, location.href), read = (opts.method || "GET") === "GET";
    if (pathname === "/api/dots/eva/threads" && read) { lists++; return Response.json({ threads: [thread()] }); }
    if (pathname === "/api/dots/eva/messages" && searchParams.get("thread_id") === "shared") { reads++; return Response.json({ messages }); }
    return original(input, opts);
  };
  const row = () => [...document.querySelectorAll(".chat-thread-item")].find(one => one.dataset.title === "Plan the garden");
  // The person comes back to the window. While the chat is still loading the page has no need to look.
  const back = () => { window.dispatchEvent(new Event("focus")); };
  const look = async () => {
    const before = lists;
    await wait(() => lists > before || back(), "a look at the list");
    await new Promise(resolve => setTimeout(resolve, 100));
  };
  try {
    location.hash = "#/chat/eva/shared";
    await wait(() => $(".chat-thread")?.textContent.includes("Peas."), "the chat");
    let again = true;
    for (let tries = 0; again && tries < 12; tries++) {
      const before = reads;
      await look();
      again = reads > before;
    }
    check(!again, "without news the chat is not read again");
    messages = [...messages, said(3, "user", "And in April?"), said(4, "assistant", "Beans.")];
    await wait(() => $(".chat-thread").textContent.includes("Beans.") || back(), "what was written on the other computer");
    check($(".chat-thread").textContent.split("And in April?").length === 2, "and once");
    const input = $("#chat-input");
    input.value = "And in May?";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => !$("#chat-send-btn").disabled, "Send");
    $("#chat-send-btn").click();
    await wait(() => $(".chat-thread").textContent.includes("And in May?") && !$("#chat-input").value, "the next message goes");
    check(!document.body.innerText.includes("The conversation changed"), "it is refused");
    return "ok";
  } catch (error) {
    return String(error.stack || error);
  } finally {
    window.fetch = original;
  }
})()
