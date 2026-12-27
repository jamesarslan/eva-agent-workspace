// Only loopback fixtures. Pause the final check to exercise duplicate clicks
// and vary the persisted transcript independently of the live stream.
(async () => {
  // Run the same failure and recovery sequence against both generations of
  // the connection report. Only a current server understands routed streams.
  const routed = new URLSearchParams(location.search).has("profiles");
  const original = window.fetch;
  const $ = selector => document.querySelector(selector);
  const input = () => $("#chat-input");
  const send = () => $("#chat-send-btn");
  const buttons = () => [...document.querySelectorAll(".chat-review-retry")];
  const transcript = () => $(".chat-thread")?.textContent || "";
  const failureText = routed
    ? "No model answered. Demo model: the connection to the model failed. Next step: Start the model server on this computer. Then send your message again."
    : "couldn’t finish";
  const type = text => {
    input().value = text;
    input().dispatchEvent(new Event("input", { bubbles: true }));
  };
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why, seconds = 5) => {
    for (let i = 0; i < seconds * 50; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error(why);
  };
  const json = body => Response.json(body);
  const frame = (event, data) => "event: " + event + "\ndata: " + JSON.stringify(data) + "\n\n";
  const stream = data => new Response(data, { headers: { "content-type": "text/event-stream" } });
  const first = "İlk soruyu açıklar mısın?";
  const rows = [
    { id: 1, sender: "user", content: first },
    { id: 2, sender: "user", content: "A later question", turn_id: "one", turn_outcome: "done" },
    { id: 3, sender: "user", content: "The stopped question", turn_id: "two", turn_outcome: "stopped", tools_used: [
      { name: "agent_screen", summary: "Clicked \"Learn more\" (link) on www.example.com.", duration_ms: 20, failed: false },
      { name: "agent_screen", summary: "Clicking item 9", duration_ms: 5, failed: true },
    ] },
    { id: 4, sender: "assistant", content: "A late answer", turn_id: "one" },
    { id: 5, sender: "user", content: "An empty response", turn_id: "three", turn_outcome: "empty" },
    { id: 6, sender: "user", content: "Interrupted question", turn_id: "four", turn_outcome: "interrupted" },
  ];
  const posts = [];
  const guards = [];
  const invalidRoutes = [];
  let release, gate, busy = false, wrongThread = false, collision = false;
  let accountGate, releaseAccounts;
  let stopping, stopReads = 0, down = false;
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    const thread = u.searchParams.get("thread_id");
    if (u.pathname === "/api/dots/eva/messages" && thread === "th-main") {
      if (down) throw new TypeError("Disconnected");
      if (gate) await gate;
      if (stopping && ++stopReads === 2) {
        stopping.turn_outcome = "stopped";
        stopping = null;
      }
      return json({ dot_id: "eva", thread_id: wrongThread ? "other" : thread, messages: rows });
    }
    if (u.pathname === "/api/dots/eva/stop") return json({ ok: true });
    if (u.pathname === "/api/dots/eva/activity") return json({ running: busy });
    if (u.pathname === "/api/local/model-connections") {
      const connections = await (await original.call(window, url, opts)).json();
      if (accountGate) await accountGate;
      if (routed) connections.vendor_profiles = [];
      else delete connections.vendor_profiles;
      return json(connections);
    }
    const route = u.pathname === "/api/dots/eva/chat/routed/stream";
    if (route || u.pathname === "/api/dots/eva/chat/stream") {
      const body = JSON.parse(opts.body);
      posts.push(body);
      guards.push(new Headers(opts.headers).get("X-Eva-Latest-Message-Id"));
      if (route !== Boolean(body.route) || route !== (routed && posts.length > 1) ||
          (route && (body.route?.agent !== "harness" || body.route.profile_id !== "default" ||
            body.route.confirm_history || guards.at(-1) !== String(rows.at(-1).id)))) {
        invalidRoutes.push(posts.length);
      }
      if (collision) {
        rows.push({ id: rows.length + 1, sender: "user", content: "From another tab", turn_id: "new", turn_outcome: "running" });
        return stream(frame("error", { code: "chat_changed", error: "Conversation changed" }));
      }
      const turn_id = "send-" + posts.length;
      const content = body.message;
      if (content === "Full disk") return stream(frame("error", { code: "disk_full", error: "The disk is full. Free some space." }));
      if (content === "Not saved" && posts.length === 4) throw new TypeError("Disconnected");
      const question = { id: rows.length + 1, sender: "user", content, turn_id, turn_outcome: "running",
        ...(routed ? { route_engine: "harness" } : {}) };
      rows.push(question);
      let out = frame("activity", { turn_id, running: true });
      if (content === "Disconnect") {
        busy = true;
        return stream(out + frame("delta", { delta: "Unfinished stream" }));
      }
      if (content === "Fail") {
        question.turn_outcome = "failed";
        if (routed) question.notices = [{ kind: "model_error", text: failureText }];
        return stream(out + frame("error", { error: "Synthetic diagnostic" }));
      }
      if (content === "Stop during retry") {
        return new Promise((_, reject) => {
          opts.signal.addEventListener("abort", () => {
            stopping = question;
            reject(new DOMException("Stopped", "AbortError"));
          }, { once: true });
        });
      }
      question.turn_outcome = "done";
      const reply = { id: rows.length + 1, sender: "assistant", content: "Retry received", turn_id };
      rows.push(reply);
      return stream(out + frame("reply", { reply }));
    }
    if ((opts.method || "GET") !== "GET") throw new Error("Unexpected request");
    return original.call(window, url, opts);
  };
  try {
    location.hash = "#/";
    await wait(() => buttons().length === 4 && !buttons()[0].disabled, "expected four distinct outcomes");
    check(transcript().includes("Stopped") && transcript().includes("restarted") &&
      transcript().includes("no answer"), "missing saved outcomes");
    check(transcript().indexOf("A late answer") < transcript().indexOf("The stopped question"),
      "answer shown under the wrong question");
    type("Keep this draft");
    buttons()[1].click();
    check(input().value === "The stopped question", "a late answer attached to the wrong question");
    check(document.querySelectorAll(".chat-turn-steps").length === 1, "the steps are not under their question");
    const done = [...document.querySelectorAll(".chat-retry-steps li")].map(item => item.textContent).join();
    check(done === "Clicked \"Learn more\" (link) on www.example.com.", "wrong steps before a retry: " + done);
    $(".chat-retry-review button").click();
    check(!$(".chat-retry-steps"), "steps stayed after cancelling");
    check(input().value === "Keep this draft" && !posts.length, "cancel changed the draft or sent a turn");
    buttons()[0].click();
    check(input().value === first && input() === document.activeElement, "review did not focus the original text");
    check(send().textContent === "Send again" && !posts.length, "review sent a turn");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "retry overflows the viewport");
    await wait(() => $("#chat-send-btn:enabled"), "first retry still waiting for the account");
    busy = true;
    send().click();
    await wait(() => $("#chat-retry-note")?.textContent.includes("still be working"), "no active turn guard");
    busy = false;
    wrongThread = true;
    send().click();
    await wait(() => $("#chat-retry-note")?.textContent.includes("Reconnect"), "accepted a different thread");
    wrongThread = false;
    gate = new Promise(resolve => { release = resolve; });
    input().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", cancelable: true }));
    send().click();
    check(send().disabled && !posts.length, "sent before verification");
    release();
    gate = null;
    await wait(() => transcript().includes("Retry received"), "no answer to retry");
    check(posts.length === 1 && posts[0].thread_id === "th-main" && posts[0].message === first && guards[0] === "6",
      "wrong payload or duplicate POST");
    check(input().value === "Keep this draft", "retry lost the prior draft");
    type("Disconnect");
    send().click();
    await wait(() => transcript().includes("still working on this answer"), "disconnect reported success");
    check(buttons().every(b => b.disabled), "retry enabled on a running turn");
    check(!transcript().includes("Unfinished stream"), "delta mistaken for an answer");
    const pending = rows.at(-1);
    pending.turn_outcome = "done";
    rows.push({ id: rows.length + 1, sender: "assistant", content: "Detached result", turn_id: pending.turn_id });
    busy = false;
    $(".chat-turn-status button:not(:disabled)").click();
    await wait(() => transcript().includes("Detached result"), "failed to recover a late result");
    check(posts.length === 2 && guards[1] === (routed ? "8" : null) &&
      Boolean(posts[1].route) === routed, "recovery replayed the question or used the wrong guard");
    type("Fail");
    send().click();
    await wait(() => transcript().includes(failureText), "no provider failure outcome");
    check(!transcript().includes("Synthetic diagnostic"), "stored a provider diagnostic");
    location.hash = "#/settings";
    await wait(() => $("#settings-guide-open"), "leave chat");
    // History can be reviewed while the account is being checked. Sending
    // must wait for that separate check, even when the thread is cached.
    accountGate = new Promise(resolve => { releaseAccounts = resolve; });
    location.hash = "#/";
    await wait(() => transcript().includes(failureText) && buttons().at(-1)?.disabled === false, "reload lost failure");
    buttons().at(-1).click();
    check(input().value === "Fail", "wrong failed question");
    check(send().disabled && posts.length === 3, "retry available before account verification");
    releaseAccounts();
    accountGate = null;
    await wait(() => $("#chat-send-btn:enabled"), "retry still waiting for the account");
    check(input().value === "Fail" && posts.length === 3, "account refresh changed or sent the retry");
    const late = rows.at(-1);
    late.turn_outcome = "done";
    rows.push({ id: rows.length + 1, sender: "assistant", content: "Already saved", turn_id: late.turn_id });
    send().click();
    await wait(() => transcript().includes("Already saved") && $("#chat-retry-note")?.textContent.includes("changed"),
      "late completion did not stop retry");
    check(posts.length === 3 && !location.href.includes("Fail"), "late turn was resent");
    $(".chat-retry-review button").click();
    // Eva is away for a moment. When she answers again, the page finds out by itself what became of the question.
    type("Not saved");
    down = true;
    send().click();
    await wait(() => transcript().includes("Connection lost."), "a lost connection is not said");
    down = false;
    await wait(() => transcript().includes("did not reach Eva"), "missing provisional question", 14);
    buttons().at(-1).click();
    check(input().value === "Not saved", "lost unsaved question");
    send().click();
    await wait(() => posts.length === 5 && send() && !$("#chat-retry-note"), "unsaved retry failed");
    check(guards[3] === (routed ? String(rows.length - 2) : null) &&
      guards[4] === String(rows.length - 2), "wrong guard before or after early disconnect");
    type("Stop during retry");
    send().click();
    await wait(() => posts.length === 6 && $("#chat-stop-btn"), "stop control");
    $("#chat-stop-btn").click();
    await wait(() => stopReads === 2 && buttons().at(-1)?.parentElement.textContent.includes("Stopped"),
      "did not recheck an in-flight stop");
    check(posts.length === 6, "Stop sent another message");
    buttons()[0].click();
    collision = true;
    send().click();
    await wait(() => transcript().includes("From another tab") && $("#chat-retry-note")?.textContent.includes("arrived"),
      "did not handle concurrent send");
    check(posts.length === 7 && send().disabled && input().value === first, "lost review after conflict");
    check([...document.querySelectorAll(".chat-msg.is-user .chat-bubble")].filter(b => b.textContent === first).length === 2,
      "rejected retry appeared as another saved question");
    // A repeated stream ID must not move the newest card above an older
    // decision or make a previous unanswered question appear answered.
    $(".chat-retry-review button").click();
    location.hash = "#/settings";
    await wait(() => $("#settings-guide-open"), "leave chat after conflict");
    for (const [sender, content] of [
      ["user", "Missing reply"], ["user", "First run"], ["assistant", "Changed folder"],
      ["user", "Second run"], ["assistant", "Original folder"],
    ]) rows.push({ id: rows.length + 1, sender, content, turn_id: "reused" });
    location.hash = "#/";
    await wait(() => transcript().includes("Original folder"), "reload repeated turn IDs");
    check(/Missing reply.*No answer was written.*First run.*Changed folder.*Second run.*Original folder/s.test(transcript()),
      "reused turn IDs reordered answers or hid a missing reply");
    // Eva could not save the question: it goes back into the box with the reason.
    if (!routed) {
      collision = false;
      rows.find(m => m.turn_outcome === "running").turn_outcome = "done";
      type("Full disk");
      await wait(() => $("#chat-send-btn:enabled"), "send after the reload");
      send().click();
      await wait(() => input().value === "Full disk" && document.body.innerText.includes("Free some space."), "a full disk is not said");
      check(!transcript().includes("Full disk") && !transcript().includes("did not reach"), "an unsaved question stands in the chat");
    }
    check(!invalidRoutes.length, "wrong stream or stale route guard on POST " + invalidRoutes.join(", "));
    return "ok";
  } catch (error) {
    return error.message;
  } finally {
    release?.();
    releaseAccounts?.();
    window.fetch = original;
  }
})()
