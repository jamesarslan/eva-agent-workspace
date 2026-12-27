// A screen is an agent-owned browser or virtual X11 display. Pictures travel
// directly from the authenticated helper to this view, never via chat history.
import { el } from "./dom.js";
import { decideApproval, streamLines } from "./api.js";
import { ALLOW_KIND, ALLOW_ONCE, allowAllButton } from "./approval-session.js";
import { browserButton } from "./browser-needed.js";
import { beforeScreen, deviceChecks } from "./device-checks.js";
import { screenSetup } from "./screen-setup.js";
import { siteSignIns } from "./site-signin.js";
import { action, chip, failure, link, loading, note, row, send, stack, sub, svgNode } from "./studio.js";
import { shownComputer } from "./visit.js";

// Every agent screen has this size. Clicks are sent in these points, however
// sharp the picture is.
const WIDTH = 1440, HEIGHT = 900;
// Control ends when nobody has looked for about half a minute.
const CHECK_IN = 10000;

// Only a page on the computer that runs Eva may show a screen.
export const screensHere = ["127.0.0.1", "localhost", "[::1]"].includes(globalThis.location?.hostname) &&
  !globalThis.navigator?.userAgentData?.mobile &&
  !/android|iphone|ipad|ipod|mobile/i.test(globalThis.navigator?.userAgent || "");

// What a person types in the address bar, as a full address or null.
export function webAddress(text) {
  const typed = text.trim();
  if (!typed || /\s/.test(typed) || /^\d+([:/]|$)/.test(typed)) return null;
  const bare = !/^[a-z][\w+.-]*:\/\//i.test(typed);
  const read = scheme => new URL(bare ? scheme + "://" + typed : typed);
  try {
    const target = read("https"), host = target.hostname;
    const local = /^(localhost|.+\.localhost|\[.*\]|[\d.]+)$/i.test(host);
    if (!/^https?:$/.test(target.protocol) || target.username || target.password || !local && !host.includes(".")) return null;
    // Sites on this computer and at a bare number rarely have a certificate.
    return bare && local ? read("http").href : target.href;
  } catch { return null; }
}

// `chat()` is the open chat with what the agent may do in it, and `goOn` when its last answer waits
// for the screen. `open` gives that chat control, as the button under the answer does.
export function screenPane({ agent, settings, chat, open, onState, large }) {
  const box = el("section", { class:"studio screen-pane", attrs: { "aria-label":agent.name + " screen" } });
  const url = "/api/agents/" + encodeURIComponent(agent.id) + "/screen";
  const options = settings?.options || {};
  const request = (op, args = {}) => send(url,{ op, ...args });
  const desktop = options.screen === "desktop";
  const device = options.machine || shownComputer;
  const title = desktop ? "Linux desktop" : "Private browser";
  let state = null, disposed = false, pending = false;
  let queue = [], page = {}, asking = null, deciding = false, answered = "";
  let sequence = 0, offered = false;

  const mode = el("header",{class:"screen-status"});
  const controls = row(), means = el("div", { class:"screen-event" });
  const ask = el("div",{class:"screen-ask",role:"status",hidden:true});
  const info = el("div",{class:"screen-event",role:"status"});
  const trouble = el("div",{class:"screen-event",role:"status"});
  const where = el("div",{class:"screen-where"});
  const tabs = el("div",{class:"screen-tabs"});
  const address = el("input", { type:"text", class:"studio-input", placeholder:"Enter a web address", autocomplete:"off", spellcheck:false,
    attrs:{"aria-label":"Web address",inputmode:"url",autocapitalize:"none",enterkeyhint:"go"} });
  const picture = el("img", { class:"screen-frame", alt:"Screen of " + agent.name, draggable:false, tabIndex:0, attrs:{role:"application","aria-label": "Agent screen. Click inside to type. Press Shift and Escape to leave the screen."} });
  picture.width=WIDTH; picture.height=HEIGHT;
  const mark = svgNode("svg",{class:"screen-mark",viewBox:"0 0 "+WIDTH+" "+HEIGHT,"aria-hidden":"true"},svgNode("rect",{rx:7}));
  const busy = el("div",{class:"screen-loading",hidden:true,attrs:{role:"progressbar","aria-label":"The page is loading"}});
  // Chrome draws nothing for an empty tab, and nothing looks like a broken screen.
  const blank = el("div",{class:"screen-blank",hidden:true,text:"New tab"});
  const canvas = el("div",{class:"screen-display"},el("div",{class:"screen-view"},picture,blank,mark,busy));
  const foot = stack();

  const button = (text, fn, className = "") => {
    const target = action(text,fn,className);
    target.disabled = pending;
    return target;
  };
  const giveControl = now => browserButton({ name:agent.name, now, open, goOn:chat()?.goOn, cls:"studio-action primary" });
  // An answer waits for the screen, so the panel has the button that lets it go on.
  const waits = () => Boolean(chat()?.canGrant && chat().goOn && !state?.signing_in);
  const failed = error => info.replaceChildren(note(failure(error),"error"));
  // The person has the screen, or answers a check on it while the agent waits.
  const byHand = () => !state?.thread || Boolean(state.helping);
  const mine = () => !disposed && state?.ready && byHand() && !pending;
  const signins = !desktop && !options.machine && siteSignIns({ agent, onChange:({ open }) => {
    if (state?.active) return;
    state = { active:false, signing_in:open };
    render();
  } });

  // ---- The address bar and the tabs, built once so typing is never lost ----
  const navButton=(glyph,op,label)=>{
    const b=action(glyph,()=>input({op}),"square quiet");b.setAttribute("aria-label",label);b.title=label;return b;
  };
  const bar=el("form",{class:"screen-url"},navButton("←","back","Back"),navButton("→","forward","Forward"),
    navButton("↻","reload","Reload"),address,el("button",{class:"studio-action",type:"submit",text:"Go"}));
  bar.noValidate=true;
  bar.onsubmit=event=>{
    event.preventDefault();
    if(!mine()||!address.value.trim())return;
    const target=webAddress(address.value);
    if(!target){info.replaceChildren(note("Enter a web address, for example example.com."));return;}
    input({op:"open",url:target});
    picture.focus({preventScroll:true});
  };
  address.addEventListener("focus",()=>address.select());
  address.addEventListener("keydown",event=>{
    if(event.key!=="Escape")return;
    event.preventDefault();event.stopPropagation();
    address.value=page.url||"";picture.focus({preventScroll:true});
  });
  const tools=el("div",{class:"screen-tools"},tabs,bar,
    desktop&&row(action("Files",()=>input({op:"files"})),action("Terminal",()=>input({op:"terminal"}))));

  // ---- Live pictures ----
  let stream=null, checkIn=0, retry=0, sharp=false;
  let waiting="", painting=0;
  function unwatch(){
    stream?.abort();stream=null;
    clearInterval(checkIn);clearTimeout(retry);
  }
  function watch(){
    unwatch();
    if(disposed||document.hidden||!state?.ready)return;
    const own=stream=new AbortController(), session=state.session;
    let ended=false, said=null;
    sharp=wantsSharp();
    const done=error=>{
      if(stream!==own||disposed)return;
      unwatch();
      if(ended||error?.status===409)void sync();
      else retry=setTimeout(sync,1500);
    };
    streamLines(url,{op:"watch",session,sharp},{signal:own.signal,headers:{"X-Eva-Agent":"active"},onLine:line=>{
      if(stream!==own)return;
      if(line.restarted||line.why)info.replaceChildren(said=note(line.restarted||line.why));
      else if(line.url)said?.remove(); // Pages are open again.
      if(line.ended)ended=true;else show(line);
    }}).then(()=>done(),done);
    checkIn=setInterval(()=>void request("look",{session}).catch(e=>{
      if(stream===own&&e.code==="closed")void sync();
    }),CHECK_IN);
  }
  function show(line){
    if("asking" in line)askFor(line.asking);
    if(line.tabs){page=line;showPage();}
    if(!line.image)return;
    waiting="data:image/"+(line.format==="png"?"png":"jpeg")+";base64,"+line.image;
    // A slow page shows only the newest picture.
    painting||=requestAnimationFrame(()=>{painting=0;if(!disposed&&waiting)picture.src=waiting;waiting="";});
  }
  // Twice the pixels only where the view is large enough to show them.
  const wantsSharp=()=>picture.clientWidth*(globalThis.devicePixelRatio||1)>WIDTH*1.15;
  let sizing=0;
  const sizes=new ResizeObserver(()=>{
    clearTimeout(sizing);
    sizing=setTimeout(()=>{if(stream&&wantsSharp()!==sharp)watch();},500);
  });
  sizes.observe(canvas);

  // ---- What surrounds the picture ----
  function showPage(){
    const theirs=!byHand(), tab=page.tabs?.find(t=>t.active);
    if(document.activeElement!==address)address.value=page.url||"";
    busy.hidden=!page.loading;
    blank.hidden=desktop||!tab||Boolean(tab.site||page.problem);
    where.replaceChildren(...(theirs&&!desktop?[el("strong",{text:siteName(tab?.site)}),sub(tab?.site?tab.title:"")]:[]));
    const key=JSON.stringify([page.tabs,pending]);
    if(tabs.dataset.key!==key){
      tabs.dataset.key=key;
      const add=button("+",()=>input({op:"new"}),"quiet square");
      add.setAttribute("aria-label","New browser tab");
      tabs.replaceChildren(...(page.tabs||[]).map(tab=>{
        const pick=button(tabName(tab),()=>input({op:"tab",tab:tab.id}),"quiet");
        pick.setAttribute("aria-pressed",String(tab.active));pick.title=tab.site||"Blank tab";
        const close=button("×",()=>input({op:"close",tab:tab.id}),"quiet");
        close.setAttribute("aria-label","Close "+tabName(tab));
        return row(pick,close);
      }),add);
    }
    showTrouble(theirs);
  }
  const tabName=tab=>tab.title==="about:blank"?"New tab":tab.title||tab.site||"New tab";
  const siteName=site=>site?site.replace(/^https?:\/\//,""):"New tab";
  // An error stays until the next address. A question stays until its answer.
  function showTrouble(theirs){
    const {problem,dialog,said}=page;
    const key=JSON.stringify([problem,dialog,said,theirs,pending]);
    if(trouble.dataset.key===key)return;
    trouble.dataset.key=key;
    trouble.replaceChildren();
    if(problem)trouble.append(note(problem,"error"));
    if(said)trouble.append(note("The page says: "+said));
    if(!dialog)return;
    trouble.append(note((dialog.kind==="prompt"?"The page wants an answer: ":"The page asks: ")+dialog.text));
    if(theirs)return;
    const text=dialog.kind==="prompt"&&el("input",{type:"text",class:"studio-input",value:dialog.value||"",attrs:{"aria-label":"Your answer to the page"}});
    if(dialog.cut)trouble.append(note("This is only the beginning of it, so you can only cancel."));
    trouble.append(row(...dialog.cut?[]:[text,button("OK",()=>input({op:"accept",text:text?text.value:""}),"primary")],button("Cancel",()=>input({op:"dismiss"}))));
  }

  // ---- The step that waits for approval ----
  function askFor(card){
    asking=card?.id&&card.id!==answered?card:null;
    deciding=false;
    drawAsk();
    if(!card&&state?.helping)void sync();
  }
  function drawAsk(){
    const spot=asking?.box;
    mark.toggleAttribute("hidden",!spot);
    if(spot)for(const [name,value] of [["x",spot.x-5],["y",spot.y-5],["width",spot.w+10],["height",spot.h+10]])mark.firstChild.setAttribute(name,value);
    ask.hidden=!asking;
    ask.replaceChildren();
    if(!asking)return;
    const pick=(text,decision,forChat,kind,covers)=>{
      const b=action(text,()=>decide(decision,forChat),kind);b.disabled=deciding;if(covers)b.title="Covers "+covers+" in this chat";return b;
    };
    const here=state.thread===chat()?.thread, watch=here&&chat()?.asking;
    ask.append(sub("Waiting for your decision"),el("strong",{text:asking.title}));
    if(asking.detail)ask.append(sub(asking.detail));
    if(asking.robot){
      const help=button("Take over",()=>operation("help"),"primary");
      ask.append(row(!state?.helping&&help,pick("Continue","approve",false,state?.helping?"primary":""),pick("Skip this page","decline",false,"")));
      return;
    }
    if(asking.why)ask.append(sub(asking.why));
    ask.append(row(pick(ALLOW_ONCE,"approve",false,"primary"),
      asking.allow&&here&&pick(ALLOW_KIND,"approve",true,"",asking.kind),
      asking.covered&&watch&&allowAllButton(watch,{disabled:deciding,cls:"btn sm studio-action"}),pick("Deny","decline",false,"")));
  }
  async function decide(decision,forChat){
    if(!asking||deciding)return;
    const {id}=asking;
    deciding=true;drawAsk();
    try{
      const context=chat();
      const saved=context?.decide ? await context.decide(id,decision,forChat) :
        await decideApproval(id,decision,"",null,forChat?{allowSession:true}:null);
      if(saved===false)throw new Error("Could not save your decision. Try again.");
      answered=id;
    }catch(e){if(!disposed)failed(e);}
    if(disposed||asking?.id!==id)return;
    askFor(asking);
  }

  // ---- The pane ----
  const changed = (next) => {
    sequence++; queue=[];
    const other=next?.session!==state?.session;
    state=next;
    if(other){asking=null;drawAsk();}
    onState?.(state);
    render();
    if(!state?.active)unwatch();
    else if(!state.ready){unwatch();retry=setTimeout(sync,600);}
    else if(other||!stream)watch();
  };

  function render() {
    if (disposed) return;
    if (!state?.active) {
      picture.removeAttribute("src"); waiting=""; page={}; showPage();
      if (signins && state) signins.known(state);
      offered=waits();
      const give=offered && giveControl("closed");
      box.replaceChildren(el("div",{class:"screen-off"},
        el("span",{class:"screen-device",attrs:{"aria-hidden":true}}),
        el("strong",{text:state?.signing_in ? "Sign-in window open" : title}),
        sub(state?.signing_in ? "Starting the screen closes it." : device),
        ...pending ? [loading("Checking and starting screen…")] : give ? [give.button,give.trouble] :
          [button("Start screen",()=>operation("start",{revision:settings.revision}),"primary")],
        !pending && button(options.machine ? "Check remote setup" : "Check permissions",
          ()=>options.machine ? screenSetup({target:options.machine}) : deviceChecks({section:"screen"}), "quiet")),
        signins && el("strong",{text:"Sign in to sites"}), signins && signins.box,
        sub(desktop ? "A separate Linux display under the same OS account. Apps can access that account’s files." :
          options.keep_signins ? "Separate from your personal tabs. It stays signed in to the sites you choose." :
          "Separate from your personal tabs. Windows and Linux keep this agent’s site data. On a Mac, turn on Keep sign-ins in the agent’s settings to stay signed in."),
        info);
      return;
    }
    if (!state.ready) { box.replaceChildren(loading("Waiting for the screen…"),info);return; }
    const theirs=!byHand(), helping=Boolean(state.helping);
    const context=chat();
    const here=theirs && state.thread===context?.thread;
    if(asking)drawAsk();
    const label=helping ? "You answer the check, "+agent.name+" waits" : theirs ? (state.routine ? "A routine is reading" : here ? agent.name+" is in control" : "Another chat is in control") : "You’re in control";
    mode.replaceChildren(chip(label,theirs?"ok":""),sub(device));
    controls.replaceChildren();means.replaceChildren();
    if (theirs) controls.append(button("Take over",()=>operation(asking?.robot?"help":"take"),"primary"));
    else if (context?.canGrant && !helping) {
      const give=giveControl("open");
      controls.append(give.button);
      means.replaceChildren(sub(context.means),give.trouble);
    }
    const full=document.fullscreenElement===box;
    if (large && !full) controls.append(button(large.on()?"Smaller view":"Large view",()=>{large.set(!large.on());render();}));
    controls.append(button(full?"Exit full screen":"Full screen",async()=>{
      try { if(document.fullscreenElement===box)await document.exitFullscreen();else await box.requestFullscreen(); }
      catch {info.replaceChildren(note("Full screen is unavailable here. Use the large view or drag the divider."));}
    }),button("Stop screen",()=>operation("stop"),"danger"));
    tools.hidden=theirs;
    for(const b of bar.querySelectorAll("button"))b.disabled=pending;
    picture.tabIndex=theirs?-1:0;
    picture.classList.toggle("watching",theirs);
    foot.replaceChildren();
    if (helping) foot.append(sub("Press Continue above the picture when the check is gone."));
    else if (!theirs && context && !context.canGrant) foot.append(sub(context.reason || "Choose Eva Native to give this chat control."));
    else if (!context) foot.append(link("Open the agent in Chat","#/agents?id="+encodeURIComponent(agent.id),"quiet"));
    foot.append(sub(theirs?"When you take over, queued agent actions expire.":"Click the screen to type. Shift + Esc returns to Eva."));
    showPage();
    if (asking?.robot) drawAsk();
    // The picture keeps its place, and with it the keyboard, while the rest changes.
    if (canvas.parentNode!==box) box.replaceChildren(mode,controls,means,ask,trouble,info,where,tools,canvas,foot);
  }

  async function operation(op,args={}){
    if(pending||disposed)return;
    const key=state?.session;
    sequence++;queue=[];pending=true;
    info.replaceChildren();render();
    try{
      if (op === "start") {
        await beforeScreen(options.machine, desktop);
        if (disposed || document.hidden) { pending=false; if (!disposed) render(); return; }
      }
      const data=await request(op,key?{session:key,...args}:args);
      pending=false;
      if(disposed)return;
      changed(data);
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
      unwatch();
      state=null; picture.removeAttribute("src");
      box.replaceChildren(note(failure(e),"error"),button("Reconnect",sync));
    }
  }

  // ---- The person's own steps ----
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
            if(["changed","closed"].includes(e.code))await sync();
            // The question is already shown above the picture.
            if(e.code!=="dialog"||!page.dialog)failed(e);
          }
          break;
        }
      }
    }finally{processing=false;}
  }
  function input(payload){
    if(!mine())return;
    // A message stays until the next step. Moving the pointer is not one.
    if(payload.op!=="move")info.replaceChildren();
    const prev=queue.at(-1)?.payload;
    if(prev?.op==="move"&&payload.op==="move")Object.assign(prev,payload);
    else if(prev?.op==="type"&&payload.op==="type"&&(prev.text.length+payload.text.length)<800)prev.text+=payload.text;
    else if(prev?.op==="scroll"&&payload.op==="scroll")prev.dy=Math.max(-3000,Math.min(3000,prev.dy+payload.dy));
    else if(queue.length<72)queue.push({key:state.session,payload});
    else{info.replaceChildren(note("The screen is busy. Wait before sending more input.","warn"));return;}
    void flush();
  }
  function point(ev){
    if(!picture.hasAttribute("src"))return null;
    const rect=picture.getBoundingClientRect();
    const x=Math.floor((ev.clientX-rect.left)*WIDTH/rect.width);
    const y=Math.floor((ev.clientY-rect.top)*HEIGHT/rect.height);
    return x>=0&&y>=0&&x<WIDTH&&y<HEIGHT ? {x,y}:null;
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
  // The card in the chat has the same button.
  const helped=event=>{
    if(!asking?.robot||asking.id!==event.detail||state?.helping)return;
    event.preventDefault();
    void operation("help");
    box.scrollIntoView({block:"nearest"});
  };
  const visibility=()=>{if(document.hidden)unwatch();else if(state?.active)void sync();};
  const fullscreen=()=>{if(state?.ready)render();};
  // Nobody sees the screen from here on, so the agent waits. That takes nothing over. `back` says
  // that the page may return, as after a reload. Only the button Take over ends the control.
  const leave=(session,back)=>void send(url,{op:"leave",session,back},undefined,true).catch(()=>{});
  const dispose=event=>{
    if(disposed)return;
    disposed=true;sequence++;queue=[];
    unwatch();sizes.disconnect();clearTimeout(sizing);
    document.removeEventListener("visibilitychange",visibility);
    document.removeEventListener("fullscreenchange",fullscreen);
    window.removeEventListener("pagehide",dispose);
    window.removeEventListener("eva:help",helped);
    if(state?.thread && state.thread===chat()?.thread)leave(state.session,event?.type==="pagehide");
    picture.removeAttribute("src");
    page={};
  };
  box.append(loading("Connecting to screen…"));
  document.addEventListener("visibilitychange",visibility);
  document.addEventListener("fullscreenchange",fullscreen);
  window.addEventListener("pagehide",dispose);
  window.addEventListener("eva:help",helped);
  void sync();
  return {box,dispose,sync,update:()=>{if(state?.ready||state&&!state.active&&waits()!==offered)render();}};
}
