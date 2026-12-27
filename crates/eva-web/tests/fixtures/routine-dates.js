// Days of a month, every few weeks and several times a day look the same on the card in Chat and in
// Routines: in Eva's own words, with the next three times. The fields of both ask Eva for them again.
(async () => {
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      check(performance.now() < end, why + "\n" + ($(".setup-card") || $(".view") || document.body).innerText);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
  };
  const original = window.fetch;
  const words = "On the first Monday of each month at 09:00";
  const next = ["2027-01-04T09:00:00+01:00","2027-02-01T09:00:00+01:00","2027-03-01T09:00:00+01:00"];
  const day = (y, m, d) => new Date(y,m - 1,d).toLocaleDateString([],{ weekday:"short",month:"short",day:"numeric" });
  const said = "Next: " + [day(2027,1,4),day(2027,2,1),day(2027,3,1)].join(" · ");
  const setup = { routine:{ name:"Invoices", request:"List open invoices.", schedule:"monthly", on:"first mon", time:"09:00" } };
  const asked = [], applied = [], saved = [], messages = [];
  let routines = [{ id:"cr_m", name:"Invoices", prompt:"List open invoices.", agent:"eva", enabled:true, plugins:[], sites:[], words,
    schedule:{ kind:"monthly", time:"09:00", on:"first mon" }, updated_at:"2026-12-04T07:00:00Z", next_run_at:next[0] }];
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href), body = opts.body ? JSON.parse(opts.body) : null;
    check(target.origin === location.origin, "external contact");
    if (target.pathname === "/api/agents/eva/suggestions") {
      if (body.op === "list") return Response.json({ items:[{ id:"s7", message:body.message, project:"", created:1800000000, thread:"th-main",
        draft:{ kind:"setup", title:"Invoices", text:"", jobs:[], setup }, done:null,
        preview:{ agent:"Eva", new_agent:false, apps:[], connect:[], keeps_signins:false, changes:false, was:{}, words, next } }] });
      applied.push(body);
      return Response.json({ error:"Not in this test." }, { status:400 });
    }
    if (target.pathname === "/api/routines/custom/when") {
      asked.push(body);
      if (body.time.includes("23:")) return Response.json({ error:"Choose another time.", field:"schedule" }, { status:400 });
      const on = / every \d+ weeks$/.test(body.on) ? body.on + " from 2027-01-01" : body.on;
      const times = body.time.split(",").length > 1 ? body.time.split(",").slice(0,3).map(t => "2027-01-01T" + t + ":00+01:00") : next;
      return Response.json({ schedule:{ kind:body.kind, time:body.time, on }, words, next:times });
    }
    if (target.pathname === "/api/routines/custom/draft") return Response.json({ understood:"Manual (only when started by hand)", unsure:true, cannot:"Every 90 minutes",
      routine:{ name:"Check the build", prompt:body.text, agent:"eva", schedule:{ kind:"manual" }, enabled:true, plugins:[] } });
    if (target.pathname === "/api/routines/custom/capabilities") return Response.json({ note:"This routine has no folder of yours and cannot run commands.", warning:false });
    if (target.pathname.startsWith("/api/routines/custom")) {
      if (body) {
        saved.push(body);
        routines = [{ ...routines[0], schedule:body.schedule }];
        return Response.json({ routine:routines[0] });
      }
      if (target.pathname === "/api/routines/custom") return Response.json({ checked_at:"2026-12-04T07:00:00Z", timezone:"UTC", limit:50, routines });
    }
    if (/\/chat(\/routed)?\/stream$/.test(target.pathname)) {
      const reply = { id:930002, sender:"assistant", model_used:"demo", content:"I prepared it below.", notices:[{ kind:"agent_setup", text:"Use the card." }] };
      messages.push({ id:930001, sender:"user", content:body.message, turn_outcome:"done" }, reply);
      return new Response("event: reply\ndata: " + JSON.stringify({ reply }) + "\n\n", { headers:{ "content-type":"text/event-stream" } });
    }
    if (messages.length && /\/messages$/.test(target.pathname)) return Response.json({ messages });
    return original(url, opts);
  };
  const press = (box, name) => {
    const button = [...box.querySelectorAll("button")].find(b => b.textContent === name);
    check(button && !button.disabled, "missing button: " + name + " in " + box.innerText);
    button.click();
  };
  const choose = (box, label, value) => {
    const field = [...box.querySelectorAll("select, input")].filter(f => f.getAttribute("aria-label") === label && !f.hidden).at(-1);
    check(field, "no field " + label + " in " + box.innerText);
    field.value = value;
    check(field.value === value, "no choice " + value + " in " + label);
    field.dispatchEvent(new Event(field.localName === "select" ? "change" : "input", { bubbles:true }));
  };
  const fits = (box, why) => check(box.scrollWidth <= box.clientWidth + 1, why + " overflows: " + box.scrollWidth + " in " + box.clientWidth);
  try {
    location.hash = "#/";
    const card = () => $(".setup-card");
    await wait(() => $('.chat-thread-item[aria-current="true"]') && $("#chat-input"), "a saved conversation");
    $("#chat-input").value = "On the first Monday of each month list open invoices";
    $("#chat-input").dispatchEvent(new Event("input", { bubbles:true }));
    await wait(() => $("#chat-send-btn:enabled"), "composer");
    $("#chat-send-btn").click();
    await wait(() => card()?.innerText.includes(words), "the schedule in words");
    check(card().innerText.includes(said), "the next dates: " + said + "\n" + card().innerText);
    check(!asked.length, "the card asks for what it was given");

    press(card(), "Change");
    await wait(() => card().innerText.includes(said), "the next dates in the form");
    fits(card(), "the days of a month");
    choose(card(), "Day of the week", "fri");
    press(card(), "Add a day");
    choose(card(), "Day of the month", "15");
    await wait(() => asked.at(-1).on === "first fri,15", "the days were not asked for");
    choose(card(), "When", "weeks");
    check(card().querySelectorAll(".schedule-days button").length === 7, "no days of the week");
    choose(card(), "How often", "3");
    await wait(() => card().querySelector('input[aria-label="First day"]')?.value === "2027-01-01", "the first day");
    fits(card(), "every few weeks");
    press(card(), "Set it up");
    await wait(() => applied.length, "nothing was sent");
    check(applied[0].setup.routine.schedule === "weekly" && applied[0].setup.routine.on === "mon every 3 weeks", "wrong days: " + JSON.stringify(applied[0].setup));

    location.hash = "#/routines";
    const row = () => $('.routine-card[data-routine-id="cr_m"]');
    await wait(row, "the routine");
    check(row().innerText.includes(words), "the page has other words: " + row().innerText);
    row().querySelector(".routine-row-toggle").click();
    await wait(() => [...row().querySelectorAll("button")].some(b => b.textContent === "Edit"), "Edit");
    press(row(), "Edit");
    const form = () => $("#routine-editor-form");
    await wait(() => form()?.innerText.includes(said), "the next dates in the editor");
    press(form(), "Add a time");
    await wait(() => asked.at(-1).time === "09:00,12:00" && asked.at(-1).id === "cr_m", "the second time");
    await wait(() => /Next: .+ · /.test(form().querySelector(".schedule-next").textContent), "the times of one day");
    choose(form(), "Time of day", "23:00");
    await wait(() => form().innerText.includes("Choose another time."), "the reason");
    choose(form(), "Time of day", "15:00");
    fits(form(), "the editor");
    press(form(), "Save");
    await wait(() => saved.length, "it was not saved");
    check(JSON.stringify(saved[0].schedule) === JSON.stringify({ kind:"monthly", time:"09:00,15:00", on:"first mon" }), "wrong schedule: " + JSON.stringify(saved[0].schedule));

    // What no schedule keeps is said in the words of the person.
    await wait(() => $("#routines-new-btn"), "New routine");
    $("#routines-new-btn").click();
    await wait(() => $("#routine-draft-input"), "the sentence");
    $("#routine-draft-input").value = "Every 90 minutes, check the build";
    $("#routine-draft-input").dispatchEvent(new Event("input", { bubbles:true }));
    $("#routine-draft-continue").click();
    await wait(() => form()?.innerText.includes("Eva has no schedule for “Every 90 minutes”"), "what Eva cannot keep");
    check($("#routine-field-schedule-kind").value === "manual", "another schedule was chosen");
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
