// The model of an open chat does not answer. One press gives the question to what new chats start
// with, also when that changed only after the failure. Accounts and answers are made up.
(async () => {
  const original = window.fetch;
  const $ = (selector) => document.querySelector(selector);
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const refused = "The model server rejected access. Check this connection in Models.";
  const connection = (id, label, model) => ({ id: "shared:" + id, label, provider: "OpenRouter", model, reasoning_effort: "auto", thinking_levels: [],
    chat_agents: ["harness"], ready: true, shared: true, billing: "OpenRouter" });
  const connections = [connection("one", "Studio", "demo/coder"), connection("two", "Team", "demo/writer")];
  const saved = (id, account, model, name) => menuKit.account("shared:" + id, account, ["harness", "Eva Native"],
    [menuKit.row(model, name, { engine: "harness", profile: "shared:" + id })]);
  const menu = { accounts: [saved("one", "Studio", "demo/coder", "Demo Coder"), saved("two", "Team", "demo/writer", "Demo Writer")] };
  const start = (n) => {
    const account = menu.accounts[n], row = account.models[0];
    menu.current = { chat: { account: account.id, model: row.id, effort: "", route: row.route } };
    menu.next = { can: true, on: false, undecided: false, first: account.id, changed: false, models: [] };
  };
  start(0);
  const broken = new Set(["shared:one"]);
  const messages = [{ id: 1, sender: "user", content: "Name one bird", turn_id: "t0", turn_outcome: "failed", route_engine: "harness",
    route_profile: "shared:one", notices: [{ kind: "model_error", text: refused }] }];
  const posts = [], started = [], removed = [];
  const liveThreads = () => [{ id: "th-open", title: "Birds" }, ...started.filter(t => !removed.includes(t.id))];
  const listMark = () => liveThreads().map(t => t.id).join(",");
  let listWaiters = [];
  const wakeList = () => listWaiters.splice(0).forEach(go => go());
  let lost = false;
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href);
    const method = options.method || "GET";
    if (url.pathname === "/api/local/model-menu" && method === "POST") {
      const body = JSON.parse(options.body);
      if (body.action === "default") start(menu.accounts.findIndex(a => a.id === body.account));
      if (body.action === "next") Object.assign(menu.next, { on: body.on, undecided: false });
    }
    const listed = menuKit.answer(menu, url, options);
    if (listed) return listed;
    if (url.pathname === "/api/local/model-connections") {
      return Response.json({ vendor_profiles: [], model_connections: connections, catalog: [], native_default_configured: true });
    }
    if (url.pathname.endsWith("/chat/routed/stream")) {
      const body = JSON.parse(options.body);
      posts.push(body);
      if (lost) throw new TypeError("Failed to fetch");
      if (broken.has(body.route.profile_id)) return Response.json({ code: "chat_route", error: refused }, { status: 409 });
      if (body.replace_from) messages.splice(messages.findIndex(m => m.id === body.replace_from));
      const turn = "t" + posts.length, id = posts.length * 2 + 10;
      messages.push({ id, sender: "user", content: body.message, turn_id: turn, turn_outcome: "done", route_engine: "harness", route_profile: body.route.profile_id });
      const reply = { id: id + 1, sender: "assistant", content: "Answer " + posts.length, turn_id: turn, model_used: "demo/writer" };
      messages.push(reply);
      return new Response("event: activity\ndata: " + JSON.stringify({ turn_id: turn, running: true }) +
        "\n\nevent: reply\ndata: " + JSON.stringify({ reply }) + "\n\n", { headers: { "Content-Type": "text/event-stream" } });
    }
    if (url.pathname === "/api/local/other-evas" && method === "GET") {
      if (url.searchParams.get("mine") === listMark()) {
        await new Promise((go, stop) => {
          listWaiters.push(go);
          options.signal?.addEventListener("abort", () => stop(new DOMException("", "AbortError")));
        });
      }
      const rows = liveThreads().map((t, i) => ({
        kind: "chat", agent: "eva", id: t.id, title: t.title, project: "",
        updated: "2026-12-04T07:0" + i + ":00Z", said: "2026-12-04T07:0" + i + ":00Z", state: "idle",
      }));
      return Response.json({ version: 1, computers: [], ask_again_seconds: 180,
        here: { mark: listMark(), rows, more: 0, asks: [], archived: false, used: {} } });
    }
    if (url.pathname.endsWith("/threads") && method === "GET") return Response.json({ threads: liveThreads() });
    if (url.pathname.endsWith("/threads") && method === "POST") {
      const thread = { id: "th-new-" + (started.length + 1), title: JSON.parse(options.body).title };
      started.push(thread);
      wakeList();
      return Response.json({ thread });
    }
    const [, id] = /\/threads\/(th-new-\d)$/.exec(url.pathname) || [];
    if (id && method === "DELETE") return removed.push(id), wakeList(), Response.json({ ok: true });
    if (url.pathname.endsWith("/messages") && method === "GET") return Response.json({ messages: url.pathname.includes("/th-new-") ? [] : messages });
    return original.call(window, target, options);
  };
  const offer = (where) => [...document.querySelectorAll(where + " [data-answer-default]")].find(b => b.offsetWidth);
  const text = () => $("#main-content").innerText;
  const type = (words) => {
    $("#chat-input").value = words;
    $("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
  };
  const again = async () => {
    location.hash = "#/models";
    await menuKit.until(() => $("#models-default-chat"), "Models");
    location.hash = "#/";
    await menuKit.until(() => $("#chat-composer-form"), "Chat");
    $("#refresh-btn").click();
  };
  try {
    (await import("/ui/other-evas.js")).forgetMine();
    location.hash = "#/";
    await menuKit.until(() => text().includes(refused), "the failed question is not shown");
    await menuKit.until(() => menuKit.shown("chat-model-picker").includes("Demo Coder"), () => "wrong model: " + menuKit.shown("chat-model-picker"));
    check(!offer("body"), "it offers the model that just failed");

    // The person changes the default because of it. The open chat offers the new one.
    location.hash = "#/models";
    await menuKit.pick("models-default-chat", "Demo Writer");
    await menuKit.until(() => $("#models-default-chat").textContent.includes("Demo Writer"), "the default did not change");
    location.hash = "#/";
    await menuKit.until(() => offer(".chat-turn-status")?.textContent === "Answer with Demo Writer", () => "the open chat offers nothing: " + text());
    check(document.documentElement.scrollWidth <= innerWidth + 1, "the button is wider than the page");
    offer(".chat-turn-status").click();
    await menuKit.until(() => text().includes("Answer 1"), () => "not answered after one press: " + text());
    check(!$("#chat-handoff"), "one press asked a second time");
    check(text().includes("Eva · Demo Writer"), "the answer has another name for the model than the menu: " + text());
    check(posts.length === 1 && posts[0].route.profile_id === "shared:two" && posts[0].message === "Name one bird" && posts[0].replace_from === 1,
      "wrong request: " + JSON.stringify(posts));
    check(!text().includes(refused) && menuKit.shown("chat-model-picker").includes("Demo Writer"), "the chat did not move to the model that answered");

    // The same when Eva refuses the message before it is saved. The draft goes once, to the default.
    await menuKit.pick("chat-model-picker", "Demo Coder");
    type("Name one tree");
    await menuKit.until(() => !$("#chat-send-btn").disabled, "the draft cannot be sent");
    $("#chat-send-btn").click();
    await menuKit.until(() => $("#chat-handoff-send"), "a chat moved to another account without a question");
    $("#chat-handoff-send").click();
    await menuKit.until(() => offer(".chat-send-issue"), () => "the refused draft has no way on: " + $("#chat-composer-form").innerText);
    check($("#chat-input").value === "Name one tree", "the draft is gone");
    offer(".chat-send-issue").click();
    await menuKit.until(() => text().includes("Answer 3"), "the draft was not answered");
    check(posts.at(-1).route.profile_id === "shared:two" && posts.at(-1).message === "Name one tree" && $("#chat-input").value === "", "wrong draft: " + JSON.stringify(posts.at(-1)));

    // An account that Eva knows to be unusable offers it before anything is sent.
    connections[0].ready = false;
    connections[0].detail = "The key of this account is missing.";
    await menuKit.pick("chat-model-picker", "Demo Coder");
    await again();
    await menuKit.until(() => offer("#chat-composer-form"), () => "a blocked chat has no way on: " + $("#chat-composer-form").innerText);
    offer("#chat-composer-form").click();
    await menuKit.until(() => menuKit.shown("chat-model-picker").includes("Demo Writer") && !offer("body"), "the chat did not take the default");
    check(posts.length === 3, "an empty message was sent");
    type("Name one fish");
    await menuKit.until(() => !$("#chat-send-btn").disabled && $("#chat-send-btn").offsetWidth, "the next message cannot be sent");
    $("#chat-send-btn").click();
    await menuKit.until(() => text().includes("Answer 4"), () => "it asks a second time: " + document.body.innerText.slice(-400));
    check(!$("#chat-handoff") && posts.at(-1).route.profile_id === "shared:two", "the next message went elsewhere");

    // A failed question and an unusable account offer the default once, beside the question.
    messages.push({ id: 90, sender: "user", content: "Name one star", turn_id: "t9", turn_outcome: "failed", route_engine: "harness",
      route_profile: "shared:one", notices: [{ kind: "model_error", text: refused }] });
    await again();
    await menuKit.until(() => offer(".chat-turn-status"), () => "the failed question offers nothing: " + text());
    check([...document.querySelectorAll("[data-answer-default]")].filter(b => b.offsetWidth).length === 1, "the same button stands there twice");

    // A default that was made in the chat asks there who answers for it, and says what the press did.
    Object.assign(menu.next, { undecided: true, models: [{ id: "neon", name: "Demo Neon", on: true, ready: true }] });
    const current = { asks: true, account: menu.current.chat.account, model: menu.current.chat.model };
    messages.push({ id: 91, sender: "assistant", content: "Done", turn_id: "t10", notices: [
      { kind: "default_model", text: "New chats start with Demo Coder.", data: { ...current, account: "shared:one" } },
      { kind: "default_model", text: "New chats start with Demo Writer.", data: current },
    ] });
    await again();
    await menuKit.until(() => $("[data-takeover-yes]")?.textContent === "Let Demo Neon take over", () => "the chat does not ask: " + text());
    check(document.querySelectorAll("[data-takeover-yes]").length === 1, "an older default offers to change this one");
    $("[data-takeover-yes]").click();
    await menuKit.until(() => !$("[data-takeover-yes]") && text().includes("If it does not answer, Demo Neon takes over."), () => "the chat does not say what the press did: " + text());
    await again();
    await menuKit.until(() => text().includes("New chats start with Demo Writer."), "the line about the default is gone");
    await menuKit.until(() => text().includes("If it does not answer, Demo Neon takes over."), "the saved fallback disappeared after refresh");
    check(text().split("If it does not answer, Demo Neon takes over.").length === 2, "another account shows the saved fallback");
    check(!text().includes("nothing takes over yet"), "the saved line denies what the press did: " + text());

    // Nothing was sent, so no empty chat stays in the list. The draft does, and goes on with one press.
    connections[0].ready = true;
    await again();
    const listed = (title) => [...document.querySelectorAll("#one-list .chat-thread-row")].some(row => row.dataset.chatTitle === title);
    const ask = async (words) => {
      if (document.body.dataset.rail === "away") {
        $("#chat-threads-btn").click();
        await menuKit.until(() => document.body.dataset.rail === "over", "the list of chats");
      }
      $(".chat-new-btn").click();
      await menuKit.until(() => !text().includes("Name one star"), "no new chat");
      await menuKit.pick("chat-model-picker", "Demo Coder");
      type(words);
      await menuKit.until(() => !$("#chat-send-btn").disabled && $("#chat-send-btn").offsetWidth, "the new chat cannot be sent");
      $("#chat-send-btn").click();
    };
    await ask("Name one cloud");
    await menuKit.until(() => offer(".chat-send-issue"), () => "a new chat has no way on: " + $("#chat-composer-form").innerText);
    await menuKit.until(() => !listed("Name one cloud"), () => "an empty chat stays behind: " + removed);
    check(started.length === 1 && removed.join() === "th-new-1", "an empty chat stays behind: " + removed);
    check($("#chat-input").value === "Name one cloud", "the draft of the new chat is gone");
    offer(".chat-send-issue").click();
    await menuKit.until(() => text().includes("Answer " + posts.length) && listed("Name one cloud"), () => "the new chat was not answered: " + text());
    check(posts.at(-1).thread_id === "th-new-2" && removed.length === 1, "the answered chat is gone: " + removed);

    // When nobody knows whether the message arrived, its chat stays.
    lost = true;
    await ask("Name one river");
    await menuKit.until(() => started.length === 3 && posts.at(-1).message === "Name one river" && !$("#chat-stop-btn")?.offsetWidth, "the message was not sent");
    await new Promise(resolve => setTimeout(resolve, 300));
    await menuKit.until(() => listed("Name one river"), "a chat that may hold the message was removed");
    check(removed.length === 1, "a chat that may hold the message was removed");
    return "ok";
  } catch (error) {
    return error.stack || String(error);
  } finally { window.fetch = original; }
})()
