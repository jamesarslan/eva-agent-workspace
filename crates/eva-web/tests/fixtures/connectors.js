// Use the preview's ordinary routes, then supply the account capability and example
// data that the preview does not have. Never send a request to a provider.
(async () => {
  const issues = [], calls = [];
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const q = selector => document.querySelector(selector);
  const wait = boxKit.until;
  const page = () => q('.connections-page[data-view="connectors"]');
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
        {id:"slack",label:"Slack",category:"chat",accounts:[{id:"team",label:"Team",paused:true}]},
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
    check(page().querySelector('a[href="#/plugins"]'), "no plugin link");
    page().querySelector('a[href="#/connections"]').click();
    await wait(() => q('.connections-page .studio-mast a[href="#/connectors"]'),"All tools");
    q('.connections-page .studio-mast a[href="#/connectors"]').click();
    await wait(page,"Connectors from Tools");
    history.back();
    await wait(() => q('.connections-page[data-view="connections"]'),"Back to Tools");
    history.forward();
    await wait(page,"Forward to Connectors");
    location.hash = "#/";
    await boxKit.pick("chat-plus","connectors");
    await wait(page,"Connectors from Chat");
    check(location.hash === "#/connectors", "wrong Chat destination");
    const {renderConnections} = await import("/ui/view-connections.js");
    const host = page().parentElement;
    host.replaceChildren();
    unavailable = true;
    renderConnections(host, {connectors:true, canUseAccounts:true, canConnect:true});
    const retry = () => [...page().querySelectorAll("button")].find(b => b.textContent === "Try again");
    await wait(retry, "retry after an account list error");
    unavailable = false;
    retry().click();
    await wait(() => q(".account-hub"), "account hub");
    const hub = q(".account-hub");
    check(["Add Gmail","Add iCloud Mail","Add Outlook","Add Slack","Saved accounts","enabled for Eva Native","paused"]
      .every(label => hub.innerText.includes(label)), "missing provider or saved account state");
    check(hub.querySelector('a[href="#/plugins?app=mail"]'), "no account management link");
    check(!calls.length, "opening Connectors started account setup");
    check(page().scrollWidth <= page().clientWidth + 1, "connectors overflow");
    const find = page().querySelector("input[type=search]");
    find.value = "Gmail";
    find.dispatchEvent(new Event("input",{bubbles:true}));
    check(document.querySelectorAll(".connection-entry").length === 1 &&
      q('.connection-entry a[href="#/plugins?app=mail"]'), "Gmail search missed saved sign-in");
    q(".connection-entry button").click();
    await wait(() => q("dialog[open]")?.innerText.includes("account-clients.json"), "Gmail setup");
    check(calls.join() === "list", "opened sign-in without consent");
    q("dialog[open] [aria-label=Close]").click();
    return issues;
  } finally { window.fetch = original; }
})()
