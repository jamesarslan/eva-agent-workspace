// Tools: what every chat can do already, then the apps and MCP servers of the current Eva host. Models have a page of their own. Setup uses the
// existing, guarded forms. Visiting this page never starts an OAuth flow.
import { el } from "./dom.js";
import { currentSessionRevision, fetchCustomMcpServers, fetchLocalPlugins, request } from "./api.js";
import { icon } from "./components.js";
import { connectPlanner } from "./work-brief.js";
import { accountHub, mailConnectors } from "./account-hub.js";
import { pluginAccountsList } from "./view-plugins.js";
import { viewState } from "./drafts.js";
import { appsChanged, connectBox } from "./plugin-connect.js";
import { toolGuide, toolsFront } from "./tools-front.js";
import { action, chip, failure, flash, head, link, loading, nav, note, row, stack, sub } from "./studio.js";

const sections = {
  code: "Engineering", work: "Productivity", chat: "Messaging", mail: "Mail & calendars",
  data: "Databases", business: "Business", cloud: "Cloud services", docs: "Reference",
  own: "Added by you", search: "Search", automation: "Automation", voice: "Voice", browser: "Web & browser", "3d": "3D & design",
};
const symbols = {
  code:"work", work:"library", chat:"chat", mail:"notice-draft", data:"models", business:"templates",
  cloud:"machines", docs:"notice-page", search:"search", automation:"routines",
  voice:"notice-info", browser:"computer", "3d":"packs",
};

function logo(name, kind) {
  return el("span", { class:"connection-logo", attrs:{ "data-symbol": kind, "aria-hidden":"true" } },
    icon(symbols[kind] || "plugins"), el("small", { text:name.slice(0,1).toUpperCase() }));
}

function entry({ title, kind, description, status, tone, controls }) {
  const box = el("div", { class:"connection-entry" }, logo(title,kind),
    stack(row(el("strong",{text:title}), status && chip(status,tone)), sub(description)), row(...controls));
  for (const control of controls.filter(Boolean)) {
    control.setAttribute("aria-label", control.textContent.trim() + " · " + title);
  }
  return box;
}

export function renderConnections(host, { openPlugin, openMcp, canConnect, canUseAccounts, connectors = false }) {
  const page = connectors ? "connectors" : "connections";
  if (host.querySelector(`.connections-page[data-view="${page}"]`)) return;
  const revision = currentSessionRevision();
  const seen=viewState(page);
  let {tab="all", show="all"}=seen;
  if (tab==="models") tab="all";
  let generation=0, items=[], pending=0, errors=[];
  const root=el("section",{class:"studio studio-page connections-page",attrs:{"data-view":page}});
  const query=el("input", {type:"search", class:"studio-input", placeholder:"Find an app",
    value:seen.query || "",
    attrs:{"aria-label":"Search connections"}, on:{input:draw}});
  const tabs=el("div",{class:"market-toolbar connection-toolbar"},query);
  const messages=el("div",{class:"studio-stack",role:"status"});
  const groups=stack();
  const guide=action("Setup guide",toolGuide,"","library");
  guide.setAttribute("aria-haspopup","dialog");
  const header=el("header",{class:"studio-mast"},
    el("h1",{text:connectors ? "Connectors" : "Tools"}),
    row(connectors ? link("All tools","#/connections") : link("Connectors","#/connectors","primary"),
      connectors ? null : guide,canConnect ? null : action("Add MCP server",openMcp,"","plus")));
  const native=stack(), accountsBox=stack();
  const yours=el("div",{class:"tools-apps",tabIndex:-1},head("Your apps",link("Manage plugins","#/plugins")),
    sub("Eva Native uses enabled MCP servers and apps your agent can access. Choose access in Agents."),native);
  const shortcuts=row(link("Agent access","#/agents","quiet"),link("Models","#/models","quiet"),
    action("Connect an assistant",connectPlanner,"quiet"),action("Refresh",()=>load(true),"quiet","refresh"));
  shortcuts.lastElementChild.id="refresh-connections";
  const box=canConnect ? connectBox({openOwnForm:openPlugin,changed:()=>load(true)}) : "";
  root.append(header,accountsBox);
  if (!connectors) root.append(toolsFront(()=>{
    yours.scrollIntoView({block:"start"});
    (box?.querySelector?.("textarea")||query).focus({preventScroll:true});
  }));
  root.append(yours,box,tabs,messages,groups,shortcuts);
  host.replaceChildren(root);

  function changeTab(next){ tab=next; show="all"; filters(); draw(); }
  function filters(){
    const count=k=>pending ? undefined : items.filter(i=>i.kind===k || i.tab===k).length;
    // Late provider responses must not detach the search field or reset the caret.
    const active=document.activeElement;
    const type=nav([["all","All"],["apps","Apps",count("apps")],
      ["chat","Messaging",count("chat")],["mcp","MCP",count("mcp")]],tab,changeTab,"Connection type");
    const saved=nav([["all","All"],["saved","Saved"]],show,k=>{show=k; filters(); draw();},"Connection status");
    for(const [old,next] of [[query.previousElementSibling,type],[query.nextElementSibling,saved]]){
      const idx=old?[...old.children].indexOf(active):-1;
      if(old) old.replaceWith(next);
      else if(next===type)query.before(next);
      else query.after(next);
      if(idx>=0)next.children[idx]?.focus({preventScroll:true});
    }
  }
  function draw(){
    Object.assign(seen,{tab,show,query:query.value});
    const text=query.value.toLowerCase().trim().split(/\s+/);
    const matches=items.filter(i=>(tab==="all"||i.tab===tab||i.kind===tab)&&(show==="all"||i.saved)&&
      text.every(w=>[i.title,i.group,i.description,i.keywords,i.status].join(" ").toLowerCase().includes(w)));
    const blocks=new Map();
    for(const i of matches.sort((a,b)=>a.order-b.order||a.title.localeCompare(b.title))){
      if(!blocks.has(i.group)) blocks.set(i.group,[]);
      blocks.get(i.group).push(entry(i));
    }
    groups.replaceChildren();
    for(const [name,nodes] of blocks){
      groups.append(el("section",{class:"connection-group"},head(name,chip(nodes.length.toString())),
        el("div",{class:"connection-list"},nodes)));
    }
    if(!matches.length&&!pending){
      groups.append(note(tab==="mcp"&&!query.value ?
        "No custom MCP servers here yet. Add a server to review its tools before enabling it." :
        "No matches. Try another name or change the filters."));
    }
    messages.replaceChildren(...errors.map(e=>note(e,"warn")));
    if (pending) messages.append(loading("Reading local connections…"));
  }

  function offerNative(report) {
    const eva = report.agents?.find(agent => agent.id === "eva" && agent.enabled);
    const choices = (report.plugins || []).flatMap(plugin => plugin.preview ? [] : plugin.accounts || [])
      .filter(account => account.can_add_native && eva?.policy_accounts?.includes(account.id));
    if (!choices.length) return;
    const accounts = choices.map(account => account.id);
    const status = stack();
    const button = action("Enable for Eva Native", async () => {
      if (revision !== currentSessionRevision() || !button.isConnected || button.disabled) return;
      button.disabled = true;
      status.replaceChildren();
      try {
        const { enabled } = await request("/api/local/plugins/enable-native", { method:"POST", body:{ accounts } });
        if (revision !== currentSessionRevision()) return;
        appsChanged();
        if (!button.isConnected) return;
        flash(enabled === accounts.length ? "Eva Native can use these connections." : "Connections changed. Check the refreshed list.");
        yours.focus({ preventScroll:true });
        load(true);
      } catch (e) {
        button.disabled = false;
        status.replaceChildren(note(failure(e), "error"));
      }
    });
    button.id = "enable-native";
    native.append(sub("Also use " + choices.map(a => a.label || a.name).join(", ") +
      " in Eva Native? Agent limits and tool rules stay in place."), row(button), status);
  }

  function apps(report){
    offerNative(report);
    if (canUseAccounts) {
      const plugins = report.plugins || [];
      const hub = { plugins, open: plugin => openPlugin(plugin.id), changed: () => load(true) };
      accountsBox.replaceChildren(accountHub(plugins, hub));
      for (const { name, vendor, accounts, add } of mailConnectors(hub)) {
        const saved = accounts.length > 0;
        const labels = accounts.map(a=>a.label||a.name).join(", ");
        items.push({tab:"apps",kind:"mail",title:name,saved,
          group:saved ? "Connected apps" : sections.mail,order:saved ? 0 : 13,
          description:labels || "Read recent inbox previews.",keywords:vendor + " mail inbox",
          status:saved ? "Saved" : "", controls:[action("Add",add),
            ...accounts.map(a=>link("Manage " + (a.label||a.name),"#/plugins?app="+encodeURIComponent(a.id)))]});
      }
    }
    for(const plugin of report.plugins||[]){
      const accounts=pluginAccountsList(plugin);
      if (canUseAccounts && ["gmail-read","gmail-imap-read","outlook-read","icloud-read"].includes(plugin.id)) continue;
      const saved=accounts.length>0 || plugin.added;
      const attention=accounts.some(a=>a.needs_key || a.ready===false);
      const labels=accounts.map(a=>a.label||a.name).filter(Boolean).join(", ");
      items.push({tab:"apps",kind:plugin.category,title:plugin.label||plugin.id,saved,
        group:saved ? "Connected apps" : sections[plugin.category]||"More apps",
        order:saved?0:10+Object.keys(sections).indexOf(plugin.category),
        status:attention?"Check setup":plugin.preview?"Example":saved?"Saved":"",
        tone:attention?"warn":saved?"ok":"",
        description:labels ? labels+" · "+plugin.summary : plugin.summary,
        keywords:[plugin.id,plugin.category,sections[plugin.category]].join(" "),
        controls:[action(saved?"Manage":"Connect",()=>openPlugin(plugin.id))]});
    }
  }

  function servers(report){
    for(const s of Array.isArray(report)?report:report.servers||[]){
      items.push({tab:"mcp",title:s.label||s.name||s.id,kind:"mcp",group:"MCP servers",order:3,
        description:s.kind==="stdio"?"Local command":"Custom server",saved:true,status:s.enabled?"Enabled":"Off",
        tone:s.enabled?"ok":"",controls:[action("Manage",openMcp)]});
    }
  }

  function load(fresh=false){
    const key=++generation;
    if (canUseAccounts) accountsBox.replaceChildren(loading("Loading accounts…"));
    else if (connectors) accountsBox.replaceChildren(note("This host does not offer the Accounts panel. Browse the available apps below."));
    pending=2; errors=[]; items=[]; native.replaceChildren(); filters(); draw();
    const alive=()=>key===generation && revision===currentSessionRevision() && root.isConnected;
    const add=async (label,task,apply)=>{
      try {const data=await task;if(alive()) apply(data);}
      catch(e){
        if(!alive()) return;
        if (canUseAccounts && apply===apps) accountsBox.replaceChildren(
          note("Could not load accounts and apps. " + failure(e),"warn"),row(action("Try again",()=>load(true))));
        else errors.push(label+" · "+failure(e));
      }
      finally{if(alive()){pending--; if(!pending) filters();draw();}}
    };
    void add("Apps",fetchLocalPlugins({fresh}),apps);
    void add("MCP",fetchCustomMcpServers(),servers);
  }
  root.addEventListener("keydown",event=>{
    if(event.key==="/"&&!event.target.closest("input,textarea,select")&&!event.ctrlKey&&!event.altKey&&!event.metaKey){
      event.preventDefault();query.focus();
    }
  });
  load();
}
