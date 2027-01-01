// Saved API accounts in the model menu of Chat. Accounts and replies are synthetic.
(async () => {
  const original = window.fetch;
  const $ = (selector) => document.querySelector(selector);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const account = (id, label, provider, model, effort, levels) => ({ id: "shared:" + id, label, provider, model,
    reasoning_effort: effort, thinking_levels: levels, chat_agents: ["harness", "omp", "pi"], ready: true, shared: true,
    billing: provider + " · " + model });
  const accounts = [
    account("one", "Studio router", "OpenRouter", "openrouter/auto", "max", ["low", "medium", "high", "xhigh", "max"]),
    account("two", "OpenRouter", "OpenRouter", "openrouter/auto", "auto", ["low", "medium", "high", "xhigh", "max"]),
    account("three", "Own server", "OpenAI-compatible", "demo-local", "high", []),
    { ...account("four", "Desk server", "OpenAI-compatible", "demo-desk", "auto", ["low", "medium", "high", "default"]), default_thinking: "medium" },
    { ...account("alternate", "Review", "OpenRouter", "demo/review", "auto", ["low", "high"]),
      account_id: "one", account_label: "Studio router" },
  ];
  const lane = { id: "lane:box", kind: "lane", engine: "harness", selector: "lane:box", model: "demo-box", model_label: "Demo box",
    provider_label: "Box", category: "local", ready: true, can_use_in_chat: true, thinking_levels: [], default_thinking: "high" };
  const catalog = [lane, ...accounts.map(a => ({ id: a.id, kind: "shared_provider", engine: "harness", connection_id: a.id, selector: a.id,
    model: a.model + (a.reasoning_effort === "auto" ? "" : ":" + a.reasoning_effort), model_label: a.label, provider_label: a.provider,
    ready: true, can_use_in_chat: true, thinking_levels: a.thinking_levels }))];
  const saved = (a, name) => menuKit.account(a.id, a.label, ["harness", "Eva Native"], [menuKit.row(a.model, name, { engine: "harness", profile: a.id },
    { efforts: a.thinking_levels, default_effort: a.default_thinking ?? (a.reasoning_effort === "auto" ? "" : a.reasoning_effort) })]);
  const menu = { accounts: [
    menuKit.account("lane:box", "Box", ["harness", "Eva Native"], [menuKit.row("demo-box", "Demo Box", { engine: "harness", model: "lane:box" }, { default_effort: "high" })]),
    saved(accounts[0], "Auto"), saved(accounts[1], "Auto"), saved(accounts[2], "Demo Local"), saved(accounts[3], "Demo Desk"),
  ] };
  // Two menu rows under the same sign-in send different profile IDs. Their catalog
  // labels can still name the account's old main model after a change.
  menu.accounts[1].models.push(menuKit.row("demo/review", "Review", { engine: "harness", profile: "shared:alternate" },
    { efforts: ["low", "high"] }));
  menu.accounts[1].on = menu.accounts[1].total = 2;
  for (const entry of catalog.filter(c => c.provider_label === "OpenRouter")) entry.model_label = "OpenRouter · demo/old";
  const messages = [], posts = [], threads = [];
  let loads = 0;
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href);
    const method = options.method || "GET";
    const listed = menuKit.answer(menu, url, options);
    if (listed) return listed;
    if (url.pathname === "/api/local/model-connections") {
      loads++;
      return Response.json({ vendor_profiles: [], model_connections: accounts, catalog, native_default_configured: true });
    }
    if (url.pathname.endsWith("/chat/routed/stream")) {
      const body = JSON.parse(options.body);
      if (body.thread_id && !threads.length) threads.push({ id: body.thread_id, dot_id: "eva", title: "Test" });
      posts.push(body);
      const turn = "t" + posts.length;
      messages.push({ id: posts.length * 2 - 1, sender: "user", content: body.message, turn_id: turn, turn_outcome: "done",
        route_engine: "harness", route_profile: body.route.profile_id, route_model: body.chat_model || null });
      const reply = { id: posts.length * 2, sender: "assistant", content: "Reply " + posts.length, turn_id: turn,
        model_used: accounts.find(a => a.id === body.route.profile_id)?.model };
      messages.push(reply);
      return new Response("event: activity\ndata: " + JSON.stringify({ turn_id: turn, running: true }) +
        "\n\nevent: reply\ndata: " + JSON.stringify({ reply }) + "\n\n", { headers: { "Content-Type": "text/event-stream" } });
    }
    if (url.pathname.endsWith("/threads") && method === "GET") return Response.json({ threads });
    if (url.pathname.endsWith("/messages") && method === "GET") return Response.json({ messages: threads.length && !url.searchParams.get("thread_id") ? [] : messages });
    return original.call(window, target, options);
  };
  const picker = "chat-model-picker";
  const shown = () => menuKit.shown(picker);
  const noLevels = async (name, account) => {
    check(!(await menuKit.levels(picker, name, account)).length &&
      menuKit.menu(picker).textContent.includes("no levels to choose"), "offered a level Eva does not know for " + name);
    $("#" + picker).click();
  };
  const send = async (message, moved, remember = "") => {
    const input = $("#chat-input");
    input.value = message;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => !$("#chat-send-btn").disabled, "cannot send " + message);
    const before = posts.length;
    $("#chat-send-btn").click();
    if (moved) {
      await wait(() => $("#chat-handoff-send"), "no question about another account");
      if (remember) {
        const label = $("#chat-handoff strong")?.textContent;
        check(label === remember, "wrong handoff destination: " + label);
        $("#chat-handoff-always").click();
      }
      $("#chat-handoff-send").click();
    }
    await wait(() => $(".chat-thread")?.textContent.includes("Reply " + (before + 1)), "no answer to " + message);
    return posts.at(-1);
  };
  try {
    location.hash = "#/";
    await wait(() => boxKit.agent(), "Chat");
    $("#refresh-btn").click();
    await wait(() => loads && $("#chat-model-picker"), "the accounts");

    // A lane from the settings file shows the effort it sends, although Chat cannot change it.
    await wait(() => shown() === "Demo Box · High", "the lane effort is missing: " + shown());
    await noLevels("Demo Box");
    await menuKit.open(picker);
    const groups = [...menuKit.menu(picker).querySelectorAll(".model-group-name")].map(n => n.textContent);
    check(groups.join() === "Box,Studio router,OpenRouter,Own server,Desk server", "accounts look the same: " + groups);
    check(menuKit.rows(picker).filter(r => menuKit.name(r) === "Auto").length === 2, "one account hides the model of the other");

    // The saved effort of an account is marked and can be changed for the next messages.
    await menuKit.pick(picker, "Auto", "shared:one");
    await wait(() => shown() === "Auto · Max", "wrong account: " + shown());
    await menuKit.open(picker);
    const ticked = menuKit.rows(picker).filter(r => r.getAttribute("aria-selected") === "true");
    check(ticked.length === 1 && ticked[0].dataset.account === "shared:one", "the selected account is not the only ticked row");
    await menuKit.levels(picker, "Auto", "shared:one");
    check(menuKit.sideItems(picker).at(-1).textContent.includes("default"), "the saved effort is not marked");
    $("#" + picker).click();
    check(!(await send("First")).chat_model, "sent an effort nobody chose");
    await menuKit.level(picker, "Auto", "Low", "shared:one");
    await wait(() => shown() === "Auto · Low", "the effort did not change");
    check(!/max/i.test($(".model-connection-hint")?.textContent || ""), "another line still names the saved effort");
    const post = await send("Second");
    check(post.chat_model === "thinking:low" && post.route.profile_id === "shared:one" && !post.route.confirm_history,
      "wrong request: " + JSON.stringify(post));
    check(shown() === "Auto · Low", "forgot the effort");

    // Another account starts from its own effort.
    await menuKit.pick(picker, "Auto", "shared:two");
    await wait(() => shown() === "Auto", "the last effort moved to another account: " + shown());
    await menuKit.pick(picker, "Demo Local");
    await wait(() => shown() === "Demo Local · High", "wrong saved effort: " + shown());
    await noLevels("Demo Local");

    // A server that says which levels it takes: Eva's own choice shows, and the model's own can be chosen.
    await menuKit.pick(picker, "Demo Desk");
    await wait(() => shown() === "Demo Desk · Medium", "the level Eva asks for is missing: " + shown());
    const levels = await menuKit.levels(picker, "Demo Desk");
    check(levels.includes("High") && !levels.includes("Max"), "wrong levels for a local server: " + levels);
    await menuKit.level(picker, "Demo Desk", "Model’s own");
    await wait(() => shown() === "Demo Desk · Model’s own", "the model's own level was not chosen: " + shown());
    check((await send("Third", true)).chat_model === "thinking:default", "the model's own level was not sent");
    // A one-time review applies to the actual model, even if its profile ID survives an edit.
    await menuKit.pick(picker, "Auto", "shared:two");
    $("#chat-send-btn").click();
    await wait(() => $("#chat-handoff[open]"), "no review before switching accounts");
    $("#chat-handoff-send").click();
    await wait(() => $("#chat-switch-note"), "review was not remembered");
    check($("#chat-switch-note").textContent.endsWith("Eva Native · OpenRouter · openrouter/auto."), "duplicate provider");
    accounts[1].model = "demo/revised";
    const before = loads;
    $("#refresh-btn").click();
    await wait(() => loads > before && $("#chat-send-btn")?.getAttribute("aria-label") === "Review switch",
      "an old review still applies to a changed model");
    check(!$("#chat-switch-note"), "old model notice remained");
    const recipient = "Eva Native · Studio router · OpenRouter · ";
    await menuKit.pick(picker, "Review", "shared:one");
    const reviewed = await send("Review once", true, recipient + "demo/review");
    check(reviewed.route.profile_id === "shared:alternate" && !reviewed.chat_model, "handoff and request disagree");
    const checkNotice = model => {
      const notice = $("#chat-switch-note")?.textContent;
      check(notice === "Your next message and this chat’s history go to " + recipient + model + ".", "wrong privacy notice: " + notice);
    };
    await menuKit.pick(picker, "Auto", "shared:one");
    checkNotice("openrouter/auto");
    check((await send("Use the main model")).route.profile_id === "shared:one", "wrong main model");
    await menuKit.level(picker, "Review", "High", "shared:one");
    checkNotice("demo/review");
    const sibling = await send("Use the other model");
    check(sibling.route.profile_id === "shared:alternate" && sibling.chat_model === "thinking:high", "wrong model or effort");
    check(!$("#chat-switch-note"), "notice remained after switching");
    const consistent = () => shown() === "Review · High" &&
      [...document.querySelectorAll(".is-assistant .chat-msg-label")].at(-1)?.textContent.endsWith(" · Review");
    await wait(consistent, "answer and selected model disagree");
    location.hash = "#/settings";
    await wait(() => $("#settings-guide-open"), "leave chat");
    location.hash = "#/chat/eva/" + (threads[0]?.id || "__default__");
    await wait(consistent, "model and effort not restored");
    await menuKit.level(picker, "Review", "Low", "shared:one");
    await wait(() => shown() === "Review · Low", "could not change effort");
    const lower = await send("Change effort only");
    check(lower.route.profile_id === "shared:alternate" && lower.chat_model === "thinking:low", "effort switched models");
    await menuKit.pick(picker, "Auto", "shared:one");
    checkNotice("openrouter/auto");
    check((await send("Back to main")).route.profile_id === "shared:one", "could not switch back");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "overflow");
    return "ok";
  } catch (e) {
    return e.message;
  } finally {
    window.fetch = original;
  }
})();
