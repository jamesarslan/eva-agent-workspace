// The connection to Eva breaks in the middle of an answer. The page finds out by itself what became
// of it: the answer goes on, or Eva restarted and one press goes on in a new message.
(async () => {
  const original = window.fetch;
  const $ = selector => document.querySelector(selector);
  const transcript = () => $(".chat-thread")?.textContent || "";
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    for (let i = 0; i < 300; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error(why);
  };
  const frame = (event, data) => "event: " + event + "\ndata: " + JSON.stringify(data) + "\n\n";
  const stream = data => new Response(data, { headers: { "content-type": "text/event-stream" } });
  const say = async text => {
    $("#chat-input").value = text;
    $("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => $("#chat-send-btn:enabled"), "cannot send " + text);
    $("#chat-send-btn").click();
  };
  const rows = [], posts = [];
  let away = false, tries = 0, follows = 0;
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    if (u.pathname === "/api/dots/eva/messages") {
      if (away && ++tries) throw new TypeError("Failed to fetch");
      return Response.json({ dot_id: "eva", thread_id: u.searchParams.get("thread_id"), messages: rows });
    }
    if (u.pathname === "/api/dots/eva/chat/live") {
      follows++;
      const reply = { id: rows.length + 1, sender: "assistant", content: "The whole answer", turn_id: rows.at(-1).turn_id };
      rows.at(-1).turn_outcome = "done";
      rows.push(reply);
      return stream(frame("delta", { delta: "The whole answer" }) + frame("reply", { reply }));
    }
    if (/^\/api\/dots\/eva\/chat\/(routed\/)?stream$/.test(u.pathname)) {
      const { message } = JSON.parse(opts.body);
      posts.push(message);
      const turn_id = "turn-" + posts.length;
      rows.push({ id: rows.length + 1, sender: "user", content: message, turn_id, turn_outcome: "running", route_engine: "harness" });
      away = message === "A slow question";
      return stream(frame("activity", { turn_id, running: true }) + frame("delta", { delta: "The whole" }));
    }
    return original.call(window, url, opts);
  };
  try {
    location.hash = "#/";
    await wait(() => $("#chat-send-btn"), "chat");
    await say("Eva still writes");
    await wait(() => transcript().includes("The whole answer"), "the running answer did not come back: " + posts + " / " + follows + " / " + transcript());
    check(follows === 1 && posts.length === 1, "followed " + follows + " times, sent " + posts.length);
    await say("A slow question");
    await wait(() => transcript().includes("Connection lost") && tries > 1, "looked again only " + tries + " times");
    rows.at(-1).turn_outcome = "interrupted";
    rows.at(-1).tools_used = [{ name: "read_page", summary: "Read example.com", duration_ms: 5, failed: false }];
    away = false;
    await wait(() => transcript().includes("Eva restarted before"), "a restart stayed a lost connection");
    check(transcript().includes("Read example.com") || $(".chat-turn-steps"), "the finished steps are gone");
    const row = [...document.querySelectorAll(".chat-turn-status")].at(-1);
    check(row.querySelectorAll("button").length === 1 && row.querySelector("button").textContent === "Go on",
      "offers " + row.textContent);
    check(posts.length === 2, "a question was sent again by itself");
    row.querySelector("button").click();
    await wait(() => posts.length === 3 && follows === 2, "the press did not go on");
    check(posts[2] === "Go on.", "sent " + posts[2]);
    return "ok";
  } catch (error) {
    return error.message;
  } finally {
    window.fetch = original;
  }
})()
