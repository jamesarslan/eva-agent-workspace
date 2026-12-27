// On a 390px phone: every button on a waiting question card is >= 44px high, and only Allow once is strong/green.
(async () => {
  const q = (s) => document.querySelector(s);
  const all = (s, root = document) => [...root.querySelectorAll(s)];
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const wait = async (fn, label) => {
    const end = Date.now() + 8000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label);
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const real = window.fetch.bind(window);
  const enc = new TextEncoder();
  let turn = 0;
  let streamCtrl = null;
  const cards = new Map([
    ["card-phone-1", {
      id: "card-phone-1",
      source_dot: "eva",
      kind: "harness_tool",
      title: "Open Calculator?",
      body: "Command:\nopen -a Calculator",
      action_payload_json: JSON.stringify({
        tool: "run_command",
        command: "open -a Calculator",
        folder: "/home/user/demo-shop",
        why: "Opening a local app needs your approval.",
        covered: true,
        session_allow_key: "scoped",
        session_allow_label: "opening Calculator",
        dot_id: "eva",
        thread_id: "th-main",
        turn_id: "turn-phone-1",
      }),
      status: "pending",
      created_at: new Date().toISOString(),
    }],
    ["card-phone-2", {
      id: "card-phone-2",
      source_dot: "eva",
      kind: "harness_tool",
      title: "Delete the folder data?",
      body: "Command:\nrm -rf data",
      action_payload_json: JSON.stringify({
        tool: "run_command",
        command: "rm -rf data",
        folder: "/home/user/demo-shop",
        why: "Deleting a folder needs your approval.",
        covered: false,
        session_allow_key: "cmd:rm",
        session_allow_label: "rm commands",
        dot_id: "eva",
        thread_id: "th-main",
        turn_id: "turn-phone-2",
      }),
      status: "pending",
      created_at: new Date().toISOString(),
    }],
  ]);

  window.fetch = async (input, init = {}) => {
    const url = new URL(typeof input === "string" ? input : input.url, location.href);
    const p = url.pathname;
    if (p === "/api/dots/eva/chat/stream" || p === "/api/dots/eva/chat/routed/stream") {
      turn += 1;
      const card = cards.get(turn === 1 ? "card-phone-1" : "card-phone-2");
      const stream = new ReadableStream({
        start(controller) {
          streamCtrl = controller;
          const send = (ev, data) => controller.enqueue(enc.encode("event: " + ev + "\ndata: " + JSON.stringify(data) + "\n\n"));
          send("started", { turn_id: "turn-phone-" + turn, message_id: 960 + turn });
          send("activity", { turn_id: "turn-phone-" + turn, dot_id: "eva", thread_id: "th-main", seq: 1, state: "approval", approval_id: card.id, running: true, step: "Waiting for your approval", tool: "run_command" });
        },
      });
      return new Response(stream, { status: 200, headers: { "Content-Type": "text/event-stream; charset=utf-8" } });
    }
    const cardMatch = p.match(/^\/api\/approvals\/([^/]+)$/);
    if (cardMatch && cards.has(cardMatch[1])) return Response.json({ approval: cards.get(cardMatch[1]) });
    const decideMatch = p.match(/^\/api\/approvals\/([^/]+)\/decide$/);
    if (decideMatch && cards.has(decideMatch[1])) {
      const updated = { ...cards.get(decideMatch[1]), status: "declined" };
      cards.set(decideMatch[1], updated);
      if (streamCtrl) {
        streamCtrl.enqueue(enc.encode("event: reply\ndata: " + JSON.stringify({ reply: { id: 970 + turn, dot_id: "eva", thread_id: "th-main", sender: "assistant", content: "Skipped.", created_at: new Date().toISOString() } }) + "\n\n"));
        streamCtrl.close();
        streamCtrl = null;
      }
      return Response.json({ ok: true, status: "declined", card: updated });
    }
    if (p === "/api/asking-off" || p === "/api/asking-off/offer") {
      return Response.json({ asking_off: false, offered: true, warning: "Allow everything?", boxes: [] });
    }
    return real(input, init);
  };

  try {
    await wait(() => q("#chat-input") && q("#chat-send-btn:enabled"), "chat ready");
    q("#chat-input").value = "Open Calculator";
    q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    q("#chat-send-btn").click();
    await wait(() => q('.approval-card[data-approval-id="card-phone-1"]') && q("#chat-stop-btn"), "card and stop button");

    const cardEl = q('.approval-card[data-approval-id="card-phone-1"]');
    check(!cardEl.textContent.includes("scoped:") && cardEl.textContent.includes("opening Calculator"), "scoped phone card scope");
    const buttons = all(".approval-card-actions button", cardEl);
    check(buttons.length === 4, "expected four scoped question buttons, got " + buttons.length);
    for (const btn of buttons) {
      const h = btn.getBoundingClientRect().height;
      check(h >= 44, btn.textContent.trim() + " is only " + Math.round(h) + "px high");
    }
    const stopBtn = q("#chat-stop-btn");
    check(stopBtn.getBoundingClientRect().height >= 44, "Stop waiting height: " + stopBtn.getBoundingClientRect().height);

    const allowOnce = buttons.find((b) => b.textContent.trim() === "Allow once");
    check(allowOnce && allowOnce.classList.contains("primary"), "Allow once must be the primary button");
    const strongBg = getComputedStyle(allowOnce).backgroundColor;
    check(strongBg && strongBg !== "rgba(0, 0, 0, 0)" && strongBg !== "transparent", "Allow once has no strong background: " + strongBg);

    for (const other of [...buttons.filter((b) => b !== allowOnce), stopBtn]) {
      const bg = getComputedStyle(other).backgroundColor;
      check(!other.classList.contains("primary") && bg !== strongBg,
        other.textContent.trim() + " must be quiet, not strong like Allow once (" + bg + ")");
    }

    // Negative check: a destructive command never offers a repeat session permission even with a legacy key.
    buttons.find((b) => b.textContent.trim() === "Deny").click();
    await wait(() => q("#chat-send-btn:enabled"), "first phone turn settled");
    q("#chat-input").value = "Delete data";
    q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    q("#chat-send-btn").click();
    await wait(() => q('.approval-card[data-approval-id="card-phone-2"]') && q("#chat-stop-btn"), "destructive card");
    const delCard = q('.approval-card[data-approval-id="card-phone-2"]');
    const delButtons = all(".approval-card-actions button", delCard);
    check(!delCard.querySelector('[data-action="approve-session"]') && delButtons.length === 2,
      "destructive command offered repeat permission: " + delButtons.map((b) => b.textContent.trim()).join(", "));
    for (const btn of delButtons) {
      check(btn.getBoundingClientRect().height >= 44, btn.textContent.trim() + " is too short");
    }
    return "ok";
  } finally {
    window.fetch = real;
  }
})()
