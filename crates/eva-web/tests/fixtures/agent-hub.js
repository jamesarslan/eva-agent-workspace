// Real agent index, project lookup and routes against the isolated preview.
(async () => {
  const q = s => document.querySelector(s);
  const all = s => [...document.querySelectorAll(s)];
  const check = (v, why) => { if (!v) throw Error(why + " at " + innerWidth + "px"); };
  const ids = () => all(".agent-card").map(c => c.dataset.agent).join(" ");
  const mode = name => all(".agent-filters button").find(b => b.textContent.startsWith(name));
  const search = () => q('[aria-label="Search agents"]');
  const type = text => {
    const box = search();
    box.focus();
    box.select();
    if (!text) {
      box.value = "";
      box.dispatchEvent(new Event("input", { bubbles:true }));
    }
    for (const c of text) {
      box.setRangeText(c, box.selectionStart, box.selectionEnd, "end");
      box.dispatchEvent(new Event("input", { bubbles:true }));
      check(document.activeElement === box, "lost the search caret");
    }
  };
  const fits = () => {
    for (const node of all("#main-content, #view-host, .agents-page, .agent-card, .agent-filters, .agent-example"))
      check(node.scrollWidth <= node.clientWidth + 1, "overflow on " + node.className);
  };
  const real = window.fetch;
  let release, blocked = false, fail = false, waiting = 2, reads = 0, sent = 0;
  const example = "Compare these two reports and point out where they disagree.";
  window.fetch = async (input, init) => {
    const url = new URL(input, location.href);
    check(url.origin === location.origin, "external request");
    if (init?.method === "POST" && url.pathname.includes("/chat")) sent++;
    if (location.hash === "#/agents") {
      if (url.pathname === "/api/local/projects") return Response.json({projects:[{id:"sample", name:"Coast map"}]});
      if (url.pathname === "/api/agents") {
        reads++;
        if (blocked) await new Promise(resolve => { release = resolve; });
        if (fail) return Response.json({error:"Preview unavailable"}, {status:503});
        const index = await (await real(input, init)).json();
        index.life.eva.waiting = waiting;
        index.starters = {
          scout:{purpose:"Research a topic or summarize a document.", example},
          builder:{purpose:"Custom profile", example},
          forge:{purpose:"Archived profile", example},
        };
        index.agent_settings.builder = {custom:true, options:{pinned:true, project:"sample", screen:"off"}};
        index.agent_settings.forge = {archived:true, options:{screen:"off"}};
        index.life.forge = {waiting:4};
        index.dots.find(d => d.id === "builder").name = "Builder" + "x".repeat(75);
        return Response.json(index);
      }
    }
    return real(input, init);
  };
  try {
    location.hash = "#/agents";
    await boxKit.until(() => q(".agent-card"), "agent list");
    fits();
    check(ids() === "eva builder scout", "pending before pinned, then scheduled");
    check(all(".agent-example").length === 1 && q('[data-agent="scout"] .agent-intro').textContent.includes("summarize"), "show only the applicable example");
    check(q(".agent-example").getBoundingClientRect().height >= 44, "example target fits a finger");
    type("summarize");
    check(ids() === "scout", "find an agent by what it can do");
    type("");
    check(mode("Needs you").querySelector("small").textContent === "1", "count agents, excluding archived ones");
    check(q('[data-kind="waiting"] a').textContent.includes("2 pending approvals"), "actual pending count");
    check(q('[data-kind="waiting"] a').hash === "#/chat?focus=approvals", "review all approvals");
    mode("Scheduled").click();
    check(ids() === "scout" && q('[data-kind="routine"] a').hash === "#/routines?routine=morning", "next routine");
    mode("Archived").click();
    check(ids() === "forge" && !q(".agent-life"), "archived activity hidden");
    check(!q(".agent-example"), "an archived agent cannot start an example");
    mode("Agents").click();
    type("COAST");
    check(ids() === "builder", "search by project");
    type("missing");
    check(!ids(), "no matches");
    q(".agent-groups .studio-note button").click();
    check(search().value === "" && document.activeElement === search(), "clear and keep focus");
    mode("Needs you").click();
    type("Plan the week");
    check(ids() === "eva", "find the last chat in a group");
    const chat = q('[data-kind="chat"] a');
    check(chat.hash === "#/chat/eva/main", "last chat address");
    chat.click();
    await boxKit.until(() => q("#chat-input"), "open chat");
    history.back();
    await boxKit.until(() => q(".agent-card"), "back to agents");
    check(search().value === "Plan the week" && mode("Needs you").getAttribute("aria-pressed") === "true", "lost filters");
    blocked = true;
    const before = reads;
    q("#refresh-btn").click();
    await boxKit.until(() => release, "shell refresh");
    q("#refresh-agents").click();
    check(reads === before + 1 && ids() === "eva", "refresh duplicated or list disappeared");
    fail = true;
    blocked = false;
    release();
    await boxKit.until(() => q(".agents-page .studio-note.error"), "refresh error");
    check(ids() === "eva" && search().value === "Plan the week", "failure lost list or search");
    fail = false;
    waiting = 0;
    q("#refresh-agents").click();
    await boxKit.until(() => !ids(), "completed approval left the list");
    check(!q(".agents-page .studio-note.error") && mode("Needs you").querySelector("small").textContent === "0", "stale status");
    fits();
    mode("Agents").click();
    type("summarize");
    const beforeExample = sent;
    q(".agent-example").click();
    await boxKit.until(() => q("#chat-input")?.value === example, "starter example is an editable draft");
    check(sent === beforeExample, "example started a model call");
    q("#chat-input").value = "My own draft";
    q("#chat-input").dispatchEvent(new Event("input",{bubbles:true}));
    location.hash = "#/agents";
    await boxKit.until(() => q(".agent-example"), "agents with a draft");
    q(".agent-example").click();
    await boxKit.until(() => q("#chat-input")?.value === "My own draft", "existing draft is intact");
    check(sent === beforeExample, "draft was sent");
    return "ok";
  } finally { window.fetch = real; }
})()
