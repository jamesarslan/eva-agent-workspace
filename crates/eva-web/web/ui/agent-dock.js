// The screen must stay mounted while tokens stream and the conversation
// re-renders. Only this pane owns the controller and it never stores frames.
import { el } from "./dom.js";
import { icon } from "./components.js";
import { reviewSuggestions } from "./agent-suggestions.js";
import { avatar } from "./companions.js";
import { engineLabel } from "./agent-model.js";
import { screenPane } from "./agent-screen.js";
import { remoteSessions } from "./remote-watch.js";
import { filesPane, reviewPane } from "./project-pane.js";
import { action, chip, head, link, nav, note, readPref, row, stack, sub, writePref } from "./studio.js";

let dock = null;
export function leaveAgentDock() {
  if (!dock) return;
  dock.close();
  dock = null;
}

function section(where, title, caption) {
  const box=el("div",{class:"agent-dock-section"});
  box.append(head(title));
  if (caption) box.append(sub(caption));
  where.append(box);
  return box;
}

function settingsHref(id, section = "profile") {
  return "#/agents?id=" + encodeURIComponent(id) + "&section=" + section;
}

function roster(sidebar, ctx) {
  const group = sidebar?.querySelector(".chat-agent-box");
  if (!group || !ctx.dots.length) return;
  const list = el("div", {class:"studio agent-roster"});
  const people = ctx.dots.filter(d=>d.enabled!==false && !ctx.all[d.id]?.archived).sort((a,b)=>
    Number(!!ctx.all[b.id]?.options.pinned)-Number(!!ctx.all[a.id]?.options.pinned));
  const groups = new Map();
  for (const agent of people) {
    const where = ctx.all[agent.id]?.options.machine || "This computer";
    if (!groups.has(where)) groups.set(where,[]);
    groups.get(where).push(agent);
  }
  const add=link("", "#/agents?new=1","quiet square");
  add.append(icon("plus"));add.title="New agent";add.setAttribute("aria-label","New agent");
  const title=el("div",{class:"agent-roster-header"},link("Agents","#/agents","quiet"),chip(String(people.length)),add);
  const items=el("div",{class:"agent-roster-body"});
  const order=[...groups].sort(([a],[b])=> Number(b===(ctx.options.machine||"This computer"))-Number(a===(ctx.options.machine||"This computer")));
  function draw() {
    items.replaceChildren();
    const expanded=readPref("showAgents",false)===true;
    let shown=0;
    for (const [where,dots] of order) {
      const shownDots = dots.filter(d => expanded || d.id===ctx.agent.id || ctx.all[d.id]?.options.pinned);
      if (!shownDots.length) continue;
      const machine=el("div",{class:"agent-roster-group"},el("div",{class:"agent-roster-device"},icon("computer"),sub(where)));
      for (const d of shownDots) {
        const pref=ctx.all[d.id];
        const active=ctx.agent.id===d.id;
        const route = active ? ctx.destination.agent : pref?.options.model.engine;
        const choose = el("button",{class:"agent-roster-select",type:"button",title:d.role,
          attrs:{"aria-pressed":String(active)},disabled:ctx.busy || active,
          on:{click:()=>ctx.onChoose(d.id)}},avatar(d,pref,"sm"),stack(el("strong",{text:d.name}),sub(engineLabel(route))));
        const edit = el("a",{href:settingsHref(d.id),class:"agent-roster-edit",title:"Manage "+d.name,attrs:{"aria-label":"Manage "+d.name}},icon("more"));
        machine.append(el("div",{class:"agent-roster-row"+(active?" current":"")},choose,edit));
        shown++;
      }
      items.append(machine);
    }
    if (shown<people.length || expanded && people.length>1) {
      const toggle=action(expanded?"Show pinned":"Show all agents ("+people.length+")",()=>{
        writePref("showAgents",!expanded);draw();items.querySelector("button[aria-expanded]")?.focus({preventScroll:true});
      },"quiet","chevron");
      toggle.setAttribute("aria-expanded",String(expanded));items.append(toggle);
    }
  }
  list.append(title,items);draw();group.after(list);
}

function overview(ctx, open) {
  const { agent, settings, options:o, project, destination } = ctx;
  const linkTo = name => settingsHref(agent.id,name);
  const title = el("div",{class:"agent-dock-identity"},
    avatar(agent,settings,"lg"),el("h2",{text:agent.name}),sub(agent.role),
    row(chip(engineLabel(destination.agent)),chip(ctx.chat.approval,ctx.chat.full?"warn":"ok")));
  const box=el("div",{class:"agent-overview"},title);
  const screen = section(box,"Screen");
  if (o.screen && o.screen!=="off") {
    const showScreen=el("button",{type:"button",class:"agent-open-screen",on:{click:()=>open("screen")}},
      el("span",{class:"screen-device",attrs:{"aria-hidden":true}}),stack(
        el("strong",{text:o.screen==="desktop"?"Linux desktop":"Private browser"}),
        sub(o.machine||"This computer")),icon("forward"));
    screen.append(showScreen);
  } else {
    screen.append(el("div",{class:"agent-screen-choice"},icon("computer"),stack(
      el("strong",{text:"Give "+agent.name+" a screen"}),sub("Use a separate browser or Linux desktop.")),
      link("Set up",linkTo("computer"))));
  }
  const facts = section(box,"This chat");
  const count=ctx.messages.reduce((total,m)=>total+(m.tools_used?.length || 0),0);
  if (count || (project && !project.sandbox_enabled)) facts.append(row(
    project && !project.sandbox_enabled && action("Project files",()=>open("files"),"","folder"),
    count > 0 && action("Review actions · "+count,()=>open("review"),"","notice-task")));
  const fact=(label,value,href,kind="")=>el(href?"a":"div",{class:"agent-dock-fact "+kind,...(href?{href}:{})},
    el("span",{text:label}),el("span",{text:value}),href && icon("chevron"));
  const skillCount = o.tools ? o.tools.skills.length+" selected" : "Built-in";
  facts.append(fact("Project",project?.name||"Personal workspace",linkTo("computer")),
    fact("Model",ctx.modelName||engineLabel(destination.agent),linkTo("model")),
    fact("Skills",skillCount,linkTo("tools")),fact("Connections",o.tools?o.tools.accounts.length+" selected":"Allowed apps",linkTo("tools")),
    fact("Memory",!settings?"Workspace default":o.shared_memory?"Agent and shared":"Agent only",linkTo("memory")),
    fact("Workers","Up to "+(o.workers||4),linkTo("model")));
  if (ctx.chat.full) facts.append(note("This chat can approve changes without asking.","warn"));
  const work=section(box,"Workspace");
  if(o.remote_computer)work.append(row(action("Remote sessions",()=>remoteSessions({target:o.remote_computer,folder:o.remote_folder,onDraft:ctx.stagePreview})),sub(o.remote_folder)));
  work.append(row(ctx.planWork && action("Plan Work",ctx.planWork),action("Suggestions",()=>reviewSuggestions(agent)),link("Edit agent",linkTo("profile")),link("Permissions",linkTo("permissions")),
    link("Routines","#/routines?agent="+encodeURIComponent(agent.id)),link("Usage","#/usage?agent="+encodeURIComponent(agent.id)),link("Market","#/market"),
    link("Library","#/library?agent="+encodeURIComponent(agent.id)+"&project="+encodeURIComponent(project?.id||""))));
  if (ctx.project) work.append(row(link("Open in Work","#/work/p/"+encodeURIComponent(ctx.project.id),"quiet")));
  return box;
}

function makeDock(viewHost, initial) {
  let ctx=initial, tab="", screen=null, visible=false, lastKey="", focusReturn=null;
  let panel=null, panelProject="";
  function releasePanel() {
    screen?.dispose();
    screen=null;
    panel?.dispose?.();
    panel=null;
    panelProject="";
  }
  const aside=el("aside",{class:"studio agent-dock",attrs:{"aria-label":"Agent workspace"}});
  const header=el("div",{class:"agent-dock-head"});
  const content=el("div",{class:"agent-dock-body"});
  const handle=el("div",{class:"agent-dock-divider",role:"separator",tabIndex:0,
    attrs:{"aria-label":"Agent workspace width","aria-orientation":"vertical","aria-valuemin":"25","aria-valuemax":"61"}});
  aside.append(header,content,handle);
  const setWidth=percent=>{
    const value=Math.max(25,Math.min(61,Math.round(Number(percent)||36)));
    viewHost.dataset.agentSide=String(value);
    handle.setAttribute("aria-valuenow",String(value));
  };
  setWidth(readPref("panelWidth",36));
  const remember=()=>writePref("panelWidth",Number(handle.getAttribute("aria-valuenow")));
  handle.onkeydown=e=>{
    const width=Number(handle.getAttribute("aria-valuenow"));
    const next={ArrowLeft:width+3,ArrowRight:width-3,Home:25,End:61,Enter:36}[e.key];
    if (next!==undefined) {e.preventDefault();setWidth(next);remember();}
  };
  handle.onpointerdown=e=>{
    if (e.button!==0) return;
    handle.setPointerCapture(e.pointerId);
    aside.classList.add("sizing");
    e.preventDefault();
  };
  handle.onpointermove=e=>{
    if (!handle.hasPointerCapture(e.pointerId)) return;
    const rect=viewHost.getBoundingClientRect();
    setWidth(100*(rect.right-e.clientX)/rect.width);
  };
  handle.onlostpointercapture=()=>{aside.classList.remove("sizing");remember();};
  handle.ondblclick=()=>{setWidth(36);remember();};

  function close() {
    visible=false; tab=""; lastKey="";
    releasePanel();
    aside.remove();viewHost.classList.remove("with-agent-dock");
    syncButtons();
  }
  function hide() {
    close();writePref("overviewOpen",false);
    (focusReturn?.isConnected ? focusReturn : viewHost.querySelector(".chat-space-title button"))?.focus({preventScroll:true});
  }
  function syncButtons() {
    for (const b of viewHost.querySelectorAll(".chat-space-title [data-tool]")) {
      b.setAttribute("aria-expanded",String(visible && b.dataset.tool===tab));
    }
  }
  function show(next, byClick = false, file = null) {
    if (!visible) {
      viewHost.append(aside);
      viewHost.classList.add("with-agent-dock");
      visible=true;
    }
    if (byClick) writePref("overviewOpen",true);
    if (next!==tab) {
      releasePanel();tab=next;lastKey="";
      content.replaceChildren();content.scrollTop=0;
      const controls=nav([["overview","Overview"],["screen","Screen"],["files","Files"],["terminal","Terminal"],["review","Review"]],tab,k=>show(k,true),"Agent panels");
      const x=action("",hide,"quiet square","close");
      x.setAttribute("aria-label","Close agent workspace");x.title="Close panel";
      header.replaceChildren(controls,x);
      if (byClick) header.querySelector('button[aria-pressed="true"]')?.focus({preventScroll:true});
    }
    const projectKey=JSON.stringify([ctx.project?.id,ctx.project?.sandbox_enabled]);
    const key=JSON.stringify([ctx.settings?.revision,ctx.agent.name,projectKey,ctx.destination.agent,ctx.chat,ctx.modelName,
      ctx.busy,ctx.messages.length,ctx.messages.at(-1)?.id]);
    if (key!==lastKey) {
      if (tab==="overview") {
        content.replaceChildren(overview(ctx,key=>show(key,true)));
      } else if (tab==="files" || tab==="terminal") {
        if (!panel || panelProject!==projectKey) {
          releasePanel();
          panelProject=projectKey;
          panel=tab==="files" ? filesPane(ctx.project,file) : ctx.openTerminal(ctx);
          content.replaceChildren(panel.box);
        }
      } else if (tab==="review") {
        if (!panel) {
          panel=reviewPane(ctx,path=>show("files",true,path));
          content.replaceChildren(panel.box);
        } else panel.refresh(ctx);
      } else if (!ctx.options.screen || ctx.options.screen==="off") {
        content.replaceChildren(stack(head("Screen is off"),sub("Choose a private browser or a Linux desktop, then start it here."),
          row(link("Set up screen",settingsHref(ctx.agent.id,"computer"),"primary"))));
      } else if (!screen) {
        screen=screenPane({agent:ctx.agent,settings:ctx.settings,chat:()=>ctx.chat,ensureThread:()=>ctx.ensureThread()});
        content.replaceChildren(screen.box);
      } else if (lastKey) screen.update();
      lastKey=key;
    }
    syncButtons();
  }
  aside.onkeydown=e=>{
    if (e.key==="Escape" && !e.defaultPrevented && !document.fullscreenElement && !e.shiftKey && !e.target.closest(".screen-frame,.agent-terminal")) {
      e.preventDefault();hide();
    }
  };
  function render(now) {
    ctx=now;
    const chat=viewHost.querySelector(".chat-view");
    if (!chat) return;
    const button=(key,title,mark)=>{
      const b=action(title,()=>{
        focusReturn=b;
        if (visible && tab===key) hide();
        else show(key,true);
      },"quiet",mark);
      b.dataset.tool=key;
      return b;
    };
    const who=el("a",{class:"chat-space-edit",href:settingsHref(ctx.agent.id),title:"Manage "+ctx.agent.name},
      avatar(ctx.agent,ctx.settings,"sm"),el("strong",{text:ctx.agent.name}));
    const title=el("div",{class:"studio chat-space-title"},who,
      ctx.options.screen && ctx.options.screen!=="off" && button("screen","Screen","computer"),
      button("overview","Overview","inspect"));
    chat.prepend(title);
    roster(viewHost.querySelector(".chat-sidebar"),ctx);
    const empty=chat.querySelector(".chat-empty");
    if (empty && !empty.querySelector(".agent-portrait")) empty.prepend(avatar(ctx.agent,ctx.settings,"lg"));
    if (visible) show(tab);
    else syncButtons();
  }
  // A maximized window can move to a smaller display without reloading.
  // Never turn a side-by-side overview into an unsolicited overlay or hide
  // a live screen while the user is supervising it.
  const split = matchMedia("(min-width:1380px)");
  const wide = matchMedia("(min-width:1780px)");
  const adapt = () => {
    if (tab==="screen") return;
    if (!split.matches) {
      if (visible) close();
      return;
    }
    const prefer=readPref("overviewOpen",null);
    if (!visible && (prefer===true || (prefer===null && wide.matches))) show("overview");
  };
  adapt();
  split.addEventListener("change",adapt);
  wide.addEventListener("change",adapt);
  return {
    render,
    close() {
      split.removeEventListener("change",adapt);
      wide.removeEventListener("change",adapt);
      close();
    },
    compatible(next) {
      return next.agent.id===ctx.agent.id && next.settings?.revision===ctx.settings?.revision &&
        (ctx.chat.thread===next.chat.thread || !ctx.chat.thread && next.chat.thread && next.project?.id===ctx.project?.id);
    },
  };
}

export function syncAgentDock(viewHost, context) {
  if (!viewHost || !context.agent || !viewHost.querySelector(".chat-layout")) {
    leaveAgentDock(); return;
  }
  if (dock && !dock.compatible(context)) leaveAgentDock();
  dock ||= makeDock(viewHost,context);
  dock.render(context);
}
