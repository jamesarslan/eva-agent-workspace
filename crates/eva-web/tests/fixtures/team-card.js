// A reply can prepare a team. One card shows who does what, when, and who gets the result, and one
// press sends all of it. Afterwards every page says who starts after whom.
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
  const message = 910101;
  const setup = { team:[
    { agent:{ name:"Tender analyst", role:"Checks <b>each</b> tender", model:"" }, routine:{ name:"Tender analyst", request:"Say which are worth an offer.", schedule:"after_routine", on:"team:1", model:"" }, sign_in:[] },
    { agent:{ name:"Tender scout", role:"Finds new tenders", model:"" }, routine:{ name:"Tender scout", request:"Search for new tenders.", schedule:"weekdays", time:"07:30", model:"" }, sign_in:[] },
  ] };
  const seen = (member, place, hands_to) => ({ member, place, hands_to, new_agent:true, apps:[], connect:[], changes:false, was:{}, keeps_signins:false });
  const preview = { order:[1,0], changes:false, team:[seen("Tender analyst","Tender scout",[]),seen("Tender scout",null,["Tender analyst"])] };
  const analyst = { id:"cr_b", name:"Tender analyst", prompt:"Say which are worth an offer.", agent:"tender-analyst", enabled:true, plugins:[], sites:[],
    schedule:{ kind:"after_routine", on:"cr_a" }, after:{ name:"Tender scout", enabled:true }, handed:{ at:"2026-12-04T07:31:00Z", from:"Tender scout", to:"Tender analyst", state:"started" } };
  const scout = { id:"cr_a", name:"Tender scout", prompt:"Search for new tenders.", agent:"tender-scout", enabled:true, plugins:[], sites:[],
    schedule:{ kind:"weekdays", time:"07:30" }, next_run_at:"2099-01-04T06:30:00Z", handed:{ ...analyst.handed, state:"skipped", reason:"Tender analyst was switched off." } };
  const page = { id:"cr_p", name:"Tender page", prompt:"Tell me.", agent:"scout", enabled:true, plugins:[], sites:[],
    schedule:{ kind:"page_changes", on:"https:" + "//example.com/tenders", hours:3 }, seen:{ checked_at:"2026-12-04T07:00:00Z", changed_at:"2026-12-04T07:00:00Z", text:"Road works, closes 12 May" } };
  const files = { ...page, id:"cr_f", name:"Invoices", schedule:{ kind:"new_files", on:"/home/user/inbox" }, seen:{ checked_at:"2026-12-04T07:00:00Z" } };
  let done = null, saved = null, said = null;
  const calls = [];
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href), body = opts.body ? JSON.parse(opts.body) : null;
    check(target.origin === location.origin, "external contact");
    if (target.pathname === "/api/agents/setup") {
      const own = (r, after) => ({ name:r.name, agent:r.agent, enabled:true, thread:"th", manual:false, next_run_at:r.next_run_at || null, waits:"", missing:"", steps:[], last:null, ...after });
      return Response.json({ agents:{ "tender-scout":{ name:"Tender scout", revision:1, missing:"", steps:[] }, "tender-analyst":{ name:"Tender analyst", revision:1, missing:"", steps:[] } },
        routines:done ? { cr_a:own(scout), cr_b:own(analyst,{ after:"cr_a" }) } : {} });
    }
    if (target.pathname === "/api/agents/eva/suggestions") {
      if (body.op === "list") return Response.json({ items:[{ id:"t1", message, project:"", created:1800000000, thread:"th-main",
        draft:{ kind:"setup", title:"Tender desk", text:"", jobs:[], setup }, preview, done }] });
      calls.push(body);
      done = { members:[{ agent:{ id:"tender-scout", name:"Tender scout" }, routine:scout, sign_in:[], connect:[] },
        { agent:{ id:"tender-analyst", name:"Tender analyst" }, routine:{ ...analyst, after:"Tender scout" }, sign_in:[], connect:[] }] };
      return Response.json(done);
    }
    if (target.pathname === "/api/routines/custom/cr_b" && opts.method === "PUT") {
      saved = body;
      return Response.json({ ...analyst, ...body });
    }
    if (target.pathname === "/api/routines/custom" && (opts.method || "GET") === "GET") {
      return Response.json({ checked_at:"2026-12-04T07:00:00Z", timezone:"UTC", limit:50, routines:[scout,analyst,page,files] });
    }
    if (/\/chat(\/routed)?\/stream$/.test(target.pathname)) {
      const reply = { id:message, sender:"assistant", model_used:"demo", content:"The team is ready.",
        notices:[{ kind:"agent_setup", text:"Use the card under this reply to start. Nothing has been created yet." }] };
      said = [{ id:message - 1, sender:"user", content:body.message, turn_outcome:"done" },reply];
      return new Response("event: reply\ndata: " + JSON.stringify({ reply }) + "\n\n",{ headers:{ "content-type":"text/event-stream" } });
    }
    if (said && /\/messages$/.test(target.pathname)) return Response.json({ messages:said });
    return original(url, opts);
  };
  const card = () => $(".setup-card");
  const row = id => $(`.routine-card[data-routine-id="${id}"]`);
  try {
    location.hash = "#/";
    await wait(() => $("#chat-input"), "the chat");
    $("#chat-input").value = "Create a small team.";
    $("#chat-input").dispatchEvent(new Event("input",{ bubbles:true }));
    await wait(() => $("#chat-send-btn:enabled"), "composer");
    $("#chat-send-btn").click();
    await wait(() => card()?.innerText.includes("Tender desk"), "the card of the team");
    const who = [...card().querySelectorAll(".team-member")];
    check(who.length === 2 && who[0].innerText.includes("Tender scout") && who[1].innerText.includes("Tender analyst"), "the first one to work stands on top");
    check(!who[0].innerText.includes("Each result to") && who[1].innerText.includes("After Tender scout"), "who gets the result, said once");
    check(card().innerText.includes("2 agents, not started yet") && who[1].innerText.includes("Checks <b>each</b> tender"), "the texts of the model stay texts");
    check(!card().innerText.includes("Your default model"), "the usual model needs no line");
    check(card().scrollWidth <= card().clientWidth + 1, "the card overflows");
    const press = [...card().querySelectorAll("button")].filter(b => b.textContent === "Set it up");
    check(press.length === 1, "one button for all of them");
    press[0].click();
    await wait(() => card().innerText.includes("Tender analyst starts when Tender scout has a result."), "the finished team");
    check(calls.length === 1 && calls[0].op === "apply" && calls[0].id === "t1", "one press is one request");

    location.hash = "#/routines";
    await wait(() => row("cr_b"), "the routines");
    check(row("cr_b").innerText.includes("After Tender scout") && row("cr_b").innerText.includes("Got the last result of Tender scout"), "the hand-over");
    check(row("cr_a").innerText.includes("The last result did not start Tender analyst: Tender analyst was switched off"), "why it did not start");
    check(row("cr_p").innerText.includes("When example.com/tenders changes") && row("cr_p").innerText.includes("Seen last: Road works, closes 12 May"), "the page");
    check(row("cr_f").innerText.includes("When a file arrives, changes or is deleted in ~/inbox") && row("cr_f").innerText.includes("Nothing new so far."), "the folder");
    row("cr_b").querySelector(".routine-row-toggle").click();
    await wait(() => row("cr_b").innerText.includes("Works in a team: Tender scout → Tender analyst"), "the team in one line");
    [...row("cr_b").querySelectorAll("button")].find(b => b.textContent === "Edit").click();
    await wait(() => $("#routine-field-schedule-kind"), "the form");
    const kind = $("#routine-field-schedule-kind");
    check(kind.value === "after_routine" && $("#routine-field-schedule-on").value === "cr_a", "the saved start");
    check(![...$("#routine-field-schedule-on").options].some(o => o.value === "cr_b"), "a routine cannot start after itself");
    kind.value = "new_files"; kind.dispatchEvent(new Event("change",{ bubbles:true }));
    await wait(() => $("#routine-field-schedule-on")?.tagName === "INPUT", "the field for a folder");
    const folder = $("#routine-field-schedule-on");
    check(folder.value === "", "the old start is not a folder");
    folder.value = "~/inbox"; folder.dispatchEvent(new Event("input",{ bubbles:true }));
    folder.closest("form").requestSubmit();
    await wait(() => saved, "the saved change");
    check(saved.schedule.kind === "new_files" && saved.schedule.on === "~/inbox", "sent: " + JSON.stringify(saved.schedule));
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
