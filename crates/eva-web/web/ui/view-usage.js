// Count only recorded events. Older chats can have activity without metered calls.
import { el } from "./dom.js";
import { currentSessionRevision, request } from "./api.js";
import { action, chip, failure, head, link, loading, nav, note, row, select, send, stack, sub, svgNode } from "./studio.js";

const fmt=new Intl.NumberFormat();
const dayLabel=new Intl.DateTimeFormat(undefined,{month:"short",day:"numeric",timeZone:"UTC"});
const date=day=>dayLabel.format(new Date(day+"T00:00:00Z"));
const format=n=>Number.isFinite(n)?fmt.format(n):"—";

function dailyView(daily, totals){
  const days=Object.entries(daily).sort(([a],[b])=>a.localeCompare(b));
  const choice=nav([["tokens","Tokens"],["turns","Messages"]],totals.measured?"tokens":"turns",show,"Chart");
  const legend=row();
  const chart=el("div",{class:"usage-chart"});
  const caption=el("div",{class:"usage-caption",role:"status"});
  const metric=el("strong");
  const body=el("section",{class:"usage-by-day"},
    head("Daily activity",choice),legend,chart,caption);
  function show(k){
    const tokens=k==="tokens";
    [...choice.children].forEach((btn,i)=>btn.setAttribute("aria-pressed",String((i===0)===tokens)));
    legend.replaceChildren(...(tokens?[chip("Input","ok"),chip("Output","usage-out")]:[chip("Messages","ok")]),metric);
    const volume=d=>tokens?d.incoming+d.outgoing:d.turns;
    const max=Math.max(0,...days.map(([,d])=>volume(d)));
    metric.textContent=max?"Peak "+format(max):"No activity recorded";
    const scale=158/Math.max(1,max), step=960/days.length;
    const plot=svgNode("svg",{viewBox:"0 0 960 168",preserveAspectRatio:"none",role:"img",
      "aria-label":"Daily "+(tokens?"reported input and output tokens":"chat messages")+". See the daily table below for values."});
    let cursor=days.length-1;
    const describe=i=>{
      cursor=i;
      plot.querySelector(".current")?.classList.remove("current");
      plot.querySelectorAll("g")[cursor]?.classList.add("current");
      const [day,d]=days[i];
      caption.textContent=date(day)+" · "+(tokens?(d.measured?format(d.incoming)+" in · "+format(d.outgoing)+" out":"No reported token counts"):format(d.turns)+" messages");
    };
    for(const y of [6,85,164]) plot.append(svgNode("line",{x1:0,x2:960,y1:y,y2:y,class:"usage-rule"}));
    days.forEach(([day,d],i)=>{
      const h1=(tokens?d.incoming:d.turns)*scale, h2=tokens?d.outgoing*scale:0;
      const x=step*i+Math.min(3,step*.09), width=step-Math.min(6,step*.18);
      const g=svgNode("g",{},
        svgNode("rect",{x,width,y:164-h1,height:h1,class:"usage-fill"}),
        svgNode("rect",{x,width,y:164-h1-h2,height:h2,class:"usage-fill-out"}),
        svgNode("rect",{x:step*i,width:step,y:0,height:168,class:"usage-hover"}));
      g.addEventListener("pointerenter",()=>describe(i));
      g.addEventListener("click",()=>describe(i));
      plot.append(g);
    });
    describe(cursor);
    chart.onkeydown=e=>{
      const index={ArrowLeft:cursor-1,ArrowRight:cursor+1,Home:0,End:days.length-1}[e.key];
      if(!Number.isInteger(index))return;
      e.preventDefault();describe(Math.min(days.length-1,Math.max(0,index)));
    };
    chart.setAttribute("tabindex","0");
    chart.setAttribute("aria-label","Inspect days using the left and right arrow keys");
    const axis=el("div",{class:"usage-axis"});
    for(const [i,[day]] of days.entries())if(i===0||i===Math.floor(days.length/2)||i===days.length-1)axis.append(sub(date(day)));
    chart.replaceChildren(plot,axis);
  }
  show(totals.measured?"tokens":"turns");
  return body;
}

function topList(title,list,unit,empty){
  const section=el("section",{class:"usage-top"},head(title));
  for (const [name,n] of list||[])section.append(el("div",{class:"studio-line"},
    el("span",{text:name}),sub(format(n)+" "+(n===1?unit:unit+"s"))));
  if(!list?.length)section.append(sub(empty));
  return section;
}

function table(daily){
  const rows=Object.entries(daily).reverse().map(([day,d])=>el("tr",{},
    el("th",{attrs:{scope:"row"},text:day}),[d.turns,d.replies,d.measured,d.measured?d.incoming:null,d.measured?d.outgoing:null].map(v=>el("td",{text:format(v)}))));
  return el("details",{class:"usage-table"},el("summary",{text:"Daily totals · UTC"}),
    el("div",{},el("table",{},el("thead",{},el("tr",{},["Day","Messages","Replies","With counts","Input","Output"].map(s=>el("th",{attrs:{scope:"col"},text:s})))),
      el("tbody",{},rows))));
}

export function renderUsage(host,{params}){
  if (host.querySelector(".usage-page")?.dataset.routeAgent === (params.agent||"")) return;
  const revision=currentSessionRevision();
  let selected=params.agent||"",days=30,key=0;
  const live=()=>root.isConnected&&revision===currentSessionRevision();
  const root=el("section",{class:"studio studio-page usage-page"});
  root.dataset.routeAgent=selected;
  const panel=el("div",{class:"usage-panel"});
  const agents=row(), controls=row();
  const content=stack();
  const periods=nav([[7,"7d"],[30,"30d"],[90,"90d"]],days,n=>{
    days=n;[...periods.children].forEach((b,i)=>b.setAttribute("aria-pressed",String([7,30,90][i]===n)));load();
  },"Date range");
  const refresh=action("Refresh",()=>load(),"quiet","refresh");
  refresh.id="refresh-usage";
  agents.append(loading("Agents…"));
  controls.append(periods,agents,refresh);
  panel.append(controls,content);
  root.append(row(link("Settings","#/settings","quiet"),sub("/"),sub("Usage")),
    el("header",{class:"studio-mast"},stack(el("h1",{text:"Usage"}),sub("Chat, token and skill activity on this computer.")),link("Manage agents","#/agents")),panel);
  host.replaceChildren(root);

  function draw(data){
    const totals={turns:0,replies:0,incoming:0,outgoing:0,measured:0};
    for (const d of Object.values(data.daily)) for(const k in totals)totals[k]+=d[k]||0;
    const {turns,replies,measured,incoming,outgoing}=totals;
    const metrics=el("div",{class:"usage-totals"});
    for(const [title,n] of [["Chat messages",turns],["Native model replies",replies],["Input tokens",measured?incoming:null],["Output tokens",measured?outgoing:null]]){
      metrics.append(stack(sub(title),el("strong",{text:format(n)})));
    }
    const outcomes=Object.entries(data.outcomes||{}).map(([outcome,n])=>chip(format(n)+" "+({done:"completed",failed:"failed",stopped:"stopped",running:"in progress",interrupted:"interrupted"}[outcome]||outcome)));
    content.replaceChildren(metrics);
    if(outcomes.length)content.append(row(...outcomes));
    content.append(dailyView(data.daily,totals),
      el("div",{class:"usage-columns"},topList("Chat models",data.models,"answer","No saved answers in this period."),
        topList("Skills",data.skills,"read","No recorded skill reads.")),
      sub("Chat messages count requests you sent. Native replies include tool steps, workers and routines. "+format(measured)+" of "+format(replies)+
        " replies reported token counts. Metering starts with this version of Eva. External agent tokens and costs are unavailable."),table(data.daily));
  }

  async function load(){
    const seq=++key;
    content.setAttribute("aria-busy","true");
    if(!content.children.length)content.append(loading("Reading local usage…"));
    try{
      const data=await send("/api/agents/usage",{agent:selected,days});
      if(live()&&seq===key)draw(data);
    }catch(e){
      if(live()&&seq===key)content.replaceChildren(note(failure(e),"error"),row(action("Try again",load)));
    }finally{if(seq===key)content.setAttribute("aria-busy","false");}
  }
  async function loadAgents(){
    try{
      const data=await request("/api/agents");
      if(!live())return;
      const options=[["","All agents"],...data.dots.map(d=>[d.id,d.name+(data.agent_settings?.[d.id]?.archived?" · Archived":"")])];
      if(!options.some(([id])=>id===selected)){options.push([selected,"Unavailable agent",true]);}
      agents.replaceChildren(select("Usage by agent",options,selected,v=>{selected=v;load();}));
    }catch(e){if(live())agents.replaceChildren(action("Reload agents",loadAgents),sub(failure(e)));}
  }
  loadAgents();load();
}
