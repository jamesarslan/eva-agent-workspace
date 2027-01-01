// Two peers. One supports Chat only. Neither has permission to edit models here.
(async () => {
  const problems = [], sent = [], local = [];
  const check = (ok, why) => { if (!ok) problems.push(why); };
  const $ = sel => document.querySelector(sel);
  const wait = async (test, why) => {
    for (let i = 0; i < 125; i++) { if (test()) return; await new Promise(done => setTimeout(done, 40)); }
    throw new Error(why + " at " + location.hash + " " + $(".chat-view.there")?.innerText);
  };
  const send = () => $("#there-send"), picker = () => $("#there-model"), text = () => $("#there-input");
  const write = words => { text().value = words; text().dispatchEvent(new Event("input", { bubbles: true })); };
  const peer = (name, host, work) => ({
    name, id: "demo@192.0.2." + host, address: "demo@192.0.2." + host, mention: "a" + host, nicknames: [],
    system: null, answered_at: new Date().toISOString(), problem: null,
    overview: { format: "eva-overview-2", version: "0.28.0", needs_you: 0, agents: [{ id: "eva", name: "Eva" }],
      routines: [], sessions: [], others: [], tools: [], can: ["chat", "model_choice", "chat_place", ...work ? ["work"] : []] },
    chats: { rows: [], needs_you: 0 },
  });
  const computers = [peer("desk", 10, false), peer("studio", 11, true)];
  const key = "a".repeat(32), second = "b".repeat(32);
  const account = (name, id, label, harness = "eva", local = false) => ({ name, id: id.slice(1) + "0", engine_label: "Eva Native",
    kind: local ? "local" : "api", local,
    models: [{ id, name: label, model: label, harness, efforts: ["low", "high"], default_effort: "low", effort: "" }] });
  let release, current = null, old = false, projectModel;
  const real = window.fetch;
  window.fetch = async (path, options = {}) => {
    const { pathname, searchParams } = new URL(path, location.href);
    if (pathname === "/api/local/hub") return Response.json({ ok: true });
    if (pathname === "/api/local/other-evas") {
      if (searchParams.get("seen") === "1") return new Promise(() => {});
      return Response.json({ computers, groups: { order: [], folded: [] }, version: 1, ask_again_seconds: 180,
        here: { mark: "m", rows: [], more: 0, asks: [], archived: false, used: { routines: false, agents: false, build: false } } });
    }
    if (!pathname.startsWith("/api/local/other-evas/")) {
      if (pathname.includes("model-menu")) local.push(pathname);
      return real(path, options);
    }
    const body = JSON.parse(options.body), desk = pathname.includes("192.0.2.10/");
    if (body.do === "model_menu") {
      if (!desk && !release) await new Promise(done => { release = done; });
      return Response.json({ current: body.id ? current : null, accounts: [
        ...old ? [] : [account(desk ? "This computer" : "Studio API", key, desk ? "Quality" : "Studio model", "eva", desk)],
        account(desk ? "This computer" : "Personal", second, "Quick", desk ? "eva" : "claude"),
      ] });
    }
    if (body.do === "work_options") return Response.json({ programs: [{ id: "eva", name: "Eva Native" }, { id: "claude", name: "Claude Code" }],
      projects: [{ id: "p1", name: "demo-repo" }], folders: [], presets: [{ name: "Earlier", program: "eva" }] });
    if (body.do === "chat_places") {
      projectModel = body.model;
      return Response.json({ places: [], usual: "" });
    }
    if (body.do.endsWith("_read")) return body.wait ? new Promise(() => {})
      : Response.json({ state: "idle", events: [{ number: 7, kind: "answer", text: "Ready." }], number: 7, waiting: [] });
    sent.push({ body, desk });
    current = body.model;
    return Response.json({ session: body.do === "chat_say" ? "c1" : "ws_1", number: 0 });
  };
  const menu = () => { picker().click(); $(".box-level-model")?.click(); };
  const choose = async (id, name, groups) => {
    menu();
    const shown = [...document.querySelectorAll("#there-model-menu .model-group-name")].map(node => node.textContent);
    check(JSON.stringify(shown) === JSON.stringify(groups), "peer names in the account list: " + shown);
    const row = $('[data-model="' + id + '"]');
    check(row?.textContent.includes(name), "the peer's row: " + name);
    check(!$(".model-row [data-act='star']") && !$("#there-model-menu").textContent.includes("Add custom"), "no local edits");
    row.querySelector("[data-act='side']").click();
    $("[data-side='level-high']").click();
    await wait(() => picker().textContent.includes("High") && picker().textContent.includes(name), "the selected model and level");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "composer fits");
  };
  try {
    (await import("/ui/other-evas.js")).forgetEva("");
    const desk = "#/there/demo%40192.0.2.10", studio = "#/there/demo%40192.0.2.11";
    location.hash = studio;
    await wait(() => release, "a slow list");
    location.hash = desk;
    await wait(picker, "Chat without Work has models");
    release();
    check(!$(".there-session-option"), "no Work on a Chat-only peer");
    const before = local.length;
    write("Hello.");
    const deskGroups = ["desk", "Account on desk"];
    await choose(key, "Quality", deskGroups);
    await wait(() => !send().disabled, "the selected program's projects");
    check(projectModel === key, "project information is for the selected model");
    check(!$(".there-choice input") && local.length === before, "no local model requests or consent for a new chat");
    send().click();
    await wait(() => $(".there-log") && picker()?.textContent.includes("High"), "opening retains the effort");
    check(sent[0].desk && sent[0].body.id === null && JSON.stringify(sent[0].body.model) === JSON.stringify({ key, effort: "high" }), "only the selected row goes to the right peer");
    write("Continue.");
    await choose(second, "Quick", deskGroups);
    check(send().disabled && $(".there-choice").textContent.includes("through Account on desk."), "history changes need consent for the peer account");
    $(".there-choice input").click();
    send().click();
    await wait(() => sent.length === 2, "message sent to existing chat");
    const later = sent[1].body;
    check(later.id === "c1" && later.model.reviewed === 7 && later.model.key === second, "existing chat and reviewed history");
    location.hash = studio;
    await wait(() => $(".there-session-option"), "both choices");
    old = true;
    $(".there-session-option").click();
    await wait(() => picker() && $('select[aria-label="Project"]'), "Work model list");
    menu();
    check($("#there-model-menu").textContent.includes("No models are available on studio."), "empty list names the peer");
    old = false;
    $(".model-menu-foot button").click();
    await wait(picker, "Work models refreshed");
    write("Review.");
    check(!$('select[aria-label="Model"]'), "one picker");
    await choose(key, "Studio model", ["Studio API"]);
    old = true;
    menu();
    check(!$('[data-model="' + second + '"]'), "only models for this program");
    $(".model-menu-foot button").click();
    await wait(() => picker() && send().disabled && $(".there-choice").textContent.includes("Choose again"), "stale choice blocked");
    check(text().value === "Review.", "draft kept");
    old = false;
    menu();
    $(".model-menu-foot button").click();
    await wait(() => picker() && !send().disabled, "the model is available again");
    send().click();
    await wait(() => sent.length === 3, "new Work session");
    const started = sent[2].body;
    check(!sent[2].desk && started.do === "session_start" && started.preset === null && started.model.effort === "high" && started.model.key === key, "Work uses its own list");
    await wait(() => location.hash.endsWith("/session/ws_1") && $(".there-log"), "the launched session opens");
    location.hash = studio;
    await wait(() => $(".there-session-option"), "another task");
    $(".there-session-option").click();
    const agent = '.there-choices select[aria-label="Agent"]';
    await wait(() => $(agent), "programs for the remote project");
    check($(agent).closest("label")?.innerText.includes("Agent"), "unlabelled agent selector");
    $(agent).value = "claude";
    $(agent).dispatchEvent(new Event("change"));
    await wait(picker, "models of Claude Code");
    write("Check the draft.");
    await choose(second, "Quick", ["Personal"]);
    send().click();
    await wait(() => sent.length === 4 && location.hash.endsWith("/session/ws_1") && $(".there-log"), "the next session opens");
    const next = sent[3].body;
    check(next.harness === "claude" && next.project === "p1" && !next.preset && next.model.key === second &&
      next.model.effort === "high" && !sent[3].desk, "program, model and effort launch together");
  } catch (e) { problems.push(e.stack || String(e)); }
  return problems;
})()
