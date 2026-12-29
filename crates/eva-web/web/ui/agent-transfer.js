// Portable templates describe an agent. They cannot select a machine,
// account, model, folder, executable, browser, network service or grant.
import { el } from "./dom.js";
import { avatars, styles } from "./companions.js";
import { action, check, failure, field, loading, note, row, send, sheet, stack, sub } from "./studio.js";

export function download(name, text, type = "text/markdown") {
  const url = URL.createObjectURL(new Blob([text],{type}));
  const save = el("a",{href:url,download:name});
  save.click();
  setTimeout(()=>URL.revokeObjectURL(url),2000);
}

function portable(agent, options) {
  return { format:"eva-agent-1", name:agent.name, role:agent.role,
    instructions:agent.instructions, style:options.style, avatar:options.avatar, color:options.color };
}

export async function readNotes(edit) {
  if (edit.memory) return {memory:edit.memory};
  if (!edit.id) return {memory:{preferences:"",facts:""}};
  const response = await send("/api/agents/" + encodeURIComponent(edit.id) + "/memory",{});
  if (response.revision !== edit.revision) throw Error("Agent settings changed. Close this editor and reopen it.");
  return response;
}

export function exportAgent(edit) {
  const ui = sheet("Export a template",{center:true});
  const data = portable(edit,edit.options);
  const preview=el("pre",{class:"agent-export"});
  const status=stack();
  const draw=()=>preview.textContent=JSON.stringify(data,null,2);
  const save=action("Download template",()=>{
    download(edit.id+".eva.json",JSON.stringify(data,null,2)+"\n","application/json");
    ui.close();
  },"primary");
  const notes = check("Include private notes",false,async(v,input)=>{
    if (!v) {
      delete data.memory;
      status.replaceChildren();
      draw(); return;
    }
    input.disabled=save.disabled=true;
    status.replaceChildren(loading("Reading notes…"));
    try {
      data.memory = (await readNotes(edit)).memory;
      status.replaceChildren(note("Anyone with the file can read these notes. Keep the downloaded file private.","warn"));
    } catch(e) {input.checked=false;status.replaceChildren(note(failure(e),"error"));}
    finally { input.disabled=save.disabled=false; draw(); }
  },"Preferences and facts stay out of the template unless you include them.");
  ui.body.append(sub("Review the current text before saving. Access, models, accounts, browser data, files and chat history stay on this computer."));
  if (edit.options.tools) ui.body.append(check("Include selected skill names",true,v=>{
    if (v) data.skill_names=edit.options.tools.skills.slice(); else delete data.skill_names;
    draw();
  },"Only names are included. Review matching skills on the other computer."));
  if (edit.options.tools) data.skill_names=edit.options.tools.skills.slice();
  ui.body.append(notes,status,preview);
  ui.foot.append(action("Cancel",ui.close,"quiet"),save);
  draw();
}

const clean=(value,n)=>typeof value==="string" && Array.from(value).length<=n && !/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/.test(value);
export async function loadTemplate(file) {
  if (!file || file.size > 100000) throw Error("Choose an Eva template under 100 KB.");
  const a = JSON.parse(await file.text());
  if (!a || a.format !== "eva-agent-1" || !clean(a.name,100) || !clean(a.role,260)
      || !clean(a.instructions,16000) || new TextEncoder().encode(a.instructions).length>16000 ||
      !styles.some(([key])=>key===a.style) || !avatars.some(([key])=>key===a.avatar) ||
      typeof a.color!=="string" || !/^#[0-9a-f]{6}$/i.test(a.color)) throw Error("Choose a template exported from Eva.");
  const data=portable(a,a);
  if (a.memory) {
    if (!clean(a.memory.preferences,1375)||!clean(a.memory.facts,2200)) throw Error("Invalid notes.");
    data.memory={preferences:a.memory.preferences,facts:a.memory.facts};
  }
  if (a.skill_names!==undefined) {
    if (!Array.isArray(a.skill_names) || a.skill_names.length>256 ||
        a.skill_names.some(s=>!clean(s,200) || !s.trim() || /[\r\n\t]/.test(s))) throw Error("Invalid skill list.");
    data.skill_names=[...new Set(a.skill_names)];
  }
  return data;
}

// Show the entire proposed change, including the text that it will replace.
// The outer agent editor is the only screen with a Save button.
export function markdownActions(filename, read, apply, limit, bytes=false) {
  const file=el("input",{type:"file",accept:".md,.txt,text/markdown,text/plain",hidden:true});
  const status=stack();
  file.onchange=async()=>{
    const chosen=file.files[0];file.value="";
    if(!chosen)return;
    try {
      if(chosen.size>100000) throw Error("Choose a text file under 100 KB.");
      const text=new TextDecoder("utf-8",{fatal:true}).decode(await chosen.arrayBuffer());
      if(!clean(text,100000)) throw Error("Use a plain text Markdown file.");
      if(!file.isConnected)return;
      const panel=sheet("Import "+filename,{size:"wide"});
      const current=read(), area=el("textarea",{class:"studio-input",rows:14});
      const hint=sub("");
      const use=action("Use in editor",()=>{apply(area.value);panel.close();},"primary");
      const update=()=>{
        const n=bytes?new TextEncoder().encode(area.value).length:Array.from(area.value).length;
        hint.textContent=n+" / "+limit+(bytes?" bytes":" characters");
        area.setAttribute("aria-invalid",String(n>limit));
        use.disabled=n>limit || !area.value.trim();
      };
      area.value=text;
      area.oninput=update;
      panel.body.append(note("Check the source and remove keys and private details. This will replace the text in the editor. Save the agent to apply it.","warn"));
      if(current.trim()){
        const append=check("Keep current text above the new text",false,v=>{
          const prefix=current.trimEnd()+"\n\n";
          if(v)area.value=prefix+area.value;
          else if(area.value.startsWith(prefix))area.value=area.value.slice(prefix.length);
          update();
        });
        panel.body.append(el("details",{},el("summary",{text:"Current text"}),el("pre",{class:"agent-export",text:current})),append);
      }
      panel.body.append(field("Review "+filename,area),hint);
      panel.foot.append(action("Cancel",panel.close,"quiet"),use);
      update();
    } catch(e) {status.replaceChildren(note(failure(e),"error"));}
  };
  return stack(row(file,action("Import "+filename,()=>{status.replaceChildren();file.click();},"quiet"),
    action("Download "+filename,()=>download(filename,read()),"quiet")),status);
}
