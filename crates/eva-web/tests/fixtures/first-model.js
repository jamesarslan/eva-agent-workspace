// The first model on a new computer. A model server already runs: one press adds it, makes it the
// default and opens Chat with it. A second server never replaces that default.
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
  const servers = [
    { base: "http://127.0.0.1:8080/v1", label: "llama.cpp server", kind: "llamacpp", models: [{ id: "demo/small-model" }] },
    { base: "http://127.0.0.1:8090/v1", label: "Second server", kind: "openai", models: [{ id: "demo/other-model" }] },
  ];
  const saved = [], posts = [];
  let refuse = true;
  const connection = one => ({ id: "shared:" + one.id, label: one.label, model: one.model, billing: "Local model", ready: true,
    is_default: one.set_default, active_default: one.set_default, supports_chat: true, chat_agents: ["harness"] });
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href);
    check(target.origin === location.origin, "external contact");
    const path = target.pathname;
    if ((opts.method || "GET") !== "GET") {
      const body = JSON.parse(opts.body || "{}");
      if (path === "/api/local/servers/models") {
        const server = servers.find(s => s.base.startsWith(body.address.replace(/\/v1$/, "")));
        return Response.json({ base: server.base, models: server.models });
      }
      if (path === "/api/local/model-router/provider") {
        posts.push(body);
        if (refuse) return Response.json({ error: "no" }, { status: 409 });
        saved.push({ ...body, id: "m" + saved.length });
        return Response.json({ ok: true, id: saved.at(-1).id, model: body.model, set_default: body.set_default });
      }
      return Response.json({}, { status: 409 });
    }
    if (path === "/api/local/servers") return Response.json({ endpoints: servers });
    if (path === "/api/local/lanes") return Response.json({ lanes: [] });
    if (path === "/api/local/model-connections") {
      return Response.json({ model_connections: saved.map(connection), connection_support: {}, vendor_profiles: [], agent_sign_in: {} });
    }
    if (path === "/api/local/model-router") {
      const report = await (await original(url, opts)).json();
      const active = saved.find(one => one.set_default);
      return Response.json({ ...report, env_keys: [], defaults_revision: "r" + saved.length, has_agent_defaults: Boolean(active),
        active_default: active ? { kind: "shared_provider", id: active.id } : null,
        routes: saved.map(one => ({ kind: "shared_provider", id: one.id, label: one.label, host: one.base_url, model: one.model,
          provider: "OpenAI-compatible", ready: true })) });
    }
    return original(url, opts);
  };
  try {
    location.hash = "#/first-steps";
    const row = () => $('[data-setup-step="server"]');
    const button = () => row()?.querySelector("button");
    const green = () => [...document.querySelectorAll(".setup-path .btn.primary")];
    await wait(() => button(), "the running server is not in the first steps");
    check(row().textContent.includes("small-model") && button().textContent === "Use it", "the row does not say what it uses");
    // One button stands out, and it is the one that needs no account.
    check(green().length === 1 && green()[0] === button(), "the found model is not the green button: " + green().map(b => b.innerText).join(", "));
    check($(".setup-path > [data-setup-step]") === row(), "the found model does not stand first");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "overflow");
    // A refusal says so in place and leaves the button.
    button().click();
    await wait(() => row()?.textContent.includes("Could not add this server"), "a problem is not said");
    check(!button().disabled, "no second try");
    refuse = false;
    button().click();
    await wait(() => location.hash === "#/" && $("#chat-send-btn"), "one press does not open Chat");
    check(posts.length === 2 && posts[1].set_default && posts[1].apply_to_all_agents && posts[1].expected_defaults === "r0"
      && posts[1].keyless && posts[1].base_url === servers[0].base, "the first model did not become the default: " + JSON.stringify(posts));

    // The Models page adds the second one and leaves the default alone.
    location.hash = "#/models";
    const other = () => $('#models-found [role=group][aria-label="Second server"]');
    await wait(() => other(), "the second server is not offered");
    other().querySelector("button").click();
    await wait(() => $("#main-content").innerText.includes("Added other-model. Your default model stays the same."), "no word about the default");
    check(posts.length === 3 && posts[2].set_default === false && posts[2].apply_to_all_agents === false && !("expected_defaults" in posts[2]),
      "a second server replaced the default");

    // Name and model are one word when they are the same.
    const { connectionSummary } = await import("/ui/model-connections.js");
    check(connectionSummary({ label: "small", model: "small", billing: "Local model" }) === "Local model", "the name stands there twice");
    return "ok";
  } finally { window.fetch = original; }
})()
