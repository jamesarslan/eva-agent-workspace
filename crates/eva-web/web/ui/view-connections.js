// Directory of accounts and apps on the current Eva host. Setup uses the
// existing, guarded forms. Visiting this page never starts an OAuth flow.
import { el } from "./dom.js";
import { currentSessionRevision, fetchCustomMcpServers, fetchLocalPlugins, fetchModelConnections } from "./api.js";
import { icon } from "./components.js";
import { openVertex } from "./vertex-accounts.js";
import { connectPlanner } from "./work-brief.js";
import { engineLabel } from "./agent-model.js";
import { pluginAccountsList } from "./view-plugins.js";
import { action, chip, failure, flash, head, link, loading, nav, note, row, stack, sub } from "./studio.js";

const sections = {
  code: "Engineering", work: "Productivity", chat: "Messaging", mail: "Mail & calendars",
  data: "Databases", business: "Business", cloud: "Cloud services", docs: "Reference",
  search: "Search", automation: "Automation", voice: "Voice", browser: "Web & browser", "3d": "3D & design",
};
const symbols = {
  code:"work", work:"library", chat:"chat", mail:"notice-draft", data:"models", business:"templates",
  cloud:"machines", docs:"notice-page", search:"search", automation:"routines",
  voice:"notice-info", browser:"computer", "3d":"packs", ai:"agents", provider:"models",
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

export function renderConnections(host, { openPlugin, openMcp, openProvider, signIn, useModel, piSignIn }) {
  if (host.querySelector(".connections-page")) return;
  const revision = currentSessionRevision();
  let tab="all", show="all", generation=0, items=[], pending=0, errors=[];
  const root=el("section",{class:"studio studio-page connections-page"});
  const query=el("input", {type:"search", class:"studio-input", placeholder:"Find apps, models or accounts",
    attrs:{"aria-label":"Search connections"}, on:{input:draw}});
  const tabs=el("div",{class:"market-toolbar connection-toolbar"},query);
  const messages=el("div",{class:"studio-stack",role:"status"});
  const groups=stack();
  const header=el("header",{class:"studio-mast"},
    stack(el("h1",{text:"Connections"}),sub("Use an existing sign-in on this computer or connect another account. Choose each agent’s access in Agents.")),
    row(action("Add MCP server",openMcp,"","plus"),action("Add account",openProvider,"primary","plus")));
  const shortcuts=row(link("Agent access","#/agents","quiet"),link("Local models","#/models?tab=local","quiet"),
    link("Manage plugins","#/plugins","quiet"),action("Connect an assistant",connectPlanner,"quiet"),action("Refresh",()=>load(true),"quiet","refresh"));
  shortcuts.lastElementChild.id="refresh-connections";
  root.append(header,tabs,messages,groups,shortcuts);
  host.replaceChildren(root);

  function changeTab(next){ tab=next; show="all"; filters(); draw(); }
  function filters(){
    const count=k=>pending ? undefined : items.filter(i=>i.kind===k || i.tab===k).length;
    // Late provider responses must not detach the search field or reset the caret.
    const active=document.activeElement;
    const type=nav([["all","All"],["apps","Apps",count("apps")],["models","Models",count("models")],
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

  function apps(report){
    for(const plugin of report.plugins||[]){
      const accounts=pluginAccountsList(plugin);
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

  function chat(agent,model,profile){
    return action("Use in chat",()=>{
      const error=useModel(agent,model,profile);
      if (error) flash(error);
    });
  }

  function models(data){
    const choices=data.catalog||[];
    const vertex=()=>openVertex({useModel,refresh:()=>load(true)});
    if (typeof data.vertex_adc_hint === "boolean") {
      const found=data.vertex_adc_hint;
      items.push({tab:"models",kind:"provider",group:found?"On this computer":"More models",order:found?4:31,
        title:"Google Vertex AI",saved:found,status:found?"Sign-in file found":"",
        description:"Use Gemini with Google Cloud Application Default Credentials.",keywords:"ADC gcloud",
        controls:[action(found?"Choose model":"Connect",vertex)]});
    }
    for (const lane of choices.filter(c=>c.kind==="lane"&&c.engine==="harness")){
      const google=lane.provider==="google-vertex";
      const ready=lane.ready && lane.can_use_in_chat;
      items.push({tab:"models",kind:"provider",group:"Model accounts",order:2,title:lane.model_label||lane.model,
        saved:true,keywords:[lane.provider_label,lane.provider,lane.model].join(" "),
        description:google?"Gemini · Google Cloud sign-in":lane.detail,
        status:ready?"Configured":"Check setup",tone:ready?"ok":"warn",
        controls:[ready&&chat("harness",lane.selector,""),google?action("Manage",vertex):link("Manage","#/models")]});
    }
    for(const profile of data.vendor_profiles||[]){
      const item=choices.find(i=>i.kind==="vendor_profile"&&i.connection_id===profile.id);
      const enabled=item?.ready && item.can_use_in_chat;
      items.push({tab:"models",kind:"ai",group:"Agent sign-ins",order:1,saved:true,
        title:profile.label||engineLabel(profile.agent), keywords:profile.billing,
        description:[engineLabel(profile.agent),profile.model||profile.billing].filter(Boolean).join(" · "),
        status:enabled?"Linked":"Check setup",tone:enabled?"ok":"warn",
        controls:[enabled&&chat(profile.agent,"",profile.id),link("Manage","#/models")]});
    }
    for(const account of data.model_connections||[]){
      const ready=account.ready && account.chat_agents?.includes("harness");
      items.push({tab:"models",kind:"provider",group:"Model accounts",order:2,title:account.label||account.id,
        saved:true,keywords:[account.account_label,account.billing,account.category_label].join(" "),
        description:[account.category_label,account.provider,account.model].filter(Boolean).join(" · "),
        status:account.ready?"Configured":"Check setup",tone:account.ready?"ok":"warn",
        controls:[ready&&chat("harness","",account.id),link("Manage","#/models")]});
    }
    for(const engine of ["codex","claude","omp","pi","freehand"]){
      const option=data.agent_sign_in?.[engine];
      if (!option || (engine==="pi"&&!piSignIn)) continue;
      const local=choices.find(c=>c.kind==="detected_cli"&&c.engine===engine&&c.can_use_in_chat);
      const linked=data.vendor_profiles?.some(p=>p.agent===engine);
      if (linked && !local) continue;
      const vendor=engine==="codex"?"ChatGPT · Codex":engineLabel(engine);
      const ready=option.installed;
      items.push({tab:"models",kind:"ai",group:ready?"On this computer":"More agents",order:ready?4:32,
        title:vendor,description:ready?"Uses the agent’s own sign-in. The agent checks access when you use it." :
          "Install the agent on this computer to connect a subscription.",saved:false,
        status:ready?"CLI found":"Not installed",keywords:"subscription",
        controls:[local&&chat(engine,"",""),ready?action("Sign in",()=>signIn(engine)):link("Setup","#/models")]});
    }
  }

  function load(fresh=false){
    const key=++generation;
    pending=3; errors=[]; items=[]; filters(); draw();
    const alive=()=>key===generation && revision===currentSessionRevision() && root.isConnected;
    const add=async (label,task,apply)=>{
      try {const data=await task;if(alive()) apply(data);}
      catch(e){if(alive()) errors.push(label+" · "+failure(e));}
      finally{if(alive()){pending--; if(!pending) filters();draw();}}
    };
    void add("Apps",fetchLocalPlugins({fresh}),apps);
    void add("Sign-ins",fetchModelConnections({composer:true}),models);
    void add("MCP",fetchCustomMcpServers(),servers);
  }
  root.addEventListener("keydown",event=>{
    if(event.key==="/"&&!event.target.closest("input,textarea,select")&&!event.ctrlKey&&!event.altKey&&!event.metaKey){
      event.preventDefault();query.focus();
    }
  });
  load();
}
