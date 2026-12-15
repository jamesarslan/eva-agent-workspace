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
  };
  const profile = { id:"vp_" + "a".repeat(32), agent:"codex", label:"Everyday", installed:true,
    ready:true, state:"ready", chat_allowed:true, preferred:true };
  const api = { id:"shared:studio", ready:true, label:"Studio", chat_agents:["harness","omp"] };
  const dots = ["eva","scout","forge","dispatch","sentinel"].map(id => ({ id, name:id, enabled:true }));
  const agents = ["harness","classic","omp","codex","pi"].map(id => ({
    id, label:id, available:id !== "pi", ready:id !== "pi", supports_chat:true,
  }));
  let settings = 0, writes = 0, failAccounts = false;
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
    if (url.pathname === "/api/overview") return Response.json({dots});
    if (url.pathname === "/api/local/model-connections" && failAccounts) return Response.json({}, {status:503});
    if (url.pathname === "/api/local/model-connections") return Response.json({
      vendor_profiles:[profile], model_connections:[api],
      default_harnesses:{eva:{connection_id:api.id}, omp:{connection_id:api.id}},
    });
    if (url.pathname.endsWith("/threads")) return Response.json({threads:[]});
    if (url.pathname.endsWith("/messages")) return Response.json({messages:[]});
    return original.call(window, target, options);
  };
  const engine = () => $("#chat-composer-engine");
  const account = () => $("#chat-model-connection")?.value || "";
  const assistant = async id => {
    const narrow = $("#chat-threads-btn").getClientRects().length > 0;
    if (narrow) $("#chat-threads-btn").click();
    const pane = narrow ? $("#chat-threads-sheet[open]") : $(".chat-sidebar");
    pane.querySelector(".chat-assistant-current").click();
    const button = [...pane.querySelectorAll(".chat-agent-item")].find(b => b.querySelector(".chat-agent-name").textContent === id);
    check(button, "missing assistant " + id);
    button.click();
    await wait(() => !$("#chat-threads-sheet[open]") && $(".chat-sidebar [data-assistant]")?.dataset.assistant === id &&
      engine() && $("#chat-input"), "changing assistant " + id);
  };
  try {
    location.hash = "#/first-steps";
    await wait(() => settings, "settings unavailable");
    location.hash = "#/";
    await wait(() => engine()?.value === "codex" && account() === profile.id, "global sign-in");
    // The initial overview may have arrived before installing this fixture.
    $("#refresh-btn").click();
    await wait(() => $(".chat-sidebar .chat-agent-list")?.textContent.includes("sentinel") &&
      account() === profile.id, "assistant list");
    await assistant("scout");
    check(engine().value === "classic" && !account(), "switched a Classic assistant to a shared or preferred account");
    await assistant("forge");
    check(engine().value === "omp" && account() === api.id, "ignored the matching API account");
    engine().value = "classic";
    engine().dispatchEvent(new Event("change", {bubbles:true}));
    await assistant("dispatch");
    check(engine().value === "codex" && account() === profile.id, "ignored the matching preferred sign-in");
    await assistant("sentinel");
    check(engine().value === "pi" && engine().selectedOptions[0].disabled && !account(), "unavailable override silently replaced");
    await assistant("forge");
    check(engine().value === "classic" && !account(), "explicit draft selection was replaced");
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
    await wait(() => engine()?.value === "codex" && account() === profile.id && !$("#chat-send-btn").disabled,
      "preferred sign-in failed to recover");
    check($("#chat-input").value === text, "account refresh dropped the draft");
    check(!writes, "unexpected account or message write");
    return "ok";
  } catch (e) {
    return e.message;
  } finally { window.fetch = original; }
})();
