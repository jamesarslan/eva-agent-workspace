// Portable plans carry human-readable suggestions only. Local accounts,
// permissions, plugins, launch tickets and machine paths stay out of the format.
import { el } from "./dom.js";
import { detectSecrets } from "./secrets.js";
import { action, field, head, note, row, sheet, stack, sub } from "./studio.js";
import { download } from "./agent-transfer.js";

const maxBytes=32768;
const bytes=text=>new TextEncoder().encode(text).length;
const limits={purpose:96,task:3200,project:256,agent:100,preset:192,runner:3};
const only=(o,keys)=>o && typeof o==="object" && !Array.isArray(o) && Object.keys(o).every(k=>keys.includes(k));
const hidden=/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069\ud800-\udfff]/u;
function plain(name,value,max,required=false) {
  if(value===undefined && !required)return "";
  if(typeof value!=="string" || (required && !value.trim()) || bytes(value)>max || hidden.test(value) ||
      (name!=="task" && /[\r\n\t]/.test(value))) throw Error("Check "+name+". Use plain text up to "+max.toLocaleString()+" bytes.");
  if(detectSecrets(value).length || /\$\$[a-z0-9_]+:L\$\$/i.test(value)) throw Error(`Remove private credentials or locked values from ${name} before sharing a plan.`);
  return value.trim();
}

export function readWorkBrief(input) {
  if(bytes(input)>maxBytes)throw Error("Choose a plan smaller than 32 KB.");
  let data;
  try {data=JSON.parse(input.trim().replace(/^\/team\s+/i,""));}
  catch {throw Error("Paste the whole /team line or open an Eva Work plan in JSON format.");}
  if(!only(data,["format","title","jobs"]) || data.format!=="eva-work-1" ||
     !Array.isArray(data.jobs) || data.jobs.length<1 || data.jobs.length>4) {
    throw Error("Use an eva-work-1 plan with a title and one to four jobs. Extra settings are not allowed.");
  }
  const title=plain("title",data.title,140,true);
  const jobs=data.jobs.map((obj,i)=>{
    const fields=Object.keys(limits);
    if(!only(obj,fields))throw Error("Job "+(i+1)+" can only contain purpose, task, project, agent, runner and preset.");
    const j=Object.fromEntries(fields.map(k=>[k,plain(k,obj[k],limits[k],["purpose","task"].includes(k))]));
    if(/[\\\/]/.test(j.project) || /^(account:|lane:|shared:|mc_|adc_)/i.test(j.preset)) {
      throw Error("Job "+(i+1)+" needs a project name and a public preset name. Leave local paths and sign-ins out.");
    }
    if(!j.runner)delete j.runner;
    else if(j.runner!=="omp" || !j.agent)throw Error("Choose an agent name and use omp for the optional runner.");
    return j;
  });
  return {format:data.format,title,jobs};
}

function copyButton(label,value,status) {
  return action(label,async()=>{
    try {
      await navigator.clipboard.writeText(value());
      status.replaceChildren(sub("Copied."));
    } catch { status.replaceChildren(note("Copy the preview manually or save it as a file.","warn")); }
  });
}

export function connectPlanner() {
  const panel=sheet("Connect an assistant");
  const config=JSON.stringify({mcpServers:{"eva-planner":{command:"eva",args:["mcp","planner"]}}},null,2);
  const url=new URL("./skills/eva-team/SKILL.md",import.meta.url);
  const clients=[
    {name:"Hermes",path:"~/.hermes/skills/eva-team/SKILL.md",
      command:"hermes mcp add eva-planner --command eva --args mcp planner",
      hint:"Use the terminal on the computer running Hermes. Review the discovered tool and select eva_work_plan. For a named profile use its own skills folder."},
    {name:"OpenClaw",path:"<workspace>/skills/eva-team/SKILL.md",
      hint:"Save it in one agent’s workspace. For all local agents, use ~/.openclaw/skills/eva-team/SKILL.md. Check availability before starting a new conversation.",
      command:"openclaw skills info eva-team",check:true},
    {name:"OMP",path:".agents/skills/eva-team/SKILL.md",config,
      hint:"Merge the eva-planner entry into .omp/mcp.json in one project or ~/.omp/agent/mcp.json for your user. Run /mcp reload and /mcp list in OMP. Keep existing servers and review tool requests."},
    {name:"Other",path:"eva-team/SKILL.md",config,
      hint:"For clients that accept mcpServers, merge this entry with your existing configuration. For other clients, choose stdio and enter the command and arguments separately."}
  ];
  const sample="Use the eva-team skill or eva_work_plan to prepare a /team line for Eva. Ask for the two project names. Assign one agent to inspect the interface and OMP to check its use in the second project. Keep the review read-only and report what each agent should verify.";
  const tabs=el("div",{class:"studio-nav",role:"group",attrs:{"aria-label":"Your assistant"}});
  const section=stack();
  function show(client) {
    for(const tab of tabs.children)tab.setAttribute("aria-pressed",String(tab.textContent===client.name));
    const guide=el("a",{href:url.href,download:"SKILL.md",text:"Download SKILL.md",class:"studio-action"});
    const status=stack(),exampleStatus=stack();
    const instructions=stack(head("Install the skill"),
      sub("Read the file before saving it. The skill can draft the plan without an MCP server."),
      el("pre",{class:"agent-export",text:client.path}),
      row(guide,el("a",{href:url.href,target:"_blank",rel:"noopener",text:"Read instructions"})));
    const server=stack(head(client.check?"Check the skill":"Use a local MCP server"),sub(client.hint),
      el("pre",{class:"agent-export",text:client.command||client.config}),
      row(copyButton(client.command?"Copy command":"Copy configuration",()=>client.command||client.config,status),status));
    if(!client.check)server.append(
      sub("Install Eva on the same computer or replace eva with the full executable path if needed."),
      sub("Only eva_work_plan is exposed. It cannot read your projects, accounts or session controls. Your assistant’s own permissions still apply."));
    const example=el("details",{class:"work-role"},
      el("summary",{text:"Example request"}),el("p",{text:sample}),row(copyButton("Copy example",()=>sample,exampleStatus),exampleStatus));
    section.replaceChildren(...(client.check?[instructions,server]:[server,instructions]),example);
  }
  for(const client of clients)tabs.append(action(client.name,()=>show(client)));
  show(clients[0]);
  panel.body.append(sub("Ask your assistant for a /team line. Paste it into Eva Chat to review each job before launch."),tabs,section);
  panel.foot.append(action("Done",panel.close,"primary"));
}

export function importWorkBrief(apply, initial="", error="") {
  const panel=sheet("Import a Work plan");
  const status=stack();
  const text=el("textarea",{class:"studio-input",rows:8,placeholder:"/team {…}",value:initial});
  const file=el("input",{type:"file",accept:".json,application/json",class:"studio-input"});
  if(error)status.append(note(error,"error"));
  file.addEventListener("change",async()=>{
    const f=file.files?.[0];
    if(!f)return;
    try{
      if(f.size>maxBytes)throw Error("Choose a plan smaller than 32 KB.");
      const value=await f.text();
      if(file.files?.[0]===f){
        text.value=value;
        status.replaceChildren();
      }
    }catch(e){status.replaceChildren(note(e.message,"error"));}
  });
  panel.body.append(sub("Load the tasks into a new plan for review. This replaces the jobs in the editor. It cannot change your saved settings or start a session."),
    field("Plan file",file),field("Or paste a plan",text),status);
  panel.foot.append(action("Cancel",panel.close),action("Load for review",()=>{
    try{
      const data=readWorkBrief(text.value);
      apply(data);
      panel.close();
    }catch(e){status.replaceChildren(note(e.message,"error"));}
  },"primary"));
}

export function exportWorkBrief(title,jobs) {
  const panel=sheet("Export a Work plan");
  const name=el("input",{class:"studio-input",type:"text",maxLength:140,value:title});
  const preview=el("pre",{class:"agent-export"});
  const status=stack();
  function draw(){
    status.replaceChildren();
    panel.foot.replaceChildren(action("Close",panel.close));
    try{
      const data=readWorkBrief(JSON.stringify({format:"eva-work-1",title:name.value,jobs}));
      preview.textContent=JSON.stringify(data,null,2);
      panel.foot.append(copyButton("Copy /team",()=>"/team "+JSON.stringify(data),status),
        action("Save JSON",()=>download("eva-work.json",JSON.stringify(data),"application/json"),"primary"));
    }catch(e){preview.textContent="";status.append(note(e.message,"error"));}
  }
  name.addEventListener("input",draw);
  panel.body.append(sub("Check the text for private details before sharing. Only the names and tasks below travel with this plan. Sign-ins, access settings, tools and folder locations stay here."),
    field("Plan name",name),preview,status);
  draw();
}
