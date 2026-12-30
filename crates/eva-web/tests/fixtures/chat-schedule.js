// An ordinary Chat request should work even if the answering model never calls a setup tool.
(async () => {
  const expect = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const until = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > until) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const q = sel => document.querySelector(sel);
  const dialog = () => q("#chat-schedule[open]");
  const button = label => [...dialog().querySelectorAll("button")].find(b => b.textContent.trim() === label);
  const type = (input, value) => {
    input.value = value;
    input.dispatchEvent(new Event("input", { bubbles:true }));
  };
  const { scheduleIntent } = await import("/ui/chat-schedule.js");
  const text = "okey use free web searches to look at important news around the world and summarize it to me every morning";
  expect(scheduleIntent(text), "news request");
  expect(scheduleIntent("Every Tuesday at 7:15 pm, prepare a progress report"), "weekly request");
  for (const request of ["Track failed builds on weekdays at 8", "On Fridays email me an update", "Make a bot for a weekly digest"]) {
    expect(scheduleIntent(request), request);
  }
  for (const other of ["Write a script to check logs daily", "Don’t check the news every day", "I run the report every morning",
    "Should we check this daily?", "Check daily sales just once", 'Translate "send me headlines every day"',"Why does this report run every morning?", "Cancel my daily report", "/team check reports every day",
    "Summarize the article", "Example: check news each day", "My alarm rings every morning"]) {
    expect(!scheduleIntent(other), other);
  }
  const real = window.fetch, calls = [];
  let sends = 0, conflict = true;
  window.fetch = async (input, init = {}) => {
    const u = new URL(input?.url || input, location.href);
    if (u.pathname === "/api/routines/custom/draft") {
      const data = JSON.parse(init.body);
      expect(data.suggest_owner && data.free_search, "chat draft must ask for a web-capable agent");
      return Response.json({routine:{schedule:{kind:"daily",time:"08:00"}},
        suggestion:{id:"scout",routine:{id:"brief",name:"News <digest>",same_time:true,enabled:true}}});
    }
    if (u.pathname === "/api/local/model-menu") return menuKit.answer({ accounts:[
      menuKit.account("desk","Computer",["harness","Eva Native"],[menuKit.row("desk","Desk",
        {engine:"harness",model:"lane:desk",work:{harness:"eva",preset:"lane:desk",model_connection:"",model:""}})],{local:true})]}, u, init);
    if (init.method === "POST" && u.pathname.endsWith("/schedule")) {
      expect(new Headers(init.headers).get("X-Eva-Agent") === "active", "desktop guard");
      const data = JSON.parse(init.body);
      calls.push(data);
      if (!data.confirm) return Response.json({preview:{...data, agent:data.new_name || "Eva", new_agent:!data.agent_id,
        worker:data.model ? null : "Helper", model_label:data.model ? "Desk" : "Primary", web_available:true,
        models:[], blockers:[], revision:calls.length}});
      if (conflict) {
        conflict = false;
        return Response.json({error:"Review again."},{status:409});
      }
      return Response.json({done:{routine:{name:data.name},agent:{name:data.new_name}}});
    }
    if (init.method === "POST" && /\/(chat\/(routed\/)?stream|threads|work-sessions)$/.test(u.pathname)) sends++;
    return real(input, init);
  };
  const { loadMenu } = await import("/ui/model-store.js");
  await loadMenu({force:true});
  location.hash = "#/";
  const draft = () => q("#chat-input");
  await wait(draft, "no chat");
  await wait(() => q("#chat-send-btn") && !q("#chat-send-btn").disabled, "chat blocked");
  type(draft(), text);
  const send = () => q("#chat-send-btn").click();
  send();
  await wait(() => dialog()?.querySelector("input[type=time]"), "no schedule");
  expect(!calls.length && !sends, "no automatic start");
  const suggestion = dialog().querySelector(".schedule-guidance");
  expect(suggestion.textContent.includes("Scout") && suggestion.textContent.includes("News <digest>") &&
    suggestion.textContent.includes("at this time") && button("View existing routine"), "suggest the matched agent and show a similar schedule");
  expect(dialog().querySelector("input[type=time]").value === "08:00" && dialog().querySelector("input[type=checkbox]").checked, "time and search");
  expect(dialog().scrollWidth <= dialog().clientWidth + 1, "horizontal overflow");
  dialog().close();
  await wait(() => !q("#chat-schedule"), "dismiss");
  expect(draft().value === text, "draft lost");
  send();
  await wait(() => dialog()?.querySelector("textarea"), "second review");
  button("Review schedule").click();
  await wait(() => button("Schedule"), "existing owner review");
  expect(calls[0].agent_id === "scout" && !calls[0].new_name && !calls[0].confirm && calls[0].request === text, "existing agent");
  button("Back").click();
  button("New agent").click();
  type(dialog().querySelector("input[type=time]"), "07:15");
  await menuKit.pick("routine-field-model","Desk");
  button("Review schedule").click();
  const confirm = "Create agent and schedule";
  await wait(() => button(confirm), "new owner review");
  expect(!calls[1].agent_id && calls[1].new_name && calls[1].model === "lane:desk" && calls[1].free_search, "new agent and pinned model");
  button(confirm).click();
  await wait(() => dialog().textContent.includes("Review again."), "stale preview");
  expect(draft().value === text, "conflict dropped the draft");
  button("Back").click();
  button("Review schedule").click();
  await wait(() => button(confirm), "review again");
  button(confirm).click();
  await wait(() => button("Done"), "save");
  expect(!draft().value && !sends && calls.length === 5 && calls[4].was.revision === 4 && calls[4].time === "07:15", "must confirm exactly once after review");
  button("Done").click();
  await wait(() => !q("#chat-schedule"), "close");
  type(draft(), "Create a new bot to check news every morning");
  send();
  await wait(() => dialog()?.querySelector("textarea"), "explicit new bot");
  expect(button("New agent").getAttribute("aria-pressed") === "true", "respect explicit creation");
  expect(calls.length === 5 && !sends, "opening a suggestion must not create anything");
  dialog().close();
  await wait(() => !q("#chat-schedule"), "dismiss new agent");
  type(draft(), "");
  q("#chat-plus").click();
  (await wait(() => boxKit.row("chat-plus","schedule"), "manual schedule")).click();
  await wait(dialog, "manual editor");
  expect(!dialog().querySelector("textarea").value, "fresh schedule");
  dialog().close();
  window.fetch = real;
  return "ok";
})();
