// What the person wrote about the model, and the pages behind an answer, in Work and in Chat.
(async () => {
  const $ = (s) => document.querySelector(s);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = menuKit.until;
  const path = "/api/local/work-sessions/ws_words", changes = [];
  const native = (id, name, more) => menuKit.row(id, name, { engine: "harness", model: "lane:" + id,
    work: { harness: "eva", preset: "lane:" + id, model_connection: "", model: "" } }, { efforts: ["low", "high", "xhigh"], ...more });
  const menu = { accounts: [menuKit.account("google", "Google", ["harness", "Eva Native"],
    [native("one", "Demo One", { default_effort: "high", own_effort: true }), native("two", "Demo Two", { own_effort: true })])] };
  const session = { id: "ws_words", title: "Words", harness: "eva", trust_mode: "strict", project_id: "p", project_name: "Demo", status: "idle",
    live: true, preset: "lane:one", current_model: "one", model_override: "one", model_effort: "", current_effort: "", model_connection: "" };
  const events = [];
  const say = (kind, payload) => events.push({ session_id: session.id, seq: events.length + 1, kind, payload });
  const choose = (choice, extra = {}) => {
    session.preset = choice.preset;
    session.model_override = session.current_model = choice.preset.slice("lane:".length);
    session.model_effort = session.current_effort = choice.agent_model.replace("thinking:", "");
    say("status", { state: "model_selected", model: session.current_model, effort: session.model_effort, preset: choice.preset, ...extra });
  };
  const original = window.fetch;
  window.fetch = async (input, options = {}) => {
    const url = new URL(input, location.href);
    const answer = menuKit.answer(menu, url, options);
    if (answer) return answer;
    if (!url.pathname.startsWith(path)) return original(input, options);
    if (url.pathname.endsWith("/events")) {
      return new Response(new ReadableStream({ start(c) { options.signal?.addEventListener("abort", () => c.close(), { once: true }); } }),
        { headers: { "Content-Type": "text/event-stream" } });
    }
    if (url.pathname.endsWith("/choice")) {
      const change = JSON.parse(options.body);
      changes.push(change);
      choose(change);
    }
    return Response.json({ session, events, events_first_seq: 1, events_last_seq: events.length });
  };
  const reopen = async () => {
    location.hash = "#/work";
    await wait(() => !$(".work-timeline"), "the session did not close");
    location.hash = "#/work/s/" + session.id;
    await wait(() => $("#work-session-model"), "the session did not open");
  };
  const line = (note) => $(`.work-milestone[data-note="${note}"]`);
  const press = (node, text) => [...node.querySelectorAll("button")].find(b => b.textContent === text)?.click();
  const shown = () => menuKit.shown("work-session-model");
  const detail = name => [...document.querySelectorAll(".kv dt")].find(node => node.textContent === name)?.nextElementSibling.textContent;
  try {
    say("user_message", { message: "Hello" });
    say("status", { state: "routing", text: "Using Demo One", model: "one", context: "1M tokens", thinking: "High, the model's own" });
    say("text_delta", { delta: "Hi." });
    location.hash = "#/work/s/" + session.id;
    await wait(() => shown() === "Demo One · High, the model's own", () => "level nobody chose: " + shown());

    check(detail("Thinking") === "High, the model's own" && detail("Working context") === "1M tokens", "missing route details");
    say("status", { state: "routing", model: "one", context: "1M tokens", thinking: "Medium, set for this model", effort: "medium" });
    say("user_message", { message: "demo one xhigh: check it with demo two" });
    choose({ preset: "lane:one", agent_model: "thinking:xhigh" },
      { as_written: true, text: "Thinking: Extra high, as you wrote", before: { preset: "lane:one", agent_model: "" } });
    say("status", { state: "model_named", text: "You named Demo Two. This session uses Demo One.",
      switch_to: { account: "google", model: "two", name: "Demo Two", effort: "low" } });
    say("status", { state: "adding_sources", text: "Adding the sources" });
    say("text_delta", { delta: "Checked." });
    say("status", { state: "sources", text: "Sources: 2 pages, 1 opened, 1 link not opened by Eva",
      pages: [{ url: "https://example.com/a", title: "Page A", opened: true }, { url: "https://example.com/b", opened: false }],
      unseen: ["https://example.org/c"] });
    say("turn_end", { status: "completed" });
    await reopen();
    await wait(() => shown() === "Demo One · Extra high", () => "level as written: " + shown());
    check(detail("Thinking") === "Extra high" && !detail("Working context"), "the previous turn still decides the session details");
    check(line("as_written").textContent === "Thinking: Extra high, as you wrote Undo", "line: " + line("as_written").textContent);
    check(line("model_named").textContent.endsWith("This session uses Demo One. Switch to Demo Two"), "no button for the named model");
    check(line("adding_sources").textContent === "Adding the sources", "no quiet step");
    const sources = $(".work-sources");
    check(!sources.open && sources.previousElementSibling.textContent.includes("Checked."), "the pages are not folded under the answer");
    sources.querySelector("summary").click();
    const rows = [...sources.querySelectorAll("li")].map(li => li.querySelector("a").href + " " + li.textContent);
    check(rows.join("|") === "https://example.com/a Page Aopened|https://example.com/b https://example.com/bfound|https://example.org/c https://example.org/cnot opened by Eva", rows.join("|"));
    check(document.documentElement.scrollWidth <= innerWidth, "the page is too wide");

    press(line("model_named"), "Switch to Demo Two");
    await wait(() => changes.length === 1, "the button did not switch");
    check(changes[0].preset === "lane:two" && changes[0].agent_model === "thinking:low", JSON.stringify(changes[0]));
    await reopen();
    await wait(() => shown() === "Demo Two · Low", () => "after the switch: " + shown());
    check(detail("Thinking") === "Low" && $(".work-session-agent").textContent.includes("Low"), "the drawer and header disagree after a model switch");
    // A delayed route report from a previous choice must not become the next model and level.
    say("status", { state: "routing", model: "two", preset: "lane:two", model_effort: "", effort: "medium",
      thinking: "Medium, set for this model", context: "1M tokens" });
    await reopen();
    check(detail("Thinking") === "Low" && !detail("Working context"), "a late retry replaced the saved choice");
    check(!line("as_written").querySelector("button") && !line("model_named").querySelector("button"), "old buttons stay after another choice");

    choose({ preset: "lane:two", agent_model: "thinking:high" },
      { as_written: true, text: "Thinking: High, as you wrote", before: { preset: "lane:two", agent_model: "thinking:low" } });
    await reopen();
    press([...document.querySelectorAll('[data-note="as_written"]')].at(-1), "Undo");
    await wait(() => changes.length === 2, "Undo did nothing");
    check(changes[1].preset === "lane:two" && changes[1].agent_model === "thinking:low", JSON.stringify(changes[1]));

    const { buildMessageNotices } = await import("/ui/view-chat.js");
    const picks = [];
    const notices = [{ kind: "chat_model:lane:one:xhigh", text: "Thinking: Extra high, as you wrote", before: "lane:one" },
      { kind: "model_named", text: "You named Demo Two. This chat uses Demo One.", switch_to: { account: "google", model: "two", name: "Demo Two" } }];
    const choice = { now: "lane:one:xhigh", undo: before => picks.push(before), pick: ({ chat }) => picks.push(chat.model) };
    const list = buildMessageNotices(notices, { choice });
    document.body.append(list);
    press(list, "Undo");
    press(list, "Switch to Demo Two");
    await wait(() => picks.length === 2, "the buttons in Chat did nothing");
    check(picks.sort().join() === "lane:one,lane:two:low", picks.join());
    check(!buildMessageNotices(notices, {}).querySelector("button"), "an older reply still has buttons");
    check(!buildMessageNotices(notices.slice(0, 1), { choice: { ...choice, now: "lane:two" } }).querySelector("button"), "Undo stays after another choice");
    return "ok";
  } catch (e) {
    return e.message + "\n" + location.href;
  } finally {
    window.fetch = original;
  }
})()
