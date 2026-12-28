// Native helper progress: live Chat, late join and the steps in a Work session.
(async () => {
  const check = (v, why) => { if (!v) throw Error(innerWidth + "px: " + why); };
  const wait = (fn, why) => boxKit.until(fn, innerWidth + "px: " + why);
  const q = s => document.querySelector(s), fit = node => node.scrollWidth <= node.clientWidth + 1;
  const original = window.fetch, enc = new TextEncoder(), id = "ws_helpers";
  const route = "/api/local/work-sessions/" + id;
  const events = [], session = { id, title: "Check notes", harness: "eva", project_name: "demo-repo",
    status: "running", live: true, trust_mode: "strict", native_tools: true };
  let chat, work;
  const sse = (kind, data) => chat.enqueue(enc.encode("event: " + kind + "\ndata: " + JSON.stringify(data) + "\n\n"));
  const worker = (worker_id, worker_state, text) => sse("status", { stage: "worker", worker_id, worker_state, text });
  const tell = (kind, payload, session_id = id) => {
    const event = { seq: events.length + 1, session_id, kind, payload };
    events.push(event);
    work?.enqueue(enc.encode("id: " + event.seq + "\ndata: " + JSON.stringify(event) + "\n\n"));
  };
  const step = (kind, number, summary, flags = {}) => tell(kind,
    { tool_name: "task", tool_call_id: "helper_" + "a".repeat(32) + "_" + number, summary, ...flags });
  const feed = start => new Response(new ReadableStream({ start }), { headers: { "content-type": "text/event-stream" } });
  window.fetch = async (input, init = {}) => {
    const url = new URL(input?.url || input, location.href);
    check(url.origin === location.origin, "external contact");
    if (/\/chat\/(routed\/)?stream$/.test(url.pathname)) return feed(c => { chat = c; });
    if (url.pathname === route + "/events") return feed(c => { work = c; });
    if (url.pathname === route) return Response.json({ session, events, events_last_seq: events.length, events_first_seq: 1 });
    return original(input, init);
  };
  try {
    // Older daemons replayed only the latest status after a late join. Helper 3
    // does not imply a count of three. A new turn can reuse its number.
    const { createAnswer } = await import("/ui/chat-streams.js");
    const late = createAnswer({ dot: "eva", thread: "demo" }, {}, { paint() {}, started() {} });
    try {
      late.handlers.onStarted({ turn_id: "prior" });
      late.handlers.onStatus({ stage: "worker", text: "Worker 3 finished" });
      check(late.view.partialHelpers && late.view.helpers.length === 1, "inferred missing workers");
      late.handlers.onStarted({ turn_id: "next" });
      late.handlers.onStatus({ stage: "worker", worker_id: 3, worker_state: "started" });
      late.handlers.onStatus({ stage: "worker", turn_id: "prior", worker_id: 3, worker_state: "failed" });
      check(!late.view.partialHelpers && late.view.helpers[0].state === "working", "a late update changed a different turn");
    } finally { late.close(); }
    location.hash = "#/";
    await wait(() => q("#chat-input:enabled") && q("#chat-composer-mode:not(.is-loading)"), "Chat");
    const send = async text => {
      q("#chat-input").value = text;
      q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
      await wait(() => q("#chat-send-btn:enabled"), "Send");
      q("#chat-send-btn").click();
      await wait(() => chat && q("#chat-streaming-msg"), "answer");
    };
    const live = () => q("#chat-streaming-msg .helper-progress");
    const end = (turn_id, id) => {
      sse("reply", { reply: { id, turn_id, sender: "assistant", content: "Checked." } });
      chat.close();
      chat = null;
    };
    await send("swarm Check the notes.");
    sse("started", { turn_id: "first" });
    sse("status", { stage: "tools", text: "Worker 8 started" });
    worker(2, "waiting", "Worker 2 waits for a free place at the model server");
    worker(1, "started", "Worker 1 started");
    worker(1, "started", "Worker 1 started");
    await wait(() => live()?.innerText.includes("1 working · 1 waiting"), "first two helpers");
    check(q(".chat-activity-live").hidden, "the current status appeared twice");
    check(fit(live()) && live().querySelectorAll("li").length === 2 && live().innerText.includes("model server"), "a duplicated or overflowing helper");
    const summary = live().querySelector("summary");
    summary.focus();
    summary.click();
    worker(1, "incomplete", "Worker 1 reached the step limit");
    sse("status", { stage: "worker", worker_id: 1, worker_state: "incomplete", text: "Worker 1 reached the step limit",
      helper_task: "Check sources", model: "demo-model", helper_calls: 3, helper_report: "<b>Found</b> one source.\nOne left.",
      reasoning: "not for display" });
    worker(1, "finished", "Worker 1 finished");
    worker(2, "working", "Worker 2 works");
    await wait(() => live()?.textContent.includes("1 working · 1 incomplete"), "model slot opened");
    check(!live().open && document.activeElement === summary, "an update opened or unfocused the group");
    summary.click();
    const report = () => live()?.querySelector('[data-helper-state="incomplete"] .helper-detail');
    await wait(() => report()?.textContent.includes("3 tool calls"), "report missing from detailed worker snapshot");
    report().querySelector("summary").click();
    check(report().innerText.includes("<b>Found</b>") && !report().querySelector("b")
      && !live().textContent.includes("not for display") && fit(live()), "unsafe or overflowing Chat report");
    worker(1, "started", "Worker 1 started");
    sse("activity", { turn_id: "first", running: false, state: "failed" });
    await wait(() => live()?.textContent.includes("1 incomplete · 1 unconfirmed"), "no false success after a lost result");
    end("first", 411);
    await wait(() => !live() && q('[data-message-id="411"]'), "first answer ended");
    await send("orchestrate Read the rest.");
    sse("started", { turn_id: "second" });
    sse("status", { stage: "worker", text: "Worker 1 started" });
    await wait(() => live()?.innerText.includes("1 working"), "number reused in a new answer");
    check(live().open && live().querySelectorAll("li").length === 1, "old status or fold escaped its turn");
    sse("status", { stage: "worker", text: "Worker 1 stopped without a result" });
    await wait(() => live()?.innerText.includes("No result"), "legacy worker result");
    end("second", 412);
    await wait(() => !live(), "second answer ended");

    // Work gives each helper a short assignment. The launcher is not a helper.
    tell("tool_start", { tool_name: "task", tool_call_id: "start", summary: "Starting 3 helpers" });
    step("tool_start", 1, "Helper 1: Compare <b>notes</b>");
    step("tool_start", 2, "Helper 2: " + "x".repeat(114));
    step("tool_start", 3, "Helper 3: Read sources");
    step("tool_update", 2, "Helper 2 waits for a free place at the model server: " + "x".repeat(114));
    tell("tool_start", { tool_name: "task", tool_call_id: "helper_" + "b".repeat(32) + "_1", summary: "Helper 1: Other chat" }, "another");
    location.hash = "#/work/s/" + id;
    const group = () => q("[data-work-timeline] .helper-progress");
    await wait(() => work && group()?.textContent.includes("2 working · 1 waiting"), "Work helpers");
    if (!group().open) group().querySelector("summary").click();
    check(!group().querySelector("b") && group().innerText.includes("<b>notes</b>") && fit(group()), "task changed or overflows");
    check(!q("[data-work-timeline]").textContent.includes("Other chat") && !q('[data-tool-call-id="start"]'), "wrong session or counted launcher");
    group().querySelector("summary").focus();
    step("tool_end", 1, "Helper 1 stopped without a result: Compare notes", { is_error: true });
    step("tool_end", 2, "Helper 2 reached the step limit: Compare sources", { ok: true, incomplete: true,
      helper_report: "Found <img>. " + "x".repeat(240), model: "demo-model", helper_calls: 4, result: "raw tool output" });
    await wait(() => group()?.innerText.includes("1 working · 1 incomplete · 1 without a result"), "partial report counted as done");
    check(document.activeElement === group().querySelector("summary"), "Work lost keyboard focus during the update");
    check(group().querySelector('[data-helper-state="missing"]').innerText.includes("Compare notes"), "which helper stopped");
    const detail = () => group().querySelector('[data-helper-state="incomplete"] .helper-detail');
    detail().querySelector("summary").click();
    detail().querySelector("summary").focus();
    check(detail().innerText.includes("Found <img>") && !detail().querySelector("img") && !group().textContent.includes("raw tool output")
      && detail().innerText.includes("4 tool calls") && fit(group()), "wrong Work report or overflow");
    step("tool_start", 2, "Helper 2: stale");
    step("tool_end", 2, "Helper 2 is done: stale", { ok: true });
    step("tool_update", 3, "Helper 3: Read sources", { model: "demo-model", helper_calls: 1 });
    await wait(() => group().innerText.includes("1 tool call"), "active helper progress");
    check(detail()?.open && document.activeElement === detail().querySelector("summary")
      && !group().innerText.includes("stale"), "updates changed an earlier result or lost disclosure focus");
    tell("turn_end", { status: "completed" });
    await wait(() => group()?.innerText.includes("Unconfirmed"), "no result on a cut-off turn");
    check(!group().innerText.includes("Working") && fit(group()), "wrong end state or overflow");
    return "ok";
  } finally { window.fetch = original; }
})()
