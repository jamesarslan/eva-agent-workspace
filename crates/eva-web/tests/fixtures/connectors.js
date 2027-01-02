// Use the preview's ordinary routes, then supply the account capability and example
// data that the preview does not have. Never send a request to a provider.
(async () => {
  const issues = [], calls = [];
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const q = selector => document.querySelector(selector);
  const wait = boxKit.until;
  const page = () => q('.plugins-hub #plugin-catalog')?.closest('.plugins-hub');
  const original = window.fetch;
  let unavailable = false;
  window.fetch = (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (path === "/api/accounts") {
      calls.push(JSON.parse(opts.body).action);
      return Response.json({configured:[], setup:{}});
    }
    if (path === "/api/local/plugins") return unavailable
      ? Response.json({error:"Offline"}, {status:503})
      : Response.json({plugins:[
        {id:"gmail-imap-read",accounts:[{id:"mail",label:"Inbox".repeat(12),enabled_harnesses:["eva"]}]},
        {id:"slack",label:"Slack",category:"chat",accounts:[{id:"team",label:"Team",only_for:{agents:["eva"]},enabled_harnesses:[]}]},
        {id:"microsoft-365",label:"Office",category:"work",transport:"http",accounts:[]},
        {id:"notes",label:"Notes",category:"work",accounts:Array.from({length:5}, (_,i) =>
          ({id:"notes" + i,label:"Workspace " + i,paused:i > 0,omp_all_folders:true,omp_chat_tools:["search"]}))},
      ]});
    if (path === "/api/local/mcp-servers") return Response.json({servers:[]});
    return original(url, opts);
  };
  try {
    q("#settings-cat-connections").click();
    const open = q('#settings-connectors-panel a[href="#/connectors"]');
    check(open?.offsetWidth && open.getBoundingClientRect().right <= innerWidth, "Settings link hidden or clipped");
    const search = q("#settings-map-filter");
    search.value = "iCloud";
    search.dispatchEvent(new Event("input",{bubbles:true}));
    check(q('#settings-map-link-connectors[href="#/connectors"]')?.offsetWidth, "Settings search missed iCloud");
    search.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape"}));
    open.click();
    await wait(page,"Connectors from Settings");
    check(page().querySelector("h1").textContent === "Connectors", "wrong title");
    check(page().querySelector('[data-plugin-page="saved"]'), "no saved accounts tab");
    page().querySelector('a[href="#/connections"]').click();
    await wait(() => q('.connections-page .studio-mast a[href="#/connectors"]'),"All tools");
    q('.connections-page .studio-mast a[href="#/connectors"]').click();
    await wait(page,"Connectors from Tools");
    history.back();
    await wait(() => q('.connections-page'),"Back to Tools");
    history.forward();
    await wait(page,"Forward to Connectors");
    location.hash = "#/";
    await boxKit.pick("chat-plus","connectors");
    await wait(page,"Connectors from Chat");
    check(location.hash === "#/connectors", "wrong Chat destination");
    location.hash = "#/settings";
    await wait(() => q("#settings-guide-open"), "Settings again");
    unavailable = true;
    location.hash = "#/connectors";
    const retry = () => [...document.querySelectorAll(".plugins-hub button")].find(b => b.textContent === "Try again");
    await wait(retry, "retry after an account list error");
    unavailable = false;
    retry().click();
    await wait(page,"retry failed");
    // The preview lacks account setup. Render the same catalog with that capability.
    const {renderPlugins} = await import("/ui/view-plugins.js");
    const host = page().parentElement;
    const pluginsData = await (await fetch("/api/local/plugins")).json();
    const props = {pluginsData, canUseAccounts:true, canConnect:true, onRedraw:() => renderPlugins(host, props),
      expandedPluginIds:new Set(), onTogglePlugin:id => props.expandedPluginIds.add(id),
      onOpenAddAccount:() => props.onRedraw(),
      onSearchChange:value => {props.searchQuery=value; props.onRedraw();}};
    props.onRedraw();
    check(["Add iCloud Mail","Add Outlook"].every(label => q('[aria-label="' + label + '"]')), "missing available providers");
    check(q('a[href="#/plugins?app=mail"]') && q('[data-your-plugin="team"]'), "missing saved accounts");
    const team = q('[data-your-plugin="team"]').textContent;
    check(team.includes("Not shared") && !team.includes("all agents") && !team.includes("eva"), "reader offered a wider grant");
    check(!calls.length, "opening Connectors started account setup");
    check(page().scrollWidth <= page().clientWidth + 1, "connectors overflow");
    const find = value => {
      const field = q("#plugins-search-input");
      field.value = value;
      field.dispatchEvent(new Event("input",{bubbles:true}));
    };
    const rows = () => document.querySelectorAll("[data-your-plugin]").length;
    const all = q(".your-plugins .studio-heading button");
    check(rows() === 3 && all?.textContent === "See all 7", "saved accounts crowd Browse");
    all.click();
    check(rows() === 7 && q('[data-plugin-page="saved"][aria-selected="true"]'), "missing saved accounts");
    const filter = value => {
      q("#plugins-filter").value = value;
      q("#plugins-filter").dispatchEvent(new Event("change",{bubbles:true}));
    };
    filter("folders");
    check(rows() === 1 && q('[data-your-plugin="notes0"]'), "included paused accounts in active OMP sharing");
    filter("paused");
    check(rows() === 4 && !q('[data-your-plugin="notes0"]'), "included active accounts among paused accounts");
    filter("");
    q('[data-plugin-page="catalog"]').click();
    find("Notes");
    check(rows() === 5, "search hid saved accounts");
    find("Workspace 3");
    check(rows() === 1 && q('[data-your-plugin="notes3"]'), "search returned unrelated accounts");
    find("Gmail");
    check(q('a[href="#/plugins?app=mail"]') && !q('[data-your-plugin="team"]'), "Gmail search missed saved sign-in");
    q('[data-your-plugin="mail"] .remove-app').click();
    const keep = [...q('[data-your-plugin="mail"]').querySelectorAll('button')].find(b=>b.textContent === "Keep it");
    check(keep, "no removal confirmation");
    keep.click();
    check(!keep.isConnected && q('[data-your-plugin="mail"]'), "cancel lost the saved account");
    find("outlook-read");
    q('[aria-label="Add Outlook"]').click();
    await wait(() => q("dialog[open]")?.innerText.includes("account-clients.json"), "Outlook setup");
    check(calls.join() === "list", "opened sign-in without consent");
    [...q("dialog[open]").querySelectorAll("button")].find(b => b.textContent === "Use Office setup").click();
    check(!q("#plugins-search-input").value && q('[data-plugin-account-form="microsoft-365"]'), "search hid fallback setup");
    check(!q(".plugins-hub .connect-input"),"advanced server input on the catalog");
    q(".plugins-hub .page-head-actions [aria-haspopup=dialog]").click();
    check(q("dialog[open] .connect-input"),"missing MCP input");
    q("dialog[open] [aria-label=Close]").click();
    return issues;
  } finally { window.fetch = original; }
})()
