// Each page uses the local preview. Filtering and navigating must not look up
// skill hubs, start a routine or ask an external provider.
(async () => {
  const q = s => document.querySelector(s);
  function check(ok, what) { if (!ok) throw Error(what); }
  const wait = async (probe, hint) => {
    const until = performance.now() + 7000;
    while (!probe()) {
      if (performance.now() > until) throw Error("Waiting for " + hint);
      await new Promise(resolve => setTimeout(resolve, 16));
    }
    return probe();
  };
  function click(text, scope) {
    const btn=[...(q(scope)||document).querySelectorAll("button")].find(b=>b.textContent.trim()===text);
    check(btn && !btn.disabled, "unavailable action " + text);
    btn.click();
  }
  function input(sel, value) {
    const el=q(sel);
    check(el, "no " + sel);
    el.value=value;
    el.dispatchEvent(new Event(el.tagName==="SELECT"?"change":"input",{bubbles:true}));
  }
  const fit=()=>check(document.documentElement.scrollWidth <= innerWidth+1, location.hash+" overflows");
  const original=window.fetch, unexpected=[], days=[];
  window.fetch=(url,opts={})=>{
    const u=new URL(url, location.href);
    if(u.origin!==location.origin || (opts.method==="POST" &&
      ["/api/market","/api/routines/custom","/api/agents","/api/agents/vertex"].includes(u.pathname))) {
      unexpected.push(u.pathname);
      return Response.json({}, {status:400});
    }
    if(u.pathname==="/api/agents/usage") days.push(JSON.parse(opts.body).days);
    return original(url,opts);
  };
  try {
    location.hash="#/market";
    const hero=await wait(()=>q(".market-hero h2"),"featured skill");
    fit();
    check(document.querySelectorAll(".market-hub").length>=5,"missing hubs");
    click("Next skill",".market-hero");
    check(hero.textContent!==q(".market-hero h2").textContent,"same featured skill");
    input('[aria-label="Search the market"]',"parallel-review");
    await wait(()=>q(".market-card"),"skill filter");
    check(document.querySelectorAll(".market-card").length===1,"unexpected results");
    q(".pet-more").click();
    await wait(()=>q(".pet-menu[data-side] button"),"companion options");
    click("Change companion",".pet-menu");
    await wait(()=>q("dialog[open] .pet-choice"),"companion choices");
    document.querySelectorAll("dialog[open] .pet-choice")[1].click();
    input('dialog[open] input[maxlength="20"]',"Copper");
    input('dialog[open] [aria-label="Accent color"]',"violet");
    click("Save","dialog[open]");
    check(document.documentElement.dataset.trim==="violet" && q(".pet-home").title.includes("Copper"),"lost pet preferences");
    location.hash="#/connections";
    await wait(()=>q('.connections-page a[href="#/connectors"]'),"connections");
    q('.connections-page a[href="#/connectors"]').click();
    await wait(()=>q("#plugins-search-input"),"app search");
    input("#plugins-search-input","Slack");
    await wait(()=>q("#plugin-catalog")?.textContent.includes("Slack"),"connection search");
    fit();
    location.hash="#/library";
    const answer=await wait(()=>q(".library-body"),"saved answer");
    fit();
    click("Create skill from answer",".library-reader");
    await wait(()=>q("dialog[open] textarea"),"skill draft");
    check([...document.querySelectorAll("dialog[open] textarea")].some(el=>el.value.includes(answer.textContent)),
      "skill draft lost the selected answer");
    location.hash="#/usage";
    await wait(()=>q(".usage-chart svg") && !q("dialog[open]"),"activity and dismissed draft");
    for(const period of [7,90]) {
      click(period+" days",".usage-page");
      await wait(()=>days.at(-1)===period && q(".usage-chart svg"),"usage period");
      fit();
    }
    click("Messages",".usage-by-day");
    check(q(".usage-chart svg").getAttribute("aria-label").includes("messages"), "wrong daily chart");
    location.hash="#/routines?agent=eva";
    (await wait(()=>q("#routine-templates-btn"),"routines")).click();
    await wait(()=>q(".routine-example"),"routine templates");
    input('input[aria-label="Search routine templates"]',"Slack");
    check(q(".routine-example").textContent.includes("Replies for review"), "missing app briefing");
    input('input[aria-label="Search routine templates"]',"After failure");
    q(".routine-example").click();
    const name=await wait(()=>q("#routine-field-name"),"routine draft");
    check(name.value && q("#routine-field-agent").value==="eva","missing routine name or agent");
    fit();
    check(!unexpected.length,"unrequested action " + unexpected.join());
    return "ok";
  } finally {window.fetch=original;}
})()
