// Searches every chat locally, or one agent and folder. A detail request always
// carries the same scope as its original search. Never put search terms in URLs.
import { el } from "./dom.js";
import { fetchProjects, request } from "./api.js";
import { writeSkill } from "./view-market.js";
import { reviewSuggestions } from "./agent-suggestions.js";
import { action, chip, failure, field, head, link, loading, note, row, select,
  send, stack, sub } from "./studio.js";

function day(value) {
  const d = new Date(value);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleDateString(undefined,{ day:"numeric", month:"short", year:"numeric" });
}

// Shows which words were found. Text only, never markup from a message.
function marked(text, words) {
  if (!words.length) return [text];
  const found = new RegExp("(" + words.map(w => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|") + ")", "giu");
  return text.split(found).map((part, i) => i % 2 ? el("mark", { text: part }) : part);
}

export function renderLibrary(host, { params, current, onOpen }) {
  if (host.querySelector(".library-page")) return;
  const root = el("section",{class:"studio studio-page library-page"});
  host.replaceChildren(root);
  let searchId=0, detailId=0;
  let changed=()=>{};
  const hints=action("Suggestions",()=>reviewSuggestions(people.find(d=>d.id===activeAgent.value)||people.find(d=>d.id===current)||people[0]));
  let activeAgent, activeProject, people=[], folders=[];
  const content = stack();
  const list = el("div",{class:"library-rows"});
  const reader = el("section",{class:"library-reader",attrs:{"aria-label":"Saved message"}});
  const layout = el("div",{class:"library-layout"},list,reader);
  const title = el("header",{class:"studio-mast"},
    stack(el("h1",{text:"Library"}),sub("Find a past conversation or save a useful answer as a skill.")),
    row(link("Manage skills","#/market"),action("New skill",()=>writeSkill(),"primary","plus")));
  root.append(title, content);
  const query = el("input",{type:"search",class:"studio-input",maxLength:160,placeholder:"Find words in past chats…"});
  const form = el("form",{class:"library-filter"});
  const search = el("button",{type:"submit",class:"studio-action primary",text:"Search"});
  const status=el("div",{role:"status"});
  const lookIn=body=>send("/api/agents/"+encodeURIComponent(activeAgent.value||people[0].id)+"/history",
    {project:activeProject.value==="*"?"":activeProject.value,all_agents:!activeAgent.value,all_projects:activeProject.value==="*",...body});
  const agentName=hit=>people.find(p=>p.id===(hit.agent||activeAgent.value))?.name||"Agent";
  const author=hit=>hit.sender==="user"?"You":agentName(hit);
  const folderName=hit=>folders.find(p=>p.id===hit.project)?.name;
  const place=hit=>[agentName(hit),folderName(hit)].filter(Boolean).join(" · ");

  async function detail(hit,button,scroll=false) {
    const index=++detailId;
    for(const node of list.children) node.setAttribute("aria-pressed",String(node===button));
    reader.replaceChildren(loading("Opening message…"));
    try {
      const result = await lookIn({message:hit.id});
      if(!root.isConnected || index!==detailId) return;
      const item=result.hits[0];
      if(!item) { reader.replaceChildren(note("This message is no longer available."));return; }
      const open=action("Open chat",()=>onOpen(item.agent||activeAgent.value,item.thread),"quiet","forward");
      const actions=row(open);
      if (item.sender==="assistant") actions.append(action("Create skill from answer",()=>writeSkill(item.text,undefined,"",{key:"answer "+item.id}),"primary"));
      reader.replaceChildren(head(item.title),row(chip(author(item)),sub([item.sender==="user"?place(item):folderName(item),day(item.when)].filter(Boolean).join(" · "))),actions,
        el("div",{class:"library-body",text:item.text,tabIndex:0}));
      if([...item.text].length >= 32768) reader.append(sub("Showing the first 32,768 characters. Open the chat to read the rest."));
      if(scroll && matchMedia("(max-width: 960px)").matches) reader.scrollIntoView({block:"start"});
    } catch (e) {
      if (root.isConnected && index===detailId) reader.replaceChildren(note(failure(e),"error"));
    }
  }

  async function lookup() {
    const epoch=++searchId;
    ++detailId;
    status.replaceChildren(loading("Searching your chats…"));
    layout.hidden=true;
    reader.replaceChildren();list.replaceChildren();
    try {
      const reply=await lookIn({query:query.value.trim()});
      if(!root.isConnected || epoch!==searchId) return;
      if(!reply.hits.length) {
        status.replaceChildren(stack(head(query.value.trim()?"No matches":"No saved messages here"),
          sub(activeAgent.value||activeProject.value!=="*"?"Only one agent or folder was searched.":query.value.trim()?"Try fewer or other words.":"Every chat you have with Eva can be found here again."),
          row(activeAgent.value||activeProject.value!=="*"?action("Search all chats",()=>{activeAgent.value="";activeProject.value="*";changed();}):link("Go to Chat","#/chat"))));
        return;
      }
      // One row per chat: its best match first, the others counted.
      const chats=new Map(), words=query.value.trim().split(/[^\p{L}\p{N}]+/u).filter(Boolean);
      for (const hit of reply.hits) chats.set(hit.thread,[...(chats.get(hit.thread)||[]),hit]);
      status.replaceChildren(row(chip(query.value.trim()?"Matches":"Recent chats"),sub(chats.size+(chats.size===1?" chat":" chats"))));
      for (const [hit,...more] of chats.values()) {
        const button=el("button",{type:"button",class:"library-hit",on:{click:()=>detail(hit,button,true)}},
          row(sub(place(hit)),sub(day(hit.when))),el("strong",{},...marked(hit.title,words)),
          el("span",{class:"studio-sub"},author(hit)+": ",...marked(hit.text,words)),words.length&&more.length?sub("+ "+more.length+" more in this chat"):null);
        list.append(button);
      }
      layout.hidden=false;
      void detail(reply.hits[0],list.firstElementChild);
    } catch(e) {
      if(root.isConnected && epoch===searchId) status.replaceChildren(note(failure(e),"error"),row(action("Try again",lookup)));
    }
  }

  async function load() {
    content.replaceChildren(loading("Opening your library…"));
    try {
      const [{dots,agent_settings:all},projects] = await Promise.all([request("/api/agents"),fetchProjects()]);
      if (!root.isConnected) return;
      people=dots.filter(d=>d.enabled!==false&&!all[d.id]?.archived);
      folders=projects.projects.filter(p=>p.shown!==false);
      const selected=people.find(d=>d.id===params.agent);
      if (!people.length) {content.replaceChildren(link("Create an agent","#/agents?new=1","primary"));return;}
      const folderFor=id=>folders.find(p=>p.id===id)?.id||"";
      changed=()=>void lookup();
      activeAgent=select("Agent",[["","All agents"],...people.map(d=>[d.id,d.name])],selected?.id||"",changed);
      activeProject=select("Project folder",[["*","All folders"],["","Without a folder"],...folders.map(p=>[p.id,p.name])],
        params.project===undefined?"*":folderFor(params.project),lookup);
      if(!hints.isConnected)title.lastElementChild.prepend(hints);
      form.onsubmit=e=>{e.preventDefault();void lookup();};
      query.addEventListener("search",()=>{if(!query.value)void lookup();});
      form.replaceChildren(field("Search chats",query),field("Agent",activeAgent),field("Project folder",activeProject),search);
      content.replaceChildren(form,el("details",{class:"studio-sub"},el("summary",{text:"Nothing leaves this computer. What is searched?"}),el("p",{text:"The latest 5,000 messages, or 1,000 when you choose one agent and one folder, up to the first 8,192 characters of each. Locked values are left out."})),status,layout);
      void lookup();
    } catch(e) {
      if(root.isConnected)content.replaceChildren(note(failure(e),"error"),row(action("Try again",load)));
    }
  }
  void load();
}
