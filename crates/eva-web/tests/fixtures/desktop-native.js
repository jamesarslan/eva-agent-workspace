// Real composer, synthetic desktop and model. A replay in ordinary chat or
// a response from another account cannot offer desktop actions.
(async () => {
  const q = sel => document.querySelector(sel);
  const check = (v, msg) => { if (!v) throw new Error(msg); };
  const wait = async (probe, label) => {
    const until = performance.now() + 4000;
    while (!probe()) {
      if (performance.now() > until) throw new Error(label);
      await new Promise(resolve => setTimeout(resolve, 16));
    }
  };
  const choose = (sel, value) => {
    q(sel).value = value;
    q(sel).dispatchEvent(new Event("change", { bubbles: true }));
  };
  const enter = value => {
    const input = q("#chat-input");
    input.value = value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    q("#chat-send-btn").click();
  };
  const active = name => [...document.querySelectorAll("#desktop-review button")].find(b => b.textContent === name);
  const showing = text => wait(() => q("#desktop-review")?.textContent.includes(text), text);
  const escape = () => q("#desktop-review").dispatchEvent(new Event("cancel", { cancelable: true }));
  const fit = () => {
    for (const host of [document.documentElement, q("#desktop-review"), q("#desktop-review .dialog-body")]) {
      check(host.scrollWidth <= host.clientWidth + 1, "review overflow");
    }
  };
  const real = window.fetch;
  const seed = await real("/api/preview/shared-model", { method:"POST", body:"{}" }).then(r => r.json());
  const account = seed.model_connections[0].id;
  const turns = [], choices = [], unexpected = [];
  let release, supported = false, foreign = false;
  const proposal = { action: "count_windows", app: "Calculator" };
  const id = "b".repeat(32);
  window.fetch = async (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (path.endsWith("/messages") && turns.length === 0 && innerWidth <= 320) {
      await new Promise(resolve => setTimeout(resolve, 600));
    }
    if ((opts.method || "GET") === "GET" || path.endsWith("/threads")) return real(url, opts);
    const headers = new Headers(opts.headers);
    const body = JSON.parse(opts.body);
    const local = headers.get("X-Eva-Local-Desktop") === "review" && opts.redirect === "error";
    if (path === "/api/local/plugins/desktop" && local) {
      if (body.action === "status") return Response.json({ ok:true, model_review:supported,
        setup:{ platform:"macos", installed:true, node:true, npm:true } });
      if (body.action === "respond") {
        choices.push(body);
        release();
        return Response.json({ ok:true });
      }
    }
    if (path.endsWith("/chat/routed/stream")) {
      turns.push({ body, local, guarded:headers.has("X-Eva-Latest-Message-Id") });
      const reply = { reply: { sender:"assistant", content:"/desktop front Calendar", turn_outcome:"done" } };
      return new Response(new ReadableStream({
        start(controller) {
          const emit = (event, data) => controller.enqueue(new TextEncoder().encode(
            "event: " + event + "\ndata: " + JSON.stringify(data) + "\n\n"));
          release = () => { emit("reply", reply); controller.close(); };
          const event = { request_id:id, proposal, model:"studio-local", profile:foreign ? "another" : account };
          emit("desktop_request", event);
          emit("desktop_request", event);
          if (!local || foreign) release();
        },
      }), { headers:{ "Content-Type":"text/event-stream" } });
    }
    unexpected.push(path);
    return Response.json({}, { status: 405 });
  };
  const question = "How many windows does Calculator have?";
  const ask = "/desktop ask " + question;
  const settled = n => wait(() => turns.length === n && q("#chat-send-btn") && !q("#chat-input")?.readOnly &&
    !q("#desktop-review") && q("#chat-input")?.value === "", "missing reply " + n);
  try {
    location.hash = "#/chat";
    const engine = "#chat-composer-engine", accountPicker = "#chat-model-connection";
    await wait(() => q(engine) && q(accountPicker), "composer");
    choose(engine, "harness");
    await wait(() => [...q(accountPicker).options].some(o => o.value === account), "saved account");
    choose(accountPicker, account);
    choose("#chat-composer-mode", "plan");
    enter(ask);
    await showing("Choose Eva Native");
    escape();
    choose("#chat-composer-mode", "chat");
    enter(ask);
    await showing("Set up Computer Use");
    escape();
    supported = true;
    enter(ask);
    await showing("Ask Eva Native once?");
    fit();
    check(document.activeElement.textContent === "Cancel", "opt-in defaulted to sending");
    escape();
    check(!turns.length && !choices.length && q("#chat-input").value === ask, "unexpected model call or draft loss");
    for (const approve of [false, true]) {
      enter(ask);
      await showing("Ask Eva Native once?");
      active("Ask model").click();
      await showing("Count windows · Calculator");
      fit();
      check(document.activeElement.textContent === "Decline", "request defaulted to approval");
      check(q("#desktop-review").textContent.includes("studio-local") && q("#desktop-review").textContent.includes("Eva Native"),
        "missing model destination");
      check(choices.length === turns.length - 1, "acted before approval");
      const offered = turns.at(-1);
      check(offered.local && offered.guarded && offered.body.message === question &&
        offered.body.route.profile_id === account && offered.body.chat_mode === "chat", "lost the pinned route");
      if (approve) active("Request approval").click();
      else escape();
      await settled(approve ? 2 : 1);
      const answer = choices.at(-1);
      check(answer.request_id === id && answer.approve === approve && answer.proposal.app === proposal.app &&
        answer.proposal.action === proposal.action, "approval for a different request");
    }
    enter("An ordinary question");
    await settled(3);
    check(!turns.at(-1).local && choices.length === 2, "another turn inherited desktop access");
    foreign = true;
    enter(ask);
    await showing("Ask Eva Native once?");
    active("Ask model").click();
    await settled(4);
    check(choices.length === 2 && !unexpected.length, "wrong account or unexpected request");
    foreign = false;
    enter(ask);
    await showing("Ask Eva Native once?");
    active("Ask model").click();
    await showing("Count windows · Calculator");
    location.hash = "#/settings";
    await wait(() => !q("#desktop-review") && choices.length === 3, "review stayed active after leaving Chat");
    check(choices[2].approve === false, "leaving Chat approved an action");
    check(![sessionStorage, localStorage].some(s => JSON.stringify(s).includes(id)), "saved a desktop decision");
    return [];
  } catch (error) {
    return [String(error.message), unexpected.join(", "), "turns " + turns.length, "reviews " + choices.length];
  } finally { window.fetch = real; }
})()
