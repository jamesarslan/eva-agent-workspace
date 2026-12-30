// A reply can prepare an agent and its schedule. Nothing is sent until the
// person presses Set it up, and edits survive the redraws Chat makes.
(async () => {
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
  };
  const original = window.fetch;
  const notice = "Use the card under this reply to start. Nothing has been created yet.";
  const setup = {
    agent: { name:"Morning desk", role:"Writes the brief", screen:"browser" },
    routine: { name:"Morning brief", request:"Read my mail and the news. <b>Write</b> five lines.",
      schedule:"weekdays", time:"07:30", sites:["news.example.com"], apps:["Calendar"] },
    sign_in: ["mail.example.com"],
  };
  const calls = [];
  const message = 910001;
  // A second reply changes Eva itself, which is the agent this chat talks to.
  const rules = "Never write about politics.\nWrite in Dutch.";
  const change = { agent: { name:"Eva", instructions:rules + "\nAdd <i>dry</i> humor.", screen:"off" } };
  let answer = null, changed = null, refuse = true, revision = 0;
  // What the daemon keeps with the agent and the routine.
  const mail = { kind:"sign_in", what:"mail.example.com", state:"open", changed:"" }, app = { kind:"connect", what:"Calendar", state:"open", changed:"" };
  const run = { kind:"first_run", what:"", state:"open", changed:"" };
  let windowOpen = false, checks = 0, last = null, deleted = false, routineChat = "th-brief";
  const now = () => {
    const missing = [mail.state !== "done" && "sign in to mail.example.com", app.state !== "done" && "connect Calendar"].filter(Boolean).join(" and ");
    return { agents:{ eva:{ name:"Eva", revision, signing_in:false, missing:"", steps:[] },
      ...(answer ? { "morning-desk":{ name:"Morning desk", revision:1, signing_in:windowOpen, missing:mail.state === "done" ? "" : "sign in to mail.example.com", steps:[mail] } } : {}) },
      routines:answer && !deleted ? { cr_1:{ name:"Morning brief", agent:"morning-desk", enabled:true, thread:routineChat, manual:false,
        next_run_at:missing ? null : "2027-01-04T06:15:00Z", waits:missing ? "Waits for the sign-in to mail.example.com" : "", missing, steps:[mail,app,run], last } } : {} };
  };
  const saved = [], sentRevisions = [];
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href), body = opts.body ? JSON.parse(opts.body) : null;
    check(target.origin === location.origin, "external contact");
    if (target.pathname === "/api/agents") {
      const index = await (await original(url, opts)).json();
      const options = { model:{ engine:"", profile:"", model:"", effort:"" }, fallbacks:[], full_projects:[], screen:"off", workers:4 };
      return Response.json({ ...index, agent_settings:revision ? { eva:{ revision, custom:false, archived:false, options } } : {} });
    }
    if (target.pathname === "/api/agents/setup") {
      if (!body) return Response.json(now());
      calls.push(body);
      if (body.op === "sign_in") return Response.json({ revision:1 });
      if (body.op === "discuss") return Response.json({ agent:"eva", thread:"th-main", name:"Morning brief" });
      app.state = "done";
      return Response.json(now());
    }
    if (target.pathname === "/api/routines/custom/cr_1/run") {
      last = { outcome:"done", summary:"Five lines.", at:"2027-01-03T08:00:00Z" };
      Object.assign(run,{ state:"done", changed:"2027-01-03T08:00:00Z" });
      return Response.json({ id:"run_1" });
    }
    if (target.pathname === "/api/agents/eva/suggestions" && (body.message === message + 2 || body.id === "s2")) {
      if (body.op === "list") return Response.json({ items: [{ id:"s2", message:message + 2, project:"", created:1800000100,
        thread:"th-main", draft:{ kind:"setup", title:"Make Eva funnier", text:"", jobs:[], setup:change },
        preview:{ agent:"Eva", new_agent:false, apps:[], connect:[], keeps_signins:false, changes:true, was:{ agent:"Harbor", instructions:rules } }, done:changed }] });
      calls.push(body);
      revision = 7;
      changed = { agent:{ id:"eva", name:"Eva", new:false, screen:"off", revision }, routine:null, sign_in:[], connect:[] };
      return Response.json(changed);
    }
    if (target.pathname === "/api/agents/eva/suggestions") {
      if (body.op === "list") check(body.message === message, "the card asks for its own reply");
      if (body.op === "list") return Response.json({ items: [{ id:"s1", message, project:"", created:1800000000,
        thread:"th-main", draft:{ kind:"setup", title:"Morning brief", text:"", jobs:[], setup },
        preview:{ agent:"Morning desk", new_agent:true, apps:[], connect:["Calendar"], keeps_signins:true, changes:false, was:{} }, done:answer }] });
      calls.push(body);
      if (refuse) { refuse = false; return Response.json({ error:"You already have 50 routines, which is the limit." }, { status:400 }); }
      answer = { agent:{ id:"morning-desk", name:"Morning desk", new:true, screen:"browser", revision:1 },
        routine:{ id:"cr_1", name:"Morning brief", next_run_at:"2027-01-04T06:15:00Z", enabled:true, changed:false },
        sign_in:["mail.example.com"], connect:["Calendar"] };
      return Response.json(answer);
    }
    if (target.pathname === "/api/agents/morning-desk/screen") {
      if (body.op === "status") return Response.json({ active:false, signing_in:false, sites:[] });
      calls.push(body);
      windowOpen = body.op === "sign_in";
      // The first check finds that the site still asks.
      if (windowOpen) mail.note = "opened";
      else if (++checks === 1) mail.note = "The site still asks for a sign-in.";
      else Object.assign(mail,{ state:"done", note:"" });
      const state = windowOpen ? "open" : mail.state === "done" ? "signed_in" : "asks";
      return Response.json({ active:false, signing_in:windowOpen, sites:body.sites.map(site => ({ site, host:site, state, note:"", checked_at:"" })) });
    }
    if (/\/chat(\/routed)?\/stream$/.test(target.pathname)) {
      // The daemon refuses a message that names older settings of the agent.
      const named = new Headers(opts.headers).get("X-Eva-Agent-Revision");
      sentRevisions.push(named);
      if (Number(named) !== revision) {
        return Response.json({ error:"The conversation changed. Review the latest messages before sending again.", code:"chat_changed" }, { status:409 });
      }
      const id = message + saved.length, card = id < message + 4;
      const reply = { id, sender:"assistant", model_used:"demo", content:card ? "I prepared it below." : "Tomorrow at eight.",
        notices:card ? [{ kind:"agent_setup", text:notice }] : [] };
      saved.push({ id:id - 1, sender:"user", content:body.message, turn_outcome:"done",
        route_engine:body.chat_engine || null, route_model:body.chat_model || null }, reply);
      // A run that this message started writes into the same chat, and no answer of the chat names it.
      if (routineChat === "th-main") saved.push({ id:message + 900, sender:"assistant", model_used:"demo", content:"Five lines for today.", notices:[] });
      return new Response("event: reply\ndata: " + JSON.stringify({ reply }) + "\n\n",
        { headers:{ "content-type":"text/event-stream" } });
    }
    if (saved.length && /\/messages$/.test(target.pathname)) {
      // As the daemon does it: without this choice a notice is part of the text as well.
      const separate = target.searchParams.get("notices") === "separate";
      return Response.json({ messages:saved.map(m => separate || !m.notices?.length ? m
        : { ...m, content:m.content + "\n\n" + m.notices.map(n => n.text).join("\n") }) });
    }
    return original(url, opts);
  };
  try {
    location.hash = "#/";
    const card = () => [...document.querySelectorAll(".setup-card")].at(-1);
    // The button is where a person can press it, not under the message box.
    const reachable = name => {
      const button = [...card().querySelectorAll("button")].find(b => b.textContent === name);
      const at = button?.getBoundingClientRect();
      return Boolean(at) && button.contains(document.elementFromPoint(at.x + at.width / 2, at.y + at.height / 2));
    };
    const say = async text => {
      await wait(() => !$("#chat-stop-btn"), "the end of the last answer");
      $("#chat-input").value = text;
      $("#chat-input").dispatchEvent(new Event("input", { bubbles:true }));
      await wait(() => $("#chat-send-btn:enabled"), "composer");
      $("#chat-send-btn").click();
    };
    const press = name => {
      const button = [...card().querySelectorAll("button")].find(b => b.textContent === name);
      check(button && !button.disabled, "missing button: " + name + " in " + card().innerText);
      button.click();
    };
    await wait(() => $('.chat-thread-item[aria-current="true"]') && $("#chat-input"), "a saved conversation");
    await say("Write me a brief every weekday");
    // This request opens the local schedule editor first. The assistant's
    // setup card still needs to work when the person chooses a normal reply.
    const chat = () => [...document.querySelectorAll("#chat-schedule[open] button")]
      .find(b => b.textContent === "Send as chat");
    await wait(chat, "send a scheduling request as chat");
    check(!saved.length && !calls.length, "sent before choosing chat");
    chat().click();
    await wait(() => card()?.innerText.includes("Morning desk"), "setup card");
    await wait(() => reachable("Set it up"), "Set it up is not where a person can press it");
    const text = card().innerText;
    for (const part of ["Not started yet","Weekdays at","news.example.com","<b>Write</b>","Sign in to mail.example.com","Connect Calendar","cannot click"]) {
      check(text.includes(part), "card leaves out: " + part + "\n" + text);
    }
    check(!$(".chat-msg-notice[data-notice-kind=agent_setup]"), "the notice repeats the card");
    check(!calls.length, "something was created without a click");
    check(card().scrollWidth <= card().clientWidth + 1, "card overflows");

    press("Change");
    const time = card().querySelector("input[type=time]");
    time.value = "06:15";
    time.dispatchEvent(new Event("input", { bubbles:true }));
    const when = card().querySelector('select[aria-label="When"]');
    when.value = "weekly";
    when.dispatchEvent(new Event("change", { bubbles:true }));
    const days = () => [...card().querySelectorAll(".schedule-days button")];
    check(days().length === 7 && days()[0].getAttribute("aria-pressed") === "true", "day choices");
    days()[3].click();
    check(card().scrollWidth <= card().clientWidth + 1, "day choices overflow");
    // Another page and back must not lose the edit.
    location.hash = "#/settings";
    await wait(() => !card(), "left Chat");
    location.hash = "#/";
    await wait(() => card()?.querySelector("input[type=time]")?.value === "06:15", "the edit after coming back");

    press("Set it up");
    await wait(() => card().innerText.includes("50 routines"), "the reason it could not be set up");
    check(card().querySelector("input[type=time]").value === "06:15", "a failure dropped the edit");
    press("Set it up");
    await wait(() => card().classList.contains("done"), "finished card");
    check(calls.length === 2 && calls[1].op === "apply" && calls[1].id === "s1", "wrong request");
    check(calls[1].setup.routine.schedule === "weekly" && calls[1].setup.routine.on === "mon,thu", "days were not sent");
    check(calls[1].setup.routine.time === "06:15" && calls[1].setup.agent.name === "Morning desk", "edits were not sent");

    // What is missing stands on the card, with the button for each step.
    const says = text => wait(() => card().innerText.includes(text), text);
    await says("Setup not finished");
    check(card().innerText.includes("Waits for the sign-in to mail.example.com. It starts by itself afterwards."), "it does not say that it waits");
    press("Sign in");
    await says("A browser window is open for Morning desk");
    check(calls.at(-1).op === "sign_in" && calls.at(-1).revision === 1 && calls.at(-1).sites.join() === "mail.example.com", "wrong sign-in request");
    press("I’ve signed in");
    await says("The site still asks for a sign-in.");
    check(calls.at(-1).op === "signed_in" && calls.at(-1).sites.join() === "mail.example.com", "the window was left open");
    press("Sign in");
    await says("A browser window is open for Morning desk");
    press("I’ve signed in");
    await says("Signed in to mail.example.com");
    check(card().querySelector('a[href="#/connections"]'), "no way to connect the app");
    press("Check again");
    await says("Calendar is connected");
    check(/is on\. Next run: .+ at /.test(card().innerText), "next run: " + card().innerText);
    press("Run now");
    await says("It ran, not checked");
    // Every step can be done again.
    for (const again of ["Sign in again","Check again","Try it once now"]) {
      check([...card().querySelectorAll("button")].some(b => b.textContent === again && !b.disabled), "no " + again);
    }
    press("Change in chat");
    await wait(() => card() && $("#chat-input")?.value === "Change “Morning brief”: ", "the start of the request");
    check(calls.at(-1).op === "discuss" && calls.at(-1).routine === "cr_1", "wrong chat");
    // Unfinished text of the person is never replaced.
    $("#chat-input").value = "My own text";
    $("#chat-input").dispatchEvent(new Event("input", { bubbles:true }));
    press("Change in chat");
    await new Promise(resolve => setTimeout(resolve, 200));
    await wait(card, "the card after the chat was opened again");
    check($("#chat-input").value === "My own text", "a draft was replaced");

    // The card shows the rules that would go next to the ones that would come.
    await say("Make yourself a bit funnier");
    await wait(() => card()?.innerText.includes("Make Eva funnier"), "the card of the second reply");
    const shown = card().innerText;
    for (const part of ["Changes a saved agent","How it works","Add <i>dry</i> humor.","Until now",rules,"Until now this routine belonged to Harbor"]) {
      check(shown.includes(part), "the change leaves out: " + part + "\n" + shown);
    }
    await wait(() => reachable("Save the change"), "Save the change is not where a person can press it");
    press("Change");
    const text2 = card().querySelector("textarea");
    check(text2.value.includes("dry") && card().innerText.includes("Until now"), "instructions cannot be edited next to the old ones");
    text2.value = rules + "\nAdd humor.";
    text2.dispatchEvent(new Event("input", { bubbles:true }));
    routineChat = "th-main";
    press("Save the change");
    await wait(() => card().classList.contains("done"), "saved change");
    check(calls.at(-1).was.instructions === rules && calls.at(-1).setup.agent.instructions.endsWith("Add humor."), "what it replaces was not sent");

    // The chat goes on with the new settings of its agent.
    await say("Thanks, when does it run first?");
    await wait(() => document.body.innerText.includes("Tomorrow at eight."), "the next answer after a setup");
    check(sentRevisions.join() === "0,0,7", "revisions sent: " + sentRevisions);
    // This is the routine's own chat: what a run wrote meanwhile appears under the reply by itself.
    await wait(() => document.body.innerText.includes("Five lines for today."), "the answer of the run");
    check(document.body.innerText.indexOf("Tomorrow at eight.") < document.body.innerText.indexOf("Five lines for today."), "the run stands above the reply");

    // Opened again, the finished card does not stand under "Nothing has been created yet".
    location.hash = "#/settings";
    await wait(() => !card(), "left Chat again");
    location.hash = "#/";
    await wait(() => document.querySelectorAll(".setup-card.done").length === 2, "finished cards after coming back");
    check(!$("#main-content").innerText.includes("Nothing has been created yet"), "the notice is part of the reply");
    // An old card shows today's state. A run that failed takes the green away.
    const again = async (why, probe) => {
      await new Promise(resolve => setTimeout(resolve, 5100));
      location.hash = "#/settings";
      await wait(() => !card(), "left Chat before: " + why);
      location.hash = "#/";
      await wait(probe, why);
    };
    Object.assign(run, { state:"failed", note:"Could not read the page." });
    last = { outcome:"failed", summary:"Could not read the page.", at:"2027-01-03T08:00:00Z" };
    const brief = () => [...document.querySelectorAll(".setup-card.done")].find(c => c.innerText.includes("Morning brief"));
    await again("the card says that the run failed", () => brief()?.innerText.includes("The last run failed"));
    check(!brief().querySelector(".studio-chip.ok") && brief().classList.contains("todo"), "a failed run stands under a green mark");
    deleted = true;
    await new Promise(resolve => setTimeout(resolve, 5100));
    location.hash = "#/settings";
    await wait(() => !card(), "left Chat a third time");
    location.hash = "#/";
    await wait(() => $(".setup-card")?.innerText.includes("Morning brief was deleted."), "the old card still says that it runs");
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
