// The same launcher handles hand-written briefs and plan_work suggestions.
// Model-written names can suggest a choice. Only reviewed local IDs go to Work.
import { el } from "./dom.js";
import { currentSessionRevision, fetchProjects, fetchLocalPresets, fetchWorkSessions, request } from "./api.js";
import { action, chip, failure, field, flash, head, link, loading, note, row, select, send, sheet, stack, sub } from "./studio.js";
import { folderCheck } from "./device-checks.js";
import { openAddProjectDialog } from "./view-projects.js";
import { protectedDraftText, attachPastedSecretGuard } from "./secrets.js";
import { checkedSignIn, formatOmpProviderLabel, modelConnectionInfo, signIns, usesSignIns } from "./model-connections.js";
import { workPluginPicker } from "./work-plugins.js";
import { remoteSessions } from "./remote-watch.js";
import { engineLabel } from "./agent-model.js";
import { customSelect } from "./components.js";
import { connectPlanner, readWorkBrief, importWorkBrief, exportWorkBrief } from "./work-brief.js";
import { onResume, openDraft, restoreScroll, takeDraft } from "./drafts.js";

const engines = {eva:"Eva Native",omp:"OMP",codex:"Codex",claude:"Claude Code",freehand:"FreeHand"};
const engineId = value => value === "harness" ? "eva" : value;
const tidy = s => (s || "").trim().toLowerCase();
const distinct = (list, test) => {
  const match = list.filter(test);
  return match.length===1 ? match[0] : null;
};
const folderName = p => (p.folder||"").replace(/[\\/]+$/,"").split(/[\\/]/).at(-1);
function findFolder(folders, value) {
  if (!value) return null;
  return folders.find(p=>p.id===value) ||
    distinct(folders,p=>p.folder===value || tidy(p.name)===tidy(value) || tidy(folderName(p))===tidy(value));
}
function available(report,engine) {
  const items=[];
  const native=engine==="eva", omp=engine==="omp";
  for(const p of report.presets || []) {
    if(p.harness!==engine || (native && !(p.name.startsWith("lane:") || p.name==="agent-default" && report.native_default_tools))) continue;
    const main=p.label||p.name;
    const label=[main,p.model && !main.includes(p.model) && p.model,
      p.thinking_level && !p.model?.endsWith(":"+p.thinking_level) && p.thinking_level].filter(Boolean).join(" · ");
    items.push({key:p.name,label,ok:p.ready===true,model:p.model||"",effort:p.thinking_level||"",preset:p.name,account:"",detail:p.detail||""});
  }
  if(omp && report.omp?.installed){
    const presets=new Set(items.map(p=>p.key));
    if(!presets.has("default")){
      items.push({key:"default",label:"OMP default"+(report.omp_default_model?" · "+report.omp_default_model:""),
        ok:true,preset:"default",model:report.omp_default_model||"",effort:report.omp_default_thinking||"",account:""});
    }
    for(const m of report.omp_models||report.omp?.models||[]) {
      if(m.selector && !presets.has(m.selector)) items.push({key:m.selector,label:m.name||m.selector,sub:m.name?m.selector:"",
        group:formatOmpProviderLabel(m.selector.split("/")[0]),ok:m.ready!==false,model:m.selector,preset:m.selector,account:""});
    }
  }
  if(usesSignIns(engine)){
    for(const a of signIns(report).filter(a=>a.agent===engine)){
      items.push({key:"account:"+a.id,label:[a.label,a.model,"Saved sign-in"].filter(Boolean).join(" · "),ok:checkedSignIn(a),account:a.id,preset:"default"});
    }
  }
  if(omp||engine==="freehand") for(const a of report.model_connections||[]){
    const info=modelConnectionInfo(report,engine,a.id);
    if(info.supported) items.push({key:"account:"+a.id,label:info.label,ok:!info.blocked,account:a.id,preset:"default",detail:info.tools});
  }
  return items;
}

function toolTarget(report, model) {
  if (!model || model.account || !report.omp_preset_tools || !model.model) return "";
  const choices=report.omp_models||report.omp?.models||[];
  const direct=choices.find(m=>m.selector===model.model);
  if(direct) return direct.selector;
  const base=model.model.slice(0,model.model.lastIndexOf(":"));
  return choices.find(m=>m.selector===base && m.thinking?.includes(model.model.slice(base.length+1)))?.selector||"";
}
function canRunOmp(person,prefs,report) {
  return Boolean(report?.omp_assignments && report.omp?.installed && person?.capability==="orchestrator"
    && prefs[person.id]?.custom);
}
function namedActor(person,prefs,report,engine) {
  if(engine==="omp")return canRunOmp(person,prefs,report) ? "omp-role:"+person.id : "";
  return "role:"+person.id;
}
function savedChoice(engine,hint,report) {
  if(!hint || engine!==engineId(hint.engine))return "";
  const key=hint.profile ? engine==="eva" ? "lane:"+hint.profile.replace(/^shared:/,"") : "account:"+hint.profile : hint.model;
  return distinct(available(report,engine),m=>m.ok && m.key===key)?.key || "";
}
function inferJob(d,agent,people,prefs,report,folders,scope,manual){
  const who=d.agent || (manual ? agent?.id : "");
  const person=who && distinct(people,a=>a.id===who||tidy(a.name)===tidy(who));
  const builtin=Object.keys(engines).find(k=>[k,tidy(engines[k])].includes(tidy(who)));
  const hint=person && prefs[person.id]?.options.model;
  const engine=person ? (d.runner==="omp" || d.preset || hint?.engine==="omp" ? "omp" : "eva") :
    d.runner && d.runner!==builtin ? "" : builtin || (!who?"eva":"");
  const actor=person ? namedActor(person,prefs,report,engine) : engine;
  const project=findFolder(folders,d.project || scope || (person && prefs[person.id]?.options.project))?.id||"";
  const match=d.preset && distinct(available(report,engine),m=>m.ok && !m.account && (m.preset===d.preset||m.model===d.preset));
  const model=!actor ? "" : d.preset ? match?.key||"" : savedChoice(engine,hint,report);
  return {actor,project,model,origin:d,task:d.task||"",purpose:d.purpose||""};
}
const assignmentURL=id=>"#/work/s/"+encodeURIComponent(id);
const ticketBase=()=>crypto.randomUUID().replaceAll("-","");

// `draft` is an unfinished plan to continue, with the answers its first opener gave.
export function reviewWorkPlan({agent=null,item=null,task="",project="",onStarted=null,onChange=null,draft=null}={}) {
  const draftKey=draft?.key || item?.id || (task ? "chat" : "new");
  if(!draft) {
    const kept=takeDraft("plan",draftKey);
    if(kept?.data.task===task) draft=kept;
  }
  let saved=draft?.data || null;
  if(draft) {
    ({agent,item,task,project}=structuredClone(saved));
    onStarted ||= draft.held?.onStarted;
    onChange ||= draft.held?.onChange;
  }
  const session=currentSessionRevision();
  const panel=sheet(item?.draft?.title||"Plan work", {size:"wide",onClose:()=>{
    for(const j of jobs) { j.picked=j.plugins.draft();j.plugins.dispose(); }
  }});
  panel.dialog.classList.add("work-plan");
  const active=()=>panel.dialog.open && session===currentSessionRevision();
  let folders=[],people=[],report,indexForEditor,prefs={},jobs=[],busy=false;
  let imported=!!saved?.imported,title=saved?.title||item?.draft?.title||"Plan work";
  const seed=item?.id||ticketBase();
  const notice=stack(),board=el("div",{class:"work-plan-grid"});
  const isPending=j=>!j.result;
  const owner=j=>j.actor.includes(":")?people.find(a=>a.id===j.actor.split(":")[1]):null;
  const runner=j=>j.actor.startsWith("omp-role:")?"omp":owner(j)?"eva":j.actor;
  const choice=j=>distinct(available(report,runner(j)),m=>m.key===j.model && m.ok);
  const target=j=>folders.find(p=>p.id===j.project);
  const personLabel=j=>owner(j)?.name || engines[runner(j)] || "Choose an agent";
  const options=j=>prefs[owner(j)?.id]?.options;
  function accessModes(j){
    return (report.agent_access?.[runner(j)] || report.trust_modes).filter(m=>m.allowed && ["strict","ask","edits","experienced_engineer"].includes(m.id)
      && !(["edits","experienced_engineer"].includes(m.id) && options(j)?.ask_changes)
      && !(runner(j)==="freehand" && m.id!=="experienced_engineer"));
  }
  function defaultAccess(j){
    const modes=accessModes(j);
    return modes.find(m=>m.id==="experienced_engineer")?.id || modes.find(m=>m.id==="ask")?.id || modes[0]?.id || "";
  }
  function newJob(d={}, slot) {
    const j=inferJob(d,agent,people,prefs,report,folders,project||item?.project,!item);
    const ticket=slot===undefined ? ticketBase()+"00" : seed+slot.toString(16).padStart(2,"0");
    const plugins=workPluginPicker();
    plugins.box.removeAttribute("id");
    return Object.assign(j,{ticket,plugins,trust:defaultAccess(j),error:""});
  }
  // Tickets and results come back too, so a job that already started is never started again.
  function savedJob({plugins,...values}) {
    const j=Object.assign(newJob(),structuredClone(values));
    j.plugins.restore(plugins);
    return j;
  }
  const jobValues=j=>({actor:j.actor,project:j.project,model:j.model,origin:j.origin,task:j.task,purpose:j.purpose,
    ticket:j.ticket,trust:j.trust,plugins:j.picked || j.plugins.draft(),existing:!!j.existing,
    result:j.result ? {id:j.result.id,title:j.result.title,project_name:j.result.project_name,harness:j.result.harness,preset:j.result.preset} : null});
  const form=panel.draft=openDraft("plan",{
    key:draftKey,label:"Plan work",root:panel.dialog,restored:!!draft,
    snapshot:()=>({agent:agent && {id:agent.id,name:agent.name},item,task,project,title,imported,
      jobs:saved ? saved.jobs : jobs.map(jobValues),scroll:saved ? saved.scroll : panel.body.scrollTop}),
    compare:()=>jobs.map(j=>{const {ticket,origin,...choices}=jobValues(j);return choices;}),
    held:()=>({onStarted,onChange}),
  });
  function syncPlugins(j) {
    const model=choice(j);
    j.plugins.sync({enabled:report.omp_preset_tools===true,project:target(j),agent:runner(j),account:model?.account,
      preset:model?.preset||"",target:toolTarget(report,model),effort:model?.effort||"",trust:j.trust,
      worktree:false,advisor:false,unavailable:!model,allowed:options(j)?.tools?.accounts});
  }

  function input(label,text,placeholder,change,lines=0) {
    const field=el(lines?"textarea":"input",{class:"studio-input",placeholder,attrs:{"aria-label":label},...(lines?{rows:lines}:{maxLength:100,type:"text"})});
    field.value=text;
    attachPastedSecretGuard({inputEl:field,onValueChange:()=>change(field.value)});
    field.addEventListener("input",()=>change(field.value));
    return field;
  }
  async function createAgent(j,draft=null){
    try{
      const {openAgentEditor}=await import("./view-agents.js");
      if(!active())return;
      openAgentEditor({record:indexForEditor,projects:folders,projectsOk:true,startProject:j.project,draft,parent:form.id,
        context:jobs.indexOf(j),done:async(id)=>{
          try {
            const latest=await request("/api/agents");
            if(!active())return;
            const person=latest.dots.find(d=>d.id===id);
            if(!person||!latest.agent_settings[id]) throw Error("Could not verify the new agent. Refresh Work to see it.");
            prefs[id]=latest.agent_settings[id];people.push(person);
            const o=prefs[id].options;
            j.actor=namedActor(person,prefs,report,o.model.engine);
            j.project=o.project||j.project;
            j.model=savedChoice(runner(j),o.model,report);
            j.trust=defaultAccess(j);
            draw();
          } catch(e) {notice.replaceChildren(note(failure(e),"error"));}
        }});
    } catch(e) {notice.replaceChildren(note(failure(e),"error"));}
  }
  function openRemote(draft=null){
    const o=prefs[agent?.id]?.options;
    remoteSessions({target:o?.remote_computer,folder:o?.remote_folder,index:indexForEditor,
      brief:jobs.length===1 ? jobs[0].task : "",draft,parent:form.id});
  }
  function startedWith({project_name,harness,preset}){
    const model=available(report,harness).find(m=>!m.account && m.preset===preset);
    return [project_name,engines[harness]||harness,model?.label].filter(Boolean).join(" · ");
  }
  function card(j,n){
    const area=el("section",{class:"work-plan-job",attrs:{"aria-label":"Job "+(n+1)}});
    if (j.result) {
      area.append(row(chip("Job "+(n+1)),chip(j.existing?"Already started":"Started","ok")),
        head(j.result.title || j.purpose),sub(startedWith(j.result)),
        row(link("Open session",assignmentURL(j.result.id),"primary")));
      return area;
    }
    const actors=[["","Choose an agent"]];
    for (const p of people) {
      actors.push(["role:"+p.id,p.name+" · Eva Native"]);
      if (canRunOmp(p,prefs,report))actors.push(["omp-role:"+p.id,p.name+" · OMP"]);
    }
    actors.push(...Object.entries(engines).map(([id,name])=>[id,name]));
    if(j.actor && !actors.some(([id])=>id===j.actor))actors.push([j.actor,"Agent · Unavailable",true]);
    const actor=select("Agent",actors,j.actor,v=>{
      j.actor=v;
      j.model=savedChoice(runner(j),options(j)?.model,report);
      j.trust=defaultAccess(j);
      update();
    });
    // A draft can name something that has since gone. Show it instead of silently clearing it.
    const missing=(rows,value,text)=>value && !rows.some(([key])=>key===value) ? [...rows,[value,text+" · Unavailable",true]] : rows;
    const projectSelect=select("Project",missing([["","Choose a project folder"],...folders.map(p=>[p.id,folders.some(f=>f.id!==p.id && f.name===p.name) ? p.name+" · "+p.folder : p.name])],j.project,"Project"),j.project,v=>{j.project=v;update();});
    const modelList=available(report,runner(j));
    const modelRows=[{value:"",label:"Choose a model or preset"},...modelList.map(m=>({value:m.key,label:m.label+(m.ok?"":" · Unavailable"),
      subtitle:m.sub||"",group:m.group||"",disabled:!m.ok}))];
    if(j.model && !modelList.some(m=>m.key===j.model))
      modelRows.push({value:j.model,label:j.model.replace(/^account:/,"Account ")+" · Unavailable",disabled:true});
    const preset=customSelect({ariaLabel:"Model or preset",value:j.model,options:modelRows,searchable:true,filterGroups:true,
      wideMenu:true,onChange:v=>{j.model=v;update();}});
    const modes=accessModes(j);
    const trust=select("Access",modes.map(m=>[m.id,m.label]),j.trust,v=>{j.trust=v;update();});
    const addFolder=()=>openAddProjectDialog({projects:folders,allowExisting:true,onAdded:p=>{
      if(!p?.id||!active())return;
      if(!folders.some(f=>f.id===p.id))folders.push(p);
      j.project=p.id;
      draw();
    }});
    const update=()=>{
      if(!active() || busy) return;
      const selection=area.contains(document.activeElement)?document.activeElement?.getAttribute("aria-label"):"";
      const next=card(j,n);
      area.replaceWith(next);
      if(selection) Array.from(next.querySelectorAll("select,.custom-select-trigger")).find(x=>x.getAttribute("aria-label")===selection)?.focus({preventScroll:true});
    };
    const mode=modes.find(m=>m.id===j.trust);
    const model=choice(j);
    const updateError=()=>{
      if(!j.validated)return;
      j.error=problem(j);
      const old=area.querySelector(".work-plan-problem");
      if(old && !j.error)old.remove();
      else if(old && j.error!==old.textContent)old.textContent=j.error;
    };
    updateError();
    const message=input("Task",j.task,"What should this agent deliver and verify?",v=>{j.task=v;updateError();},4);
    area.append(row(chip("Job "+(n+1)), action("New agent",()=>createAgent(j),"quiet","plus"), jobs.length>1 ? action("Remove",()=>{
      j.plugins.dispose();jobs=jobs.filter(a=>a!==j);draw();
    },"quiet") : null));
    const requested=[j.origin.agent,j.origin.runner==="omp" && "OMP",j.origin.project,j.origin.preset].filter(Boolean).join(" · ");
    if(requested)area.append(sub("Suggested · "+requested));
    area.append(field("Purpose",input("Purpose",j.purpose,"For example, verify totals",v=>j.purpose=v)),
      field("Task",message),
      el("div",{class:"work-plan-folder"},field("Project",projectSelect),action("Add project",addFolder,"quiet","plus")),
      el("div",{class:"studio-sub"},target(j)?.folder||"Select a registered folder on this computer.", " ",folderCheck(report,target(j))),
      el("div",{class:"work-plan-pair"},field("Agent",actor),field("Access",trust)),
      el("div",{class:"studio-field"},el("span",{text:"Model or preset"}),preset));
    if (owner(j)) {
      const o=options(j);
      const access={orchestrator:"Project tools",read_only:"Read only",worktree_write:"Project files",draft_only:"Read only"}[owner(j).capability]||"Read only";
      const external=runner(j)==="omp";
      area.append(el("details",{class:"work-role"},
        el("summary",{text:owner(j).name+" · "+(external ? "OMP tools" : access+" · "+(o.tools?o.tools.skills.length+" skills":"Built-in skills"))}),
        sub(owner(j).role),el("p",{text:owner(j).instructions || "No extra instructions."}),
        !external && o.tools?.skills.length ? sub(o.tools.skills.join(" · ")) : null,
        sub(o.shared_memory ? "Matching shared notes can accompany the task. Private notes and screen access stay in Chat." :
          "Private and shared notes stay out of this session. Screen access stays in Chat.")));
      if(external) {
        area.append(sub("OMP receives the role, instructions and style. It uses its own settings and tools. Choose any Eva app tools separately."));
      } else if(o.model?.engine && o.model.engine!=="harness"){
        area.append(note("This agent uses "+engineLabel(o.model.engine)+" in Chat. Here its role runs in Eva Native. Choose the external agent above to use its own setup.","warn"));
      }
    }
    if(!mode)area.append(note("This agent needs a different access level. Choose another agent or review your settings.","warn"));
    else if(runner(j)==="freehand")area.append(note("FreeHand can run commands without asking. Use only in a trusted folder.","warn"));
    else area.append(sub(runner(j)==="eva" && mode.id==="experienced_engineer" ?
      "Smart allows routine edits and checks in this folder. Sensitive or risky actions need approval." :
      mode.description));
    if(model?.detail && runner(j)!=="eva" && !model.detail.startsWith("Ready ("))area.append(sub(model.detail));
    syncPlugins(j);
    area.append(j.plugins.box);
    if(j.error){
      const alert=note(j.error,"error");
      alert.classList.add("work-plan-problem");
      area.append(alert);
    }
    return area;
  }
  function problem(j) {
    if(!j.task.trim()) return "Give this agent a task.";
    if(!target(j))return "Choose the project folder for this job.";
    if(!engines[runner(j)])return "Choose an agent for this job.";
    if(!choice(j))return "Choose an available model or preset.";
    if(runner(j)==="eva" && target(j).sandbox_enabled)return "Native project tools need a local checkout. Choose another folder or a sandbox-compatible agent.";
    if(!accessModes(j).some(m=>m.id===j.trust))return "Choose an available access level.";
    return j.plugins.waiting();
  }
  function payload(j) {
    const model=choice(j);
    const agent_id=owner(j)?.id||"";
    const assignment={ticket:j.ticket,agent_id,revision:prefs[agent_id]?.revision||0};
    const title=protectedDraftText(j.purpose.trim()) || personLabel(j)+" · "+target(j).name;
    const prompt=protectedDraftText("Assignment: "+title+"\n\n"+j.task.trim());
    const body={assignment,title,prompt,project_id:j.project,harness:runner(j),trust_mode:j.trust,
      native_tools:runner(j)==="eva",model_connection:model.account,preset:model.preset,
      session_only:true,worktree:false,advisor:false};
    if(agent_id && runner(j)==="omp")body.omp_role=true;
    const tools=j.plugins.accounts();
    if (tools.length && runner(j)==="omp") {
      body.omp_plugins=tools;
      if(!model.account){
        const selector=toolTarget(report,model);
        if(!selector)throw Error("Review the OMP model and tools again.");
        body.omp_tool_model=selector;
        if(model.preset==="default")body.omp_primary={selector,effort:model.effort||""};
      }
    }
    return body;
  }

  function loadImported(data){
    if(!active() || busy || item || jobs.some(j=>j.result))return;
    for(const j of jobs) j.plugins.dispose();
    imported=true;
    title=data.title;
    panel.name.textContent=title;
    panel.dialog.setAttribute("aria-label",title);
    jobs=data.jobs.map(d=>{
      // Match public names only. A portable plan cannot address internal IDs
      // or inherit the current chat's folder, role, credentials or tools.
      const j=newJob();
      const named=d.agent ? distinct(people,a=>a.name===d.agent) : null;
      const engine=Object.keys(engines).find(k=>tidy(engines[k])===tidy(d.agent) || k===tidy(d.agent));
      j.actor=engine && (named || d.runner && d.runner!==engine) ? "" :
        engine || (named ? namedActor(named,prefs,report,d.runner==="omp" || d.preset ? "omp" : "eva") : "");
      j.origin=d;
      j.purpose=d.purpose;
      j.task=d.task;
      j.project=d.project && distinct(folders,p=>p.name===d.project)?.id || "";
      j.model=runner(j)==="omp" && d.preset ?
        distinct(available(report,"omp"),m=>m.ok && !m.account && m.preset===d.preset)?.key || "" : "";
      j.trust=defaultAccess(j);
      return j;
    });
    draw();
    panel.body.scrollTop=0;
  }
  function sharePlan(){
    const briefs=jobs.filter(isPending).map((j,i)=>{
      const model=choice(j);
      return {task:j.task,purpose:j.purpose.trim() || "Job "+(i+1),project:target(j)?.name || "",
        agent:owner(j)?.name || engines[runner(j)] || "",
        ...(owner(j) && runner(j)==="omp" ? {runner:"omp"} : {}),
        preset:runner(j)==="omp" && !model?.account ? model?.preset || "" : ""};
    });
    exportWorkBrief(title,briefs);
  }
  function draw() {
    if(!active())return;
    panel.body.replaceChildren(
      sub("Each job starts a separate Work session. The previous chat stays here. Folder defaults stay unchanged."),
      notice,board);
    if(indexForEditor.machines?.length){
      panel.body.insertBefore(row(action("Remote sessions",()=>openRemote()),sub("Inspect or start a separate pane over SSH.")),notice);
    }
    notice.replaceChildren();
    board.replaceChildren(...jobs.map(card));
    panel.foot.replaceChildren();
    const pending=jobs.filter(isPending);
    if(!pending.length){
      notice.append(note("Open a session to follow progress, review approvals or stop the agent. Closing this panel keeps sessions running."));
      panel.foot.append(action("Done",panel.close),link("View Work","#/work","primary"));
      return;
    }
    const tools=row(action("Export plan",sharePlan,"quiet"),action("Connect an assistant",connectPlanner,"quiet"));
    if(!item && pending.length===jobs.length)tools.prepend(action("Import plan",()=>importWorkBrief(loadImported),"quiet"));
    panel.body.insertBefore(tools,notice);
    if(imported)notice.append(note("Imported suggestions. Verify each folder, agent, model and task before starting. Access comes from your local settings.","warn"));
    const add=action("Add job",()=>{
      jobs.push(newJob());draw();
      board.lastElementChild.querySelector("input").focus();
    },"","plus");
    if(jobs.length<4)panel.foot.append(add);
    panel.foot.append(action("Cancel",panel.cancel,"quiet"),action("Review "+pending.length+(pending.length===1?" job":" jobs"),review,"primary"));
  }
  function review() {
    if(busy||!active())return;
    const pending=jobs.filter(isPending);
    for(const j of pending){j.error=problem(j);j.validated=!!j.error;}
    const bad=pending.find(j=>j.error);
    if(bad){
      draw();
      board.children[jobs.indexOf(bad)].querySelector("[role=alert]")?.scrollIntoView({block:"center"});
      return;
    }
    let entries;
    try {entries=pending.map(j=>({j,body:payload(j),model:choice(j)}));}
    catch(e){notice.replaceChildren(note(failure(e),"error"));return;}
    const summary=stack(head("Confirm the destinations"));
    for (const {j,body,model} of entries) {
      const mode=accessModes(j).find(m=>m.id===j.trust);
      const role=owner(j);
      const tools=body.omp_plugins?.flatMap(a=>a.tools)||[];
      summary.append(el("section",{class:"suggestion-card"},
        row(chip(personLabel(j)),role && chip(engines[runner(j)]),chip(mode.label),chip(target(j).name)),
        el("strong",{text:model.label}),sub(target(j).folder),
        el("pre",{class:"agent-export",text:body.prompt}),
        role && sub(body.omp_role ? "OMP will receive these instructions and the "+(options(j).style||"default")+" conversation style." :
          "Include "+role.name+"’s instructions, style and allowed skills."),
        body.omp_role && el("pre",{class:"agent-export",text:[role.name,role.role,role.instructions].filter(Boolean).join("\n")}),
        role && options(j).shared_memory && sub("Includes matching shared notes."),
        tools.length>0 && sub("Share plugin tools · "+tools.join(", "))));
    }
    if(new Set(entries.map(({j})=>target(j).folder)).size<entries.length){
      summary.append(note("Jobs share a folder. Check that their edits will not overlap.","warn"));
    }
    summary.append(sub("Each session can use the tools allowed by its agent and access setting. The selected providers may charge for model use."));
    panel.body.replaceChildren(summary);
    panel.body.scrollTop=0;
    panel.foot.replaceChildren(action("Back",draw),action(entries.length===1?"Start job":"Start "+entries.length+" jobs",()=>{
      if(!busy)void form.submit(()=>start(entries),()=>jobs.every(j=>j.result));
    },"primary"));
  }
  async function start(entries) {
    if(!active() || busy)return;
    busy=true;
    panel.foot.replaceChildren();
    panel.body.replaceChildren(loading("Checking folders, agents and models…"));
    try {
      const [current,latest,projects]=await Promise.all([request("/api/agents"),fetchLocalPresets(),fetchProjects()]);
      if(!active())return;
      for(const {j,model,body} of entries) {
        const match=distinct(available(latest,body.harness),p=>p.ok && p.key===model.key);
        const folder=projects.projects.find(p=>p.id===j.project && p.shown!==false);
        if (!match || match.label!==model.label || match.model!==model.model || match.effort!==model.effort ||
            !(latest.agent_access?.[runner(j)] || latest.trust_modes).some(m=>m.id===j.trust && m.allowed) ||
            !folder || folder.folder!==target(j).folder || !!folder.sandbox_enabled!==!!target(j).sandbox_enabled ||
            (body.assignment.agent_id && current.agent_settings[body.assignment.agent_id]?.revision!==body.assignment.revision)){
          j.error="Folder, agent or model settings changed. Close this plan and review the new choices.";
        }
      }
      if(entries.some(({j})=>j.error)){draw();return;}
      // Register in order. A lost response can be retried with the same
      // ticket. An earlier successful session is never launched a second time.
      for (const [i,{j,body}] of entries.entries()) {
        if(!active())break;
        panel.body.replaceChildren(loading("Starting job "+(i+1)+" of "+entries.length+"…"));
        try {
          const result=await send("/api/local/work-sessions",body);
          if(!result.session?.id || result.session.assignment?.ticket!==j.ticket) throw Error("Check Work for this session before retrying.");
          j.result=result.session;
          j.existing=!!result.already_started;
          j.plugins.dispose();
          onChange?.(result.session);
        } catch(e) { j.error=failure(e); }
      }
      if(jobs.every(j=>j.result)) {
        await onStarted?.();
        if(!panel.dialog.open)flash("Your planned jobs started. Open Work to follow them.");
      }
      draw();
    } catch(e){
      draw();
      notice.replaceChildren(note(failure(e),"error"));
    } finally {busy=false;}
  }
  async function init(){
    panel.body.replaceChildren(loading("Loading local agents and projects…"));
    try {
      const [index,projects,presets,sessions]=await Promise.all([request("/api/agents"),fetchProjects(),fetchLocalPresets(),item || saved ? fetchWorkSessions() : null]);
      if(!active())return;
      if(!presets.work_assignments) throw Error("Update the local Eva service to start a Work plan.");
      report=presets;
      indexForEditor=index;
      folders=projects.projects.filter(p=>p.shown!==false && p.folder_exists!==false);
      prefs=index.agent_settings;
      people=index.dots.filter(p=>p.enabled!==false && prefs[p.id] && !prefs[p.id].archived);
      const markStarted=()=>{
        for(const j of jobs) {
          const existing=sessions?.sessions?.find(s=>s.assignment?.ticket===j.ticket);
          if(existing){j.result=existing;j.existing=true;}
        }
      };
      if(saved?.jobs.length) {
        jobs=saved.jobs.map(savedJob);
        const {scroll}=saved;
        saved=null;
        markStarted();
        panel.name.textContent=title;
        draw();
        restoreScroll(panel.body,scroll);
        onResume("agent",d=>createAgent(jobs[d.data.context]||jobs[0],d),{owner:panel.dialog,parent:form.id});
        onResume("remote",openRemote,{owner:panel.dialog,parent:form.id});
        return;
      }
      saved=null;
      if(!item && task.trimStart().startsWith("{")) {
        try {loadImported(readWorkBrief(task));}
        catch(e){
          jobs=[newJob()];draw();
          importWorkBrief(loadImported,task,e.message);
        }
        return;
      }
      const briefs=item?.draft.jobs || [{task}];
      jobs=briefs.map((d,i)=>newJob(d,i));
      markStarted();
      draw();
      form.rebase();
    } catch(e) {
      if(active())panel.body.replaceChildren(note(failure(e),"error"),row(action("Try again",init)));
    }
  }
  void init();
}
