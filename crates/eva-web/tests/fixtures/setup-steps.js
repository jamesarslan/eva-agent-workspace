// A setup that is not finished says so wherever the person looks, with the button that does it.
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
  const calls = [];
  const step = { kind:"sign_in", what:"mail.example.com", state:"open", changed:"" };
  const waits = () => step.state === "done" ? "" : "Waits for the sign-in to mail.example.com";
  const missing = () => step.state === "done" ? "" : "sign in to mail.example.com";
  const routine = () => ({ id:"cr_1", name:"Morning brief", prompt:"Read my mail.", agent:"scout", enabled:true, plugins:[],
    sites:["mail.example.com"], schedule:{ kind:"daily", time:"07:30" }, waits:waits(), next_run_at:waits() ? null : "2099-01-04T06:30:00Z" });
  let revision = 3, archived = false, small = null;
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href), body = opts.body ? JSON.parse(opts.body) : null;
    if (target.pathname === "/api/agents/setup") {
      if (!body) return Response.json({ agents:archived ? {} : { scout:{ name:"Scout", revision, signing_in:step.note === "opened", missing:missing(), steps:[step] } },
        routines:{ cr_1:{ name:"Morning brief", agent:"scout", enabled:true, thread:"th-brief", manual:false, next_run_at:routine().next_run_at,
          waits:waits(), missing:missing(), steps:[step,{ kind:"first_run", what:"", state:"failed", note:"**mail.example.com** asks for a sign-in.", changed:"2026-12-04T07:00:00.000Z" }], last:null } } });
      calls.push(body);
      if (body.op === "sign_in") return Response.json({ revision:++revision });
      return Response.json({ agent:"eva", thread:"th-main", name:"Morning brief" });
    }
    // On a Mac the agents have a small browser of their own, which is asked for once.
    if (target.pathname === "/api/local/small-browser") {
      if (body.action === "get") small = { ...small, installed:true };
      return Response.json(small);
    }
    // The window for the sign-in may be an ordinary Chrome, so Eva offers a browser of its own.
    if (target.pathname === "/api/local/sign-in-browser") {
      check(body.action === "status", "a download nobody asked for");
      return Response.json(small && { installed:false, usual:true, megabytes:191, job:null });
    }
    if (target.pathname === "/api/agents/scout/screen") {
      calls.push(body);
      if (body.op === "sign_in" && calls.filter(c => c.op === "sign_in" && c.sites).length === 1) {
        return Response.json({ error:"Google Chrome was not found." }, { status:409 });
      }
      if (body.op === "sign_in") step.note = "opened";
      else Object.assign(step,{ state:"done", note:"", changed:"2026-12-04T08:00:00.000Z" });
      const state = body.op === "sign_in" ? "open" : "signed_in";
      return Response.json({ active:false, signing_in:state === "open", sites:body.sites.map(site => ({ site, host:site, state, note:"" })) });
    }
    if (target.pathname === "/api/routines/custom" && !opts.method?.startsWith("P")) {
      return Response.json({ checked_at:"2026-12-04T07:00:00Z", timezone:"UTC", limit:50, routines:[routine()] });
    }
    return original(url, opts);
  };
  const card = () => $('.routine-card[data-routine-id="cr_1"]');
  const press = (box, name) => {
    const button = [...box.querySelectorAll("button")].find(b => b.textContent === name);
    check(button && !button.disabled, "missing button: " + name + " in " + box.innerText);
    button.click();
  };
  try {
    location.hash = "#/routines";
    await wait(() => card()?.innerText.includes("Setup not finished: sign in to mail.example.com."), "the routine does not say what is missing");
    check(card().querySelector(".routine-row-next").textContent === waits(), "the row does not say that it waits");
    check(!card().innerText.includes("Next:"), "a time is promised");
    check(card().scrollWidth <= card().clientWidth + 1, "the row overflows");
    // A window that does not open says why, and the button stays.
    press(card(), "Sign in");
    await wait(() => card().innerText.includes("Google Chrome was not found."), "the reason");
    const before = calls.length;
    small = { installed:false, megabytes:101 };
    press(card(), "Sign in");
    await wait(() => $("dialog[open] .small-browser"), "the question for the small browser");
    press($("dialog[open]"), "Not now");
    await wait(() => card().innerText.includes("Without the small browser your agents open no pages."), "what to do without it");
    check(calls.length === before, "a browser was started before the person said yes");
    press(card(), "Sign in");
    await wait(() => $("dialog[open] .small-browser"), "the question again");
    press($("dialog[open]"), "Get it, 101 MB");
    // The other browser is an offer. It can be left out, and then nobody asks again.
    await wait(() => $("dialog[open]")?.innerText.includes("Get the sign-in browser, 191 MB"), "the offer of the sign-in browser");
    check(calls.length === before, "the window opened before the answer");
    press($("dialog[open]"), "Go on without it");
    await wait(() => !$("dialog[open]") && step.note === "opened", "the sign-in after the answer");
    await wait(() => card().innerText.includes("I’ve signed in"), "the second try");
    const asked = calls.filter(c => c.op === "sign_in" && c.sites).at(-1);
    check(asked.revision === revision && asked.sites.join() === "mail.example.com", "wrong sign-in request");

    location.hash = "#/agents";
    const agent = () => $('.agent-card[data-agent="scout"]');
    await wait(() => agent()?.innerText.includes("I’ve signed in"), "the card of the agent");
    press(agent(), "Open it again");
    await wait(() => calls.filter(c => c.op === "sign_in" && c.sites).length === 3, "the window once more");
    check(!$("dialog[open]"), "the offer came again");
    await wait(() => [...agent().querySelectorAll("button")].some(b => b.textContent === "I’ve signed in" && !b.disabled), "the end of the sign-in");
    press(agent(), "I’ve signed in");
    await wait(() => !agent().innerText.includes("Setup not finished"), "the step after the sign-in");
    check(calls.at(-1).op === "signed_in", "the sign-in was not closed");

    location.hash = "#/routines";
    await wait(() => /Next: /.test(card()?.innerText || ""), "the next run after the sign-in");
    check(!card().innerText.includes("Setup not finished"), "the row still asks");
    card().querySelector(".routine-row-toggle").click();
    await wait(() => card().innerText.includes("Signed in to mail.example.com"), "the steps of the open routine");
    check([...card().querySelectorAll("button")].some(b => b.textContent === "Sign in again"), "the sign-in cannot be repeated");
    check(card().innerText.includes("That was before the step above was done.") && !card().innerText.includes("**"), "an old failure looks new");
    press(card(), "Change in chat");
    await wait(() => $("#chat-input")?.value === "Change “Morning brief”: ", "the start of the request");
    check(document.activeElement === $("#chat-input"), "the person cannot type at once");
    check(calls.at(-1).op === "discuss" && calls.at(-1).agent === "scout" && calls.at(-1).routine === "cr_1", "wrong setup");

    // With an archived agent no button is left that could only fail.
    archived = true; step.state = "open"; step.note = "";
    await new Promise(resolve => setTimeout(resolve, 5100));
    location.hash = "#/routines";
    await wait(() => card()?.innerText.includes("Its agent is archived. Restore it in Agents, under Archived."), "the archived agent");
    if (!card().querySelector(".routine-detail")) card().querySelector(".routine-row-toggle").click();
    await wait(() => card().querySelector(".routine-detail-actions"), "the open routine");
    check(![...card().querySelectorAll("button")].some(b => ["Sign in","Change in chat"].includes(b.textContent)), "a button that cannot work");
    check(card().innerText.includes("Its agent is archived."), "the open routine does not say it");
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
