// A mode belongs to one chat or one Work session. Older browsers saved a cross-session choice.
// "Allow everything" does not carry over by itself, and its two boxes start off.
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
  const openRail = async () => {
    if (document.body.dataset.rail === "away") {
      q("#chat-threads-btn").click();
      await wait(() => document.body.dataset.rail === "over", "the list");
    }
  };
  const newChat = async () => {
    await openRail();
    q("#nav-new").click();
    await wait(() => document.body.dataset.rail !== "over" && !q('#one-list .chat-thread-item[aria-current="true"]') && q("#chat-input"), "a new chat");
  };
  const prior = window.fetch;
  const sent = [];
  let safeLevel = false;
  window.fetch = async (path, opts = {}) => {
    const url = new URL(path, location.href);
    check(url.origin === location.origin, "external request");
    if (/\/chat(\/routed)?\/stream$/.test(url.pathname)) sent.push(new Headers(opts.headers).get("X-Eva-Project-Access"));
    const res = await prior(path, opts);
    if (url.pathname === "/api/local/work-level" && (opts.method || "GET") === "GET" && safeLevel) {
      const data = await res.json();
      return Response.json({ ...data, level: "safe" });
    }
    if (url.pathname === "/api/local/work-sessions" && (opts.method || "GET") === "GET") {
      const data = await res.json();
      const demo = (data.projects || []).find(p => p.id === "p_demo");
      if (demo) demo.last_profile = null;
      const older = data.projects?.find(p => p.id === "p_web");
      if (older) older.last_profile = { harness: "omp", preset: "fast", trust_mode: "turbo" };
      return Response.json(data);
    }
    if (url.pathname === "/api/local/presets" && (opts.method || "GET") === "GET") {
      const data = await res.json();
      data.native_work_tools = true;
      data.trust_modes.push({ id: "turbo", label: "Allow everything", allowed: true, default: true });
      data.work_default = { harness: "eva", preset: "lane:demo", model_connection: "", agent_model: "" };
      if (!data.presets.some(p => p.harness === "eva" && p.name === "lane:demo")) {
        data.presets.push({ id: "eva:lane:demo", source: "eva_lane", name: "lane:demo", harness: "eva", label: "Demo", ready: true });
      }
      return Response.json(data);
    }
    return res;
  };
  const ID = "chat-composer-mode";
  const shows = val => wait(() => boxKit.value(ID) === val, "mode " + val + ", got " + boxKit.value(ID));
  try {
    localStorage.setItem("eva.mode.last", "ask");
    location.hash = "#/";
    await wait(() => q("#chat-input") && q("#" + ID), "Chat");
    await newChat();
    await shows("smart");
    await boxKit.pick(ID, "edits");
    await shows("edits");

    // Starting over discards a selection made in an empty draft.
    await newChat();
    await shows("smart");
    await boxKit.pick(ID, "edits");
    await shows("edits");
    q("#chat-input").value = "Hello in edits";
    q("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    (await wait(() => q("#chat-send-btn:enabled"), "Send")).click();
    await wait(() => sent.length === 1 && q("#chat-send-btn") && !q("#chat-streaming-msg"), "answer");
    check(sent[0] === "edits", "sent mode: " + sent[0]);
    await shows("edits");

    // After sending, neither New chat nor a fresh Work launch inherits the choice.
    await newChat();
    await shows("smart");
    location.hash = "#/work";
    (await wait(() => q('[data-work-launcher="p_demo"]'), "Work launcher")).click();
    await wait(() => q('dialog[open] [data-launcher-submit]:enabled'), "trust radios");
    check(q('input[data-trust="experienced_engineer"]').checked, "Work inherited another chat’s mode");
    q('input[data-trust="strict"]').click();
    check(localStorage.getItem("eva.mode.last") === "ask", "a launcher choice changed the browser’s old preference");
    q('dialog[open] .work-dialog-actions button[type="button"]').click();
    await wait(() => !q("dialog[open]"), "dialog closed");

    // An older host can still list Turbo and return it in a saved profile.
    const older = await wait(() => q('[data-work-start="p_web"]'), "older project");
    check(older.textContent === "Choose access", "a legacy full-access profile offered an immediate start");
    older.click();
    await wait(() => q('dialog[open] [data-launcher-submit]:enabled'), "review old access");
    check(!q("#work-trust-turbo") && !q("#work-launch-everything").checked && q("#work-trust-strict").checked,
      "legacy full access was restored without review");
    q('dialog[open] .work-dialog-actions button[type="button"]').click();
    await wait(() => !q("dialog[open]"), "review closed");

    // "Allow everything" starts with its two boxes OFF and does not carry over to the next new chat.
    location.hash = "#/";
    await wait(() => q("#chat-input") && q("#" + ID), "back in Chat");
    await newChat();
    await shows("smart");
    await boxKit.pick(ID, "everything");
    const boxes = await wait(() => {
      const list = [...document.querySelectorAll('#allow-all-dialog input[data-box]')];
      return list.length === 2 ? list : null;
    }, "Allow everything dialog boxes");
    check(boxes.every(b => !b.checked), "Still ask before boxes should start OFF");
    q("#allow-all-confirm").click();
    await shows("everything");
    await newChat();
    await shows("smart");

    // The computer’s Safe level still limits a new chat to Ask for everything.
    safeLevel = true;
    q("#refresh-btn").click();
    await shows("strict");
    return "ok";
  } finally {
    window.fetch = prior;
  }
})()
