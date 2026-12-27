// One control for model and effort. Sign-in answers and replies are synthetic.
(async () => {
  const original = window.fetch;
  const $ = (selector) => document.querySelector(selector);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(typeof why === "function" ? why() : why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const models = [
    { id: "demo-large", label: "Demo Large", efforts: ["low", "medium", "high", "xhigh"], default_effort: "medium" },
    { id: "demo-small", label: "Demo Small", efforts: ["low"], default_effort: "low" },
  ];
  const agents = [["harness", "Eva Native"], ["codex", "Codex CLI"]].map(([id, label]) => ({
    id, label, kind: id === "codex" ? "cli" : "native", available: true, ready: true, supports_chat: true,
    sign_in: id === "codex" ? "not_checked" : "", login_preset: id === "codex" ? "codex-login" : null,
  }));
  const messages = [];
  const checks = [], posts = [];
  let signedIn = false, loads = 0, slow = null;
  const codex = menuKit.account("host:codex", "ChatGPT plan", ["codex", "Codex CLI"], [
    menuKit.row("", "Codex CLI default", { engine: "codex" }),
    ...models.map(m => menuKit.row(m.id, m.label, { engine: "codex", model: m.id }, { efforts: m.efforts, default_effort: m.default_effort })),
  ], { can_refresh: true, state: "not_checked" });
  const menu = { accounts: [codex] };
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href);
    const method = options.method || "GET";
    if (url.pathname === "/api/settings/harness") return Response.json({ chat_engine: "harness", available_agents: agents });
    const listed = menuKit.answer(menu, url, options);
    if (listed) {
      if (method === "GET") await slow;
      return listed;
    }
    if (url.pathname === "/api/local/model-connections") {
      loads++;
      return Response.json({ vendor_profiles: [], model_connections: [], catalog: [],
        agent_sign_in: { codex: { sign_in: "not_checked", checked_at: 0, models: [] } } });
    }
    if (url.pathname === "/api/local/agent-profiles" && method === "POST") {
      const body = JSON.parse(options.body);
      checks.push(body);
      signedIn = body.recheck === true;
      Object.assign(codex, signedIn ? { state: "ready", detail: "" } : { state: "sign_in", detail: "Not signed in on this computer." });
      return Response.json({ sign_in: signedIn ? "signed_in" : "signed_out", checked_at: 1700000000, models });
    }
    if (url.pathname.endsWith("/chat/routed/stream")) {
      const body = JSON.parse(options.body);
      posts.push(body);
      if (body.check_sign_in) return Response.json({ code: "sign_in_required", agent: "codex", account: false,
        error: "Codex CLI is not signed in on this computer." }, { status: 409 });
      if (body.replace_from) messages.length = 0;
      messages.push({ id: 1, sender: "user", content: body.message, turn_id: "t1", turn_outcome: "done", route_engine: "codex" });
      const reply = { id: 2, sender: "assistant", content: "Sent it", turn_id: "t1" };
      messages.push(reply);
      return new Response("event: started\ndata: " + JSON.stringify({ turn_id: "t1", message_id: 1 }) +
        "\n\nevent: activity\ndata: " + JSON.stringify({ turn_id: "t1", running: true }) +
        "\n\nevent: reply\ndata: " + JSON.stringify({ reply }) + "\n\n", { headers: { "Content-Type": "text/event-stream" } });
    }
    if (url.pathname.endsWith("/threads") && method === "GET") return Response.json({ threads: [] });
    if (url.pathname.endsWith("/messages") && method === "GET") return Response.json({ messages });
    return original.call(window, target, options);
  };
  const picker = "chat-model-picker";
  const note = () => menuKit.menu(picker).querySelector(".model-menu-note");
  try {
    location.hash = "#/";
    await wait(() => boxKit.agent(), "Chat");
    $("#refresh-btn").click();
    await wait(() => loads && boxKit.agent() === "harness", "agent list");
    check(!checks.length, "a page load checked a sign-in");
    await boxKit.use("codex");
    await wait(() => checks.length === 1, "picking the agent did not check it");
    check(checks[0].action === "host" && checks[0].agent === "codex" && !checks[0].recheck, "wrong check");

    await menuKit.open(picker);
    await wait(() => note()?.textContent.includes("Not signed in"), "signed-out agent called signed in");
    check(note().querySelector("a").getAttribute("href") === "#/terminal?preset=codex-login", "wrong sign-in link");
    const large = menuKit.find(picker, "Demo Large");
    check(large.title === "demo-large" && !menuKit.menu(picker).textContent.includes("demo-large"), "raw id shown as text");
    await menuKit.pick(picker, "Demo Large");
    await wait(() => menuKit.shown(picker) === "Demo Large · Medium", "model and its own level not shown: " + menuKit.shown(picker));
    // The menu is read again each time it opens. This answer comes after the choice below, and is older.
    let arrive;
    slow = new Promise(resolve => { arrive = resolve; });
    const names = await menuKit.levels(picker, "Demo Large");
    slow = null;
    check(names.join() === "Low,Medium,High,Extra high", "levels the model does not have: " + names);
    const help = menuKit.sideItems(picker).map(item => item.textContent);
    check(help[1].includes("Balanced") && help[1].includes("default") && help[3].includes("For hard problems"), "effort help missing: " + help);
    await menuKit.level(picker, "Demo Large", "Extra high");
    await wait(() => menuKit.shown(picker) === "Demo Large · Extra high", "effort not shown");
    arrive();
    await new Promise(resolve => setTimeout(resolve, 100));
    const { menuView } = await import("/ui/model-store.js");
    check(menuView().accounts[0].models.find(m => m.id === "demo-large").effort === "xhigh", "an older answer took the level back");
    check(checks.length === 1, "opening a known list checked again");
    await menuKit.open(picker);
    $("#chat-input").focus();
    check(!menuKit.menu(picker), "the model list stays open over the chat after the keyboard left it");

    // A choice here counts for this chat, and the menu says so. The side menu has the default beside it.
    await menuKit.levels(picker, "Demo Small");
    const side = () => menuKit.menu(picker).querySelector(".model-menu-side");
    check($("#" + picker + "-search").placeholder === "Model for this chat", "it does not say what a choice counts for");
    side().querySelector('[data-side="default"]').click();
    await wait(() => menu.asked?.at(-1)?.action === "default", "the default was not saved");
    check(menu.asked.at(-1).place === "chat" && menu.asked.at(-1).model === "demo-small", "wrong default: " + JSON.stringify(menu.asked.at(-1)));
    check(menuKit.shown(picker) === "Demo Large · Extra high", "a new default changed the open chat");
    $("#" + picker).click();

    // Each model keeps its own level. One with fewer levels never gets a level it lacks.
    await menuKit.pick(picker, "Demo Small");
    await wait(() => menuKit.shown(picker) === "Demo Small · Low", "kept a level the model lacks: " + menuKit.shown(picker));
    await menuKit.pick(picker, "Demo Large");
    await wait(() => menuKit.shown(picker) === "Demo Large · Extra high", () => "forgot the level of the model: " + menuKit.shown(picker));
    await menuKit.level(picker, "Demo Large", "High");
    await wait(() => menuKit.shown(picker) === "Demo Large · High", "High not chosen");

    const draft = "Keep this while I sign in";
    const input = $("#chat-input");
    input.value = draft;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => !$("#chat-send-btn").disabled, "the draft cannot be sent");
    $("#chat-send-btn").click();
    await wait(() => $("#chat-sign-in"), "missing Sign in button after " + posts.length + " requests: " + $("#chat-composer-form").innerText);
    check(posts.length === 1 && posts[0].chat_model === "demo-large:high" && posts[0].check_sign_in === true, "wrong first request");
    check($("#chat-input").value === draft && !$(".chat-thread")?.textContent.includes(draft), "the draft was not kept");
    check($("#chat-sign-in").getAttribute("href") === "#/terminal?preset=codex-login", "Sign in goes to the wrong place");

    await menuKit.open(picker);
    [...note().querySelectorAll("button")].find(b => b.textContent === "Check again").click();
    await wait(() => menu.asked?.some(body => body.action === "refresh" && body.account === "host:codex"), "Check again asked nobody");
    $("#" + picker).click();
    check(!menuKit.menu(picker), "list stayed open");

    $("#chat-send-anyway").click();
    await wait(() => $(".chat-thread")?.textContent.includes("Sent it"), "Send anyway did not send");
    check(posts.length === 2 && !posts[1].check_sign_in && posts[1].chat_model === "demo-large:high" && posts[1].message === draft,
      "Send anyway changed the message");

    // Regenerate leaves the draft alone, so Send anyway must repeat the question itself.
    const again = () => [...document.querySelectorAll(".chat-msg-actions button")].find(b => b.textContent === "Regenerate");
    await wait(again, "no Regenerate");
    again().click();
    await wait(() => $("#chat-send-anyway"), "Regenerate did not offer Send anyway");
    check(posts.length === 3 && posts[2].check_sign_in && posts[2].replace_from === 1, "wrong Regenerate request");
    $("#chat-send-anyway").click();
    await wait(() => posts.length === 4 && again(), "Regenerate was not sent");
    check(!posts[3].check_sign_in && posts[3].replace_from === 1 && posts[3].message === draft, "Send anyway lost the question");
    return "ok";
  } catch (e) {
    return e.message;
  } finally {
    window.fetch = original;
  }
})();
