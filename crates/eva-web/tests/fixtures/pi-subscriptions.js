// Real preview profiles. In the second visit only, simulate the device challenge
// and its completion. Never navigate to the provider.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const dialog = () => $("#agent-profile-dialog[open]");
  const row = label => $(':is(#models-needs-sign-in, #agent-profiles) [aria-label="Pi · ' + label + '"]');
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    // The limit only ends a check that never comes true. A busy computer may take long for one step.
    const end = performance.now() + 30000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const click = (node, text) => {
    const btn = [...node.querySelectorAll("button")].find(b => b.textContent === text);
    check(btn && !btn.disabled, "missing " + text);
    btn.click();
  };
  const select = (el, value) => {
    el.value = value;
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const profiles = async () => (await (await fetch("/api/local/model-connections")).json()).vendor_profiles;
  const pages = { xai: "https://accounts.x.ai/oauth2/device", "kimi-coding": "https://www.kimi.com/code" };
  const created = [];
  let simulate = false, mismatch = false, pending, cancelled = 0;
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    check(u.origin === location.origin, "external request");
    if (simulate && u.pathname === "/api/local/model-connections") {
      return Response.json({ ...await (await original(url, opts)).json(), sign_in_preview: false });
    }
    if (u.pathname === "/api/local/agent-profiles" && opts.body) {
      const body = JSON.parse(opts.body);
      if (body.action === "add") created.push(body);
      if (body.action === "sign_in") {
        check(simulate && body.method === "device", "unexpected login");
        pending = body.id;
        const page = pages[created.at(-1).provider];
        return Response.json({ request_id: "a".repeat(32), method: "device", expires_in: 100,
          url: mismatch ? pages["kimi-coding"] : page, user_code: "DEMO-ONLY" });
      }
      if (body.action === "cancel") {
        cancelled++;
        return Response.json({ state: "cancelled" });
      }
      if (body.action === "poll") {
        check(!mismatch && pending, "wrong account polled");
        const result = await original(url, { ...opts, body: JSON.stringify({ action: "preview_sign_in", id: pending }) });
        return Response.json({ state: "complete", ...await result.json() });
      }
    }
    return original(url, opts);
  };
  const open = async (provider, label) => {
    await wait(() => $("#agent-profiles:not([hidden])") && !$("#agent-profiles").inert, "profile list");
    $("#models-add-provider-btn").click();
    const pi = $('[data-provider="pi"]');
    check(pi.textContent.includes("Grok") && pi.textContent.includes("Kimi Code"), "hidden subscriptions");
    pi.click();
    await wait(() => $("#agent-pi-provider"), "subscription picker");
    select($("#agent-pi-provider"), provider);
    $("#agent-profile-label").value = label;
    check(dialog().scrollWidth <= dialog().clientWidth + 1, "overflowing sign-in");
    click(dialog(), "Device code");
    if (!simulate) {
      await wait(() => dialog()?.innerText.includes("Finish preview"), "sample confirmation");
      check(!dialog().querySelector("a, code"), "preview offered a real login");
      click(dialog(), "Finish preview");
    } else if (!mismatch) {
      await wait(() => dialog()?.querySelector("a"), "device link");
      const link = dialog().querySelector("a");
      check(link.href === pages[provider] && link.textContent.includes(provider === "xai" ? "xAI" : "Kimi"),
        "wrong provider link");
    }
    await wait(() => !dialog() && row(label) && !$("#agent-profiles").inert, "finished " + provider);
    check(created.at(-1).provider === (provider === "openai-codex" ? undefined : provider), "wrong provider sent");
  };
  try {
    location.hash = "#/models";
    await open("openai-codex", "Legacy");
    await open("xai", "Studio");
    check(row("Studio").innerText.includes("Grok") && row("Studio").innerText.includes("Chat only · no tools"), "plan or tools");
    click(row("Studio"), "Choose model");
    await wait(() => $(".profile-model-picker select"), "model choices");
    select($(".profile-model-picker select"), "demo-small");
    click(row("Studio"), "Save");
    await wait(() => row("Studio")?.innerText.includes("demo-small") && !$(".profile-model-picker"), "model saved");
    location.hash = "#/settings";
    await wait(() => $("#settings-guide-open"), "leave Models");
    simulate = true;
    location.hash = "#/models";
    await open("kimi-coding", "Travel");
    const saved = await profiles();
    check(saved.some(p => p.label === "Travel" && p.ready && !p.chat_allowed && p.provider === "kimi-coding") &&
      saved.some(p => p.label === "Studio" && p.chat_allowed && p.model === "demo-small" && p.provider === "xai") &&
      saved.some(p => p.label === "Legacy" && p.provider === "openai-codex"), "wrong model or provider after reopening");
    await open("xai", "Another");
    mismatch = true;
    await open("xai", "Rejected");
    check(cancelled === 1 && !(await profiles()).find(p => p.label === "Rejected").ready, "different device page accepted");
    click(row("Studio"), "Remove");
    click(dialog(), "Remove profile");
    await wait(() => !dialog() && !row("Studio") && row("Travel") && row("Another"), "remove one account");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "overflowing accounts");
    return "ok";
  } finally { window.fetch = original; }
})()
