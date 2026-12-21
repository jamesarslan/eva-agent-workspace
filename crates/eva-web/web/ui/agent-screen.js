// A screen is an agent-owned browser or virtual X11 display. Images travel
// directly from the authenticated helper to this view, never via chat history.
import { el } from "./dom.js";
import { beforeScreen, deviceChecks } from "./device-checks.js";
import { screenSetup } from "./screen-setup.js";
import { action, chip, failure, link, loading, note, row, send, stack, sub } from "./studio.js";

export function screenPane({ agent, settings, chat, ensureThread, onState }) {
  const box = el("section", { class:"studio screen-pane", attrs: { "aria-label":agent.name + " screen" } });
  const url = "/api/agents/" + encodeURIComponent(agent.id) + "/screen";
  const options = settings?.options || {};
  const request = (op, args = {}) => send(url,{ op, ...args });
  const desktop = options.screen === "desktop";
  const device = options.machine || "This computer";
  const title = desktop ? "Linux desktop" : "Private browser";
  let state = null, disposed = false, drawing = false, pending = false;
  let timer, last = 0, lastTabs = "", lastAction = 0, queue = [], active, canvas;
  let sequence = 0;
  let frameId="";
  let requestControl = null;
  const info = el("div", { class:"screen-event",role:"status" });
  const tabs = el("div", { class:"screen-tabs" });
  const address = el("input", { type:"url", class:"studio-input", placeholder:"Enter a web address", autocomplete:"off", spellcheck:false, attrs:{"aria-label":"Web address"} });
  const picture = el("img", { class:"screen-frame", alt:"Screen of " + agent.name, draggable:false, tabIndex:0, attrs:{role:"application","aria-label": "Agent screen. Click inside to type. Press Shift and Escape to leave the screen."} });
  const tools = el("div",{class:"screen-tools"});
  const controls = row();
  const mode = el("header",{class:"screen-status"});
  const button = (text, fn, className = "") => {
    const target = action(text,fn,className);
    target.disabled = pending;
    return target;
  };
  const failed = error => info.replaceChildren(note(failure(error),"error"));
  const mine = () => !disposed && state?.ready && !state.thread && !pending;
  const later = delay => {
    clearTimeout(timer);
    if (!disposed && !document.hidden && state?.active) timer=setTimeout(()=>state.ready?frame():sync(),delay);
  };
  const refresh = () => {
    if (!disposed && !document.hidden && state?.active) later(0);
  };
  const changed = (next) => {
    sequence++; queue=[]; lastTabs=""; lastAction=performance.now();
    state=next;
    info.replaceChildren();
    onState?.(state);
    render(); later(next?.ready?0:600);
  };

  function render() {
    if (disposed) return;
    if (!state?.active) {
      frameId=""; active=null; picture.removeAttribute("src"); address.value=""; tabs.replaceChildren();
      box.replaceChildren(el("div",{class:"screen-off"},
        el("span",{class:"screen-device",attrs:{"aria-hidden":true}}),el("strong",{text:title}),sub(device),
        pending ? loading("Checking and starting screen…") : button("Start screen",()=>operation("start",{revision:settings.revision}),"primary"),
        !pending && button(options.machine ? "Check remote setup" : "Check permissions",
          ()=>options.machine ? screenSetup({target:options.machine}) : deviceChecks({section:"screen"}), "quiet")),
        sub(desktop ? "A separate Linux display under the same OS account. Apps can access that account’s files." :
          "Separate from your personal tabs. Windows and Linux keep this agent’s site data. Mac browsers clear it when closed."),
        info);
      return;
    }
    if (!state.ready) { box.replaceChildren(loading("Waiting for the screen…"),info);return; }
    const theirs=Boolean(state.thread);
    const here=theirs && state.thread===chat()?.thread;
    const label=theirs ? (here ? agent.name+" is in control" : "Another chat is in control") : "You’re in control";
    const take=button("Take over",()=>operation("take"),"primary");
    mode.replaceChildren(chip(label,theirs?"ok":""),sub(device));
    controls.replaceChildren();
    const context=chat();
    if (theirs) controls.append(take);
    else if (context?.canGrant) {
      controls.append(button("Give control",reviewGrant,"primary"));
    }
    const expand=button(document.fullscreenElement===box?"Exit full screen":"Full screen",async()=>{
      try { if(document.fullscreenElement===box)await document.exitFullscreen();else await box.requestFullscreen(); }
      catch {info.replaceChildren(note("Full screen is unavailable here. Drag the divider to widen the panel."));}
    });
    controls.append(expand,button("Stop screen",()=>operation("stop"),"danger"));
    const bar=el("form",{class:"screen-url"});
    const submit=()=>{
      if(!mine())return;
      const s=address.value.trim(); if(!s)return;
      try {
        const bare = !/^[a-z][\w+.-]*:\/\//i.test(s);
        const target = bare ? new URL("//" + s, location.href) : new URL(s);
        if (bare) target.protocol = "https:";
        if (!target.hostname || !["http:", "https:"].includes(target.protocol) ||
            target.username || target.password) throw new Error();
        input({ op:"open", url:target.href });
      } catch {
        info.replaceChildren(note("Enter a website address without a password."));
        return;
      }
      picture.focus({preventScroll:true});
    };
    bar.onsubmit=event=>{event.preventDefault();submit();};
    const navButton=(glyph,op,label)=>{
      const b=button(glyph,()=>input({op}),"square quiet");b.setAttribute("aria-label",label);b.title=label;return b;
    };
    bar.append(navButton("←","back","Back"),navButton("→","forward","Forward"),navButton("↻","reload","Reload"),
      address,button("Go",submit));
    tools.replaceChildren(tabs,bar);
    if(desktop)tools.append(row(button("Files",()=>input({op:"files"})),button("Terminal",()=>input({op:"terminal"}))));
    tools.hidden=theirs;
    picture.tabIndex=theirs?-1:0;
    picture.classList.toggle("watching",theirs);
    if (!canvas) canvas=el("div",{class:"screen-display"},picture);
    box.replaceChildren(mode,controls,info,tools,canvas);
    if (!theirs && context && !context.canGrant) box.append(sub(context.reason || "Choose Eva Native to give this chat control."));
    else if (!context) box.append(link("Open the agent in Chat","#/agents?id="+encodeURIComponent(agent.id),"quiet"));
    box.append(sub((active?.temporary?"Temporary Mac browser. ":"")+(theirs?"When you take over, queued agent actions expire.":"Click the screen to type. Shift + Esc returns to Eva.")));
    if (active) updateTabs(active);
  }

  function reviewGrant(){
    if(!mine())return;
    const context=chat();
    if(!context?.canGrant)return;
    const capability=context.readOnly ? "This agent can read the open page." :
      context.full ? "Full access is enabled. The agent can use the screen without asking." :
      "Smart asks before actions such as clicking, typing or navigating.";
    const description=desktop ? "This includes the virtual desktop and its terminal, running under your Linux account." :
      "The agent can read page text and use this profile’s signed-in sites.";
    const no=button("Cancel",()=>{requestControl=null;info.replaceChildren();});
    const yes=button("Allow this chat",async()=>{
      const dest=chat();
      if(!mine()||!dest?.canGrant||requestControl!==yes)return;
      yes.disabled=true;
      const key=state.session;
      try{
        const thread=dest.thread || await ensureThread();
        if (!thread||!mine()||state.session!==key||!chat()?.canGrant||chat().thread!==thread||requestControl!==yes) throw new Error("Chat changed. Check the active chat before sharing.");
        requestControl=null;
        await operation("grant",{thread});
      }catch(e){if(!disposed)failed(e);}
    },"primary");
    requestControl=yes;
    info.replaceChildren(note(capability+" "+description+" Take over before entering passwords.","warn"),row(no,yes));
  }

  async function operation(op,args={}){
    if(pending||disposed)return;
    const key=state?.session;
    sequence++;queue=[];pending=true;
    clearTimeout(timer);requestControl=null;render();
    try{
      if (op === "start") {
        await beforeScreen(options.machine, desktop);
        if (disposed || document.hidden) { pending=false; if (!disposed) render(); return; }
      }
      const data=await request(op,key?{session:key,...args}:args);
      pending=false;
      if(disposed){
        if(op==="grant"&&data.thread)void request("take",{session:data.session}).catch(()=>{});
        return;
      }
      active=null;changed(data);
    }catch(e){
      pending=false;
      if(disposed)return;
      if(op==="start")changed({active:false});else await sync();
      failed(e);
    }
  }
  async function sync(){
    if(disposed||pending)return;
    const ticket=++sequence;
    try{
      const data=await request("status");
      if(!disposed&&ticket===sequence)changed(data);
    }catch(e){
      if(disposed||ticket!==sequence)return;
      state=null; picture.removeAttribute("src");
      box.replaceChildren(note(failure(e),"error"),button("Reconnect",sync));
    }
  }
  function updateTabs(next){
    const list=next.tabs||[];
    const key=JSON.stringify(list);
    if(lastTabs===key)return;
    lastTabs=key;
    const focused=list.find(tab=>tab.active);
    if(document.activeElement!==address)address.value=focused?.site||"";
    tabs.replaceChildren(...list.map(tab=>{
      const pick=button(tab.title||tab.site||"New tab",()=>input({op:"tab",tab:tab.id}),"quiet");
      pick.setAttribute("aria-pressed",String(tab.active));pick.title=tab.site||"Blank tab";
      const close=button("×",()=>input({op:"close",tab:tab.id}),"quiet");
      close.setAttribute("aria-label","Close "+(tab.title||"tab"));
      return row(pick,close);
    }),button("+",()=>input({op:"new"}),"quiet square"));
    tabs.lastChild.setAttribute("aria-label","New browser tab");
  }

  async function frame(){
    if(drawing||pending||disposed||!state?.ready||document.hidden||!box.isConnected)return;
    const generation=sequence;
    const now=performance.now();
    drawing=true;
    try{
      const data=await request("frame",{session:state.session,frame_id:frameId});
      if(disposed||generation!==sequence)return;
      if(data.thread!==state.thread){frameId="";await sync();return;}
      const unchanged=data.unchanged===true && frameId && frameId===data.frame_id && picture.hasAttribute("src");
      if(!unchanged&&!data.image){frameId="";await sync();return;}
      if(!active) {
        active=data;
        if(active.temporary)render();
      }
      active=data; updateTabs(data);
      if(!unchanged){
        frameId=data.frame_id||"";
        picture.onerror=()=>{frameId="";};
        const format=data.format==="png" ? "png" : "jpeg";
        picture.src="data:image/"+format+";base64,"+data.image;
      }
      picture.width=data.width;picture.height=data.height;
      last=performance.now();
    }catch(e){
      if(disposed||generation!==sequence)return;
      if(e.status===409)await sync();
      else failed(e);
    }finally{
      drawing=false;
      const recent=performance.now()-lastAction<3500;
      const interval=state?.thread?320:recent?125:1350;
      later(Math.max(24,interval-Math.max(0,last-now)));
    }
  }

  let processing=false;
  async function flush(){
    if(processing)return;
    processing=true;
    try{
      while(queue.length && mine()){
        const {key,payload}=queue.shift();
        if(key!==state.session)continue;
        try{await request("input",{session:key,action:payload});}
        catch(e){
          if(!disposed&&key===state?.session){
            queue=[];
            if(e.status===409)await sync();
            failed(e);
          }
          break;
        }
      }
    }finally{processing=false;refresh();}
  }
  function input(payload){
    if(!mine())return;
    if(requestControl){requestControl=null;info.replaceChildren();}
    lastAction=performance.now();
    const prev=queue.at(-1)?.payload;
    if(prev?.op==="move"&&payload.op==="move")Object.assign(prev,payload);
    else if(prev?.op==="type"&&payload.op==="type"&&(prev.text.length+payload.text.length)<800)prev.text+=payload.text;
    else if(prev?.op==="scroll"&&payload.op==="scroll")prev.dy=Math.max(-3000,Math.min(3000,prev.dy+payload.dy));
    else if(queue.length<72)queue.push({key:state.session,payload});
    else{info.replaceChildren(note("The screen is busy. Wait before sending more input.","warn"));return;}
    void flush();
  }
  function point(ev){
    if(!active)return null;
    const rect=picture.getBoundingClientRect();
    const x=Math.floor((ev.clientX-rect.left)*active.width/rect.width);
    const y=Math.floor((ev.clientY-rect.top)*active.height/rect.height);
    return x>=0&&y>=0&&x<active.width&&y<active.height ? {x,y}:null;
  }
  let drag, priorClick, hover=0;
  picture.addEventListener("pointerdown",e=>{
    if(!mine())return;
    const p=point(e);if(!p)return;
    e.preventDefault();picture.focus({preventScroll:true});
    picture.setPointerCapture(e.pointerId); drag={p,right:e.button===2};
  });
  picture.addEventListener("pointermove",e=>{
    if(!mine())return;
    const p=point(e);if(!p)return;
    if(drag&&!drag.moving){
      if(Math.hypot(drag.p.x-p.x,drag.p.y-p.y)<6)return;
      drag.moving=true;input({op:"down",...drag.p,right:drag.right});
    }
    const now=performance.now();
    if(now-hover>(drag?35:100)){hover=now;input({op:"move",...p,held:Boolean(drag)});}
  });
  const endDrag=e=>{
    if(!drag)return;
    const p=point(e)||drag.p;
    if(drag.moving)input({op:"up",...p,right:drag.right});
    else if(e.type==="pointerup"){
      const now=performance.now();
      const second=priorClick && now-priorClick.time<400 && Math.hypot(priorClick.x-p.x,priorClick.y-p.y)<6;
      input({op:"click",...p,right:drag.right,double:Boolean(second&&!state.desktop)});
      priorClick=second?null:{time:now,...p};
    }
    drag=null;
  };
  picture.addEventListener("pointerup",endDrag);
  picture.addEventListener("pointercancel",endDrag);
  picture.addEventListener("contextmenu",e=>e.preventDefault());
  picture.addEventListener("wheel",e=>{
    const p=point(e);if(!mine()||!p)return;
    e.preventDefault();
    input({op:"scroll",...p,dy:Math.max(-2500,Math.min(2500,Math.round(e.deltaY*(e.deltaMode===1?22:1))))});
  },{passive:false});
  picture.addEventListener("keydown",e=>{
    if(!mine()||e.isComposing)return;
    if(e.shiftKey&&e.key==="Escape"){e.preventDefault();controls.querySelector("button")?.focus();return;}
    if(["Shift","Alt","Meta","Control","CapsLock","Dead"].includes(e.key))return;
    const plain=!e.ctrlKey&&!e.metaKey&&!e.altKey;
    if((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==="v")return;
    if(Array.from(e.key).length!==1 && !/^(?:Enter|Tab|Escape|Backspace|Delete|Home|End|PageUp|PageDown|Arrow(?:Up|Down|Left|Right))$/.test(e.key))return;
    e.preventDefault();e.stopPropagation();
    if(plain&&Array.from(e.key).length===1)input({op:"type",text:e.key});
    else input({op:"key",key:e.key,ctrl:e.ctrlKey,shift:e.shiftKey,alt:e.altKey,meta:e.metaKey});
  });
  picture.addEventListener("paste",e=>{
    if(!mine())return;
    const text=e.clipboardData?.getData("text/plain");
    e.preventDefault();
    if(!text)return;
    if(new TextEncoder().encode(text).length>4096||/[\r\n]/.test(text)){
      info.replaceChildren(note("Paste one line under 4 KB at a time.","warn"));return;
    }
    input({op:"type",text});
  });
  const visibility=()=>{if(document.hidden)clearTimeout(timer);else refresh();};
  const fullscreen=()=>render();
  const dispose=()=>{
    if(disposed)return;
    disposed=true;sequence++;queue=[];clearTimeout(timer);
    document.removeEventListener("visibilitychange",visibility);
    document.removeEventListener("fullscreenchange",fullscreen);
    window.removeEventListener("pagehide",dispose);
    if(state?.thread && state.thread===chat()?.thread)void request("take",{session:state.session}).catch(()=>{});
    picture.removeAttribute("src");
    active=null;
  };
  box.append(loading("Connecting to screen…"));
  document.addEventListener("visibilitychange",visibility);
  document.addEventListener("fullscreenchange",fullscreen);
  window.addEventListener("pagehide",dispose);
  void sync();
  return {box,dispose,refresh,update:()=>{if(state?.active)render();refresh();}};
}
