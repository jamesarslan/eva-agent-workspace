// A suggestion is an untrusted, local draft. Opening the list does not
// enable a skill, change an agent or create any Work sessions.
import { el } from "./dom.js";
import { fetchProjects, request } from "./api.js";
import { action, chip, failure, flash, head, loading, note, row, send, sheet, stack, sub } from "./studio.js";

const kinds = { preference:"Preference", fact:"Fact", instructions:"Standing instructions", skill:"Skill", work:"Work plan", remote:"Remote task" };
const endpoint = id => "/api/agents/" + encodeURIComponent(id) + "/suggestions";
export const listSuggestions = (id, message) => send(endpoint(id),{op:"list",...(message ? {message} : {})});
export const discardSuggestions = (id, ids) => send(endpoint(id),{op:"dismiss",ids});
export const isNote = draft => ["preference","fact","instructions"].includes(draft?.kind);
export const suggestionAccessError = e => e?.status === 401
  ? "Sign in to Eva again, then reopen Suggestions."
  : e?.status === 403
    ? "Sign in as the hub owner with Chat or Work access, or open Eva on the computer running it."
    : "";

export function reviewSuggestions(agent, {message, edit} = {}) {
  const panel = sheet("Suggestions for " + agent.name, {size:"wide"});
  const workspace = stack(), status = stack();
  let requests = 0, folders = [], hosted = false;
  panel.body.append(status,workspace);
  const close = action("Close",panel.close);
  panel.foot.append(close);
  function problem(e, canRetry) {
    const denied = suggestionAccessError(e);
    if (denied) {
      workspace.replaceChildren();
      panel.foot.replaceChildren(close);
      status.replaceChildren(head("Owner access required"),note(denied, "error"));
      return;
    }
    status.replaceChildren(note(failure(e),"error"));
    if (canRetry) status.append(row(action("Try again",refresh)));
  }
  function openEditor(item) {
    panel.close();
    if (edit) return edit(item);
    const params = new URLSearchParams({id:agent.id, suggestion:item.id});
    window.location.hash = "#/agents?" + params;
  }
  async function remove(ids) {
    const n=++requests;
    status.replaceChildren(loading("Updating suggestions…"));
    workspace.inert=true;
    try {
      const result = await discardSuggestions(agent.id, ids);
      if (n===requests && panel.dialog.open) draw(result);
    } catch (e) {
      if(n===requests && panel.dialog.open) problem(e,false);
    } finally { if(n===requests) workspace.inert=false; }
  }
  const done = item => async () => {
    try {
      await discardSuggestions(agent.id,[item.id]);
      if (panel.dialog.open) void refresh();
    } catch (e) {
      if (panel.dialog.open && suggestionAccessError(e)) problem(e,false);
      else flash("Check Suggestions to see if the original draft still needs to be discarded.");
    }
  };
  async function accept(item) {
    try {
      if (item.draft.kind==="skill") {
        const { writeSkill, improveSkill } = await import("./view-market.js");
        if(!panel.dialog.open) return;
        if(item.draft.replaces) improveSkill(item.draft.replaces,item.draft.text,done(item));
        else writeSkill(item.draft.text,done(item),item.draft.title,{key:"suggestion "+item.id});
      } else if (item.draft.kind==="remote") {
        const [{remoteSessions},index]=await Promise.all([import("./remote-watch.js"),request("/api/agents")]);
        const saved=index.agent_settings[agent.id],job=item.draft.jobs[0];
        if(!panel.dialog.open)return;
        const o=saved?.options;
        if(!o?.remote_computer || !o.remote_folder || saved.archived){
          status.replaceChildren(note("Set a remote folder in this agent’s workspace first.","warn"));
          return;
        }
        remoteSessions({index,target:o.remote_computer,folder:o.remote_folder,
          brief:job.task,presetHint:job.preset,onSent:done(item)});
      } else if (item.draft.kind==="work") {
        const { reviewWorkPlan } = await import("./work-plan.js");
        if(panel.dialog.open) reviewWorkPlan({agent, item, onStarted:done(item)});
      } else if(isNote(item.draft)) openEditor(item);
    } catch(e) { status.replaceChildren(note(failure(e),"error")); }
  }
  function card(item) {
    const d = item.draft, work = d.kind==="work", skill=d.kind==="skill";
    const source = item.project ? folders.find(f=>f.id===item.project)?.name || "Project unavailable" : "Personal workspace";
    const selected = !!message && item.message===message;
    const container = el("section",{class:"suggestion-card" + (selected?" selected":"")});
    const label = d.kind==="remote" ? "Review remote task" : work ? "Review Work plan" : skill ? (d.replaces ? "Review changes" : "Edit skill") : d.kind==="instructions" ? "Edit instructions" : "Edit memory";
    container.append(row(chip(d.replaces ? "Better skill" : kinds[d.kind]),sub(source+" · "+new Date(item.created*1000).toLocaleString()),
      d.learned && chip("From a look back"),selected && chip("From this reply","ok")),head(d.title));
    if(work || d.kind==="remote"){
      container.append(el("ol",{},...d.jobs.map(job=>el("li",{},el("strong",{text:job.purpose}),
        sub([job.project,job.agent,job.preset].filter(Boolean).join(" · ")),el("p",{text:job.task})))));
    } else container.append(el("p",{text:d.text}));
    const discard = action("Discard",()=>remove([item.id]),"quiet");
    if (hosted && !["fact","preference"].includes(d.kind)) {
      container.append(row(sub("Open Eva on the computer running it to use this draft."),discard));
    } else container.append(row(action(label,()=>accept(item),"primary"),discard));
    return container;
  }
  function draw(result) {
    hosted = result.hosted === true;
    // A setup has its own card under the reply that prepared it.
    const items = result.items.filter(i => i.draft.kind !== "setup");
    workspace.replaceChildren();
    status.replaceChildren();
    panel.foot.replaceChildren(close);
    if (!items.length) {
      workspace.append(head("No pending suggestions"),
        sub("When Eva drafts a note, skill or Work plan, you can review it here."));
      return;
    }
    workspace.append(sub("Review each draft before using it. Discarding a draft keeps the original chat."));
    const here = items.filter(i=>i.message===message), others=items.filter(i=>i.message!==message);
    if (message && !here.length) workspace.append(note("There are no pending suggestions from that answer."));
    workspace.append(...here.map(card));
    if (message && others.length) workspace.append(head("Other suggestions"));
    workspace.append(...others.map(card));
    workspace.append(sub("Drafts expire after 30 days. Each agent keeps up to 16 drafts plus 6 from reviews of finished work."));
    if(items.length>1) panel.foot.prepend(action("Discard all · "+items.length,()=>{
      const check=sheet("Discard these drafts?",{center:true});
      check.body.append(sub("Remove the "+items.length+" drafts shown here. Saved notes, skills and sessions stay unchanged."));
      check.foot.append(action("Cancel",check.close),action("Discard all",()=>{check.close();void remove(items.map(i=>i.id));},"danger"));
    },"quiet"));
  }
  async function refresh() {
    const n=++requests;
    status.replaceChildren(loading("Loading suggestions…"));
    try {
      const result = await listSuggestions(agent.id);
      if (n!==requests || !panel.dialog.open) return;
      const index = result.items.some(item=>item.project) ? await fetchProjects().catch(()=>null) : null;
      if (n!==requests || !panel.dialog.open) return;
      folders=index?.projects||[];
      draw(result);
    } catch(e) {
      if(n===requests && panel.dialog.open) problem(e,true);
    }
  }
  void refresh();
}
