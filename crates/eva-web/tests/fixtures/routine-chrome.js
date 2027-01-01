// A routine reads in the person's own Chrome only after they saw the terms and chose it. The card
// leads through the steps in Chrome, and one click ends it for the routine.
(async () => {
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      check(performance.now() < end, why + "\n" + ($(".setup-card") || $(".routine-card") || document.body).innerText);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
  };
  const original = window.fetch;
  const setup = { routine:{ name:"Morning mail", request:"Read my mail.", schedule:"daily", time:"07:30", sites:["mail.example.com"] }, sign_in:["mail.example.com"] };
  const site = { kind:"chrome_site", what:"mail.example.com", state:"open", changed:"" };
  const chrome = { kind:"chrome", what:"", state:"open", next:"share", changed:"" };
  const plugin = { id:"my-chrome", label:"My Chrome", added:false, transport:"stdio", accounts:[], setup:{ installable:true, installed:false } };
  const calls = [], saved = [], refreshed = [];
  let revision = 0;
  window.addEventListener("eva:setup", () => refreshed.push(revision));
  let answer = null, browser = "my_chrome", missing = "share My Chrome with Eva and sign in to mail.example.com", waits = "Waits for My Chrome to be shared with Eva and for the sign-in to mail.example.com";
  const next = (step, todo) => { chrome.next = step; chrome.state = step ? "open" : "done"; missing = todo; waits = todo && "Waits for " + todo; };
  const routine = () => ({ id:"cr_9", name:"Morning mail", prompt:"Read my mail.", agent:"eva", enabled:true, plugins:[], sites:["mail.example.com"], browser,
    schedule:{ kind:"daily", time:"07:30" }, waits, updated_at:"2026-12-04T07:00:00Z", next_run_at:waits ? null : "2099-01-04T06:30:00Z" });
  let ownAsks = false;
  const steps = () => browser === "own" ? ownAsks ? [{ kind:"sign_in", what:"mail.example.com", state:"open", changed:"" }] : [] : [chrome, ...(browser === "ended" ? [] : [site])];
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href), body = opts.body ? JSON.parse(opts.body) : null;
    check(target.origin === location.origin, "external contact");
    if (target.pathname === "/api/agents/setup") {
      if (body) {
        calls.push(body);
        if (body.op === "check") next(plugin.accounts[0]?.enabled_harnesses.length ? chrome.next === "share" ? "switch" : "connect" : "share", "your Allow in Chrome");
        if (body.op === "chrome") next("", "");
        if (body.op === "chrome_sites") {
          next("", "");
          if (site.note) Object.assign(site, { state:"done", note:"" });
          else { site.note = "The site still asks for a sign-in. Its tab is open in your Chrome."; missing = "sign in to mail.example.com"; waits = "Waits for the sign-in to mail.example.com"; }
        }
        if (body.op === "browser") {
          browser = body.browser;
          // The agent gets a screen and keeps sign-ins, which are new settings.
          if (browser === "own") revision = 4;
          if (browser === "ended") next("choose", "a browser you choose for it"); else next(browser === "own" ? "" : "connect", browser === "own" ? "" : "your Allow in Chrome");
        }
      }
      return Response.json({ has_chrome:true, agents:{ eva:{ name:"Eva", revision, signing_in:false, missing:"", steps:[] } }, routines:answer ? { cr_9:{ name:"Morning mail",
        agent:"eva", enabled:true, thread:"th", manual:false, next_run_at:routine().next_run_at, waits, missing, browser, sites:["mail.example.com"], steps:steps(), last:null } } : {} });
    }
    if (target.pathname === "/api/agents/eva/suggestions") {
      if (body.op === "list") return Response.json({ items:[{ id:"s9", message:body.message, project:"", created:1800000000, thread:"th-main",
        draft:{ kind:"setup", title:"Morning mail", text:"", jobs:[], setup }, done:answer,
        preview:{ agent:"Eva", new_agent:false, apps:[], connect:[], keeps_signins:true, changes:false, was:{}, browser:"my_chrome", has_chrome:true } }] });
      calls.push(body);
      answer = { agent:{ id:"eva", name:"Eva", new:false, screen:"off", revision:0 }, routine:{ id:"cr_9", name:"Morning mail", next_run_at:null, enabled:true, changed:false }, sign_in:[], connect:[], browser:"my_chrome" };
      return Response.json(answer);
    }
    if (target.pathname === "/api/local/plugins") return Response.json({ plugins:[plugin], agents:[] });
    if (target.pathname.startsWith("/api/local/plugins/accounts")) {
      calls.push(body);
      if (opts.method === "POST") plugin.accounts = [{ id:"c9", label:"My Chrome", name:"my-chrome", ready:true, enabled_harnesses:[], allowed_tools:[], fields:{} }];
      else plugin.accounts[0].enabled_harnesses = body.enabled_harnesses;
      return Response.json({ ok:true, account:plugin.accounts[0] });
    }
    if (target.pathname.startsWith("/api/routines/custom")) {
      if (opts.method === "PUT") {
        check(new Headers(opts.headers).get("X-Eva-Agent") === "active", "Eva would refuse this choice");
        calls.push(body);
        browser = body.browser;
        return Response.json({ routine:routine() });
      }
      if (target.pathname === "/api/routines/custom") return Response.json({ checked_at:"2026-12-04T07:00:00Z", timezone:"UTC", limit:50, routines:[routine()] });
    }
    if (/\/chat(\/routed)?\/stream$/.test(target.pathname)) {
      const reply = { id:920002, sender:"assistant", model_used:"demo", content:"I prepared it below.", notices:[{ kind:"agent_setup", text:"Use the card." }] };
      saved.push({ id:920001, sender:"user", content:body.message, turn_outcome:"done" }, reply);
      return new Response("event: reply\ndata: " + JSON.stringify({ reply }) + "\n\n", { headers:{ "content-type":"text/event-stream" } });
    }
    if (saved.length && /\/messages$/.test(target.pathname)) return Response.json({ messages:saved });
    return original(url, opts);
  };
  const press = (box, name) => {
    const button = [...box.querySelectorAll("button")].find(b => b.textContent === name);
    check(button && !button.disabled, "missing button: " + name + " in " + box.innerText);
    button.click();
  };
  const pick = (box, value) => { const radio = box.querySelector('.browser-choice input[value="' + value + '"]'); check(radio, "no choice " + value); radio.click(); };
  try {
    location.hash = "#/";
    const card = () => $(".setup-card");
    const says = text => wait(() => card()?.innerText.includes(text), "the card does not say: " + text);
    await wait(() => $('.chat-thread-item[aria-current="true"]') && $("#chat-input"), "a saved conversation");
    $("#chat-input").value = "Read my mail every morning";
    $("#chat-input").dispatchEvent(new Event("input", { bubbles:true }));
    await wait(() => $("#chat-send-btn:enabled"), "composer");
    $("#chat-send-btn").click();

    // Chrome comes first, and the card says in plain words what a click agrees to.
    await says("Use my Chrome");
    check(card().querySelector('.browser-choice input[value="my_chrome"]').checked, "their Chrome is not proposed");
    for (const part of ["mail.example.com in your own Chrome","only opens and reads","cannot click, type, send","your other tabs","goes to the model","Stop sharing in Connectors","Be signed in to mail.example.com"]) {
      check(card().innerText.includes(part), "the terms leave out: " + part);
    }
    pick(card(), "own");
    await says("Sign in to mail.example.com");
    check(!card().innerText.includes("only opens and reads"), "the terms stay with the other browser");
    pick(card(), "my_chrome");
    check(!calls.length, "something was sent without a click");
    check(card().scrollWidth <= card().clientWidth + 1, "the choice overflows");
    press(card(), "Set it up");
    await says("Share My Chrome with Eva");
    check(calls[0].op === "apply" && calls[0].setup.routine.browser === "my_chrome", "the choice was not sent");

    // Each step has one button, and the next one follows by itself.
    press(card(), "Share with Eva");
    await says("Turn on remote debugging in Chrome");
    check(calls[1].service === "my-chrome" && calls[1].install_adapter === true && !calls[1].enabled_harnesses.length, "wrong account");
    check(calls[2].enabled_harnesses.join() === "eva", "not shared");
    check(card().innerText.includes("chrome://inspect/#remote-debugging") && !card().querySelector('a[href^="chrome:"]'), "no address to copy");
    press(card(), "Check again");
    await says("Choose Allow there.");
    press(card(), "Connect Chrome");
    await says("The site still asks for a sign-in. Its tab is open in your Chrome.");
    check(calls.at(-1).op === "chrome_sites" && calls.at(-1).routine === "cr_9", "the websites were not opened");
    press(card(), "Open and check");
    await says("It opens without asking for a sign-in.");
    check(!card().classList.contains("todo") && /Next run/.test(card().innerText), "it is not finished: " + card().innerText);

    // The other browser is one click away. Chat learns the new settings of the agent, or its next
    // message would be refused.
    const before = refreshed.length;
    press(card(), "Use Eva’s own browser");
    await says("Reads mail.example.com in Eva’s own browser.");
    check(calls.at(-1).op === "browser" && calls.at(-1).browser === "own", "wrong browser");
    check(refreshed.length === before + 1 && refreshed.at(-1) === 4, "Chat keeps the old settings of the agent");
    press(card(), "Use my Chrome");
    await says("only opens and reads them, in tabs of its own that it closes again");
    press(card(), "Use my Chrome for this routine");
    await says("Connect Chrome");
    press(card(), "Connect Chrome");
    await says("Your Chrome is connected");
    check(refreshed.length === before + 1, "Chat was read again without a reason");

    // The page of the routine says where it reads, and one click ends it.
    location.hash = "#/routines";
    const row = () => $('.routine-card[data-routine-id="cr_9"]');
    await wait(row, "the routine");
    row().querySelector(".routine-row-toggle").click();
    await wait(() => row().innerText.includes("Reads mail.example.com in your Chrome. It only opens and reads them, in tabs of its own."), "where it reads");
    press(row(), "Stop reading in my Chrome");
    await wait(() => row().innerText.includes("Choose where it reads"), "the end");
    check(calls.at(-1).op === "browser" && calls.at(-1).browser === "ended", "wrong end");
    // Taking it back shows the terms again first.
    press(row(), "Use my Chrome");
    await wait(() => row().innerText.includes("only opens and reads them"), "the terms");
    check(calls.at(-1).browser === "ended", "it started without the terms");
    press(row(), "Use my Chrome for this routine");
    await wait(() => row().innerText.includes("Connect Chrome"), "the choice");
    check(calls.at(-1).browser === "my_chrome", "wrong choice");
    check(row().scrollWidth <= row().clientWidth + 1, "the routine overflows");

    // A sign-in that is still open in the agent's own browser offers their Chrome first.
    ownAsks = true;
    press(row(), "Use Eva’s own browser");
    await wait(() => row().innerText.includes("In your own Chrome you may be signed in already."), "the offer");
    check([...row().querySelectorAll(".setup-list button")].slice(0, 2).map(b => b.textContent).join() === "Use my Chrome,Sign in", "their Chrome is not first");
    check(!row().innerText.includes("Reads mail.example.com in Eva’s own browser"), "the same choice twice");
    press($(".routine-card .setup-list"), "Use my Chrome");
    await wait(() => $(".routine-card .setup-list").innerText.includes("only opens and reads them"), "the terms of the offer");
    check(calls.at(-1).browser === "own", "the offer started without the terms");
    press($(".routine-card .setup-list"), "Use my Chrome for this routine");
    await wait(() => row().innerText.includes("Connect Chrome"), "the choice from the offer");

    // The form has the same choice and sends what it shows.
    press(row(), "Edit");
    const form = () => $("#routine-field-sites")?.closest("form");
    await wait(() => form()?.querySelector(".browser-choice"), "the choice in the form");
    check(form().querySelector('input[value="my_chrome"]').checked && form().innerText.includes("mail.example.com in your own Chrome"), "the form shows another choice");
    pick(form(), "own");
    $("#routine-save-btn").click();
    await wait(() => calls.at(-1).prompt, "the saved form");
    check(calls.at(-1).browser === "own", "the form sent another choice");
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
