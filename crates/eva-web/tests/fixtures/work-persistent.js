// Eva Native goes on by itself: Persistent for a new session and in the panel of the level, the line
// with Pause and Stop, the report, next steps as buttons, and finished steps in one line.
(async () => {
  const one = (selector, root = document) => root.querySelector(selector), all = (selector, root = document) => [...root.querySelectorAll(selector)];
  const check = (ok, why) => { if (!ok) throw new Error(innerWidth + "px: " + why); };
  const wait = async (probe, why) => { let found; await boxKit.until(() => (found = probe()), innerWidth + "px: " + why); return found; };
  const choose = (select, value) => { select.value = value; select.dispatchEvent(new Event("change", { bubbles: true })); };
  const write = (input, value) => { input.value = value; input.dispatchEvent(new Event("input", { bubbles: true })); };
  const real = window.fetch;
  const row = (id, name, more) => menuKit.row(id, name, { engine: "harness", model: "lane:" + id, work: { harness: "eva", preset: "lane:" + id, model_connection: "", model: "" } }, more);
  const menu = { accounts: [menuKit.account("google", "Google", ["harness", "Eva Native"], [
    row("priced", "Demo Priced", { efforts: ["low", "high"], default_effort: "low", price: { input: 1, output: 4 } }),
    row("flat", "Demo Flat"),
  ])] };
  const created = [], inputs = [], goals = [];
  let mine = "", stops = 0, seq = 0, push = null, held = [], goal = null, session = null, asks = [];
  const until = new Date(Date.now() + 4 * 3600000).toISOString();
  const event = (kind, payload, second = 0) => ({ seq: ++seq, kind, payload, created_at: new Date(Date.UTC(2026, 11, 7, 10, 0, second)).toISOString() });
  const tell = (kind, payload, second) => {
    const next = event(kind, payload, second);
    held.push(next);
    push.enqueue(new TextEncoder().encode("id: " + next.seq + "\ndata: " + JSON.stringify(next) + "\n\n"));
  };
  const step = (id, name, args, summary, second, failed = false) => [
    ["tool_start", { tool_call_id: id, tool_name: name, args }, second],
    ["tool_end", { tool_call_id: id, tool_name: name, summary, result: summary, is_error: failed }, second + 2],
  ].forEach((part) => tell(...part));
  const status = (name) => { session.status = name; tell("session_status", { status: name }); };
  const follow = (next, more = {}) => { goal = next; tell("status", { state: "goal", goal: next, ...more }); };
  window.fetch = async (input, init = {}) => {
    const url = new URL(input?.url || input, location.href), { pathname } = url, body = init.body && typeof init.body === "string" ? JSON.parse(init.body) : null;
    if (menuKit.answer(menu, url, init)) return menuKit.answer(menu, url, init);
    if (pathname === "/api/local/presets") {
      const report = await (await real(input, init)).json();
      const own = ["priced", "flat"].map((id) => ({ harness: "eva", name: "lane:" + id, label: "Demo " + id, ready: true }));
      return Response.json({ ...report, native_work_tools: true, native_default_tools: true, presets: [...own, ...report.presets.filter((preset) => preset.harness !== "eva")] });
    }
    if (pathname === "/api/local/work-sessions" && init.method === "POST") {
      created.push(body);
      const answer = await real(input, init);
      const { session: made } = await answer.clone().json();
      mine = "/api/local/work-sessions/" + made.id;
      session = { ...made, harness: "eva", preset: "lane:priced", native_tools: true, status: "idle", live: true };
      return answer;
    }
    if (!mine || !pathname.startsWith(mine)) return real(input, init);
    if (pathname === mine + "/events") {
      return new Response(new ReadableStream({ start(to) { push = to; } }), { headers: { "Content-Type": "text/event-stream" } });
    }
    if (pathname === mine + "/input") { inputs.push(body); return Response.json({ ok: true, session, queue: [] }); }
    if (pathname === mine + "/interrupt") { stops += 1; return Response.json({ ok: true, session }); }
    if (pathname === mine + "/goal") {
      goals.push(body);
      if (body.limits.money === 1) return Response.json({ error: "Eva does not know what this model costs.", code: "price_unknown" }, { status: 400 });
      if (body.action === "pause") goal = { ...goal, state: "paused", note: "" };
      if (body.action === "go_on") goal = { ...goal, state: "running", note: "" };
      if (body.action === "off") goal = null;
      return Response.json({ goal });
    }
    if (pathname === mine + "/left") return Response.json({ reported_at: null, done_count: 0, left_count: 0, done: [], left: [], waiting: [], next: "Send a message." });
    if (pathname === mine) {
      return Response.json({ session, events: held, events_last_seq: seq, events_has_more_before: false, pending_approvals: [], pending_questions: asks, queue: [], todos: [], goal });
    }
    return real(input, init);
  };
  try {
    // A new session: the round button is there with project tools only, and its limit goes along.
    const { loadMenu } = await import("/ui/model-store.js");
    await loadMenu({ force: true });
    location.hash = "#/work";
    (await wait(() => one("[data-work-new-session]"), "Work")).click();
    await wait(() => one("#work-launch-prompt") && one("[data-launcher-submit]")?.getAttribute("aria-busy") !== "true", "the dialog");
    choose(one("#work-launch-project"), "p_notes");
    const place = () => one(".work-launch-goal"), launch = () => one("[data-launcher-submit]");
    one('[data-harness="claude"]').click();
    check(place().hidden, "Persistent for another agent");
    one('[data-harness="eva"]').click();
    await wait(() => !place().hidden && !launch().disabled, "no Persistent for Eva Native");
    const round = one(".box-persist", place());
    check(round.title === "Persistent" && round.getAttribute("aria-pressed") === "false" && one(".box-limits", place()).hidden, "it is on by itself");
    round.click();
    check(round.getAttribute("aria-pressed") === "true" && one('[aria-label="Work for"]', place()).value === "4", "four hours are the usual limit");
    choose(one('[aria-label="Work for"]', place()), "8");
    launch().click();
    await wait(() => one("dialog[open]").textContent.includes("Write the goal first."), "a goal without words");
    check(!created.length, "a session without a goal");
    write(one("#work-launch-prompt"), "All tests pass.");
    await wait(() => !launch().disabled, "ready again");
    launch().click();
    await wait(() => created.length === 1, "the new session");
    check(created[0].persistent.hours === 8 && !("money" in created[0].persistent) && created[0].native_tools && created[0].prompt === "All tests pass.", "sent: " + JSON.stringify(created[0]));

    // Finished steps are one line. A failed one and the one that runs keep their own.
    await wait(() => push && one("#work-composer-input:enabled"), "the session");
    const lines = () => all(".work-activity > .work-tool").map((node) => (one(".work-tool-line", node) || node).textContent.replace(/\s+/g, " ").trim());
    tell("user_message", { message: "All tests pass.", mode: "send" });
    follow({ text: "All tests pass.", state: "running", until }, { text: "Persistent is on." });
    status("running");
    step("t0", "update_todo", {}, "Checklist updated", 0);
    tell("todo_update", { items: [{ id: "a", title: "Fix the sum", status: "in_progress" }, { id: "b", title: "Write the guide", status: "pending" }] });
    step("t1", "read_file", { path: "a.py" }, "Read a.py", 1);
    step("t2", "read_file", { path: "b.py" }, "Read b.py", 4);
    step("t3", "read_file", { path: "a.py" }, "Read a.py", 7);
    step("t4", "run_command", { command: "ls" }, "Ran ls", 71);
    step("t5", "run_command", { command: "test" }, "Command failed: test", 75, true);
    step("t6", "edit_file", { path: "a.py" }, "Edited a.py", 78);
    tell("tool_start", { tool_call_id: "t7", tool_name: "run_command", args: { command: "test" } }, 81);
    await wait(() => lines().length === 4, "steps: " + JSON.stringify(lines()));
    check(lines()[0] === "Read 2 files, ran 1 command" && one("[data-step-group] .work-steps-time").textContent === "1 min 12 s", "the first line: " + one("[data-step-group]").textContent);
    check(one('.work-activity > [data-tool-error="true"]').textContent.includes("Failed") && lines()[3].includes("Running"), "failed and running steps: " + JSON.stringify(lines()));
    const group = one("[data-step-group]");
    one("summary", group).click();
    await wait(() => all(".work-tool-body .work-tool, .work-tool .work-tool", one("[data-step-group]")).length, "the steps of the line");
    tell("tool_end", { tool_call_id: "t7", tool_name: "run_command", summary: "Ran test", result: "", is_error: false }, 82);
    await wait(() => lines().at(-1).startsWith("Ran"), "the last step ended");
    check(one("[data-step-group]").open && lines().length === 4, "a line closed, or the newest step went into one while the agent works");
    const { groupWords } = await import("/ui/step-groups.js"), helpers = (...ids) => groupWords(ids.map((callId) => ({ callId })), () => "helper", () => "");
    check(helpers("call_1", "helper_t_1", "helper_t_2") === "Used 2 helpers" && helpers("call_1") === "Used 1 helper", "the helpers: " + helpers("call_1", "helper_t_1", "helper_t_2"));
    check(one(".work-todo-list").textContent.includes("Fix the sum") && one(".work-stage").textContent.includes("Fix the sum · 0/2 done"), "the task that runs");
    // A question that stood already asked the person nothing, so no line says that it did.
    step("t8", "ask_user", {}, "Asked you a question", 83);
    step("t9", "ask_user", {}, "Your answer to a question is still open", 85);
    step("t10", "run_command", { command: "ls" }, "Ran ls", 87);
    await wait(() => lines().at(-1).includes("ls"), "the step after the questions: " + JSON.stringify(lines()));
    check(/asked you 1 question\b/i.test(lines().at(-2)), "the questions: " + JSON.stringify(lines()));
    // While the model thinks there is no step to show.
    const now = () => one("[data-work-now-text]").textContent;
    tell("status", { state: "thinking" });
    await wait(() => now() === "Now: Thinking", "the page does not say that the model thinks: " + now());
    tell("status", { state: "thought" });
    await wait(() => !now().includes("Thinking"), "the page still says that the model thinks");
    // The only place of a model server can be taken for minutes.
    const busy = "Waiting for the model server. It is busy with another request.", stage = () => one(".work-stage").textContent;
    tell("status", { state: "server", text: busy });
    await wait(() => now() === busy && stage().startsWith(busy), "the page does not say that it waits for the server: " + now() + " / " + stage());
    tell("status", { state: "server", text: "Reading" });
    await wait(() => now() === "Now: Reading" && stage().includes("Fix the sum"), "the page does not say that the model reads: " + now() + " / " + stage());
    tell("status", { state: "server", text: "" });
    await wait(() => !now().includes("Reading"), "the page still says that the model reads");
    // A question waits beside the work.
    asks = [{ request_id: "ask_1", method: "ask", title: "Name", text: "Which name?", fields: [{ kind: "text", name: "name", label: "Which name?" }], created_at: until }];
    tell("question", asks[0]);
    await wait(() => now() === "The work goes on. 1 request waits for your answer.", "the page does not say that the work goes on: " + now());
    tell("status", { state: "question_answered", request_id: asks.pop().request_id });
    await wait(() => !now().includes("waits for your answer"), "the answered question still waits: " + now());

    // One calm line with Pause and Stop. The limits change in the panel.
    const bar = one("[data-work-goal]"), words = () => one(".work-goal-text", bar).textContent;
    const act = (name) => one(`[data-goal="${name}"]`, bar);
    check(/^Working until the goal is reached, until .*\d/.test(words()) && !bar.hidden && !act("pause").hidden && act("go_on").hidden, "the line: " + words());
    check(bar.scrollWidth <= bar.clientWidth + 1 && document.documentElement.scrollWidth <= innerWidth, "the line does not fit");
    if (innerWidth < 720) check(act("stop").getBoundingClientRect().height >= 44, "Stop is too small to tap");
    act("pause").click();
    await wait(() => words() === "Paused" && act("stop").hidden && !act("go_on").hidden, "paused: " + words());
    act("go_on").click();
    await wait(() => words().startsWith("Working"), "going on");
    act("stop").click();
    await wait(() => stops === 1, "Stop");
    const picker = "work-session-model", panel = () => boxKit.card(picker);
    await wait(() => menuKit.shown(picker).startsWith("Demo Priced"), "the model: " + menuKit.shown(picker));
    check(one("#" + picker).getAttribute("aria-label").endsWith("Persistent") && one("#" + picker + " > .icon"), "the button does not show it");
    one("#" + picker).click();
    await wait(() => panel()?.querySelector(".box-slider"), "the panel");
    const time = one('[aria-label="Work for"]', panel()), money = one('[aria-label="Spend"]', panel());
    check(one(".box-persist", panel()).getAttribute("aria-pressed") === "true" && time.selectedOptions[0].textContent.startsWith("Until ") && !money.hidden, "the limits in the panel");
    choose(time, "2");
    await wait(() => goals.at(-1).limits.hours === 2, "a new time");
    choose(money, "5");
    await wait(() => goals.at(-1).limits.money === 5, "a limit on money");
    choose(money, "1");
    await wait(() => words() === "Eva does not know what this model costs.", "a refused change says why");
    const box = panel().getBoundingClientRect();
    check(box.left >= -1 && box.right <= innerWidth + 1 && box.top >= -1 && box.bottom <= innerHeight + 1, "the panel is outside the screen");
    boxKit.card(picker).dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    follow({ ...goal, note: "The model does not answer.", again: new Date(Date.now() + 60000).toISOString() });
    await wait(() => words().startsWith("The model does not answer. Next try at "), "a slow model: " + words());

    // The end: one report, and nothing says that it still works.
    tell("status", { state: "going_on", text: "Eva checks the goal and the proof once more." });
    follow({ ...goal, state: "ended", note: "", again: null, report: { reached: false, why: "The time is over.", minutes: 65, rounds: 3,
      done: [{ title: "Fix the sum", proof: "python3 -m unittest" }], open: ["Write the guide"], left_out: [], unanswered: [] } });
    tell("turn_end", { status: "completed" });
    status("idle");
    const report = await wait(() => one(".work-report"), "the report");
    check(/Not finished.*1 h 5 min.*The time is over\..*Done.*Fix the sum.*Checked with python3 -m unittest.*Open.*Write the guide/s.test(report.textContent) && !report.textContent.includes("Left out"), "report: " + report.textContent);
    check(bar.hidden && !one("[data-work-timeline]").textContent.includes("once more"), "still working after the end");
    await wait(() => lines().length === 3 && lines()[2] === "Changed 1 file, ran 2 commands, asked you 1 question", "the last steps fold at the end: " + JSON.stringify(lines()));

    // Persistent for the next message. A model without levels and without a price keeps the button.
    session.preset = "lane:flat";
    tell("status", { state: "model_selected", model: "", effort: "", preset: "lane:flat" });
    await wait(() => menuKit.shown(picker) === "Demo Flat", "the second model: " + menuKit.shown(picker));
    one("#" + picker).click();
    const press = await wait(() => panel()?.querySelector(".box-persist"), "no panel without levels");
    check(!one(".box-slider", panel()).checkVisibility() && press.getAttribute("aria-pressed") === "false", "a slider without levels");
    press.click();
    await wait(() => press.getAttribute("aria-pressed") === "true" && !one('[aria-label="Spend"]', panel()).checkVisibility(), "money for an unknown price");
    panel().dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    check(one("#work-composer-input").placeholder === "Write the goal…", "the box does not ask for the goal");
    write(one("#work-composer-input"), "Write the guide");
    one("[data-composer-send]").click();
    await wait(() => inputs.length === 1, "the goal went out");
    check(inputs[0].persistent.hours === 4 && inputs[0].message === "Write the guide", "sent: " + JSON.stringify(inputs[0]));
    await wait(() => one("#work-composer-input").placeholder !== "Write the goal…", "the next message is a goal too");

    // Next steps are words of the model: they stand as text, and only a press sends one.
    const steps = ["Run the tests on Linux too", "<img src=x onerror=alert(1)>"];
    tell("assistant_text", { text: "The guide is ready." });
    tell("status", { state: "next_steps", steps });
    tell("turn_end", { status: "completed" });
    status("idle");
    await wait(() => all(".next-step").length === 2, "next steps");
    check(all(".next-step").map((node) => node.textContent).join() === steps.join() && !one(".next-steps img") && inputs.length === 1, "the buttons");
    if (innerWidth < 720) check(one(".next-step").getBoundingClientRect().height >= 44, "a step is too small to tap");
    one(".next-step").click();
    await wait(() => inputs.length === 2, "the step went out");
    check(inputs[1].message === steps[0] && inputs[1].mode === "next_step" && !inputs[1].persistent, "sent: " + JSON.stringify(inputs[1]));
    tell("user_message", { message: steps[0], mode: "next_step" });
    await wait(() => !one(".next-step"), "old steps stay");
    return "ok";
  } finally {
    window.fetch = real;
  }
})()
