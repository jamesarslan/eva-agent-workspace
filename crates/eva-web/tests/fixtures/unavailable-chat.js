// Local, synthetic history. Never send a message or invoke an agent.
(async () => {
  const original = window.fetch;
  const el = (id) => document.getElementById(id);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why + " " + agent + " reads " + reads +
        " selected " + (engine()?.value || "missing") + ", account " + (el("chat-model-connection")?.value === api.id));
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const engine = () => el("chat-composer-engine");
  const send = () => el("chat-send-btn");
  const api = { id:"shared:studio", label:"Studio", ready:true, chat_agents:["omp","pi"] };
  const thread = { id:"th-main", title:"General" };
  const base = "/api/dots/eva";
  let agent, info, shimOnly, reads = 0, posts = 0, revision = 0;
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href);
    if (url.origin !== location.origin || (options.method || "GET") !== "GET") {
      posts++;
      return Response.json({}, {status:409});
    }
    if (url.pathname === "/api/settings/harness") {
      reads++;
      return Response.json({chat_engine:"harness", available_agents:[
        {id:"harness", kind:"native", available:true, ready:true, supports_chat:true},
        ...(info ? [{id:agent, kind:"cli", label:"Test agent", ready:true, ...info}] : []),
      ]});
    }
    if (url.pathname === "/api/local/model-connections") {
      return Response.json({vendor_profiles:[], model_connections:[api],
        ...(shimOnly ? {connection_support:{omp:{supported:false,detail:"Use the standalone omp.exe."}}} : {})});
    }
    if (url.pathname === base + "/threads") return Response.json({threads:[thread]});
    if (url.pathname === base + "/messages") return Response.json({messages:!url.searchParams.get("thread_id") ? [] : [
      {id: revision + 1, sender:"user", content:"Earlier question", route_engine:agent, route_profile:api.id},
      {id: revision + 2, sender:"assistant", content:"Original answer " + revision},
    ]});
    return original.call(window, target, options);
  };
  try {
    for (const [selected, facts, usable, shim] of [
      ["omp", {available:false, supports_chat:true}, false],
      ["omp", {available:true, supports_chat:true}, false, true],
      ["omp", {available:true, supports_chat:true}, true],
      ["pi", {available:true, supports_chat:false}, false],
      ["pi", null, false],
      ["pi", {available:true, supports_chat:true}, true],
    ]) {
      agent = selected;
      info = facts;
      shimOnly = shim;
      revision += 10;
      thread.id = "th-" + revision;
      const before = reads;
      // Enter a page that refreshes installed agents before reopening Chat.
      location.hash = "#/first-steps";
      await wait(() => reads > before, "refresh agent availability");
      location.hash = "#/";
      await wait(() => engine()?.value === selected &&
        el("chat-model-connection")?.value === api.id &&
        document.querySelector(".chat-thread")?.textContent.includes("Original answer " + revision), "lost the saved route");
      const text = el("chat-input");
      text.value = "Continue the example";
      text.dispatchEvent(new Event("input", {bubbles:true}));
      const option = engine().selectedOptions[0];
      if (shimOnly) {
        check(!option.disabled && send().disabled && el("chat-model-connection").selectedOptions[0].disabled,
          "the Windows launcher cannot serve a pinned API account");
        check(document.body.innerText.includes("standalone omp.exe"), "missing standalone guidance");
      } else {
        check(option.disabled === !usable && send().disabled === !usable, "incorrect availability for " + agent);
      }
      if (!usable) {
        if (!shimOnly) check(option.textContent.includes("unavailable"), "agent looks ready");
        text.form.requestSubmit();
        await new Promise(resolve => requestAnimationFrame(resolve));
        check(!posts && text.value && !el("chat-handoff")?.open, "posted or silently rerouted a disabled draft");
      }
      text.value = "";
      text.dispatchEvent(new Event("input", {bubbles:true}));
      location.hash = "#/settings";
      await wait(() => el("settings-guide-open"), "return to settings");
    }
    check(!posts, "unexpected request");
    return "ok";
  } catch (e) {
    return e.message;
  } finally {
    window.fetch = original;
  }
})();
