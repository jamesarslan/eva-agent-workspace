// Somebody writes into the open chat from another computer. This page shows it, and the next message
// from here is not refused.
(async () => {
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("waiting for " + why + " " + latest + " " + $("#main").innerText.slice(-700));
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const at = minute => new Date(Date.UTC(2026, 11, 4, 9, minute)).toISOString(), original = window.fetch;
  const said = (id, sender, content) => ({ id, dot_id: "eva", thread_id: "shared", sender, content, route_engine: "harness", created_at: at(id) });
  const messages = [said(1, "user", "What grows in spring?"), said(2, "assistant", "Chives."),
    said(3, "user", "What can I sow?"), said(4, "assistant", "Peas.")];
  let running = false, reads = 0, lists = 0;
  let latest = null, project = null;
  const thread = () => ({ id: "shared", title: "Plan the garden", created_at: at(0), updated_at: at(messages.at(-1).id), running, project_id: project });
  window.fetch = async (input, opts = {}) => {
    const { pathname, searchParams } = new URL(input, location.href), read = (opts.method || "GET") === "GET";
    if (pathname === "/api/dots/eva/threads" && read) {
      lists++;
      const recent = ["first", "second", "third"].map(id => ({ ...thread(), id, title: id, updated_at: at(30) }));
      const threads = messages.length > 4 ? [...recent, thread()] : [thread()];
      const watch = searchParams.get("watch") === "shared" && { id: "shared", last_message_id: messages.at(-1).id, running, project_id: project };
      return Response.json({ threads: threads.slice(0, Number(searchParams.get("limit")) || threads.length), watch });
    }
    if (pathname === "/api/dots/eva/messages" && searchParams.get("thread_id") === "shared") {
      reads++;
      const rows = messages.filter(row => row.id < (Number(searchParams.get("before")) || Infinity));
      return Response.json({ messages: rows.slice(-3), has_more: rows.length > 3 });
    }
    if (pathname.endsWith("/stream") && !read) latest = new Headers(opts.headers).get("X-Eva-Latest-Message-Id");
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
    messages.push(said(5, "user", "And in April?"), said(6, "assistant", "Beans."));
    await wait(() => $(".chat-thread").textContent.includes("Beans.") || back(), "what was written on the other computer");
    check($(".chat-thread").textContent.split("And in April?").length === 2, "and once");
    const input = $("#chat-input");
    input.value = "And in May?";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    project = "p_notes";
    await wait(() => $("#chat-composer-project").dataset.value === project || back(), "folder attached on another device");
    check($("#chat-input").value === "And in May?", "the folder changed the draft");
    $("#chat-earlier").click();
    await wait(() => $(".chat-thread").textContent.includes("Chives.") && !$("#chat-earlier"), "earlier messages");
    messages.push(said(7, "user", "And indoors?"), said(8, "assistant", "Basil."));
    document.dispatchEvent(new Event("visibilitychange"));
    await wait(() => $(".chat-thread").textContent.includes("Basil."), "another message with the chat outside the three most recent");
    check($("#chat-input").value === "And in May?", "the draft moved");
    check($(".chat-thread").textContent.includes("Chives.") && !$("#chat-earlier"), "lost the extra page after a refresh");
    check(document.querySelectorAll(".chat-msg").length === messages.length, "duplicated an older message");
    await wait(() => !$("#chat-send-btn").disabled, "Send");
    $("#chat-send-btn").click();
    await wait(() => $(".chat-thread").textContent.includes("And in May?") && !$("#chat-input").value, "the next message goes");
    check(!document.body.innerText.includes("The conversation changed"), "it is refused");
    check(latest === "8", "the message did not include the last saved ID");
    return "ok";
  } catch (error) {
    return String(error.stack || error);
  } finally {
    window.fetch = original;
  }
})()
