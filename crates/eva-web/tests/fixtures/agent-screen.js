// The real screen panel against a made-up agent browser. The stub answers the
// requests of the panel and pushes the lines a daemon would push.
(async () => {
  const { screenPane, webAddress } = await import("/ui/agent-screen.js");
  const check = (v, msg) => { if (!v) throw Error(msg); };
  const same = (a, b, msg) => check(JSON.stringify(a) === JSON.stringify(b), msg + ": " + JSON.stringify(a));
  const wait = async (probe, label) => {
    const until = performance.now() + 7000;
    while (!probe()) {
      if (performance.now() > until) throw Error("Waiting for " + label);
      await new Promise(resolve => setTimeout(resolve, 16));
    }
  };
  for (const [typed, target] of [
    ["example.com", "https://example.com/"], ["https://example.com/a?b=1", "https://example.com/a?b=1"],
    ["localhost:3000/app", "http://localhost:3000/app"], ["127.0.0.1:8000", "http://127.0.0.1:8000/"],
    ["192.0.2.10", "http://192.0.2.10/"], ["two words", null], ["nowhere", null], ["file:///etc/hosts", null],
    ["https://robin:secret@example.com", null], ["", null],
  ]) same(webAddress(typed), target, "address " + typed);

  const real = window.fetch, calls = [], decided = [];
  const dot = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
  const known = [{ site:"https://mail.example.com/", host:"mail.example.com", state:"asks", note:"", checked_at:"" }];
  let state = { active:true, ready:true, session:"s1", thread:"" }, line, watching = 0, small = null, apart = null;
  window.fetch = async (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (path === "/api/agents/screen-setup") return Response.json({ fits:true, browser:true, platform:"linux-x86_64" });
    if (path === "/api/local/small-browser") {
      if (JSON.parse(opts.body).action === "get") small = { ...small, installed:true };
      return Response.json(small);
    }
    if (path === "/api/local/sign-in-browser") {
      const { action } = JSON.parse(opts.body);
      if (action === "get") { calls.push({ op:"download" }); apart = { ...apart, installed:true }; }
      return Response.json(apart);
    }
    if (path !== "/api/agents/agent-demo/screen") return real(url, opts);
    check(new Headers(opts.headers).get("X-Eva-Agent") === "active", "unguarded request");
    const body = JSON.parse(opts.body);
    if (body.op === "watch") {
      check(body.session === state.session, "watched an old session");
      watching++;
      opts.signal.addEventListener("abort", () => watching--);
      const encoder = new TextEncoder();
      return new Response(new ReadableStream({ start(pipe) {
        // One line may arrive in several pieces.
        line = (value) => {
          const text = JSON.stringify(value) + "\n";
          pipe.enqueue(encoder.encode(text.slice(0, 9)));
          pipe.enqueue(encoder.encode(text.slice(9)));
        };
      } }));
    }
    calls.push(body);
    if (body.op === "take") state = { ...state, session:"s" + calls.length, thread:"" };
    if (body.op === "leave") { check(opts.keepalive, "the last word of a page got lost"); return Response.json(state); }
    if (body.op === "start") state = { active:true, ready:true, session:"s" + calls.length, thread:"" };
    if (body.op === "help") state = { ...state, helping:true };
    if (body.op === "stop") state = { active:false, signing_in:false, sites:known };
    if (body.op === "sign_in" || body.op === "signed_in") {
      const now = body.op === "sign_in" ? () => "open" : host => host === "mail.example.com" ? "signed_in" : "asks";
      const sites = body.sites.map(site => ({ site, host:site, state:now(site), note:"", checked_at:"" }));
      return Response.json({ active:false, signing_in:body.op === "sign_in", sites });
    }
    // The one press: Eva starts the browser if it is closed and gives this chat control.
    if (body.op === "open") state = { active:true, ready:true, session:"s" + calls.length, thread:body.thread };
    return Response.json(body.op === "input" || body.op === "look" ? { ok:true } : state);
  };
  const quiet = { state:null, busy:false, error:"", started:false, start:() => { quiet.started = true; }, end:() => {},
    scope:() => chat.thread, offered:() => Boolean(quiet.state?.offered && !quiet.state.asking_off) };
  const chat = { thread:"t1", canGrant:true, means:"Demo asks before it types.", asking:quiet, decide:async (...a) => { decided.push(a); } };
  let shown = null;
  const open = async () => {
    const now = await (await window.fetch("/api/agents/agent-demo/screen", { method:"POST", headers:{ "X-Eva-Agent":"active" }, body:JSON.stringify({ op:"open", thread:"t1" }) })).json();
    if (!now.first) await shown.sync();
    return now.first ? now : true;
  };
  const demo = (more = {}) => shown = screenPane({ agent:{ id:"agent-demo", name:"Demo" }, settings:{ options:{ screen:"browser" } }, chat:() => chat, open, ...more });
  const pane = demo();
  const q = (s) => pane.box.querySelector(s);
  const button = (text) => [...pane.box.querySelectorAll("button")].find(b => b.textContent.trim() === text);
  const steps = () => calls.filter(c => c.op === "input").map(c => c.action);
  const page = (more = {}) => ({ tabs:[{ id:"a", title:"First page", site:"https://www.example.com", active:true }],
    url:"https://www.example.com/", loading:false, ...more });
  const host = document.querySelector("#main-content").appendChild(document.createElement("div"));
  try {
    host.append(pane.box);
    await wait(() => watching === 1 && q(".screen-frame"), "live view");
    const picture = q(".screen-frame"), address = q(".screen-url input");
    line(page({ loading:true }));
    line({ image:dot, format:"png" });
    await wait(() => picture.src.startsWith("data:image/png"), "first picture");
    check(address.value === "https://www.example.com/" && !q(".screen-loading").hidden, "no address or loading sign");
    check(address.type === "text" && q(".screen-url").noValidate, "the browser would refuse a short address");

    // Typing an address is never overwritten, and the keyboard goes to the page.
    address.focus();
    address.value = "localhost:3000";
    line(page());
    await wait(() => q(".screen-loading").hidden, "page state");
    check(address.value === "localhost:3000" && document.activeElement === address, "lost what was typed");
    q(".screen-url").requestSubmit();
    await wait(() => steps().length, "address");
    same(steps()[0], { op:"open", url:"http://localhost:3000/" }, "opened");
    check(document.activeElement === picture, "the page has no keyboard");
    line(page({ problem:"There is no site called nowhere.example. Check the address." }));
    line({ image:dot, format:"png" });
    await wait(() => q(".screen-event .error, .screen-event [data-kind=error]") || pane.box.textContent.includes("nowhere.example"), "page error");
    pane.update();
    check(q(".screen-frame") === picture && document.activeElement === picture, "an update moved the picture or the keyboard");
    check(pane.box.textContent.includes("nowhere.example"), "the page error went away by itself");

    // A question of the page is answered here. One that is not whole has no yes.
    line(page({ dialog:{ kind:"confirm", text:"Thank you for", value:"", cut:true } }));
    await wait(() => button("Cancel"), "a cut question");
    check(!button("OK") && pane.box.textContent.includes("only the beginning of it"), "a yes to a part of a question");
    line(page({ dialog:{ kind:"prompt", text:"Your name?", value:"Robin" } }));
    await wait(() => button("OK"), "page question");
    check(!pane.box.textContent.includes("nowhere.example"), "an old error stayed");
    button("OK").click();
    await wait(() => steps().length === 2, "answer");
    same(steps()[1], { op:"accept", text:"Robin" }, "answered");

    // A tab without a page looks like an empty page, not like a broken screen.
    check(q(".screen-blank").hidden, "a page is covered");
    line(page({ tabs:[{ id:"a", title:"about:blank", site:"", active:true }], url:"" }));
    await wait(() => !q(".screen-blank").hidden, "the empty tab");
    same(getComputedStyle(q(".screen-blank")).backgroundColor, "rgb(255, 255, 255)", "an empty tab looks like");
    line(page());
    await wait(() => q(".screen-blank").hidden, "the page again");

    // One press gives control, and what it means stands beside it. No question follows it.
    check(pane.box.textContent.includes(chat.means) && !calls.some(c => c.op === "open"), "control without its meaning");
    button("Give control").click();
    await wait(() => state.thread === "t1" && watching === 1 && button("Take over"), "shared control");
    check(q(".screen-tools").hidden, "address bar while the agent works");
    line(page());
    line({ asking:{ id:"card-1", title:"Click \"Learn more\" (link) on www.example.com", detail:"It leads to https://www.example.com/help", allow:true, kind:"clicks on www.example.com", box:{ x:100, y:200, w:80, h:20 } } });
    await wait(() => !q(".screen-ask").hidden, "approval");
    check(q(".screen-ask").textContent.includes("Click \"Learn more\" (link) on www.example.com"), "no words");
    check(!q(".screen-mark").hasAttribute("hidden") && q(".screen-mark rect").getAttribute("x") === "95", "no mark");
    check(pane.box.scrollWidth <= pane.box.clientWidth + 1, "panel overflow");
    button("Allow this kind for the session").click();
    await wait(() => decided.length && q(".screen-ask").hidden, "decision");
    same(decided, [["card-1", "approve", true]], "decided");
    line({ asking:{ id:"card-2", title:"Type in \"City\" (field) on www.example.com", detail:"Text: Lund", allow:false } });
    await wait(() => !q(".screen-ask").hidden, "second approval");
    check(!button("Allow this kind for the session") && q(".screen-mark").hasAttribute("hidden"), "typing was offered for the whole site");

    // A covered step can switch to "Allow everything" for the whole chat. No label covers the picture.
    check(!button("Allow everything for this session"), "offered for a step that is always asked");
    quiet.state = { offered:true, asking_off:false, allowed:[], allowed_count:0, warning:"It can delete things.", never:"", boxes:[] };
    line({ asking:{ id:"card-3", title:"Open www.example.com", detail:"https://www.example.com/", why:"This opens another page.", covered:true } });
    await wait(() => button("Allow everything for this session"), "the offer");
    check(q(".screen-ask").textContent.includes("This opens another page."), "no reason");
    button("Allow everything for this session").click();
    check(!quiet.started && document.querySelector("#allow-all-dialog").textContent.includes("It can delete things."), "no second question");
    chat.thread = "t2";
    document.querySelector("#allow-all-confirm").click();
    await wait(() => !document.querySelector("#allow-all-dialog"), "the old warning closed");
    check(!quiet.started, "the warning for a different chat gave this one control");
    chat.thread = "t1";
    button("Allow everything for this session").click();
    document.querySelector("#allow-all-confirm").click();
    check(quiet.started, "not started");
    Object.assign(quiet.state, { offered:false, asking_off:true, confirmed:true, allowed_count:1, allowed:[{ tool:"open_page", what:"Open www.example.com", at:"2026-12-22T12:00:00Z" }] });
    line({ asking:null });
    pane.update();
    await wait(() => q(".screen-ask").hidden, "the covered step waits no longer");
    check(!/asking is off|turn on again/i.test(pane.box.textContent), "a label covers the picture");
    quiet.state = null;

    // Taking over ends the waiting step at once.
    button("Take over").click();
    await wait(() => state.thread === "" && button("Give control"), "take over");
    check(q(".screen-ask").hidden && !q(".screen-tools").hidden, "an old approval stayed");
    await wait(() => watching === 1, "one live view");

    // A browser that was started again is named once, and the pictures go on.
    line({ restarted:"The browser stopped and Eva started it again." });
    await wait(() => pane.box.textContent.includes("Eva started it again"), "the restart");
    check(watching === 1 && q(".screen-frame"), "the view ended");

    // A check for a person: the person gets the picture, the agent keeps its place and waits.
    button("Give control").click();
    await wait(() => state.thread === "t1" && watching === 1 && button("Take over"), "shared control again");
    line(page());
    const robot = { id:"card-3", title:"This site wants to know that a person is here", detail:"www.example.com shows a check (reCAPTCHA).", allow:false, robot:"reCAPTCHA" };
    line({ asking:robot });
    await wait(() => !q(".screen-ask").hidden, "the check");
    check(["Take over", "Continue", "Skip this page"].every(button) && !button("Approve"), "wrong buttons: " + q(".screen-ask").textContent);
    const { buildApprovalCard } = await import("/ui/view-chat.js");
    const inChat = buildApprovalCard({ id:"card-3", status:"pending", kind:"harness_tool", title:robot.title, body:robot.detail,
      action_payload_json:JSON.stringify({ tool:"agent_screen", detail:robot.detail, screen:{ site:"www.example.com", robot:"reCAPTCHA" } }) },
      { onConfirmDecide() {}, onRequestConfirm() {}, inline:true });
    host.append(inChat);
    const names = [...inChat.querySelectorAll("button")].map(b => b.textContent);
    same(names, ["Take over", "Continue", "Skip this page"], "card in the chat");
    inChat.querySelector("button").click();
    await wait(() => state.helping && !q(".screen-tools").hidden, "the person at the screen");
    check(calls.at(-1).op === "help" && state.thread === "t1", "the agent lost the screen");
    check(!button("Take over") && button("Continue"), "the person is asked to take over twice");
    const clicks = steps().length;
    q(".screen-frame").dispatchEvent(new KeyboardEvent("keydown", { key:"Tab", bubbles:true }));
    await wait(() => steps().length === clicks + 1, "a key of the person");
    button("Continue").click();
    await wait(() => decided.length === 2, "continue");
    same(decided[1], ["card-3", "approve", false], "continued");
    state = { ...state, helping:false };
    line({ asking:null });
    await wait(() => q(".screen-tools").hidden && button("Take over"), "the agent goes on");

    // Without a screen the panel names the sites that need a sign-in and opens them itself.
    button("Stop screen").click();
    await wait(() => q(".site-signins li"), "known sites");
    check(q(".site-signins li").textContent.includes("Still asks for a sign-in"), "state of the site");
    // On a Mac Eva first offers a browser that no link from elsewhere reaches. It says its size and what
    // it is for, and nothing comes before the press.
    apart = { installed:false, usual:false, megabytes:191, job:null };
    const offer = () => document.querySelector("dialog[open]");
    const offers = () => [...offer().querySelectorAll("footer button, .small-browser button")].map(b => b.textContent);
    const answer = name => [...offer().querySelectorAll("button")].find(b => b.textContent === name).click();
    const press = () => q(".site-signins li button").click(), callsBefore = calls.length;
    press();
    await wait(offer, "the offer without another browser");
    same(offers(), ["Get the sign-in browser, 191 MB", "Not now"], "no way on without a browser");
    answer("Not now");
    await wait(() => pane.box.textContent.includes("The sign-in window was not opened."), "why nothing opened");
    apart = { ...apart, usual:true };
    press();
    await wait(offer, "the offer");
    same(offers(), ["Get the sign-in browser, 191 MB", "Go on without it"], "the two ways");
    check(offer().textContent.includes("a link you click in another app can open in that window"), "no word about what it is for");
    check(offer().scrollWidth <= offer().clientWidth + 1, "the offer overflows");
    check(calls.length === callsBefore, "something began before the press");
    answer("Get the sign-in browser, 191 MB");
    await wait(() => q(".site-signins li.open") && button("I’ve signed in"), "sign-in window");
    same([calls.at(-1).op, calls.at(-1).sites], ["sign_in", ["https://mail.example.com/"]], "opened");
    check(!offer() && calls.filter(c => c.op === "download").length === 1, "the window waits for one download");
    // An open window goes on in the browser it has.
    apart = { ...apart, installed:false };
    q(".site-signins input").value = "chat.example.com";
    q(".site-signins form").requestSubmit();
    await wait(() => pane.box.querySelectorAll(".site-signins li.open").length === 2, "another site");
    same(calls.at(-1).sites, ["chat.example.com"], "opened another");
    check(pane.box.scrollWidth <= pane.box.clientWidth + 1, "sign-in overflow");
    pane.dispose();
    check(watching === 0, "pictures go on without a viewer");
    check(calls.at(-1).op !== "leave", "left a screen that no chat had");

    // An answer that needs the browser has one button: it opens it, gives this chat control and goes on.
    const { messageCard, hasCard } = await import("/ui/message-cards.js");
    const said = { kind:"screen_needed", text:"", data:{ agent:"agent-demo", first:true, now:"closed", chrome:{ connect:"My Chrome" } } }, sent = [];
    check(hasCard(said), "no card for a closed browser");
    let card = null;
    const goOn = text => sent.push([text, state.thread]);
    const next = () => demo({ onState:now => card?.dispatchEvent(new CustomEvent("eva:screen", { detail:{ ...now, agent:"agent-demo" } })) });
    const place = { key:"chat/7", name:"Demo", thread:"t1", goOn, browser:{ open, means:"Demo asks before it sends something." } };
    const words = () => [...card.querySelectorAll("button")].map(b => b.textContent);
    const old = messageCard({ ...said, text:"The screen was stopped." }, { key:"chat/7" });
    check(old.textContent === "The screen was stopped." && !old.querySelector("button"), "an older answer still offers it");
    card = messageCard(said, place);
    host.append(card);
    same(words(), ["Open Demo’s browser"], "buttons");
    check(card.textContent.indexOf(place.browser.means) < card.textContent.indexOf("Open Demo’s browser"), "its meaning comes too late");
    check(card.querySelector("details:not([open]) summary").textContent === "Use my own Chrome", "the other choice is not folded");
    host.append(next().box);
    const opened = () => calls.filter(c => c.op === "open").length, before = opened();
    // The panel offers the same press from the moment that an answer waits.
    await wait(() => [...shown.box.querySelectorAll("button")].some(b => b.textContent === "Start screen"), "the closed screen");
    chat.goOn = goOn;
    shown.update();
    await wait(() => [...shown.box.querySelectorAll("button")].some(b => b.textContent === "Open Demo’s browser"), "the same button in the panel");
    check(![...shown.box.querySelectorAll("button")].some(b => b.textContent === "Start screen"), "two ways to start");
    card.querySelector("button").click();
    await wait(() => sent.length, "going on");
    same([sent, opened()], [[["Go on.", "t1"]], before + 1], "one press");
    // Eva has control, so nothing is left but to go on.
    await wait(() => words()[0] === "Go on", "the state of the screen on the card");
    check(card.querySelector(".browser-means").hidden, "the meaning of a yes that was given");
    [...shown.box.querySelectorAll("button")].find(b => b.textContent === "Take over").click();
    await wait(() => state.thread === "" && words()[0] === "Give control and go on", "after taking over");
    [...shown.box.querySelectorAll("button")].find(b => b.textContent === "Give control and go on").click();
    await wait(() => sent.length === 2, "going on from the panel");
    same([sent[1], state.thread], [["Go on.", "t1"], "t1"], "the panel does the same");
    chat.goOn = null;
    // Something may have to be fetched first. The same card says so, and nothing goes on.
    small = { text:"Eva needs a small browser.", megabytes:90, installed:false };
    const fetchFirst = messageCard(said, { ...place, key:"chat/8", browser:{ ...place.browser, open:async () => small.installed || { first:small } } });
    host.append(fetchFirst);
    fetchFirst.querySelector("button").click();
    const seen = box => [...box.querySelectorAll("button")].filter(b => !b.hidden).map(b => b.textContent);
    // One yes fetches it, and the press goes on by itself.
    await wait(() => fetchFirst.textContent.includes("Eva needs a small browser."), "what is missing");
    same([seen(fetchFirst), sent.length], [["Get it, 90 MB"], 2], "one thing to press, and nothing went on");
    fetchFirst.querySelector(".small-browser button").click();
    await wait(() => sent.length === 3 && seen(fetchFirst)[0] !== "Get it, 90 MB", "going on with the small browser");
    same(sent.slice(2), [["Go on.", "t1"]], "went on once");
    const away = messageCard(said, { ...place, key:"chat/9", browser:null });
    check(!away.querySelector("button") && away.textContent.includes("opens only on the computer that runs Eva"), "a phone cannot open it");
    const chrome = data => messageCard({ kind:"chrome_needed", text:"Your Chrome is not ready.", data }, place);
    const link = chrome({ account:"mine 1" }).querySelector("a");
    same([link.textContent, link.getAttribute("href")], ["Share my Chrome", "#/plugins?app=mine%201"], "sharing Chrome");
    check(chrome({ agent:"demo" }).querySelector("a").getAttribute("href").includes("id=demo") && !chrome({}).querySelector("a"), "the other steps");

    // A page that closes or is loaded again takes nothing over. The chat keeps its screen for a while.
    const taken = () => calls.filter(c => c.op === "take").length, takenBefore = taken(), left = [];
    for (const go of [() => window.dispatchEvent(new PageTransitionEvent("pagehide")), () => shown.dispose()]) {
      await wait(() => watching === 1, "the shared screen");
      go();
      const { op, session, back } = calls.at(-1);
      check(session === state.session, "left another screen");
      left.push([op, back]);
      host.append(next().box);
    }
    same(left, [["leave", true], ["leave", false]], "said on the way out");
    check(taken() === takenBefore && state.thread === "t1", "a closed page took the screen over");
    shown.dispose();
    return "ok";
  } finally { pane.dispose(); host.remove(); window.fetch = real; }
})()
