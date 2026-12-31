// A chat that never named a model, such as one from Telegram or from before the model was chosen,
// goes on with the model of its agent and says so in the message box. Without one it says which model
// is first in the owner's order, also when new chats start with an account.
(async () => {
  const original = window.fetch;
  const $ = (selector) => document.querySelector(selector);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = menuKit.until;
  const lane = (id, name, category = "cloud") => ({ id: "lane:" + id, kind: "lane", engine: "harness", selector: "lane:" + id, model: id, model_label: name,
    provider_label: name, category, ready: true, can_use_in_chat: true, thinking_levels: ["low", "high"], default_thinking: "" });
  const row = (id, name) => menuKit.row(id, name, { engine: "harness", model: "lane:" + id }, { efforts: ["low", "high"] });
  const account = (id, label, provider, model, local, category) => ({ id: "shared:" + id, label, provider, model, category, local,
    keyless: local, reasoning_effort: "auto", thinking_levels: [], chat_agents: ["harness", "omp", "pi"], ready: true, shared: true,
    billing: provider + " · " + model });
  const accounts = [
    account("studio", "Studio", "OpenRouter", "demo/writer", false, "federated_api"),
    account("remote", "LAN Box", "OpenAI-compatible", "demo-lan", false, "cloud"),
    account("here", "This PC", "OpenAI-compatible", "demo-local", true, "local"),
  ];
  const codexProfile = { id: "vp_" + "1".repeat(32), agent: "codex", label: "Everyday", existing: true,
    installed: true, ready: true, state: "ready", in_use: false, chat_allowed: true, billing: "ChatGPT account" };
  const ompItem = (selector, provider, label, levels = []) => ({ id: "omp:" + selector, kind: "omp_model", category: "subscription",
    engine: "omp", provider, provider_label: provider, model: selector, model_label: label, selector, ready: true,
    can_use_in_chat: true, thinking_levels: levels, default_thinking: "" });
  const saved = (a, name) => menuKit.account(a.id, a.label, ["harness", "Eva Native"],
    [menuKit.row(a.model, name, { engine: "harness", profile: a.id })], a.local ? { local: true, kind: "local" } : {});
  const menu = { accounts: [
    menuKit.account("box", "Box", ["harness", "Eva Native"], [row("cloud", "Demo Cloud"), row("desk", "Demo Desk")]),
    menuKit.account("local", "This computer", ["harness", "Eva Native"], [row("here", "Demo Here")], { local: true, kind: "local" }),
    saved(accounts[0], "Demo Writer"), saved(accounts[1], "Demo LAN"), saved(accounts[2], "Demo Local"),
    menuKit.account("omp:openai", "OpenAI in OMP", ["omp", "OMP"], [menuKit.row("openai/gpt-5", "GPT-5", { engine: "omp", model: "openai/gpt-5" }, { efforts: ["medium", "high"] })]),
    menuKit.account("omp:anthropic", "Anthropic in OMP", ["omp", "OMP"], [menuKit.row("anthropic/claude-sonnet-4", "Claude Sonnet 4", { engine: "omp", model: "anthropic/claude-sonnet-4" })]),
  ] };
  const chats = { telegram: { route_engine: null, route_model: null }, before: { route_engine: "harness", route_model: null },
    named: { route_engine: "harness", route_model: "lane:cloud" }, open: { route_engine: "harness", route_model: null } };
  const customMessages = {
    routine: [{ id: 10, thread_id: "routine", sender: "assistant", model_used: "demo/writer", content: "Morning brief.",
      route_engine: "harness", route_profile: "shared:studio" }],
    "routine-old": [{ id: 20, thread_id: "routine-old", sender: "assistant", model_used: "demo-local", content: "Earlier brief." }],
    "hosted-chat": [
      { id: 30, thread_id: "hosted-chat", sender: "user", content: "Question", route_engine: "codex", route_profile: codexProfile.id },
      { id: 31, thread_id: "hosted-chat", sender: "assistant", content: "Codex answer." },
    ],
    "omp-chat": [
      { id: 40, thread_id: "omp-chat", sender: "user", content: "Draft", route_engine: "omp", route_model: "openai/gpt-5:medium" },
      { id: 41, thread_id: "omp-chat", sender: "assistant", content: "Draft answer." },
    ],
  };
  let first = "cloud", chatDefault = { engine: "harness", preset: "lane:cloud" }, nativeDefault = true, defaultHarnesses = null, accountReads = 0, messageReads = 0, threadReads = 0;
  const none = { engine: "", profile: "", model: "", effort: "" };
  const own = { revision: 3, custom: false, archived: false, options: { color: "#9085f8", avatar: "orbit", style: "default", project: "",
    model: { ...none, engine: "harness", model: "lane:desk" }, worker_model: none, fallbacks: [], screen: "off", machine: "", tools: null, full_projects: [] } };
  const posts = [], routing = [];
  let hosted = false;
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href), get = (options.method || "GET") === "GET";
    if (hosted && get && url.pathname === "/api/asking-off") {
      return Response.json({ chat_mode_here: false, asking_off: false, offered: false });
    }
    const listed = menuKit.answer(menu, url, options);
    if (listed) return listed;
    if (["/api/agents", "/api/overview"].includes(url.pathname) && get) {
      const all = await (await original.call(window, target, options)).json();
      all.agent_settings = { eva: own };
      return Response.json(all);
    }
    if (url.pathname === "/api/local/model-connections") {
      accountReads++;
      return Response.json({
        vendor_profiles: [codexProfile],
        model_connections: accounts,
        catalog: [
          lane("cloud", "Demo Cloud"), lane("desk", "Demo Desk"), lane("here", "Demo Here", "local"),
          ompItem("openai/gpt-5", "openai", "GPT-5", ["medium", "high"]),
          ompItem("anthropic/claude-sonnet-4", "anthropic", "Claude Sonnet 4"),
        ],
        native_default_configured: nativeDefault,
        ...(defaultHarnesses ? { default_harnesses: defaultHarnesses } : {}),
        native_first: first,
        active_summary: { chat: chatDefault },
      });
    }
    if (url.pathname === "/api/local/other-evas" && get) {
      if (url.searchParams.get("mine") === "agent-model") {
        return new Promise((_, stop) => options.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError"))));
      }
      const ids = [...Object.keys(chats), ...Object.keys(customMessages)];
      return Response.json({ version: 1, computers: [], ask_again_seconds: 180, here: {
        mark: "agent-model", more: 0, asks: [], archived: false, used: {},
        rows: ids.map(id => ({ kind: "chat", agent: "eva", id, title: id, project: "", updated: "2026-12-04T07:00:00Z", said: "2026-12-04T07:00:00Z", state: "idle" })),
      } });
    }
    if (url.pathname === "/api/dots/eva/threads" && get) {
      threadReads++;
      const ids = [...Object.keys(chats), ...Object.keys(customMessages)];
      return Response.json({ threads: ids.map(id => ({ id, dot_id: "eva", title: id, created_at: "2026-12-04T07:00:00Z", updated_at: "2026-12-04T07:00:00Z" })) });
    }
    if (url.pathname === "/api/dots/eva/messages" && get) {
      messageReads++;
      const id = url.searchParams.get("thread_id");
      if (customMessages[id]) return Response.json({ messages: customMessages[id] });
      return Response.json({ messages: [{ id: 1, thread_id: id, sender: "user", content: "Hello", ...chats[id] },
        { id: 2, thread_id: id, sender: "assistant", content: "Answer in " + id }] });
    }
    if (url.pathname.startsWith("/api/dots/eva/chat/")) {
      routing.push(new Headers(options.headers).get("X-Eva-Agent-Routing"));
      posts.push(JSON.parse(options.body));
      return Response.json({ error: "That is all for this check." }, { status: 409 });
    }
    return original.call(window, target, options);
  };
  const shown = () => menuKit.shown("chat-model-picker");
  try {
    (await import("/ui/other-evas.js")).forgetMine();
    const chat = id => $('#one-list .chat-thread-item[data-key="chat eva ' + id + '"]');
    const openChat = async id => {
      if (document.body.dataset.rail === "away") {
        $("#chat-threads-btn").click();
        await wait(() => document.body.dataset.rail === "over", "the list of chats");
      }
      await wait(() => chat(id), "the chat " + id + " in the list");
      chat(id).click();
    };
    location.hash = "#/";
    own.options.fallbacks = [{ ...none, engine: "harness", model: "lane:cloud" }];
    await wait(() => $("#chat-input"), "Chat");
    $("#refresh-btn").click();
    await wait(() => chat("telegram") && chat("named"), "the chats");
    for (const [id, name, model] of [["telegram", "Demo Desk", "lane:desk"], ["before", "Demo Desk", "lane:desk"], ["named", "Demo Cloud", "lane:cloud"]]) {
      hosted = id === "before";
      await openChat(id);
      await wait(() => $(".chat-thread")?.textContent.includes("Answer in " + id), "the chat " + id);
      await wait(() => shown().startsWith(name), () => id + " shows " + shown());
      if (hosted) await wait(() => boxKit.text("chat-composer-mode") === "Extra checks", "hosted Chat");
      const input = $("#chat-input"), before = posts.length;
      input.value = "Go on";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await wait(() => !$("#chat-send-btn").disabled, "cannot send in " + id);
      $("#chat-send-btn").click();
      // A chat that was never sent from a page asks once before its history goes to a model.
      if (id === "telegram") {
        await wait(() => $("#chat-handoff-send"), "no question about the history");
        $("#chat-handoff-send").click();
      }
      await wait(() => posts.length > before, "nothing was sent in " + id);
      check(posts.at(-1).chat_model === model, id + " asked " + posts.at(-1).chat_model);
      if (id === "telegram") check(routing.at(-1) === "reviewed", "local agent lost its backups");
      if (hosted) check(!routing.at(-1), "hosted Chat requested desktop-only routing");
    }
    own.options.fallbacks = [];
    own.options.model = none;
    first = "desk";
    chatDefault = { engine: "harness", account_id: "shared:demo", preset: "lane:demo" };
    $("#refresh-btn").click();
    await openChat("open");
    await wait(() => $(".chat-thread")?.textContent.includes("Answer in open"), "the open chat");
    await wait(() => shown().startsWith("Desk"), () => "the first of the order is Desk, and the box says " + shown());

    const sendLabel = () => $("#chat-send-btn")?.getAttribute("aria-label");
    const type = (text) => {
      const input = $("#chat-input");
      input.value = text;
      input.dispatchEvent(new Event("input", { bubbles: true }));
    };
    const sendDirect = async (text, why) => {
      type(text);
      await wait(() => !$("#chat-send-btn").disabled && sendLabel() === "Send", () => why + " asked: " + sendLabel());
      const before = posts.length, mBefore = messageReads, tBefore = threadReads;
      $("#chat-send-btn").click();
      await wait(() => posts.length > before && messageReads > mBefore && threadReads > tBefore &&
        !$("#chat-stop-btn") && $("#chat-send-btn") && !$("#chat-model-picker")?.disabled, why + " did not send");
      check(!$("#chat-handoff[open]"), why + " opened handoff dialog");
      return posts.at(-1);
    };

    // A routine's chat keeps the account that wrote its answer and needs no review to continue there.
    await openChat("routine");
    await wait(() => $(".chat-thread")?.textContent.includes("Morning brief."), "routine chat");
    await wait(() => shown().startsWith("Demo Writer"), () => "routine shows " + shown());
    check(!$("#chat-model-hint")?.textContent.includes("Review"), "routine showed review hint");
    let sent = await sendDirect("Tell me more", "routine on same account");
    check(sent.route.profile_id === "shared:studio" && sent.route.confirm_history === false,
      "routine route: " + JSON.stringify(sent.route));

    // Switching that routine's chat to a server on another address still asks for review.
    await menuKit.pick("chat-model-picker", "Demo LAN");
    type("Move to LAN");
    await wait(() => !$("#chat-send-btn").disabled && sendLabel() === "Review switch", () => "LAN server should ask: " + sendLabel());
    check($("#chat-model-hint")?.textContent.includes("Review"), "missing review hint for LAN server");
    const beforeLan = posts.length;
    $("#chat-send-btn").click();
    await wait(() => $("#chat-handoff[open]"), "no handoff dialog for LAN server");
    check(posts.length === beforeLan, "LAN server sent before review");
    $("#chat-handoff .chat-handoff-actions button:not(.primary)").click();
    await wait(() => !$("#chat-handoff[open]"), "handoff dialog stayed open");

    // Switching the same chat to a local server on this computer needs no review.
    await menuKit.pick("chat-model-picker", "Demo Local");
    await wait(() => shown().startsWith("Demo Local") && sendLabel() === "Send", () => "local server asked: " + sendLabel());
    check(!$("#chat-switch-note"), "local server showed switch note");
    sent = await sendDirect("Stay local", "local server");
    check(sent.route.profile_id === "shared:here" && sent.route.confirm_history === true,
      "local server route: " + JSON.stringify(sent.route));

    // Switching a hosted vendor chat to a local file lane on this computer needs no review.
    await openChat("hosted-chat");
    await wait(() => $(".chat-thread")?.textContent.includes("Codex answer."), "hosted chat");
    await menuKit.pick("chat-model-picker", "Demo Here");
    await wait(() => shown().startsWith("Demo Here") && sendLabel() === "Send", () => "local lane asked: " + sendLabel());
    check(!$("#chat-switch-note"), "local lane showed switch note");
    sent = await sendDirect("Continue locally", "local lane");
    check(sent.chat_model === "lane:here" && sent.route.confirm_history === true,
      "local lane post: " + JSON.stringify(sent));

    // Changing only the effort on the same hosted OMP model is not a switch; another hosted model still asks.
    await openChat("omp-chat");
    await wait(() => $(".chat-thread")?.textContent.includes("Draft answer."), "omp chat");
    await menuKit.level("chat-model-picker", "GPT-5", "High");
    sent = await sendDirect("Try harder", "same OMP model");
    check(sent.chat_model === "openai/gpt-5:high", "same OMP model post: " + JSON.stringify(sent));
    await menuKit.pick("chat-model-picker", "Claude Sonnet 4");
    await wait(() => sendLabel() === "Review switch", () => "other hosted OMP model did not ask: " + sendLabel());

    // Even an older unstamped routine chat needs no review when the default is a local model on this computer.
    nativeDefault = false;
    defaultHarnesses = { eva: { connection_id: "shared:here" } };
    const readsBefore = accountReads;
    $("#refresh-btn").click();
    await wait(() => accountReads > readsBefore, "reloaded local default");
    await openChat("routine-old");
    await wait(() => $(".chat-thread")?.textContent.includes("Earlier brief."), "old routine chat");
    sent = await sendDirect("Explain", "old routine on local default");
    check(sent.route.profile_id === "shared:here" && sent.route.confirm_history === true,
      "old routine on local default: " + JSON.stringify(sent));

    // A model nearby with one outside behind it is not near: Eva names the other one and asks first.
    const refused = async (why, name) => {
      const note = "If this model does not answer, " + name + " reads this chat and answers.";
      await wait(() => $("#chat-switch-note")?.textContent === note, () => why + " says " + $("#chat-switch-note")?.textContent);
      type("Go near");
      await wait(() => !$("#chat-send-btn").disabled && sendLabel() === "Review switch", () => why + ": " + sendLabel());
      await asks(why, name);
    };
    const asks = async (why, name) => {
      const before = posts.length;
      $("#chat-send-btn").click();
      await wait(() => $("#chat-handoff[open]"), why + " did not ask");
      check($("#chat-handoff-note").textContent.includes("If it does not answer, " + name + " reads them instead."), $("#chat-handoff-note").textContent);
      check(posts.length === before, why + " was sent before the question");
      $("#chat-handoff .chat-handoff-actions button:not(.primary)").click();
      await wait(() => !$("#chat-handoff"), "the question stayed open");
    };
    const settings = async (model, fallbacks) => {
      Object.assign(own.options, { model, fallbacks });
      own.revision++;
      const reads = accountReads;
      $("#refresh-btn").click();
      await wait(() => accountReads > reads, "new settings of the agent");
    };
    const model = id => ({ ...none, engine: "harness", model: "lane:" + id });
    await settings(model("here"), [model("cloud")]);
    await openChat("hosted-chat");
    await wait(() => $(".chat-thread")?.textContent.includes("Codex answer."), "hosted chat again");
    await menuKit.pick("chat-model-picker", "Demo Here");
    await refused("a backup of the agent", "Demo Cloud");

    // The main model stays local, but its worker can receive files. The warning
    // follows the agent's reviewed route and disappears when it is paused.
    own.options.worker_model = model("cloud");
    own.options.offer_worker = true;
    await settings(model("here"), []);
    const workerNote = "Eva may send independent tasks and the files they need to cloud.";
    await wait(() => $("#chat-switch-note")?.textContent === workerNote && sendLabel() === "Review switch",
      () => "outside worker says " + $("#chat-switch-note")?.textContent + " / " + sendLabel());
    $("#chat-send-btn").click();
    await wait(() => $("#chat-handoff[open]"), "no review for outside worker");
    check($("#chat-handoff-note").textContent.includes(workerNote), "worker missing from history review");
    $("#chat-handoff .chat-handoff-actions button:not(.primary)").click();
    await wait(() => !$("#chat-handoff"), "history review stayed open");
    await boxKit.pick("chat-plus", "backups");
    await wait(() => !$("#chat-switch-note") && sendLabel() === "Send", "paused worker still shown");
    await boxKit.pick("chat-plus", "backups");
    await wait(() => $("#chat-switch-note")?.textContent === workerNote, "worker not restored");
    own.options.offer_worker = false;
    await settings(model("here"), []);
    await wait(() => !$("#chat-switch-note") && sendLabel() === "Send", "worker offered without opt-in");
    own.options.worker_model = none;

    // Another window lets an outside model take over after this page read the menu.
    await settings(none, []);
    await menuKit.pick("chat-model-picker", "Demo Local");
    type("Go near");
    await wait(() => !$("#chat-send-btn").disabled && sendLabel() === "Send" && !$("#chat-switch-note"), () => "nothing takes over: " + sendLabel());
    menu.next = { can: true, on: true, first: "shared:here", undecided: false, changed: true,
      models: [{ id: "cloud", account: "box", row: "cloud", name: "Demo Cloud", model: "cloud", label: "Box", on: true, ready: true }] };
    await asks("a page with an old menu", "Demo Cloud");
    await refused("a model that takes over", "Demo Cloud");
    return "ok";
  } catch (e) {
    return e.message + "\n" + location.href;
  } finally {
    window.fetch = original;
  }
})()
