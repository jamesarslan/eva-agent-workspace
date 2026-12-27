// Question cards in Chat and Work, and Needs you in the side list, show plain deed titles, full commands, reason, and no clutter.
(async () => {
  const q = (s) => document.querySelector(s);
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const wait = async (fn, label) => {
    const end = Date.now() + 8000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label + "\n" + (q("#main-content")?.innerText || "").slice(0, 600));
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const real = window.fetch.bind(window);
  const enc = new TextEncoder();
  const longCmd = Array.from({ length: 20 }, (_, i) => "echo step-" + (i + 1)).join("\n") + "\necho final-line";
  let mode = "delete";
  let streamCtrl = null;
  const cards = new Map();

  const makeCard = (id, title, command, why, folder = "/home/user/demo-shop") => ({
    id,
    source_dot: "eva",
    kind: "harness_tool",
    title,
    body: "Command:\n" + command,
    action_payload_json: JSON.stringify({
      tool: "run_command",
      command,
      folder,
      why,
      dot_id: "eva",
      thread_id: "th-main",
      turn_id: "turn-" + id,
    }),
    status: "pending",
    created_at: new Date().toISOString(),
  });

  window.fetch = async (input, init = {}) => {
    const url = new URL(typeof input === "string" ? input : input.url, location.href);
    const p = url.pathname;
    if (p === "/api/dots/eva/chat/stream" || p === "/api/dots/eva/chat/routed/stream") {
      const id = mode === "delete" ? "card-del" : "card-long";
      const card = mode === "delete"
        ? makeCard(id, "Delete the folder data?", "rm -rf data", "Deleting a folder needs your approval.")
        : makeCard(id, "Run a command?", longCmd, "This chat asks before every change and command.");
      cards.set(id, card);
      const stream = new ReadableStream({
        start(controller) {
          streamCtrl = controller;
          const send = (ev, data) => controller.enqueue(enc.encode("event: " + ev + "\ndata: " + JSON.stringify(data) + "\n\n"));
          send("started", { turn_id: "turn-" + id, message_id: 950 });
          send("activity", { turn_id: "turn-" + id, dot_id: "eva", thread_id: "th-main", seq: 1, state: "approval", approval_id: id, running: true, step: "Waiting for your approval", tool: "run_command" });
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
      const updated = { ...cards.get(id), status: "declined" };
      cards.set(id, updated);
      if (streamCtrl) {
        streamCtrl.enqueue(enc.encode("event: reply\ndata: " + JSON.stringify({ reply: { id: 951, dot_id: "eva", thread_id: "th-main", sender: "assistant", content: "Skipped.", created_at: new Date().toISOString() } }) + "\n\n"));
        streamCtrl.close();
        streamCtrl = null;
      }
      return Response.json({ ok: true, status: "declined", card: updated });
    }
    if (p === "/api/local/other-evas") {
      const res = await real(input, init);
      const data = await res.json();
      if (cards.get("card-del")?.status === "pending") {
        data.here.asks = [{ kind: "chat", agent: "eva", id: "th-main", title: "General", text: "Delete the folder data?" }];
        data.here.mark = "ask-del";
      }
      return Response.json(data);
    }
    if (p === "/api/local/work-sessions/ws_demo1") {
      const res = await real(input, init);
      const detail = await res.json();
      detail.pending_questions = [];
      detail.pending_approvals = [{
        request_id: "a_long",
        tool_name: "run_command",
        title: "Run a command?",
        summary: "Run a command?",
        command: longCmd,
        detail: longCmd,
        folder: "/home/user/demo-shop",
        reason: "This chat asks before every change and command.",
        irreversible: false,
        session_allow_key: null,
        covered: false,
        options: ["Allow once", "Deny"],
      }];
      return Response.json(detail);
    }
    return real(input, init);
  };

  try {
    await wait(() => q("#chat-input") && q("#chat-send-btn:enabled"), "chat ready");
    q("#chat-input").value = "Clean data";
    q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    q("#chat-send-btn").click();

    await wait(() => q('.approval-card[data-approval-id="card-del"]'), "delete card");
    const msg = q("#chat-streaming-msg");
    const card = q('.approval-card[data-approval-id="card-del"]');
    const visible = msg.innerText;
    check(card.querySelector(".approval-card-title").textContent.trim() === "Delete the folder data?", "title: " + card.querySelector(".approval-card-title").textContent);
    check(card.textContent.includes("rm -rf data"), "command missing");
    check(card.textContent.includes("Deleting a folder needs your approval."), "reason missing");
    for (const clutter of ["Waiting for your approval", "Waiting for your decision", "Approving will let", "From: Eva", "/home/user/demo-shop"]) {
      check(!visible.includes(clutter), "clutter still visible: " + clutter + "\n" + visible);
    }
    check(Boolean(card.querySelector('[title="/home/user/demo-shop"]')), "folder path must be a title attribute");

    // Deny first card and test a 20-line command: it must NEVER be shortened!
    [...card.querySelectorAll("button")].find((b) => b.textContent.trim() === "Deny").click();
    await wait(() => q("#chat-send-btn"), "first turn done");

    mode = "long";
    q("#chat-input").value = "Run all steps";
    q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    q("#chat-send-btn").click();
    await wait(() => q('.approval-card[data-approval-id="card-long"]'), "long command card");
    const longCard = q('.approval-card[data-approval-id="card-long"]');
    const cmdPre = longCard.querySelector(".ask-command");
    check(cmdPre && cmdPre.textContent === longCmd && !longCard.querySelector(".ask-all"), "chat command was shortened");

    // Work session card follows the same rules: plain title, full unshortened command, folder as title attribute, no "Folder " line.
    location.hash = "#/work/s/ws_demo1";
    await wait(() => q('.work-approval-card[data-approval-id="a_long"]'), "work approval card");
    const wcard = q('.work-approval-card[data-approval-id="a_long"]');
    check(wcard.querySelector(".work-card-title").textContent.trim() === "Run a command?", "work title: " + wcard.querySelector(".work-card-title").textContent);
    const wcmd = wcard.querySelector("[data-approval-command]");
    check(wcmd && wcmd.textContent === longCmd && !wcard.querySelector("[data-approval-show-all]"), "work command was shortened");
    check(!wcard.innerText.includes("/home/user/demo-shop") && !wcard.innerText.includes("Needs your OK"), "work card clutter: " + wcard.innerText);
    check(Boolean(wcard.querySelector('[title="/home/user/demo-shop"]')), "work card folder path title attr missing");
    return "ok";
  } finally {
    window.fetch = real;
  }
})()
