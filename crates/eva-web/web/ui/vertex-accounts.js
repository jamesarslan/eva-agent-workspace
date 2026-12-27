// Connects Gemini on Google Vertex AI with an API key (vault or local file path),
// a service account JSON file path, or the computer's gcloud sign-in. Pasted keys and
// credential file paths are sent once, never kept in drafts, and never returned to the page.
import { el, formatDateTime } from "./dom.js";
import { currentSessionRevision } from "./api.js";
import { commandBox } from "./components.js";
import { openDraft, restoreScroll, takeDraft } from "./drafts.js";
import { action, chip, failure, field, head, loading, nav, note, row, select, send, sheet, stack, sub } from "./studio.js";

const endpoint = "/api/agents/vertex";
const savedKeyPlaceholder = "Saved. Leave empty to use it again.";

export function openVertex({ useModel, refresh = () => {}, draft = null }) {
  draft ||= takeDraft("vertex");
  const revision = currentSessionRevision();
  const controller = new AbortController();
  let clearKey = () => {};
  const pane = sheet("Google Vertex AI", { onClose: () => { clearKey(); controller.abort(); } });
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
    if (body.action !== "status") {
      const waitText = body.action === "remove" ? "Removing model…"
        : (body.action === "save_key" || body.action === "save_key_file") ? "Asking Google…"
        : body.action === "save_credentials_file" ? "Checking your service account…"
        : "Checking your Google sign-in…";
      update(loading(waitText));
    }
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
    const content = stack();
    const list = [...(data.saved || []), ...(data.configured || []).map(r => ({ ...r, file: true }))];
    let keySaved = Boolean(data.key_saved);
    const hasKey = list.some(r => Boolean(r.key));
    const hasSa = list.some(r => Boolean(r.service_account));
    const hasGoogle = list.some(r => !r.key && !r.service_account);
    let mode = hasKey ? "key" : hasSa ? "service_account" : hasGoogle ? "google" : "key";
    const first = list[0]?.target;
    const firstGoogle = list.find(r => !r.key && !r.service_account)?.target;
    const input=(key,value,placeholder,maxlength)=>el("input",{
      class:"studio-input",value,placeholder,
      attrs:{id:"vertex-"+key,maxlength,spellcheck:"false",autocomplete:"off",autocapitalize:"off"},
    });
    const keyFile = input("key-file", "", "~/keys/vertex.key", 512);
    const credsFile = input("credentials-file", "", "~/keys/service-account.json", 512);
    const saProject = input("sa-project", "", "Leave empty to read from JSON", 30);
    const apiKey = el("input", {
      class: "studio-input",
      placeholder: keySaved ? savedKeyPlaceholder : "",
      attrs: { id: "vertex-api-key", type: "password", autocomplete: "off", spellcheck: "false", autocapitalize: "off" },
    });
    clearKey = () => {
      apiKey.value = "";
      keyFile.value = "";
      credsFile.value = "";
      saProject.value = "";
    };
    const syncKeyState = (has) => {
      keySaved = Boolean(has);
      apiKey.placeholder = keySaved ? savedKeyPlaceholder : "";
    };
    const project = input("project", data.project || firstGoogle?.project || "", "example-project", 30);
    const location = input("region", data.project ? data.location : firstGoogle?.location || data.location || "global", "global", 48);
    const model=input("model",first?.model || "gemini-4-neon","Gemini model ID",100);
    const names={low:"Low",medium:"Medium",high:"High",xhigh:"Extra high",max:"Max"};
    const effort=select("Reasoning", [["","Model default"]], "");
    function showLevels(levels,wanted){
      effort.replaceChildren(...[["","Model default"],...levels.map(l=>[l,names[l] || l])]
        .map(([value,text])=>el("option",{value,text})));
      effort.value=wanted;
    }
    // The wanted level, or the nearest weaker one that the model takes.
    function nearest(levels,wanted){
      const order=Object.keys(names);
      return levels.filter(l=>order.indexOf(l)<=order.indexOf(wanted)).at(-1) || levels[0] || "";
    }
    // Each model takes its own levels, so ask again whenever the model changes. The choice stays
    // on screen until the answer arrives, and when none does.
    async function offerLevels(wanted=effort.value, fresh=false){
      const asked=model.value.trim();
      showLevels(wanted ? [wanted] : [],wanted);
      const answer=await send(endpoint,{action:"levels",model:asked},controller.signal).catch(()=>null);
      if(!answer || !active() || model.value.trim()!==asked) return;
      const levels=answer.levels || [];
      const unchanged=!pane.draft.dirty();
      const preferred = fresh ? ["high", "medium", "low"].find(name => levels.includes(name)) : "";
      showLevels(levels,effort.value ? nearest(levels,effort.value) : preferred || "");
      if(unchanged) pane.draft.rebase();
    }
    model.addEventListener("change",()=>offerLevels());

    const keyFileField = field(
      "Path to API key file (one line)",
      keyFile,
      "Eva keeps the path in eva.toml and reads the file when needed. Leave empty to paste a key below.",
    );
    const credsFileField = field(
      "Path to service account JSON file",
      credsFile,
      "A JSON file with \"type\": \"service_account\". Eva keeps the path and passes it only to gcloud.",
    );
    const saProjectField = field("Google Cloud project (optional)", saProject);
    const apiKeyField = field(
      "API key",
      apiKey,
      "Eva keeps it in the credential vault of this computer and never shows it again. Google Cloud charges for use.",
    );
    const projectField = field("Google Cloud project", project);
    const locationField = field("Location", location);
    const modelField = field("Gemini model ID", model);
    const effortField = field("Reasoning", effort);
    const keyForm = stack();
    const saForm = stack();
    const googleForm = stack();
    const modes = [
      ["key", "API key"],
      ["service_account", "Service account file"],
      ["google", "Google sign-in (runs out from time to time)"],
    ];
    const switcher = nav(modes, mode, next => {
      if (next === mode) return;
      mode = next;
      message.replaceChildren();
      renderMode();
    }, "Sign-in method");

    function use(id){
      if (!active()) return;
      const error=useModel("harness","lane:"+id,"");
      if (error) update(note(error,"error"));
      else pane.close();
    }
    const shortId = (id) => (id.includes("_") ? id.split("_")[1] : id).slice(0, 5);
    function renderList(){
      saved.replaceChildren();
      if(list.length) saved.append(head("Available in Chat and Work"));
      for(const entry of list){
        const { id, target: t, file, key, service_account } = entry;
        const buttons=row();
        const authLabel = key ? "API key" : service_account ? "Service account" : t.project;
        const card = stack(
          row(el("strong", { text: t.model }), chip(file ? "From eva.toml" : "Saved")),
          sub([authLabel, t.location, t.effort || "Model default", !file && shortId(id)].filter(Boolean).join(" · ")),
          buttons,
        );
        if(entry.enabled !== false) buttons.append(action("Use in chat",()=>use(id)));
        else buttons.append(chip("Disabled in Models","warn"));
        buttons.append(action("Copy settings",()=>{
          const targetMode = key ? "key" : service_account ? "service_account" : "google";
          if (mode !== targetMode) {
            mode = targetMode;
            message.replaceChildren();
            renderMode();
          }
          if (service_account) {
            saProject.value = "";
            location.value = t.location || "global";
          } else if (!key) {
            project.value = t.project;
            location.value = t.location;
          }
          model.value = t.model;
          offerLevels(t.effort);
          model.focus();
        },"quiet"));
        if(!file)buttons.append(action("Remove",()=>{
          const confirm = () => run({ action: "remove", id }, result => {
            list.splice(list.indexOf(entry),1);
            if (result?.key_removed) syncKeyState(false);
            renderList();
            update(note(result?.key_removed ? "Model and API key removed."
              : key ? "Model removed."
              : "Model removed. Your Google sign-in is unchanged."));
            refresh();
          });
          buttons.replaceChildren(
            sub("Chats and sessions pinned to this model will need a new selection."),
            action("Keep", renderList),
            action("Remove model", confirm, "danger"),
          );
        },"quiet"));
        saved.append(card);
      }
    }
    const accepted=at=>"Google accepted the credentials. Last check: "+formatDateTime(at)+". Model access is checked when you send a message.";
    function checked(){
      status.replaceChildren(row(chip("Signed in","ok"),recheck()),sub(accepted(Date.now())));
    }
    function saveKey() {
      const filePath = keyFile.value.trim();
      const key = apiKey.value.trim();
      const modelId = model.value.trim();
      const effortVal = effort.value;
      if (filePath && key) {
        update(note("Use either a key file path or a pasted API key, not both.", "error"));
        keyFile.focus();
        return;
      }
      if (filePath) {
        run({ action: "save_key_file", path: filePath, model: modelId, effort: effortVal }, result => {
          keyFile.value = "";
          const entry = {
            id: result.id,
            key: true,
            file: true,
            target: { project: "", location: "global", model: modelId, effort: result.effort ?? effortVal },
          };
          const at = list.findIndex(r => r.id === result.id);
          if (at >= 0) list[at] = entry;
          else list.unshift(entry);
          renderList();
          const msg = "API key file saved to eva.toml. This key also has the other Gemini 4 models: choose one in Chat or Work."
            + (result.warning ? " " + result.warning : "");
          update(note(msg, result.warning ? "warn" : undefined));
          pane.draft.rebase();
          saved.scrollIntoView({ block: "start" });
          saved.querySelector("button")?.focus({ preventScroll: true });
          refresh();
        });
        return;
      }
      if (!key && !keySaved) {
        update(note("Paste an API key or enter a key file path first.", "error"));
        apiKey.focus();
        return;
      }
      const body = { action: "save_key", ...(key ? { key } : {}), model: modelId, effort: effortVal };
      run(body, result => {
        apiKey.value = "";
        syncKeyState(true);
        const entry = {
          id: result.id,
          key: true,
          target: { project: "", location: "global", model: modelId, effort: result.effort ?? effortVal },
        };
        const at = list.findIndex(r => r.id === result.id);
        if (at >= 0) list[at] = entry;
        else list.unshift(entry);
        renderList();
        update(note("Model saved. This key also has the other Gemini 4 models: choose one in Chat or Work."));
        pane.draft.rebase();
        saved.scrollIntoView({ block: "start" });
        saved.querySelector("button")?.focus({ preventScroll: true });
        refresh();
      });
    }
    function saveServiceAccount() {
      const filePath = credsFile.value.trim();
      if (!filePath) {
        update(note("Enter the path to your service account JSON file.", "error"));
        credsFile.focus();
        return;
      }
      const locationVal = location.value.trim() || "global";
      const modelId = model.value.trim();
      const effortVal = effort.value;
      const body = {
        action: "save_credentials_file",
        path: filePath,
        project: saProject.value.trim(),
        location: locationVal,
        model: modelId,
        effort: effortVal,
      };
      run(body, result => {
        credsFile.value = "";
        saProject.value = "";
        const entry = {
          id: result.id,
          service_account: true,
          file: true,
          target: { project: "", location: result.location || locationVal, model: modelId, effort: result.effort ?? effortVal },
        };
        const at = list.findIndex(r => r.id === result.id);
        if (at >= 0) list[at] = entry;
        else list.unshift(entry);
        renderList();
        const msg = "Service account file saved to eva.toml." + (result.warning ? " " + result.warning : "");
        update(note(msg, result.warning ? "warn" : undefined));
        pane.draft.rebase();
        saved.scrollIntoView({ block: "start" });
        saved.querySelector("button")?.focus({ preventScroll: true });
        refresh();
      });
    }
    function save(){
      const target={project:project.value.trim(),location:location.value.trim(),model:model.value.trim(),effort:effort.value};
      const found = list.find(r => !r.key && !r.service_account && Object.keys(target).every(k => target[k] === r.target[k]));
      if(found) {
        update(note(found.enabled===false?"This model is disabled in Models.":"These settings are already saved. Select Use in chat above."));
        return;
      }
      run({action:"save",target},result=>{
        checked();
        list.unshift({id:result.id,target:{...target,effort:result.effort ?? target.effort}});
        renderList();
        update(note("Model saved. Existing defaults stay in place."));
        pane.draft.rebase();
        saved.scrollIntoView({block:"start"});
        saved.querySelector("button")?.focus({preventScroll:true});
        refresh();
      });
    }
    renderList();
    const recheck=()=>action("Check sign-in",()=>run({action:"check"},()=>{
      checked(); message.replaceChildren();
    }));
    const last=data.checked;
    const [label,tone,detail]=data.gcloud_missing
      ? ["gcloud not found","warn","Google credentials found, but gcloud is not available to Eva. Install the Google Cloud CLI, or add its folder to the PATH of the Eva service and restart Eva."]
      : last?.ok ? ["Signed in","ok",accepted(last.at*1000)]
      : last ? ["Check failed","warn",last.problem+" Last check: "+formatDateTime(last.at*1000)+"."]
      : [data.stored ? "Google sign-in found" : "Not checked","","Eva uses the Google Cloud sign-in that gcloud keeps on this computer. It never copies it."];
    status.replaceChildren(row(chip(label,tone),recheck()),sub(detail));
    const steps=el("details",{class:"studio-stack"},
      el("summary",{text:"Sign in or switch Google accounts"}),
      sub("In a terminal on the computer running Eva, use the Google Cloud CLI. Signing in replaces the current credentials for other apps that use them."),
      commandBox("gcloud auth application-default login"),
      sub("Complete sign-in in your browser. Never paste passwords or verification codes into Eva."));
    function renderMode() {
      [...switcher.querySelectorAll("button")].forEach((b, i) =>
        b.setAttribute("aria-pressed", String(modes[i][0] === mode)));
      if (mode === "key") {
        keyForm.replaceChildren(
          head("Connect a model"),
          keyFileField,
          apiKeyField,
          el("div", { class: "vertex-fields" }, modelField, effortField),
          row(action("Save", saveKey, "primary")),
        );
        content.replaceChildren(saved, keyForm, message);
      } else if (mode === "service_account") {
        saForm.replaceChildren(
          head("Connect a service account"),
          credsFileField,
          el("div", { class: "vertex-fields" }, saProjectField, locationField, modelField, effortField),
          sub("Project is read from the JSON file when left empty. Requires gcloud; otherwise use an API key."),
          row(action("Save", saveServiceAccount, "primary")),
        );
        content.replaceChildren(saved, saForm, message);
      } else {
        googleForm.replaceChildren(
          head("Connect a model"),
          el("div", { class: "vertex-fields" }, projectField, locationField, modelField, effortField),
          sub("Choose a model and region available to this project. Sending messages may use Google Cloud credits or incur charges."),
          row(action("Save model", save, "primary")),
        );
        content.replaceChildren(status, steps, saved, googleForm, message);
      }
    }
    const fields={project,location,model,effort};
    // Never include apiKey, keyFile, credsFile, or saProject in draft snapshots or comparisons.
    const values = () => ({ mode, project: project.value, location: location.value, model: model.value, effort: effort.value });
    showLevels(first?.effort ? [first.effort] : [],first?.effort || "");
    renderMode();
    pane.body.replaceChildren(stack(switcher, content));
    pane.draft = openDraft("vertex", {
      label: "Google Vertex AI",
      root: pane.dialog,
      snapshot: () => ({ ...values(), scroll: pane.body.scrollTop }),
      compare: values,
    });
    // The effort goes last: its list depends on the model.
    if (draft) {
      if (draft.data.mode === "key" || draft.data.mode === "service_account" || draft.data.mode === "google") {
        mode = draft.data.mode;
        renderMode();
      }
      for (const key of ["project", "location", "model"]) {
        if (typeof draft.data[key] === "string") fields[key].value = draft.data[key];
      }
    }
    void offerLevels(draft ? draft.data.effort || "" : effort.value, !draft && !first);
    if(draft) restoreScroll(pane.body,draft.data.scroll);
  }
  pane.foot.append(action("Done",pane.cancel));
  pane.body.append(loading("Looking for Google settings…"));
  void run({action:"status"},show);
}
