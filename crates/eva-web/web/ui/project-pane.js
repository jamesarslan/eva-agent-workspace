// Files are fetched only while this panel is open. They never enter the
// prompt, the agent screen, a draft, browser storage or a tool response.
import { el } from "./dom.js";
import { icon } from "./components.js";
import { action, chip, failure, head, link, loading, nav, note, row, send, stack, sub } from "./studio.js";

const size = n => n < 1024 ? n + " B" : n < 1048576 ? Math.ceil(n / 1024) + " KB" :
  (n / 1048576).toFixed(1) + " MB";

export function filesPane(project, selected) {
  const box = stack();
  box.classList.add("agent-files");
  let pending, timer, closed = false;
  function cancel() {
    clearTimeout(timer);
    pending?.abort();
  }
  if (!project || project.sandbox_enabled || project.shown === false) {
    box.append(head("Project files"),sub(!project ? "Choose a project in Chat to look through its files." :
      "Files are unavailable for this project. Choose a visible project outside a sandbox."),
      row(link("Manage projects","#/work")));
    return {box,dispose:cancel};
  }
  let path = selected?.slice(0,-1) || [], file = selected?.at(-1) || "";
  const filter = el("input",{class:"studio-input",type:"search",placeholder:"Filter this folder",
    attrs:{"aria-label":"Filter this folder",maxlength:256}});
  const crumbs = el("div",{class:"studio-row agent-breadcrumb",attrs:{"aria-label":"Folder path"}});
  const result = stack();
  const refresh = action("Refresh",()=>read(),"quiet","refresh");
  box.append(head("Project files",refresh),crumbs,filter,result,
    sub("Local preview only. Hidden items, links and private folders are excluded."));
  function open(next, name = "") {
    if (path.join("/") !== next.join("/")) filter.value = "";
    path = next;
    file = name;
    void read(true);
  }
  function trail() {
    crumbs.replaceChildren(action(project.name,()=>open([]),"quiet","folder"));
    path.forEach((folder,i)=>{
      crumbs.append(sub("/"),action(folder,()=>open(path.slice(0,i+1)),"quiet"));
    });
    if (file) crumbs.append(sub("/"),el("strong",{text:file}));
    filter.hidden=Boolean(file);
  }
  async function read(focus=false) {
    cancel();
    const request = new AbortController();
    pending = request;
    trail();
    result.replaceChildren(loading(file ? "Opening file…" : "Reading folder…"));
    try {
      const body = file ? {project:project.id,path,file} : {project:project.id,path,filter:filter.value.trim()};
      const data = await send("/api/agents/project-files",body,request.signal);
      if (closed || request.signal.aborted) return;
      result.replaceChildren();
      if (file) {
        const back = action("Back to folder",()=>open(path),"quiet","up");
        result.append(row(back,chip(size(data.bytes))));
        if (typeof data.text==="string") {
          const preview=el("pre",{class:"agent-file-text",tabIndex:0,text:data.text,
            attrs:{"aria-label":"Text in "+file}});
          result.append(preview);
          if (!data.text) result.append(sub("Empty file"));
        } else if (typeof data.image==="string" && /^data:image\/(?:jpeg|png|webp);base64,/.test(data.image)) {
          result.append(el("img",{class:"agent-file-picture",attrs:{src:data.image,alt:file}}));
        } else result.append(note("This file has no preview."));
        if (focus) back.focus({preventScroll:true});
      } else {
        const list=el("div",{class:"agent-folder-list"});
        if (path.length) list.append(action("Parent folder",()=>open(path.slice(0,-1)),"quiet","up"));
        for (const entry of data.entries) {
          list.append(el("button",{type:"button",class:"agent-file-row",on:{
            click:()=>entry.folder?open([...path,entry.name]):open(path,entry.name)
          }},icon(entry.folder?"folder":"notice-page"),el("span",{text:entry.name}),
          entry.folder?icon("forward"):sub(size(entry.bytes))));
        }
        if (!data.entries.length) list.append(sub(filter.value?"No matching items.":"No visible files in this folder."));
        result.append(list);
        if (data.more) result.append(note("This list is limited. Type part of a name to narrow it down."));
        if (focus) filter.focus({preventScroll:true});
      }
      if (focus) box.closest(".agent-dock-body").scrollTop = 0;
    } catch (e) {
      if (closed || request.signal.aborted) return;
      result.replaceChildren(note(failure(e),"error"));
      if (file || path.length) result.append(row(action("Back to folder",()=>open(file?path:path.slice(0,-1)),"quiet","up")));
    }
  }
  filter.oninput=()=>{
    cancel();
    timer=setTimeout(()=>read(),135);
  };
  void read();
  return {box,dispose(){closed=true;cancel();}};
}

function fileFrom(tool) {
  if (tool.failed || !["write_file","edit_file","read_file"].includes(tool.name)) return null;
  const match = /^(?:Wrote|Edited|Read) (.+)$/.exec(tool.summary);
  if (!match || match[1].includes("…")) return null;
  const names = match[1].split(/[\\/]/);
  if (names.some(n=>!n || n.startsWith(".") || n.includes(":"))) return null;
  return names;
}

function isEdit(tool) {
  return !tool.failed && ["write_file","edit_file","apply_patch"].includes(tool.name);
}
const isProblem = item => Boolean(item.failed);
const millis = n => n >= 1000 ? (n/1000).toFixed(1)+" s" : n+" ms";

// Reuse the same bounded, redacted tool receipts shown under each reply.
// A path from a summary is only a shortcut. Opening one is always a click.
export function reviewPane(context,openFile) {
  const box = stack();
  const content = stack();
  let active = "all";
  function refresh(ctx) {
    const groups = [];
    let omitted = 0;
    for (const message of ctx.messages || []) {
      if (message.sender !== "assistant") continue;
      omitted += message.tools_used_omitted || 0;
      if (message.tools_used?.length) groups.push(message);
    }
    const tools = groups.flatMap(m=>m.tools_used);
    const filters = {all:()=>true, edits:isEdit, problems:isProblem};
    const options = [["all","All",tools.length],["edits","Edits",tools.filter(isEdit).length],
      ["problems","Failed",tools.filter(isProblem).length]];
    function paint() {
      const controls=nav(options,active,key=>{
        active=key;
        paint();
        content.querySelector('[aria-pressed="true"]')?.focus({preventScroll:true});
      },"Review actions");
      content.replaceChildren(controls);
      if (ctx.busy) content.append(sub("The current turn will appear here when it finishes."));
      if (omitted) content.append(note(omitted+" more actions were omitted from the saved summaries."));
      if (!groups.length) {
        content.append(sub("When a reply includes tool results, you can review them here."));
        return;
      }
      if (!tools.some(filters[active])) {
        content.append(sub(active==="edits"?"No direct file edits recorded.":"No failed actions recorded."));
        return;
      }
      for (const msg of [...groups].reverse()) {
        const actions=msg.tools_used.filter(filters[active]);
        if (!actions.length) continue;
        const section=el("section",{class:"agent-receipts"});
        const when=new Date(msg.created_at);
        section.append(row(el("strong",{text:msg.model_used || ctx.agent.name}),
          Number.isFinite(when.getTime())&&sub(when.toLocaleString())));
        for (const item of actions) {
          const path=ctx.project&&!ctx.project.sandbox_enabled&&fileFrom(item);
          const title=item.summary||item.name;
          const contents=[icon(item.failed?"notice-info":isEdit(item)?"notice-draft":"notice-task"),
            stack(el("span",{text:title}),sub([item.failed?"Failed":"",item.name,
              Number.isFinite(item.duration_ms)&&millis(item.duration_ms)].filter(Boolean).join(" · ")))];
          if (path) section.append(el("button",{class:"agent-receipt",type:"button",
            title:"Open the current project file",on:{click:()=>openFile(path)}},contents,icon("forward")));
          else section.append(el("div",{class:"agent-receipt"+(item.failed?" failed":"")},contents));
        }
        content.append(section);
      }
    }
    paint();
  }
  box.append(head("Review actions"),sub("Saved results in this chat. Edits count direct file changes. Commands can also change files."),content);
  refresh(context);
  return {box,refresh};
}
