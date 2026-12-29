(async () => {
  const expect = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const until = performance.now() + 7000;
    while (!probe()) {
      if (performance.now() > until) throw new Error(why + " · " + menuKit.shown("chat-model-picker") + " · " + menuKit.shown("work-launch-pick"));
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const q = selector => document.querySelector(selector);
  const preset = { name: "day", primary: "demo", worker: "local-gpu" };
  const native = { active_native_preset: preset, native_default_configured: true, native_work_configured: true };
  const prior = window.fetch;
  const creates = [];
  window.fetch = async (path, opts = {}) => {
    const { pathname } = new URL(path, location.href);
    if (pathname === "/api/local/work-sessions" && opts.method === "POST") {
      creates.push({ ...JSON.parse(opts.body), review: new Headers(opts.headers).get("X-Eva-Native-Preset") });
      return Response.json({ error: "Review only" }, { status: 409 });
    }
    const result = await prior(path, opts);
    if (pathname === "/api/local/model-connections") {
      const row = { kind: "lane", provider: "eva", engine: "harness", ready: true, can_use_in_chat: true };
      return Response.json({ ...await result.json(), ...native, native_first: "local-gpu", catalog: [
        { ...row, model: "qwen2.5-coder-14b", selector: "lane:local-gpu", is_chat_default: true },
        { ...row, model: "Design model", selector: "lane:demo" },
      ] });
    }
    if (pathname === "/api/local/presets") {
      const data = await result.json();
      const entry = name => data.presets.find(p => p.harness === "eva" && p.name === name);
      Object.assign(entry("local"), { label: "Native preset · day", detail: "Uses demo for text only." });
      Object.assign(entry("agent-default"), { label: "Native preset · day", detail: "Main demo · Worker local-gpu" });
      return Response.json({ ...data, ...native, native_local_uses_preset: true, native_default_tools: true, native_work_tools: true });
    }
    if (pathname === "/api/local/work-sessions") {
      const data = await result.json();
      const project = id => data.projects.find(p => p.id === id);
      project("p_notes").last_profile = null;
      project("p_web").last_profile = { harness: "eva", preset: "local", native_tools: false, trust_mode: "strict" };
      return Response.json(data);
    }
    return result;
  };

  location.hash = "#/";
  const chat = "chat-model-picker";
  await wait(() => menuKit.shown(chat).includes("Design model · day"), "automatic Chat showed the old first model");
  expect(q("#" + chat).title.includes("local-gpu"), "worker missing");
  await menuKit.open(chat);
  const row = menuKit.find(chat, "Native preset · day");
  expect(row?.getAttribute("aria-selected") === "true" && row.innerText.includes("local-gpu"), "wrong automatic choice");
  const other = () => menuKit.rows(chat).find(node => node.dataset.account === "local");
  await wait(other, "no alternative model");
  other().click();
  await wait(() => !menuKit.shown(chat).includes("day") && menuKit.shown(chat).includes("Qwen"), "pin replaced by the preset");
  await menuKit.pick(chat, "Native preset · day");
  await wait(() => menuKit.shown(chat).includes("Design model · day"), "could not return to automatic");

  location.hash = "#/work";
  const launch = id => q('[data-work-launcher="' + id + '"]');
  await wait(() => launch("p_notes"), "Work unavailable");
  launch("p_notes").click();
  const selected = () => q("#work-launch-preset")?.value;
  const tools = () => q("#work-native-tools")?.checked;
  const submit = () => q("[data-launcher-submit]:enabled");
  await wait(() => selected() && submit(), "launcher not ready");
  expect(selected() === "agent-default" && tools(), "fresh project ignored the Native preset · " + selected());
  expect(menuKit.shown("work-launch-pick").includes("day"), "unnamed automatic Work model");
  await menuKit.pick("work-launch-pick", "Native preset · day · Messages only");
  await wait(() => selected() === "local" && !tools(), "local gained project tools");
  const change = (id, value) => {
    const field = q("#work-launch-" + id);
    field.value = value;
    field.dispatchEvent(new Event("change", { bubbles: true }));
  };
  change("project", "p_web");
  expect(selected() === "local" && !tools(), "existing project elevated to project tools");
  change("preset", "lane:free");
  expect(selected() === "lane:free" && !menuKit.shown("work-launch-pick").includes("day"), "project pin lost");
  change("project", "p_demo");
  expect(!tools(), "sandboxed project gained tools");
  change("project", "p_notes");
  await wait(() => selected() === "agent-default" && submit(), "could not switch back to preset");
  submit().click();
  await wait(() => creates.length && submit(), "no launch");
  expect(creates.length === 1 && creates[0].preset === "agent-default" && creates[0].native_tools === true, "wrong Work payload");
  expect(creates[0].review === JSON.stringify(preset), "Work did not bind the reviewed models to this launch");
  return "ok";
})()
