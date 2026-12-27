// All model and account choices are synthetic. No messages leave the page.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const profile = { id:"vp_" + "a".repeat(32), agent:"codex", label:"Everyday", installed:true,
    ready:true, state:"ready", chat_allowed:true, preferred:true };
  const api = { id:"shared:studio", ready:true, label:"Studio", chat_agents:["harness","omp"] };
  const dots = ["eva","scout","forge","dispatch","sentinel"].map(id => ({ id, name:id, role:"", enabled:true }));
  const agents = ["harness","classic","omp","codex","pi"].map(id => ({
    id, label:id, available:id !== "pi", ready:id !== "pi", supports_chat:true,
  }));
  let settings = 0, accounts = 0, writes = 0, failAccounts = false;
  window.fetch = async (target, options = {}) => {
    const url = new URL(target, location.href);
    if (url.origin !== location.origin || (options.method || "GET") !== "GET") {
      writes++;
      return Response.json({}, {status:409});
    }
    if (url.pathname === "/api/settings/harness") {
      settings++;
      return Response.json({chat_engine:"harness", available_agents:agents,
        assistant_engines:{ scout:"classic", forge:"omp", dispatch:"codex", sentinel:"pi" }});
    }
    if (url.pathname === "/api/overview" || url.pathname === "/api/agents") return Response.json({dots, agent_settings:{}, machines:[]});
    if (url.pathname === "/api/local/model-connections") {
      accounts++;
      if (failAccounts) return Response.json({}, {status:503});
      return Response.json({
        vendor_profiles:[profile], model_connections:[api],
        default_harnesses:{eva:{connection_id:api.id}, omp:{connection_id:api.id}},
      });
    }
    if (url.pathname.endsWith("/threads")) return Response.json({threads:[]});
    if (url.pathname.endsWith("/messages")) return Response.json({messages:[]});
    return original.call(window, target, options);
  };
  const { agent: engine, account } = boxKit;
  const assistant = async id => {
    location.hash = "#/agents";
    const button = await wait(() => $(`.agent-card[data-agent="${id}"] button.primary`), "missing assistant " + id);
    const before = accounts;
    button.click();
    await wait(() => location.hash === "#/" && accounts > before &&
      $(".chat-empty-title")?.textContent.includes(id) && engine() && $("#chat-input") &&
      !/Checking|Loading/.test($(".model-connection-hint")?.textContent || ""), "changing assistant " + id);
  };
  try {
    location.hash = "#/first-steps";
    await wait(() => settings, "settings unavailable");
    location.hash = "#/";
    await wait(() => engine() === "codex" && account() === profile.id, "global sign-in");
    const before = accounts;
    $("#refresh-btn").click();
    await wait(() => accounts > before && account() === profile.id, "refreshed sign-in");
    await assistant("scout");
    check(engine() === "classic" && !account(), "switched a Classic assistant to a shared or preferred account");
    await assistant("forge");
    check(engine() === "omp" && account() === api.id, "ignored the matching API account");
    await boxKit.use("classic");
    await assistant("dispatch");
    check(engine() === "codex" && account() === profile.id, "ignored the matching preferred sign-in");
    await assistant("sentinel");
    check(engine() === "pi" && !account(), "unavailable override silently replaced");
    check($("#chat-send-btn").disabled, "an agent that is not installed can get a message");
    await assistant("forge");
    check(engine() === "classic" && !account(), "explicit draft selection was replaced");
    await assistant("dispatch");
    failAccounts = true;
    $("#refresh-btn").click();
    await wait(() => $(".model-connection-hint")?.textContent.includes("Refresh before sending"), "missing account report");
    const text = "Keep this draft until my usual account is available";
    $("#chat-input").value = text;
    $("#chat-input").dispatchEvent(new Event("input", { bubbles:true }));
    check($("#chat-send-btn").disabled, "unverified host account allowed");
    failAccounts = false;
    $("#refresh-btn").click();
    await wait(() => engine() === "codex" && account() === profile.id && !$("#chat-send-btn").disabled,
      "preferred sign-in failed to recover");
    check($("#chat-input").value === text, "account refresh dropped the draft");
    check(!writes, "unexpected account or message write");
    return "ok";
  } catch (e) {
    return e.message;
  } finally { window.fetch = original; }
})();
