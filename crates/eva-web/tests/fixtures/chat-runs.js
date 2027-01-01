(async () => {
  const wait = boxKit.until;
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const q = selector => document.querySelector(selector);
  const original = window.fetch;
  const run = { run_id: "run-20261203-140000-b7c8", repo: "demo-repo" };
  const step = { kind: "tool_done", label: "Started Workbench run in demo-repo", tool: "start_workbench_run" };
  const path = "/api/runs/" + run.run_id;
  const link = "#/runs/" + run.run_id;
  const turn = { turn_id: "turn1", running: true };
  const messages = [];
  let stream, finished = false, details = 0, polls = 0;
  const send = (kind, body) => stream.enqueue(new TextEncoder().encode("event: " + kind + "\ndata: " + JSON.stringify(body) + "\n\n"));
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href);
    check(url.origin === location.origin, "external request");
    if (url.pathname === path && url.searchParams.get("progress") === "true") {
      polls++;
      const progress = finished ? { state: "failed", state_label: "Failed" }
        : { state: "running", state_label: "Running", stage_title: "Build", progress_pct: 45 };
      return Response.json({ run: { id: run.run_id, ...progress } });
    }
    if (url.pathname.startsWith("/api/runs/")) details++;
    if (url.pathname.endsWith("/threads") && options.method !== "POST") return Response.json({ threads: [] });
    if (url.pathname.endsWith("/messages")) return Response.json({ messages });
    if (/\/chat\/(routed\/)?stream$/.test(url.pathname)) {
      messages.push({ id: 1, sender: "user", content: "Try a sample task", turn_id: turn.turn_id });
      return new Response(new ReadableStream({ start(controller) {
        stream = controller;
        send("started", { ...turn, message_id: 1 });
        send("activity", { ...turn, recent: [step] });
        send("workbench", { runs: [run] });
      } }), { headers: { "Content-Type": "text/event-stream" } });
    }
    return original(target, options);
  };

  try {
    location.hash = "#/";
    await wait(() => q("#chat-input") && boxKit.agent(), "no chat");
    check(q("#nav-runs")?.getAttribute("href") === "#/runs" && !q("#nav-runs").hidden, "no Runs menu entry");
    const input = q("#chat-input");
    input.value = "Try a sample task";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => q("#chat-send-btn:not(:disabled)"), "send not available");
    q("#chat-send-btn").click();
    const live = "#chat-streaming-runs .chat-run";
    await wait(() => q(live)?.textContent.includes("Build · 45%"), "live status missing");
    check(q(live).getAttribute("href") === link && q(live).textContent.includes("demo-repo"), "wrong launch link");
    send("activity", { ...turn, recent: [{ kind: "tool_done", label: "Read a file" }] });
    await wait(() => q("#chat-streaming-steps")?.textContent.includes("Read a file"), "no later activity");
    check(q(live)?.getAttribute("href") === link, "later steps displaced the job");
    check(q("#chat-streaming-steps a")?.getAttribute("href") === link, "launch step is not linked");
    const reply = { id: 2, turn_id: turn.turn_id, sender: "assistant", content: "I started the job.",
      tools_used: [{ name: step.tool, summary: step.label }],
      notices: [
        { kind: "task_started", text: "Started a run in demo-repo.", data: run },
        { kind: "task_finished", text: "An older run ended." },
      ] };
    messages.push(reply);
    send("reply", { reply });
    stream.close();
    const saved = ".chat-msg-notice .chat-run";
    await wait(() => q(saved)?.textContent.includes("Build · 45%"), "no progress on saved launch");
    check(q(saved).getAttribute("href") === link && q(".chat-steps-list a")?.getAttribute("href") === link, "no saved launch links");
    check(q(".chat-run-list")?.getAttribute("href") === "#/runs", "legacy message guessed a run");
    const rect = q(saved).getBoundingClientRect();
    check(rect.width > 0 && rect.left >= 0 && rect.right <= innerWidth + 1, "run link outside screen");
    finished = true;
    await wait(() => q(saved)?.textContent.includes("Failed"), "completion did not replace running state");
    check(!q(saved).textContent.includes("45%") && !details, "stale progress or full run loaded in Chat");
    const total = polls;
    document.dispatchEvent(new Event("visibilitychange"));
    check(polls === total, "finished run still polled");
    q(saved).click();
    await wait(() => location.hash === link && details && q("#nav-runs")?.getAttribute("aria-current") === "page", "did not open the matching run");
    return "ok";
  } finally { window.fetch = original; }
})()
