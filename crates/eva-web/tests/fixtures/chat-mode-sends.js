// In a project the mode alone decides about changes: "Smart" sends project tools and the access, and
// "Plan first" sends no tools. Someone who saved an old way of working sends the same.
(async () => {
  const check = (ok, why) => { if (!ok) throw new Error(innerWidth + "px: " + why); };
  const q = (selector) => document.querySelector(selector);
  const original = window.fetch;
  const posts = [];
  const usual = window.oldMode === "freeform" ? "freeform" : "build";
  window.fetch = async (target, options = {}) => {
    const url = new URL(target.url || target, location.href);
    if (/\/chat\/(routed\/)?stream$/.test(url.pathname)) {
      const body = JSON.parse(options.body);
      posts.push({ mode: body.chat_mode, tools: body.route?.project_tools, access: new Headers(options.headers).get("X-Eva-Project-Access") });
      return Response.json({ error: "Only looked at" }, { status: 409 });
    }
    return original.call(window, target, options);
  };
  const mode = () => boxKit.value("chat-composer-mode");
  const send = async (text) => {
    const before = posts.length;
    q("#chat-input").value = text;
    q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    await boxKit.until(() => !q("#chat-send-btn").disabled, "cannot send: " + q(".chat-composer").innerText);
    q("#chat-send-btn").click();
    await boxKit.until(() => posts.length > before, "nothing was sent: " + q(".chat-composer").innerText);
    await boxKit.until(() => !q("#chat-stop-btn") && q("#main").innerText.includes("Try again"), "the refusal ended nothing");
    return posts.at(-1);
  };
  try {
    await boxKit.until(() => q("#chat-composer-mode:enabled"), "Chat");
    if (window.oldMode) {
      await boxKit.open("chat-plus");
      await boxKit.until(() => boxKit.row("chat-plus", "assistant") && boxKit.row("chat-plus", "notebook"), "missing assistant or notebook");
      boxKit.row("chat-plus", "notebook").click();
      await boxKit.until(() => q("#chat-notebook[open]"), "notebook did not open");
      q("#chat-notebook").close();
    }
    await boxKit.pick("chat-composer-project", "p_notes");
    await boxKit.until(() => boxKit.value("chat-composer-project") === "p_notes", "the project is not used");
    // As far as this computer and the agent allow: Smart is what a project starts with.
    await boxKit.until(() => mode() === "smart", "a project does not start with Smart: " + mode());
    let sent = await send("Make a small file");
    check(sent.mode === usual && sent.tools === true && sent.access === "usual", "Smart that nobody chose sent " + JSON.stringify(sent));
    // Smart stays the usual mode even when a server lists a model in untested_models; a choice stays explicit.
    await boxKit.pick("chat-composer-mode", "smart");
    sent = await send("Make another file");
    check(sent.access === "smart", "the chosen Smart sent " + JSON.stringify(sent));
    const { chatModes, usualMode } = await import("/ui/box-mode.js"), report = { untested_models: ["lane:desk"] };
    check(usualMode(chatModes(""), report, "lane:desk:low") === "smart" && usualMode(chatModes(""), report, "lane:desk-2") === "smart" &&
      usualMode(chatModes("why"), report, "lane:desk") === "strict", "the usual mode is Smart when allowed, else Ask for everything");
    await boxKit.pick("chat-plus", "plan");
    await boxKit.until(() => mode() === "plan", "Plan first is not on");
    sent = await send("Make a plan");
    check(sent.mode === "plan" && !sent.tools, "Plan first sent " + JSON.stringify(sent));
    // The mode is one choice: another one ends the plan.
    await boxKit.pick("chat-composer-mode", "ask");
    await boxKit.until(() => mode() === "ask", "still in the plan");
    sent = await send("Now do it");
    check(["build", usual].includes(sent.mode) && sent.tools === true && sent.access === "ask", "Ask for changes sent " + JSON.stringify(sent));
    return "ok";
  } finally {
    window.fetch = original;
  }
})();
