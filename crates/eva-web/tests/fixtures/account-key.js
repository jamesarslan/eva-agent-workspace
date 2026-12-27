// The Models page before there is an account, and an account whose key the service refuses: the row
// says so, and Manage → Change the key puts a new one in its place.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const refused = "The service refused the saved key. Change it in Models.";
  let accounts = [], key = "made-up-old";
  const changes = [], looks = [];
  const row = name => $('.model-account-row[aria-label="' + name + '"]');
  const menu = () => ({ accounts: accounts.map(a => ({ id: a.id, name: a.label, kind: "local", kind_label: "", engine: "harness", state: "ready",
    detail: "", models: [], total: 1, on: 1, can_add: true, can_refresh: true, problem: a.keyless || key === "made-up-right" ? "" : refused })),
    chosen: {}, current: {}, recent: [] });
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href);
    check(target.origin === location.origin, "external contact");
    const path = target.pathname;
    if (path === "/api/local/model-menu") {
      if (opts.method === "POST") looks.push(JSON.parse(opts.body).account);
      return Response.json(menu());
    }
    if (path === "/api/dots/eva/messages") return Response.json({ dot_id: "eva", thread_id: target.searchParams.get("thread_id") || "", messages: [
      { id: 1, dot_id: "eva", sender: "user", content: "Name one bird", created_at: "2026-12-04T10:00:00Z", turn_id: "t1", turn_outcome: "failed",
        route_engine: "harness", route_profile: "shared:own", notices: [{ kind: "model_error",
          text: "The model server rejected access. Check this connection in Models." }], tools_used: [] }] });
    if (path === "/api/local/model-router/provider/own/key" && opts.method === "PUT") {
      changes.push(opts.body);
      key = JSON.parse(opts.body).api_key;
      return Response.json({ ok: true, id: "own", model: "demo-ok" });
    }
    if (path === "/api/local/servers") return Response.json({ endpoints: [] });
    if (path === "/api/local/model-connections") {
      return Response.json({ model_connections: accounts, connection_support: {}, vendor_profiles: [], agent_sign_in: {} });
    }
    if (path === "/api/local/model-router") {
      const report = await (await original(url, opts)).json();
      return Response.json({ ...report, env_keys: [], active_default: null, routes: accounts.map(a => ({ kind: "shared_provider",
        id: a.id.slice(7), connection_id: a.id, label: a.label, provider: "OpenAI-compatible", raw_model: a.model, ready: true, can_change_model: true })) });
    }
    return original(url, opts);
  };
  try {
    // Without an account there is nothing to choose a default from.
    location.hash = "#/models";
    await wait(() => $("#main-content").innerText.includes("Sign in with a plan you already have"), "the page does not say how to begin");
    await wait(() => $("#models-defaults").hidden, "an empty choice of a default model");
    check(!$("#main-content").innerText.includes("bill separately"), "a word about bills without an account");

    const account = (id, label, keyless) => ({ id: "shared:" + id, label, model: "demo-ok", provider: "OpenAI-compatible", category: "local",
      ready: true, shared: true, managed: false, keyless, key_env: null, detail: "Saved in Models.", chat_agents: ["harness"] });
    accounts = [account("own", "My server", false), account("open", "Open server", true)];
    location.hash = "#/today";
    await wait(() => !$("#model-accounts"), "the page did not change");
    location.hash = "#/models";
    await wait(() => row("My server")?.innerText.includes(refused), "the row hides the refused key");
    check(!$("#models-defaults").hidden, "no choice of a default model with an account");
    check(row("My server").innerText.includes("Your own model server") && row("Open server").innerText.includes("Model server without a key"), "wrong kind of server");
    check(row("My server").querySelector(".mark.warn") && row("Open server").querySelector(".mark.ok"), "a green mark next to a refused key");
    const action = name => [...row(name).querySelectorAll(".model-account-more button")].find(b => b.textContent === "Change the key");
    check(!action("Open server"), "a server without a key offers to change it");

    await wait(() => action("My server"), "no way to change the key");
    row("My server").querySelector("summary").click();
    action("My server").click();
    const dialog = () => $("#account-key-dialog[open]");
    await wait(dialog, "no form for the key");
    check(document.activeElement.id === "account-new-key" && document.activeElement.type === "password", "the field is not ready");
    check(dialog().scrollWidth <= dialog().clientWidth + 1, "overflow");
    const send = value => { $("#account-new-key").value = value; dialog().querySelector("button[type=submit]").click(); };
    send("made-up-wrong");
    await wait(() => dialog()?.querySelector("[role=alert]").textContent === "Saved. " + refused, "a refused new key is not said");
    check($("#account-new-key").value === "" && !dialog().querySelector("button[type=submit]").disabled, "no second try");
    send("made-up-right");
    await wait(() => !dialog() && $("#main-content").innerText.includes("The new key of My server is saved."), "no word about the new key");
    await wait(() => row("My server") && !row("My server").innerText.includes(refused), "the old problem stays");
    check(JSON.stringify(changes) === JSON.stringify(['{"api_key":"made-up-wrong"}', '{"api_key":"made-up-right"}']), "more than the key was sent: " + changes);
    check(!document.documentElement.innerHTML.includes("made-up-"), "the key stands in the page");

    // The key stops working later. The way from the failed question to Models asks for it anew.
    key = "made-up-old";
    looks.length = 0;
    location.hash = "#/chat";
    const link = () => [...document.querySelectorAll(".chat-turn-status a")].find(a => a.textContent === "Open Models");
    await wait(() => { const found = link(); found?.click(); return found; }, "no way from the failed question to Models");
    await wait(() => row("My server")?.innerText.includes(refused), "Models hides what the chat said");
    check(looks.length === 1 && looks[0] === "shared:own", "asked for " + looks);
    return "ok";
  } finally { window.fetch = original; }
})()
