// The only credential operation in this sheet is a gcloud sign-in check.
// The browser never has access to a Google token or the ADC file.
import { el } from "./dom.js";
import { currentSessionRevision } from "./api.js";
import { commandBox } from "./components.js";
import { action, chip, failure, field, head, loading, note, row, select, send, sheet, stack, sub } from "./studio.js";

const endpoint = "/api/agents/vertex";

export function openVertex({ useModel, refresh = () => {} }) {
  const revision = currentSessionRevision();
  const controller = new AbortController();
  const pane = sheet("Google Vertex AI", { onClose: () => controller.abort() });
  const active = () => pane.dialog.open && currentSessionRevision() === revision;
  let busy = false;
  const message = stack();
  const update = (node) => {
    message.replaceChildren(node);
    message.scrollIntoView({ block: "nearest" });
  };
  async function run(body, done) {
    if (busy || !active()) return;
    busy = true;
    const controls = [...pane.body.querySelectorAll("button:enabled,input:enabled,select:enabled")];
    controls.forEach(c => { c.disabled = true; });
    if (body.action !== "status") update(loading(body.action === "remove" ? "Removing model…" : "Checking your Google sign-in…"));
    try {
      const result = await send(endpoint,body,controller.signal);
      if (active()) done(result);
    } catch (e) {
      if (!active()) return;
      if (body.action === "status") pane.body.replaceChildren(message);
      update(note(failure(e),"error"));
    } finally {
      controls.forEach(c => { c.disabled = false; });
      busy = false;
    }
  }

  function show(data) {
    const saved=stack();
    const status=stack();
    const list=[...data.saved,...data.configured.map(r => ({ ...r, file:true }))];
    const first=list[0]?.target;
    const input=(key,value,placeholder,maxlength)=>el("input",{
      class:"studio-input",value,placeholder,
      attrs:{id:"vertex-"+key,maxlength,spellcheck:"false",autocomplete:"off",autocapitalize:"off"},
    });
    const project=input("project", data.project || first?.project || "", "example-project",30);
    const location=input("region",data.project ? data.location : first?.location || data.location, "global",48);
    const model=input("model",first?.model || "gemini-4-neon","Gemini model ID",100);
    const effort=select("Reasoning", [["","Model default"],["low","Low"],["medium","Medium"],["high","High"],["xhigh","Extra high"],["max","Max"]], first?.effort || "");
    const form=stack(
      head("Connect a model"),
      el("div",{class:"vertex-fields"}, field("Google Cloud project",project),field("Location",location),
        field("Gemini model ID",model),field("Reasoning",effort)),
      sub("Choose a model and region available to this project. Sending messages may use Google Cloud credits or incur charges."),
      row(action("Save model",save,"primary")),
    );

    function use(id){
      if (!active()) return;
      const error=useModel("harness","lane:"+id,"");
      if (error) update(note(error,"error"));
      else pane.close();
    }
    function renderList(){
      saved.replaceChildren();
      if(list.length) saved.append(head("Available in Chat and Work"));
      for(const entry of list){
        const {id,target:t,file}=entry;
        const buttons=row();
        const card=stack(row(el("strong",{text:t.model}),chip(file?"From eva.toml":"Saved")),
          sub([t.project,t.location,t.effort || "Model default",!file && id.slice(4,9)].filter(Boolean).join(" · ")),buttons);
        if(entry.enabled !== false) buttons.append(action("Use in chat",()=>use(id)));
        else buttons.append(chip("Disabled in Models","warn"));
        buttons.append(action("Copy settings",()=>{
          project.value=t.project;location.value=t.location;model.value=t.model;effort.value=t.effort;
          model.focus();
        },"quiet"));
        if(!file)buttons.append(action("Remove",()=>{
          const confirm=()=>run({action:"remove",id},()=>{
            list.splice(list.indexOf(entry),1);
            renderList();
            update(note("Model removed. Your Google sign-in is unchanged."));
            refresh();
          });
          buttons.replaceChildren(sub("Chats and sessions pinned to this model will need a new selection."),
            action("Keep",renderList),action("Remove model",confirm,"danger"));
        },"quiet"));
        saved.append(card);
      }
    }
    function checked(){
      status.replaceChildren(chip("Signed in","ok"),sub("Google accepted the credentials. Model access is checked when you send a message."));
    }
    function save(){
      const target={project:project.value.trim(),location:location.value.trim(),model:model.value.trim(),effort:effort.value};
      const found=list.find(r=>Object.keys(target).every(k=>target[k]===r.target[k]));
      if(found) {
        update(note(found.enabled===false?"This model is disabled in Models.":"These settings are already saved. Select Use in chat above."));
        return;
      }
      run({action:"save",target},result=>{
        checked();
        list.unshift({id:result.id,target});
        renderList();
        update(note("Model saved. Existing defaults stay in place."));
        saved.scrollIntoView({block:"start"});
        saved.querySelector("button")?.focus({preventScroll:true});
        refresh();
      });
    }
    renderList();
    status.replaceChildren(row(chip(data.stored ? "Sign-in file found" : "Sign-in unverified"),
      action("Check sign-in",()=>run({action:"check"},()=>{
        checked(); message.replaceChildren();
      }))), sub("Eva uses Application Default Credentials through gcloud on this computer."));
    const steps=el("details",{class:"studio-stack"},
      el("summary",{text:"Sign in or switch Google accounts"}),
      sub("In a terminal on the computer running Eva, use the Google Cloud CLI. Signing in replaces the current credentials for other apps that use them."),
      commandBox("gcloud auth application-default login"),
      sub("Complete sign-in in your browser. Never paste passwords or verification codes into Eva."));
    pane.body.replaceChildren(stack(status,steps,saved,form,message));
  }
  pane.foot.append(action("Done",pane.close));
  pane.body.append(loading("Looking for Google settings…"));
  void run({action:"status"},show);
}
