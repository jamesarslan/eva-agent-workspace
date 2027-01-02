// The screen must stay mounted while tokens stream and the conversation
// re-renders. Only this pane owns the controller and it never stores frames.
import { el } from "./dom.js";
import { icon } from "./components.js";
import { reviewSuggestions } from "./agent-suggestions.js";
import { avatar } from "./companions.js";
import { engineLabel } from "./agent-model.js";
import { agentHref } from "./router.js";
import { openMenu } from "./menu.js";
import { makePanes, paneKeys } from "./chat-panes.js";
import { besidePane } from "./chat-beside.js";
import { browserButton } from "./browser-needed.js";
import { agentChanged } from "./routine-browser.js";
import { screenPane, screensHere } from "./agent-screen.js";
import { remoteSessions } from "./remote-watch.js";
import { filesPane, reviewPane } from "./project-pane.js";
import { setupList } from "./setup-steps.js";
import { action, chip, head, link, nav, note, readPref, row, send, stack, sub, writePref } from "./studio.js";
import { shownComputer } from "./visit.js";

let dock = null;
let beside = null; // The chat that is open beside the conversation: { agent, id, title }.
/** Show another chat in the right panel, or none. It stays there while other chats are opened. */
export function showBeside(chat) {
  beside = chat;
  dock?.beside();
}
/**
 * One press of the person: the agent's browser is turned on and started if it has to be, the open
 * chat gets control of it, and it is shown beside the conversation. False when the person went to
 * another chat meanwhile, and `{ first }` when something has to be fetched before.
 */
export async function openBrowser() {
  if (!dock) throw Error("Open this chat again, then press once more.");
  const { agent, settings, chat, ensureThread } = dock.context();
  if (!chat.canGrant) throw Error(chat.reason);
  const thread = chat.thread || await ensureThread();
  const now = await send("/api/agents/" + encodeURIComponent(agent.id) + "/screen", { op:"open", thread });
  if (now.first) return now;
  // Other settings bring a new panel.
  await agentChanged(settings?.revision, now.revision);
  return Boolean(dock?.showScreen(thread));
}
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

// An agent without a screen gets a browser with one press. Anything else is in its settings.
function browserOff({ agent, chat, goOn }) {
  const { button, trouble }=browserButton({name:agent.name,now:"closed",open:openBrowser,goOn,cls:"studio-action primary"});
  return [sub(chat.means),row(button,link("Other screens",agentHref(agent.id,"computer"),"quiet")),trouble];
}

function overview(ctx, open) {
  const { agent, settings, options:o, project, destination } = ctx;
  const linkTo = name => agentHref(agent.id,name);
  const title = el("div",{class:"agent-dock-identity"},
    avatar(agent,settings,"lg"),el("h2",{text:agent.name}),sub(agent.role),
    row(chip(engineLabel(destination.agent)),chip(ctx.chat.approval,ctx.chat.full?"warn":"ok")));
  const box=el("div",{class:"agent-overview"},title,setupList(agent.id,"","Setup"));
  const screen = section(box,"Screen");
  if (o.screen && o.screen!=="off" && !screensHere) {
    screen.append(sub("Open Eva on the computer running it to see this screen."));
  } else if (o.screen && o.screen!=="off") {
    const showScreen=el("button",{type:"button",class:"agent-open-screen",on:{click:()=>open("screen")}},
      el("span",{class:"screen-device",attrs:{"aria-hidden":true}}),stack(
        el("strong",{text:o.screen==="desktop"?"Linux desktop":"Private browser"}),
        sub(o.machine||shownComputer)),icon("forward"));
    screen.append(showScreen);
  } else if (screensHere && ctx.chat.canGrant) {
    screen.append(...browserOff(ctx));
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
  if (ctx.chat.full) facts.append(note("Eva does not ask in this chat. Change it in the message box.","warn"));
  const work=section(box,"Workspace");
  if(o.remote_computer)work.append(row(action("Remote sessions",()=>remoteSessions({target:o.remote_computer,folder:o.remote_folder,onDraft:ctx.stagePreview})),sub(o.remote_folder)));
  work.append(row(ctx.planWork && action("Plan work",ctx.planWork),action("Suggestions",()=>reviewSuggestions(agent)),link("Edit agent",linkTo("profile")),link("Permissions",linkTo("permissions")),
    link("Routines","#/routines?agent="+encodeURIComponent(agent.id)),link("Usage","#/usage?agent="+encodeURIComponent(agent.id)),link("Market","#/market"),
    link("Library","#/library?agent="+encodeURIComponent(agent.id)+"&project="+encodeURIComponent(project?.id||""))));
  if (ctx.project) work.append(row(link("Open in Work","#/work/p/"+encodeURIComponent(ctx.project.id),"quiet")));
  return box;
}

function makeDock(viewHost, initial) {
  let ctx=initial, tab="", last=beside ? "beside" : "overview", screen=null, visible=false, lastKey="", focusReturn=null;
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
    aside.remove();viewHost.classList.remove("large-screen");
    syncButtons();
  }
  function hide() {
    panes.set(false);
    (focusReturn?.isConnected ? focusReturn : viewHost.querySelector(".chat-space-title button"))?.focus({preventScroll:true});
  }
  function syncButtons() {
    for (const b of viewHost.querySelectorAll(".chat-space-title [data-tool]")) {
      b.setAttribute("aria-expanded",String(visible && (b.dataset.tool===tab || b.dataset.tool==="overview")));
    }
  }
  // A large screen leaves the chat a narrow column, and gives it back on any other tab.
  const large={
    on:()=>readPref("largeScreen",false)===true,
    set(on) {writePref("largeScreen",on);viewHost.classList.toggle("large-screen",on);},
  };
  function show(next, byClick = false, file = null) {
    last=next;
    if (byClick && !panes.isOpen()) panes.set(true);
    if (!visible) {
      viewHost.append(aside);
      visible=true;
    }
    if (next!==tab) {
      releasePanel();tab=next;lastKey="";aside.dataset.tab=tab;
      content.replaceChildren();content.scrollTop=0;
      viewHost.classList.toggle("large-screen",tab==="screen" && large.on());
      const controls=nav([["overview","Overview"],...(screensHere?[["screen","Screen"]]:[]),["files","Files"],["terminal","Terminal"],["review","Review"],...(beside?[["beside","Chat"]]:[])],tab,k=>show(k,true),"Agent panels");
      const x=action("",()=>{
        if (tab==="beside") {beside=null;last="overview";}
        hide();
      },"quiet square","close");
      x.setAttribute("aria-label","Close agent workspace");x.title="Close panel";
      header.replaceChildren(controls,x);
      if (byClick) header.querySelector('button[aria-pressed="true"]')?.focus({preventScroll:true});
    }
    const projectKey=JSON.stringify([ctx.project?.id,ctx.project?.sandbox_enabled]);
    const key=JSON.stringify([ctx.settings?.revision,ctx.agent.name,projectKey,ctx.destination.agent,ctx.chat,ctx.modelName,
      ctx.busy,Boolean(ctx.goOn),ctx.messages.length,ctx.messages.at(-1)?.id]);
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
      } else if (tab==="beside") {
        if (!panel) {
          panel=besidePane(beside,id=>ctx.dots.find(d=>d.id===id)?.name || id);
          content.replaceChildren(panel.box);
        }
      } else if (tab==="review") {
        if (!panel) {
          panel=reviewPane(ctx,path=>show("files",true,path));
          content.replaceChildren(panel.box);
        } else panel.refresh(ctx);
      } else if (!ctx.options.screen || ctx.options.screen==="off") {
        content.replaceChildren(stack(head("Screen is off"),...ctx.chat.canGrant ? browserOff(ctx) : [
          sub("Choose a private browser or a Linux desktop, then start it here."),
          row(link("Set up screen",agentHref(ctx.agent.id,"computer"),"primary"))]));
      } else if (!screen) {
        screen=screenPane({agent:ctx.agent,settings:ctx.settings,chat:()=>({...ctx.chat,goOn:ctx.goOn}),open:openBrowser,onState:tellCard,large});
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
    const pane=(name,tool,label,mark,run)=>{
      const b=action("",run,"quiet square",mark);
      b.setAttribute("aria-label",label);b.title=label+" ("+paneKeys()+")";
      b.dataset[tool?"tool":"paneToggle"]=tool||name;
      return b;
    };
    const side=pane("overview","overview","Overview","inspect",()=>{
      focusReturn=side;
      if (visible) hide();
      else show(last,true);
    });
    const watch=hasScreen() && action("Screen",()=>{
      focusReturn=watch;
      if (visible && tab==="screen") hide();
      else show("screen",true);
    },"quiet","computer");
    if (watch) watch.dataset.tool="screen";
    const who=el("button",{type:"button",class:"chat-space-edit",title:"Switch agent",
      attrs:{"aria-label":"Switch agent, currently "+ctx.agent.name,"aria-haspopup":"menu","aria-expanded":"false"},
      on:{click:event=>openMenu({
        name:"Switch agent",detail:"Start a chat with another agent",
        items:[
          ...ctx.dots.filter(d=>d.enabled!==false).map(d=>({
            label:d.name, hint:d.role, mark:d.id===ctx.agent.id?"check":"",
            disabled:d.id===ctx.agent.id || ctx.busy, run:()=>ctx.onChoose(d.id),
          })),
          "-",
          {label:"Edit "+ctx.agent.name,mark:"settings",run:()=>{location.hash=agentHref(ctx.agent.id);}},
          {label:"Manage agents",run:()=>{location.hash="#/agents";}},
        ],
      },{button:who,keyboard:event.detail===0})}},
      avatar(ctx.agent,ctx.settings,"sm"),el("strong",{text:ctx.agent.name}),icon("chevron"));
    const title=el("div",{class:"studio chat-space-title"},who,chat.querySelector(":scope > .chat-proj-bar"),chat.querySelector("#chat-composer-form")?.reviewWork,watch,side);
    chat.prepend(title);
    if (visible) show(tab);
    else syncButtons();
  }
  const panes=makePanes(viewHost,{
    busy:()=>visible && ["screen","terminal"].includes(tab),
    changed() {
      if (panes.isOpen()) {if (!visible) show(last);}
      else if (visible) close();
      syncButtons();
    },
  });
  panes.place();
  // The button under the answer says the same as the panel.
  const tellCard=state=>{
    const card=viewHost.querySelector(".browser-card");
    card?.dispatchEvent(new CustomEvent("eva:screen",{detail:{...state,agent:ctx.agent.id}}));
  };
  const hasScreen=()=>screensHere && ctx.options.screen && ctx.options.screen!=="off";
  const bringScreen=()=>{
    last="screen";
    if (!panes.isOpen()) panes.set(true);
    show("screen");
  };
  // A page that was loaded again shows the screen that this chat still uses, so the person sees it.
  if (hasScreen() && ctx.chat.thread) send("/api/agents/"+encodeURIComponent(ctx.agent.id)+"/screen",{op:"status"}).then(now=>{
    if (dock?.render!==render || tab==="screen" || now.routine || !now.thread || now.thread!==ctx.chat.thread) return;
    bringScreen();
  },()=>{});
  return {
    render,
    context:()=>ctx,
    showScreen(thread) {
      if (!hasScreen() || ctx.chat.thread!==thread) return false;
      bringScreen();
      screen.sync();
      return true;
    },
    beside() {
      const shown=tab==="beside";
      if (shown) tab="";
      if (beside) show("beside",true);
      else if (shown) {last="overview";hide();}
    },
    close() {
      panes.close();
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
