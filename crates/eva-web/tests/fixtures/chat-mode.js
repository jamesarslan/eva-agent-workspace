// The mode in Chat is one word in the message box. It goes with every message, it stays with its
// own chat, and "Allow everything" chosen before the first message moves to the new chat.
(async () => {
  const q = sel => document.querySelector(sel);
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const until = performance.now() + 8000;
    while (!probe()) {
      check(performance.now() < until, why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    return probe();
  };
  const prior = window.fetch;
  const sent = [], asked = [], chosen = [];
  let answerMode;
  let hosted = false;
  window.fetch = async (path, opts = {}) => {
    const url = new URL(path, location.href), body = opts.body && typeof opts.body === "string" ? JSON.parse(opts.body) : null;
    check(url.origin === location.origin, "external request");
    if (/\/chat(\/routed)?\/stream$/.test(url.pathname)) sent.push(new Headers(opts.headers).get("X-Eva-Project-Access"));
    if (url.pathname === "/api/asking-off" && opts.method === "POST") asked.push(body);
    if (hosted && url.pathname === "/api/asking-off" && opts.method === "GET") {
      if (hosted === "owner") return Response.json({ chat_mode_here:false, hosted_full:true, asking_off:false,
        offered:true, confirmed:false, boxes:[], warning:"Review this chat", allowed:[], allowed_count:0 });
      return Response.json({ chat_mode_here:false, asking_off:true, offered:false, confirmed:true, allowed:[], allowed_count:0 });
    }
    if (url.pathname === "/api/chat-mode") {
      chosen.push(body);
      if (answerMode) return answerMode();
    }
    return prior(path, opts);
  };
  const ID = "chat-composer-mode";
  const mode = () => q("#" + ID);
  const send = async text => {
    const before = sent.length;
    q("#chat-input").value = text;
    q("#chat-input").dispatchEvent(new Event("input", { bubbles:true }));
    (await wait(() => q("#chat-send-btn:enabled"), "Send")).click();
    await wait(() => sent.length > before && q("#chat-send-btn") && !q("#chat-streaming-msg"), "the answer");
  };
  const shows = word => wait(() => boxKit.text(ID) === word, "the mode " + word + ", not " + boxKit.text(ID));
  const openRail = async () => {
    if (document.body.dataset.rail === "away") {
      q("#chat-threads-btn").click();
      await wait(() => document.body.dataset.rail === "over", "the list");
    }
  };
  try {
    location.hash = "#/";
    await wait(() => q('#one-list [data-chat-title="General"] .chat-thread-item[aria-current="true"]'), "the saved chat");
    await shows("Smart");
    check(mode().closest(".box-row"), "not in the message box");
    await boxKit.open(ID);
    await wait(() => boxKit.row(ID, "everything"), "four modes");
    check(boxKit.entries(ID).join() === "plan,strict,ask,edits,smart,everything", "modes: " + boxKit.entries(ID));
    await boxKit.pick(ID, "ask");
    await shows("Ask for changes");
    check(chosen.at(-1).mode === "ask" && chosen.at(-1).thread_id === "th-main", "Eva does not hear the choice: " + JSON.stringify(chosen));
    const saved = () => [localStorage.getItem("eva.mode.last"), localStorage.getItem("eva.chat.modes")].join();
    const before = saved();
    let reply;
    answerMode = () => new Promise(resolve => { reply = resolve; });
    await boxKit.pick(ID, "edits");
    check(reply && boxKit.value(ID) === "ask" && saved() === before, "unconfirmed access was shown or remembered");
    check(q("#chat-send-btn")?.disabled, "the previous mode could still be sent during a change");
    reply(Response.json({ code: "not_the_owner_here", error: "Only the owner here can change this." }, { status: 403 }));
    await wait(() => mode()?.title.includes("Only the owner here"), "refusal on the mode button");
    check(boxKit.value(ID) === "ask" && saved() === before, "refused access was shown or remembered");

    await boxKit.pick("chat-plus", "plan");
    await shows("Plan first");
    answerMode = () => { throw new TypeError("disconnected"); };
    await boxKit.pick(ID, "smart");
    await wait(() => mode()?.title.includes("Could not reach Eva"), "connection error");
    check(boxKit.value(ID) === "plan" && saved() === before, "failed change left the plan");
    await boxKit.pick(ID, "ask");
    await shows("Ask for changes");
    answerMode = null;
    await send("Look at the folder.");
    check(sent.at(-1) === "ask", "the mode did not go with the message: " + sent);

    // A new chat takes the last chosen mode. What is allowed before the first message goes with it.
    answerMode = () => new Promise(resolve => { reply = resolve; });
    await boxKit.pick(ID, "edits");
    await openRail();
    q("#nav-new").click();
    await wait(() => document.body.dataset.rail !== "over" && !q('#one-list .chat-thread-item[aria-current="true"]') && q("#chat-input"), "a new chat");
    reply(Response.json({ mode: "edits" }));
    await new Promise(resolve => setTimeout(resolve, 0));
    check(saved() === before, "a late reply changed the mode of a different chat");
    await shows("Ask for changes");
    await boxKit.pick(ID, "everything");
    (await wait(() => q('#allow-all-dialog input[data-box="deletes"]'), "the warning")).click();
    check(!mode().classList.contains("is-warning") && !asked.length, "on before the yes");
    q("#allow-all-confirm").click();
    await shows("Allow everything");
    check(mode().classList.contains("is-warning") && !asked.length, "a chat that does not exist yet was saved");
    await send("Hello there.");
    await shows("Allow everything");
    check(asked.length === 1 && asked[0].thread_id && asked[0].in_my_name === false && asked[0].deletes === true && asked[0].understood === true, "not saved for the new chat: " + JSON.stringify(asked));
    check(!q("#allow-all-dialog") && !/asking is off/i.test(document.body.innerText), "a second question or a box");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "overflow");
    // The other chat kept its own mode.
    await openRail();
    q('#one-list [data-chat-title="General"] .chat-thread-item').click();
    await wait(() => document.body.dataset.rail !== "over", "the list closed");
    await shows("Ask for changes");
    const kept = saved();
    hosted = true;
    await boxKit.open(ID);
    await shows("Extra checks");
    await boxKit.close(ID);
    await boxKit.open(ID);
    check(boxKit.entries(ID).join() === "plan,ask,work,turn-off", "hosted modes: " + boxKit.entries(ID));
    check(boxKit.row(ID, "ask")?.textContent.includes("similar reads"), "hosted checks and read choice");
    await boxKit.close(ID);
    await send("Read this page.");
    check(sent.at(-1) === "ask" && saved() === kept, "remote access replaced the selected local mode");
    hosted = "owner";
    await boxKit.open(ID);
    await wait(() => boxKit.row(ID, "everything"), "signed owner choice");
    await boxKit.pick(ID, "everything");
    await wait(() => q("#allow-all-confirm"), "review before granting");
    q("#allow-all-dialog").close();
    check(asked.length === 1, "closing the warning granted access");
    return "ok";
  } finally {
    window.fetch = prior;
  }
})()
