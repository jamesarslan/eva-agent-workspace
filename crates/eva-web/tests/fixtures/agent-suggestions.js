// Use the real dialog, agent editor and notes form. Only the server answers
// are simulated. No setup, profile or Work session should be created here.
(async () => {
  const { reviewSuggestions } = await import("/ui/agent-suggestions.js");
  const { setupCard } = await import("/ui/setup-card.js");
  const original = window.fetch, agent = { id:"eva", name:"Eva" };
  const open = () => reviewSuggestions(agent);
  const panel = () => document.querySelector("dialog[open][aria-label='Suggestions for Eva']");
  const editor = () => document.querySelector("dialog[open].agent-editor");
  const button = (label, root = panel()) =>
    [...root?.querySelectorAll("button") || []].find(b => b.textContent.trim() === label);
  const check = (v, why) => { if (!v) throw new Error(innerWidth + "px: " + why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 7000;
    while (!probe()) {
      check(performance.now() < end, why + " " + (panel() || editor())?.innerText);
      await new Promise(resolve => setTimeout(resolve, 15));
    }
  };
  const drafts = [
    {kind:"fact", title:"Reports", text:"Use short summaries."},
    {kind:"instructions", title:"Style", text:"Use plain language."},
    {kind:"skill", title:"Review", text:"Compare the files."},
  ].map((draft, i) => ({ id:String(i+1).repeat(32), draft, message:2, project:"", created:1734864000 }));
  const dismissed = [], writes = [], bad = [];
  let hosted = true, status = 403, listCount = 0;
  const blocked = () => Response.json({error:"Review suggestions on the computer running Eva."},{status});
  window.fetch = async (target, options = {}) => {
    const url = new URL(target.url || target, location.href);
    if (url.origin !== location.origin) throw Error("external request");
    const method = options.method || "GET";
    if (url.pathname === "/api/agents/eva/suggestions") {
      const body = JSON.parse(options.body);
      if (new Headers(options.headers).get("X-Eva-Agent") !== "active" || method !== "POST") bad.push("guard");
      if (body.op === "list") listCount++;
      if (status !== 200) return blocked();
      if (body.op === "dismiss") dismissed.push(...body.ids);
      else if (body.op !== "list") bad.push(body.op);
      return Response.json({hosted, items: drafts.filter(i => !dismissed.includes(i.id))});
    }
    if (url.pathname === "/api/agents/eva/memory") {
      if (method === "PUT") {
        writes.push(JSON.parse(options.body));
        if (writes.length === 1) return Response.json({error:"Notes changed elsewhere."},{status:409});
        return Response.json({ok:true,id:agent.id});
      }
      return Response.json({revision:0, notes_only:true, memory:{preferences:"Short answers",facts:"Existing fact"}});
    }
    if (url.pathname === "/api/agents" && method === "POST") {
      bad.push("profile");
      return Response.json({},{status:403});
    }
    return original.call(window, target, options);
  };
  const denied = async () => {
    await wait(() => panel()?.innerText.includes("hub owner"), "no owner guidance");
    check(!button("Try again") && !button("Discard") && !panel().querySelector(".suggestion-card"), "exposed actions after denial");
    check(!panel().innerText.includes("No pending"), "denial shown as empty");
    check(panel().scrollWidth <= panel().clientWidth + 1, "denial overflows");
    button("Close").click();
  };
  try {
    open();
    await denied();
    check(listCount === 1, "blind retry on permanent denial");
    const card = setupCard(agent, 3);
    await wait(() => card.textContent.includes("hub owner"), "no setup denial");
    check(!button("Try again",card), "setup denial offers retry");
    status = 503;
    open();
    await wait(() => button("Try again"), "no retry for a temporary outage");
    status = 200;
    button("Try again").click();
    await wait(() => button("Edit memory"), "drafts did not load");
    check(!button("Edit instructions") && !button("Edit skill"), "desktop actions in hub");
    check(panel().querySelectorAll(".suggestion-card").length === 3, "missing drafts");
    check(panel().querySelector(".studio-sheet-body").scrollWidth <= panel().clientWidth + 1, "drafts overflow");
    status = 403;
    button("Discard").click();
    await denied();
    check(!dismissed.length, "dismissed after denial");
    status = 200;
    open();
    await wait(() => button("Edit memory"), "missing notes action");
    button("Edit memory").click();
    await wait(() => button("Add to facts",editor()), "no hosted review");
    check(!writes.length && !dismissed.length, "changed a draft without saving");
    button("Add to facts",editor()).click();
    const expected = "Existing fact\n\nUse short summaries.";
    const facts = () => editor().querySelector('[aria-label="Facts and decisions"]').value;
    check(facts() === expected, "draft did not enter the notebook");
    button("Save notes",editor()).click();
    await wait(() => editor()?.innerText.includes("Notes changed elsewhere"), "missing save failure");
    check(!dismissed.length && facts() === expected, "save error lost the draft");
    button("Save notes",editor()).click();
    await wait(() => dismissed.length && !editor(), "did not retire saved draft");
    check(writes.length === 2 && writes[1].facts === expected && writes[1].preferences === "Short answers" &&
      Object.keys(writes[1]).sort().join() === "facts,preferences,revision", "wrong notes saved");
    check(dismissed.join() === drafts[0].id && !bad.length, "unexpected changes");
    hosted = false;
    open();
    await wait(() => button("Edit skill") && button("Edit instructions"), "local actions missing");
    button("Close").click();
    hosted = true;
    open();
    await wait(() => button("Discard all · 2"), "wrong pending draft count");
    button("Discard all · 2").click();
    const confirmation = document.querySelector("dialog[open][aria-label='Discard these drafts?']");
    check(confirmation && dismissed.length === 1, "discarded without confirmation");
    button("Discard all", confirmation).click();
    await wait(() => panel()?.innerText.includes("No pending suggestions"), "missing empty state");
    check(dismissed.join() === drafts.map(i=>i.id).join() && !button("Discard"), "remaining drafts after discard");
    button("Close").click();
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
