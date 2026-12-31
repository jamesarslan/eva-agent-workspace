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
        same_time:data.agent_id === "scout" ? [{id:"brief",name:"News <digest>"}] : [],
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
  await wait(() => button("Schedule another"), "existing owner review");
  expect(button("View existing routine") && dialog().innerText.includes("News <digest>") &&
    !dialog().querySelector("digest"), "show the actual saved schedule again before a second save");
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
  const { assistantIntent } = await import("/ui/chat-schedule.js");
  const once = "Can you create me a bot that checks posts";
  expect(assistantIntent(once) && !assistantIntent("How do I make a bot?") &&
    !assistantIntent("Create a bot every morning") && !assistantIntent("Make a bot prompt"), "manual intent");
  type(draft(), once);
  send();
  await wait(dialog, "assistant editor");
  expect(!dialog().querySelector("input[type=time]") && !sends, "no implicit schedule");
  type(dialog().querySelector("input[type=text]"), "Post reader");
  button("Review assistant").click();
  await wait(() => button("Create assistant"), "no assistant review");
  expect(calls.at(-1).schedule === "manual" && !calls.at(-1).confirm &&
    calls.at(-1).request === "checks posts" && !calls.at(-1).time, "must review just the task");
  dialog().close();
  await wait(() => !q("#chat-schedule"), "dismiss assistant");
  type(draft(), "");
  q("#chat-plus").click();
  (await wait(() => boxKit.row("chat-plus","schedule"), "manual schedule")).click();
  await wait(dialog, "manual editor");
  expect(!dialog().querySelector("textarea").value, "fresh schedule");
  dialog().close();
  await wait(() => !q("#chat-schedule"), "manual close");
  const { openSchedule } = await import("/ui/chat-schedule.js");
  const beforeAdvice = calls.length;
  const followUp = "Do that every morning at 8";
  expect(scheduleIntent(followUp), "contextual recurring request");
  const earlier = "Summarize international developments using free web searches";
  const advice = {id:"scout",why:"Handles public briefings",earlier,
    routine:{id:"brief",name:"News digest",enabled:true,same_time:true,time_only:true}};
  let answer = () => Promise.resolve(Response.json(advice));
  window.fetch = async (input, init = {}) => {
    const path = new URL(input?.url || input, location.href).pathname;
    if (path === "/api/routines/custom/draft") return Response.json({routine:{schedule:{kind:"daily",time:"08:00"}}});
    if (path === "/api/agents/eva/schedule/suggest") {
      const body = JSON.parse(init.body);
      expect(body.thread_id === "thread-a" && body.text === followUp && !body.messages, "only send the current thread reference");
      expect(JSON.stringify(body.paired_titles) === '["Daily <digest>"]' && !JSON.stringify(body).includes("Other device"), "only paired titles");
      return answer();
    }
    return real(input, init);
  };
  const open = (manual = false) => openSchedule({text:followUp, source:"eva", thread:"thread-a", localAdvice:true,
    paired:[{computer:"Other device", title:"Daily <digest>",schedule:"Daily at 8"}],
    agents:[{id:"eva",name:"Eva"},{id:"scout",name:"Scout"}],current:()=>true,sendOnce:manual ? null : ()=>sends++});
  const dismiss = async () => {
    dialog().close();
    await wait(() => !q("#chat-schedule"), "dismiss contextual draft");
  };
  open();
  await wait(() => button("Use earlier request"), "no local recommendation");
  const task = () => dialog().querySelector("textarea");
  expect(dialog().innerText.includes("Local Muse suggests Scout") && task().value === followUp, "earlier words require a click");
  expect(dialog().innerText.includes("Also scheduled at this time") && button("View existing routine"),
    "a time overlap is not proof of the same task");
  button("Use earlier request").click();
  expect(task().value === earlier && dialog().querySelector("input[type=checkbox]").checked, "carry forward the selected request");
  await dismiss();
  answer = () => Promise.resolve(Response.json({new_name:"Plant care",why:"No gardening specialist"}));
  open();
  await wait(() => dialog().innerText.includes("Local Muse suggests a new agent"), "no new bot");
  expect(dialog().querySelector("input[type=text]").value === "Plant care", "suggested name");
  await dismiss();
  let resolve;
  answer = () => new Promise(done => { resolve = done; });
  open();
  await wait(() => resolve, "advice pending");
  button("New agent").click();
  type(dialog().querySelector("input[type=text]"), "My choice");
  resolve(Response.json(advice));
  await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
  expect(dialog().querySelector("input[type=text]").value === "My choice" && !button("Use earlier request"), "late advice changed my draft");
  await dismiss();
  answer = () => Promise.resolve(Response.json({paired_index:0}));
  open(true);
  await wait(() => button("View paired routines"), "paired match");
  expect(dialog().innerText.includes("Other device") && dialog().innerText.includes("Daily <digest>") && !dialog().querySelector("digest"), "escaped paired title");
  expect(!sends && calls.length === beforeAdvice, "advice ran an action");
  await dismiss();
  window.fetch = real;
  return "ok";
})();
