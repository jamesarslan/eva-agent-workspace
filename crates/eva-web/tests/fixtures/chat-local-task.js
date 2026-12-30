(async () => {
  const expect = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    await boxKit.until(probe,why);
    return probe();
  };
  const q = key => document.querySelector(key);
  const fields = selector => q("dialog[open].local-task-agent " + selector);
  const button = label => [...document.querySelectorAll("dialog[open].local-task-agent button,.menu-item")]
    .find(el => el.textContent.trim() === label);
  const real = window.fetch, posted = [];
  let moved = false, sent, sends = 0, created = false, firstLoad = true, confirmed = false;
  const id = "agent-handoff";
  const lane = {kind:"lane",engine:"harness",provider_label:"Local server",model_label:"Desk",category:"local",
    selector:"lane:desk",ready:true,can_use_in_chat:true};
  // Exercise both ways a local model can be configured.
  const account = innerWidth === 390 ? "shared:station" : "";
  const choice = account ? {...lane,kind:"shared_provider",connection_id:account,selector:""} : lane;
  window.fetch = async (input, init = {}) => {
    const u = new URL(input?.url || input, location.href);
    if (u.pathname === "/api/local/model-menu") return menuKit.answer({accounts:[
      menuKit.account("desk","Computer",["harness","Eva Native"],
        [menuKit.row("desk","Desk",{engine:"harness",model:choice.selector,profile:account})], {local:!moved})]}, u, init);
    if (u.pathname === "/api/local/model-connections") {
      const catalog = [{...lane,category:"cloud",selector:"lane:remote",model_label:"Cloud"},
        {...lane,ready:false,selector:"lane:disabled",model_label:"Disabled"}];
      if (!firstLoad) catalog.push(choice);
      return Response.json({catalog,model_connections:account ? [
        {id:account,label:"Desk",chat_agents:["harness"],ready:true,local:true},
      ] : []});
    }
    if (u.pathname === "/api/agents" && init.method === "POST") {
      expect(new Headers(init.headers).get("X-Eva-Agent") === "active", "missing desktop check");
      posted.push(JSON.parse(init.body));
      if (posted.length === 1) return Response.json({error:"Name already used."},{status:409});
      created = true;
      return Response.json({ok:true,id});
    }
    if (u.pathname === "/api/agents" && created) {
      const data = await (await real(input,init)).json();
      const model = posted.at(-1).local_task_model;
      data.dots.push({id,name:"Handoff",enabled:true,capability:"read_only"});
      data.agent_settings[id] = {revision:1,custom:true,options:{model:confirmed ? model : {},local_model_only:true,workers:4,tools:null}};
      return Response.json(data);
    }
    if (init.method === "POST" && /\/(chat\/(routed\/)?stream|threads|work-sessions)$/.test(u.pathname)) {
      sends++;
      if (u.pathname.endsWith("/threads")) return Response.json({thread:{id:"th-new",title:"Handoff"}});
      sent = {path:u.pathname,body:JSON.parse(init.body),headers:new Headers(init.headers)};
      return new Response('event: reply\ndata: {"reply":"Next steps"}\n\n',{headers:{"Content-Type":"text/event-stream"}});
    }
    return real(input,init);
  };
  const {loadMenu} = await import("/ui/model-store.js");
  await loadMenu({force:true});
  location.hash = "#/";
  await wait(() => q("#chat-input"), "chat");
  const source = await wait(() => q('[data-chat-title="Morning check-in"]'), "chat history");
  const sourceId = source.dataset.chatId;
  source.dispatchEvent(new MouseEvent("contextmenu", {bubbles:true,cancelable:true,button:2,clientX:40,clientY:75}));
  (await wait(() => button("New local agent…"), "local agent action")).click();
  const name = await wait(() => fields("input[type=text]"), "name");
  expect(name === document.activeElement, "keyboard focus");
  name.value = "Handoff";
  const save = button("Create agent");
  const retry = await wait(() => button("Check again"),"setup action");
  expect(save.disabled && fields('a[href="#/models?tab=local"]'), "requires a ready local model");
  firstLoad = false;
  retry.click();
  const model = await wait(() => fields("select"), "local model picker");
  expect(model.options.length === 1 && model.selectedOptions[0].text === "Desk", "wrong models");
  const include = fields("input[type=checkbox]");
  expect(!save.disabled && !include.checked && fields(".studio-check").textContent.includes("Morning check-in"), "source requires opt-in");
  include.click();
  expect(![model,save,name].some(el => el.getBoundingClientRect().right > innerWidth), "clipped controls");
  const task = fields("textarea");
  task.value = "Write a handoff for the next person.";
  save.click();
  save.click();
  await wait(() => fields('[role="alert"]')?.textContent.includes("Name already used."), "create error");
  expect(posted.length === 1 && task.value === posted[0].instructions && name.value === "Handoff", "lost draft or saved twice");
  name.value = "Handoff team";
  save.click();
  const reopen = await wait(() => button("Open chat"), "missing model must block context");
  expect(!q("#chat-input")?.value.includes("Morning check-in") && !sends, "reference under another model");
  confirmed = true;
  reopen.click();
  const draft = await wait(() => q("#chat-input")?.value.includes("@Morning check-in") && q("#chat-input"), "no mention in the new chat");
  const {withLinks} = await import("/ui/chat-references.js");
  expect(withLinks(draft.value).includes("(#/chat/eva/" + sourceId + ")"), "wrong source");
  expect(posted.length === 2 && posted[1].local_task_model.model === choice.selector &&
    posted[1].local_task_model.profile === account &&
    !JSON.stringify(posted).includes("Morning check-in") && !JSON.stringify(posted).includes(sourceId),
    "source saved to agent or incorrect model");
  expect(!sends && !q("dialog[open].local-task-agent"), "sent the draft or left the dialog open");
  await wait(() => menuKit.shown("chat-model-picker").includes("Desk") && q("#chat-send-btn")?.disabled === false, "local model must be usable");
  const text = q("#chat-input").value;
  // The account or lane ID remains the same. A refresh reports a new, hosted destination.
  moved = true;
  q("#chat-send-btn").click();
  await wait(() => document.body.textContent.includes("verify this model is local"), "missing locality warning");
  expect(!sends && q("#chat-input").value === text, "sent to a hosted model or lost the draft");
  moved = false;
  await loadMenu({force:true});
  await wait(() => q("#chat-send-btn")?.disabled === false, "local model must recover");
  q(".ref-row .ref-remove").click();
  expect(!q("#chat-input").value.includes("Morning check-in"), "could not remove reference");
  const input = q("#chat-input");
  input.value = text;
  input.dispatchEvent(new Event("input",{bubbles:true}));
  q("#chat-send-btn").click();
  await wait(() => sent, "not sent");
  expect(sent.path === "/api/dots/" + id + "/chat/routed/stream" && sent.headers.get("X-Eva-Agent-Revision") === "1" &&
    sent.body.chat_engine === "harness" && (account ? sent.body.route.profile_id === account : sent.body.chat_model === choice.selector) &&
    sent.body.message.includes("(#/chat/eva/" + sourceId + ")"), "wrong destination " + JSON.stringify(sent));
  window.fetch = real;
  return "ok";
})()
