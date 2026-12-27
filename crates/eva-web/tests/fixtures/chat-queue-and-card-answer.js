// Chat queues messages while Eva answers, and answers a waiting question card only with words typed AFTER it appeared.
(async () => {
  const q = (s) => document.querySelector(s);
  const all = (s) => [...document.querySelectorAll(s)];
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const wait = async (fn, label) => {
    const end = Date.now() + 8000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label + "\n" + (q(".chat-view")?.innerText || "").slice(0, 600));
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const type = (text) => {
    const input = q("#chat-input");
    input.focus();
    input.value = text;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const pressEnter = (options = {}) => {
    q("#chat-input").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, ...options }));
  };

  const real = window.fetch.bind(window);
  const sent = [];
  const steering = [];
  const shortcut = () => q("[data-queue-shortcut]:not([hidden])");
  const decisions = [];
  const cards = new Map();
  let streamCtrl = null;
  let nextId = 900;
  let messages = [];

  const enc = new TextEncoder();
  const sse = (ev, data) => streamCtrl.enqueue(enc.encode("event: " + ev + "\ndata: " + JSON.stringify(data) + "\n\n"));
  const finishTurn = (replyText) => {
    const reply = { id: ++nextId, dot_id: "eva", thread_id: "th-main", sender: "assistant", turn_outcome: "done", content: replyText, created_at: new Date().toISOString() };
    messages.push(reply);
    sse("chunk", { delta: replyText });
    sse("reply", { reply });
    streamCtrl.close();
    streamCtrl = null;
  };
  const showCard = (id, command, title) => {
    const card = {
      id,
      source_dot: "eva",
      kind: "harness_tool",
      title,
      body: "Command:\n" + command,
      action_payload_json: JSON.stringify({
        tool: "run_command",
        command,
        folder: "/home/user/demo-shop",
        why: "Deleting a folder needs your approval.",
        dot_id: "eva",
        thread_id: "th-main",
        turn_id: "turn-" + id,
      }),
      status: "pending",
      created_at: new Date().toISOString(),
    };
    cards.set(id, card);
    sse("activity", { turn_id: "turn-" + id, dot_id: "eva", thread_id: "th-main", seq: nextId++, state: "approval", approval_id: id, running: true, step: "Waiting for your approval", tool: "run_command" });
    return card;
  };

  window.fetch = async (input, init = {}) => {
    const url = new URL(typeof input === "string" ? input : input.url, location.href);
    const p = url.pathname;
    if (p === "/api/dots/eva/chat/steer") {
      return new Promise(resolve => steering.push({ body: JSON.parse(init.body), headers: new Headers(init.headers), resolve }));
    }
    if (p === "/api/dots/eva/chat/stream" || p === "/api/dots/eva/chat/routed/stream") {
      const body = JSON.parse(init.body || "{}");
      sent.push(body.message);
      const userMsg = { id: ++nextId, dot_id: "eva", thread_id: "th-main", sender: "user", content: body.message, created_at: new Date().toISOString() };
      messages.push(userMsg);
      const stream = new ReadableStream({
        start(controller) {
          streamCtrl = controller;
          sse("started", { turn_id: "turn-" + userMsg.id, message_id: userMsg.id });
          if (sent.length === 1) sse("steer", { turn_id: "turn-" + userMsg.id, ready: true });
          sse("activity", { turn_id: "turn-" + userMsg.id, dot_id: "eva", thread_id: "th-main", seq: 1, state: "thinking", running: true, step: "Thinking…" });
        },
      });
      return new Response(stream, { status: 200, headers: { "Content-Type": "text/event-stream; charset=utf-8" } });
    }
    const cardMatch = p.match(/^\/api\/approvals\/([^/]+)$/);
    if (cardMatch && cards.has(cardMatch[1])) {
      return Response.json({ approval: cards.get(cardMatch[1]) });
    }
    const decideMatch = p.match(/^\/api\/approvals\/([^/]+)\/decide$/);
    if (decideMatch && cards.has(decideMatch[1])) {
      const id = decideMatch[1];
      const body = JSON.parse(init.body || "{}");
      decisions.push({ id, ...body });
      const updated = { ...cards.get(id), status: body.decision === "approve" ? "approved" : "declined", decision_note: body.note || null };
      cards.set(id, updated);
      return Response.json({ ok: true, status: updated.status, card: updated });
    }
    if (p === "/api/dots/eva/messages") {
      return Response.json({ dot_id: "eva", thread_id: "th-main", messages });
    }
    return real(input, init);
  };

  try {
    await wait(() => q("#chat-input") && q("#chat-send-btn:enabled"), "chat ready");

    // 1. Enter while Eva answers queues as "Next" (never "The answer is not finished"), can be taken back, and auto-sends when done.
    type("First question");
    pressEnter();
    await wait(() => q("#chat-stop-btn") && sent.length === 1, "first turn running");

    type("Take me back");
    pressEnter();
    await wait(() => q(".work-queue-chip"), "queued chip");
    check(!q(".chat-send-issue")?.innerText.includes("The answer is not finished"), "must not show old error");
    check(q(".work-queue-chip").textContent.includes("Next") && q(".work-queue-chip").textContent.includes("Take me back"), "chip wording: " + q(".work-queue-chip").textContent);
    check(q("#chat-input").value === "", "input cleared after queueing");
    q(".work-queue-chip [data-queue-remove]").click();
    await wait(() => !q(".work-queue-chip"), "taken back");

    // Empty Enter delivers one message. A receipt on the open stream can beat the POST reply.
    type("Keep the notes");
    pressEnter();
    await wait(shortcut, "Enter hint on the queued message");
    const chip = q(".work-queue-chip");
    check(shortcut().innerText === "Enter" && chip.scrollWidth <= chip.clientWidth + 1, "queue shortcut fits");
    pressEnter({ repeat: true });
    pressEnter({ isComposing: true });
    pressEnter({ shiftKey: true });
    check(!steering.length, "modified Enter took the waiting message");
    pressEnter();
    await wait(() => steering.length === 1, "send now by Enter");
    pressEnter();
    check(!shortcut() && !q("[data-queue-interrupt]") && q("[data-queue-remove]").disabled, "duplicate send available");
    const { body, headers, resolve } = steering[0];
    check(headers.get("X-Eva-Agent") === "active" && body.turn_id === "turn-901" && body.thread_id === "th-main" &&
      body.message === "Keep the notes" && body.submission_id, "missing turn identity " + JSON.stringify(body));
    const receipt = { turn_id: body.turn_id, submission_id: body.submission_id, accepted: true, content: "First question\n\nKeep the notes" };
    sse("steered", receipt);
    await wait(() => !q(".work-queue-chip") && q(".chat-view").innerText.includes("Keep the notes"), "accepted beside the question");
    resolve(Response.json(receipt));
    check(q("#chat-stop-btn") && steering.length === 1 && sent.length === 1, "the current turn was interrupted or repeated");

    // Queue a message BEFORE a question card appears: it must NEVER answer the card, and goes after the turn finishes.
    type("yes");
    pressEnter();
    await wait(() => q(".work-queue-chip")?.textContent.includes("yes"), "queued yes before card");

    // Also type text in the box BEFORE the card appears.
    type("no");

    // Now card c1 appears while "no" is already in the box and "yes" is already queued.
    showCard("c1", "rm -rf data", "Delete the folder data?");
    await wait(() => q('.approval-card[data-approval-id="c1"]'), "card c1 shown");
    check(!q("[data-queue-interrupt]"), "send now offered during approval");
    check(decisions.length === 0, "pre-queued 'yes' must never answer c1");

    // Pressing Enter on "no" (typed BEFORE c1 appeared) must NOT answer c1; it queues instead.
    pressEnter();
    await wait(() => all(".work-queue-chip").length === 2, "pre-typed 'no' queued instead of answering");
    check(decisions.length === 0 && q('.approval-card[data-approval-id="c1"]'), "pre-typed 'no' answered c1");

    // Clear the two queued messages so we test auto-send cleanly later.
    q(".work-queue-chip [data-queue-remove]").click();
    await wait(() => all(".work-queue-chip").length === 1, "removed first queued");
    q(".work-queue-chip [data-queue-remove]").click();
    await wait(() => !q(".work-queue-chip"), "removed second queued");

    // 2. Words typed AFTER the card appeared: 'yes', 'y', 'ja', 'ok' -> Allow once; 'no', 'n', 'nej' -> Deny.
    const pairs = [
      ["c1", "yes", "approve"],
      ["c2", "y", "approve"],
      ["c3", "ja", "approve"],
      ["c4", "ok", "approve"],
      ["c5", "no", "decline"],
      ["c6", "n", "decline"],
      ["c7", "nej", "decline"],
    ];
    for (const [id, word, expected] of pairs) {
      if (id !== "c1") {
        showCard(id, "rm -rf data", "Delete the folder data?");
        await wait(() => q('.approval-card[data-approval-id="' + id + '"]'), "card " + id);
      }
      const before = decisions.length;
      type(word);
      pressEnter();
      await wait(() => decisions.length === before + 1 && !q('.approval-card[data-approval-id="' + id + '"]'), "answered " + id + " with " + word);
      check(decisions.at(-1).id === id && decisions.at(-1).decision === expected && !decisions.at(-1).note, "wrong decision for " + word + ": " + JSON.stringify(decisions.at(-1)));
      check(q("#chat-input").value === "", "input cleared after " + word);
    }

    // 3. Other words typed AFTER a card appeared: Deny with the words as note!
    showCard("c8", "rm -rf data", "Delete the folder data?");
    await wait(() => q('.approval-card[data-approval-id="c8"]'), "card c8");
    const beforeOther = decisions.length;
    type("move data to backup instead");
    pressEnter();
    await wait(() => decisions.length === beforeOther + 1 && !q('.approval-card[data-approval-id="c8"]'), "denied c8 with words");
    check(decisions.at(-1).decision === "decline" && decisions.at(-1).note === "move data to backup instead",
      "denial note missing: " + JSON.stringify(decisions.at(-1)));

    // A long text goes whole as the next message: the no must not carry a part of it.
    showCard("c9", "rm -rf data", "Delete the folder data?");
    await wait(() => q('.approval-card[data-approval-id="c9"]'), "card c9");
    type("long ".repeat(500));
    pressEnter();
    await wait(() => decisions.at(-1).id === "c9" && all(".work-queue-chip").length === 1 && !q('.approval-card[data-approval-id="c9"]'), "denied c9 and queued the text");
    check(decisions.at(-1).decision === "decline" && !decisions.at(-1).note, "a cut text went with the no: " + JSON.stringify(decisions.at(-1)));
    q(".work-queue-chip [data-queue-remove]").click();
    await wait(() => !q(".work-queue-chip"), "removed the long text");

    // 4. Queue a follow-up, then finish the first turn: the queued message goes by itself!
    type("Second question");
    pressEnter();
    await wait(() => q(".work-queue-chip")?.textContent.includes("Second question"), "queued second question");
    type("Unsent draft");
    check(!shortcut(), "Enter hint competed with the draft");
    q("[data-queue-interrupt]").click();
    await wait(() => steering.length === 2, "send now by button");
    check(steering[1].body.message === "Second question" && q("#chat-input").value === "Unsent draft", "wrong message");
    // Eva finishes before the request can be accepted. Wait for refusal before falling back.
    finishTurn("First answer");
    await wait(() => !q("#chat-stop-btn"), "first turn ended");
    check(sent.length === 1 && q(".work-queue-chip"), "automatic retry before confirmation");
    steering[1].resolve(Response.json({ accepted: false }));
    await wait(() => sent.length === 2 && sent[1] === "Second question" && !q(".work-queue-chip"), "queued message sent automatically");
    check(q("#chat-input").value === "Unsent draft", "fallback lost the draft");
    type("One more");
    pressEnter();
    await wait(() => q(".work-queue-chip"), "unsupported agent queues");
    pressEnter();
    check(!shortcut() && !q("[data-queue-interrupt]") && steering.length === 2, "shortcut offered without support");
    finishTurn("Second answer");
    await wait(() => sent.length === 3 && sent[2] === "One more" && !q(".work-queue-chip"), "unsupported agent continues in order");
    // A reply with no receipt cannot authorize a retry, even when the person sends more text.
    sse("steer", { turn_id: "turn-" + messages.at(-1).id, ready: true });
    type("Check first");
    pressEnter();
    await wait(shortcut, "next shortcut");
    pressEnter();
    await wait(() => steering.length === 3, "delivery with missing receipt");
    steering[2].resolve(new Response(null, { status: 204 }));
    await wait(() => q(".work-queue-chip")?.textContent.includes("Unconfirmed"), "uncertain delivery visible");
    finishTurn("Third answer");
    await wait(() => q("#chat-send-btn") && !q("#chat-stop-btn"), "third turn finished");
    type("A new question");
    pressEnter();
    await wait(() => sent.length === 4, "new question");
    check(sent[3] === "A new question" && q(".work-queue-chip")?.textContent.includes("Check first"), "uncertain delivery repeated or lost");
    finishTurn("Fourth answer");
    await wait(() => q("#chat-send-btn") && !q("#chat-stop-btn"), "fourth turn finished");
    q("[data-queue-remove]").click();
    await wait(() => !q(".work-queue-chip"), "remove unconfirmed message");
    return "ok";
  } finally {
    window.fetch = real;
  }
})()
