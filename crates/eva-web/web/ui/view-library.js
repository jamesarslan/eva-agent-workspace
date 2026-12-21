// Searches the selected agent and folder locally. A detail request always
// carries the same scope as its original search. Never put search terms in URLs.
import { el } from "./dom.js";
import { fetchProjects, request } from "./api.js";
import { avatar } from "./companions.js";
import { writeSkill } from "./view-market.js";
import { reviewSuggestions } from "./agent-suggestions.js";
import { action, chip, failure, field, head, link, loading, note, row, select,
  send, stack, sub } from "./studio.js";

function day(value) {
  const d = new Date(value);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleDateString(undefined,{ day:"numeric", month:"short", year:"numeric" });
}

export function renderLibrary(host, { params, current, onOpen }) {
  if (host.querySelector(".library-page")) return;
  const root = el("section",{class:"studio studio-page library-page"});
  host.replaceChildren(root);
  let searchId=0, detailId=0;
  let activeAgent, activeProject;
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
  const endpoint=()=>"/api/agents/"+encodeURIComponent(activeAgent.value)+"/history";
  const author=hit=>hit.sender==="user"?"You":activeAgent.selectedOptions[0]?.textContent || "Agent";

  async function detail(hit,button,scroll=false) {
    const index=++detailId;
    for(const node of list.children) node.setAttribute("aria-pressed",String(node===button));
    reader.replaceChildren(loading("Opening message…"));
    try {
      const result = await send(endpoint(),{project:activeProject.value,message:hit.id});
      if(!root.isConnected || index!==detailId) return;
      const item=result.hits[0];
      if(!item) { reader.replaceChildren(note("This message is no longer available."));return; }
      const open=action("Open chat",()=>onOpen(activeAgent.value,item.thread),"quiet","forward");
      const actions=row(open);
      if (item.sender==="assistant") actions.append(action("Create skill from answer",()=>writeSkill(item.text),"primary"));
      reader.replaceChildren(head(item.title),row(chip(author(item)),sub(day(item.when))),actions,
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
    status.replaceChildren(loading("Searching this workspace…"));
    layout.hidden=true;
    reader.replaceChildren();list.replaceChildren();
    try {
      const reply=await send(endpoint(),{project:activeProject.value,query:query.value.trim()});
      if(!root.isConnected || epoch!==searchId) return;
      if(!reply.hits.length) {
        status.replaceChildren(stack(head(query.value.trim()?"No matches":"No saved messages here"),
          sub("Select another project or agent to look in a different workspace."),row(link("Go to Chat","#/chat"))));
        return;
      }
      status.replaceChildren(row(chip(query.value.trim()?"Matches":"Recent messages"),sub(reply.hits.length+" shown")));
      for (const hit of reply.hits) {
        const button=el("button",{type:"button",class:"library-hit",on:{click:()=>detail(hit,button,true)}},
          row(sub(author(hit)),sub(day(hit.when))),el("strong",{text:hit.title}),sub(hit.text));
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
      const people=dots.filter(d=>d.enabled!==false&&!all[d.id]?.archived);
      const folders=projects.projects.filter(p=>p.shown!==false);
      const selected=people.find(d=>d.id===(params.agent||current))||people[0];
      if (!selected) {content.replaceChildren(link("Create an agent","#/agents?new=1","primary"));return;}
      const face=el("div");
      const folderFor=id=>folders.find(p=>p.id===id)?.id||"";
      const changed=()=>{
        const person=people.find(d=>d.id===activeAgent.value);
        activeProject.value=folderFor(all[person.id]?.options.project);
        face.replaceChildren(avatar(person,all[person.id]));
        void lookup();
      };
      activeAgent=select("Agent",people.map(d=>[d.id,d.name]),selected.id,changed);
      activeProject=select("Project folder",[["","Personal workspace"],...folders.map(p=>[p.id,p.name])],
        folderFor(params.project??all[selected.id]?.options.project),lookup);
      face.replaceChildren(avatar(selected,all[selected.id]));
      form.onsubmit=e=>{e.preventDefault();void lookup();};
      query.addEventListener("search",()=>{if(!query.value)void lookup();});
      form.replaceChildren(face,field("Agent",activeAgent),field("Project folder",activeProject),field("Search chats",query),search);
      content.replaceChildren(form,row(action("Suggestions",()=>reviewSuggestions(people.find(d=>d.id===activeAgent.value)))),sub("Search stays on this computer and covers the first 8,192 characters of the latest 1,000 messages in this folder. Locked values are excluded."),status,layout);
      void lookup();
    } catch(e) {
      if(root.isConnected)content.replaceChildren(note(failure(e),"error"),row(action("Try again",load)));
    }
  }
  void load();
}
