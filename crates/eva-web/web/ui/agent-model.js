// A named agent can pin a route for new chats. The selector and account are
// independent. Never substitute a similar model or the first available account.
import { el } from "./dom.js";
import { action, field, head, link, note, row, select, stack, sub } from "./studio.js";
import { directChatAccounts } from "./model-connections.js";

export const engineLabel = (key) => ({
  harness: "Eva Native", omp: "OMP", pi: "Pi", claude: "Claude Code",
  codex: "Codex", agy: "Antigravity", antigravity: "Antigravity", freehand: "FreeHand",
  classic: "Classic",
}[key] || key || "Chat default");

export function selectorOf(model) {
  return model?.model ? model.model + (model.effort ? ":" + model.effort : "") : "";
}
export function matchesModel(a, b) {
  return ["engine", "profile", "model"].every(k => (a?.[k] || "") === (b?.[k] || ""));
}
// The whole report is replaced on a refresh, including completion of the
// deferred OMP probe. Streaming a token doesn't invalidate these lookups.
const choicesFor = new WeakMap();
export function catalogChoices(report) {
  if (!Array.isArray(report?.catalog)) return [];
  if (choicesFor.has(report)) return choicesFor.get(report);
  const choices = [], seen = new Set();
  const accounts = new Map(["harness", "omp", "pi"].map(engine => [
    engine, new Map(directChatAccounts(report, engine).map(row => [row.id, row])),
  ]));
  for (const item of report?.catalog || []) {
    const direct = ["shared_provider", "api_connection"].includes(item.kind);
    const profile = direct || item.kind === "vendor_profile" ? item.connection_id : "";
    const route = ["lane", "omp_model", "omp_preset"].includes(item.kind) ? item.selector : "";
    const engines = direct ? [...accounts.keys()].filter(id => accounts.get(id).has(profile)) : [item.engine];
    for (const engine of engines) {
      if (!engine || ((direct || item.kind === "vendor_profile") && !profile)) continue;
      const model = { engine, profile, model: route, effort: "" };
      const key = JSON.stringify(model);
      if (seen.has(key)) continue;
      seen.add(key);
      const account = direct ? accounts.get(engine).get(profile) : null;
      const ready = !!(item.can_use_in_chat && item.ready && (!direct || account?.ready));
      const levels = ["lane", "omp_model"].includes(item.kind) ? item.thinking_levels || [] : [];
      const label = [engineLabel(engine), account?.label, item.provider_label, item.model_label || item.model || route]
        .filter((a,i,all) => a && all.indexOf(a) === i).join(" · ");
      choices.push({ model, label, ready, levels, detail: account?.detail || item.detail || "", item });
    }
  }
  choicesFor.set(report, choices);
  return choices;
}

export function modelFields(options, report, { title = "Model for new chats", fallback = null, onChange } = {}) {
  const choices = catalogChoices(report);
  const model = () => fallback ? options[fallback] : options.model;
  const set = value => { options[fallback || "model"] = value; };
  const filter = el("input", { type:"search", class:"studio-input", placeholder:"Find a model, preset or account", attrs:{"aria-label":"Search " + title.toLowerCase()} });
  const control = el("div", { class:"studio-stack" });
  const details = el("div", {class:"studio-stack"});
  function render() {
    const current = choices.findIndex(c => matchesModel(c.model, model()));
    const missing = current < 0 && !!model()?.engine;
    const search = filter.value.trim().toLowerCase();
    const entries = choices.map((c,i) => [String(i), c.label + (c.ready ? "" : " · Unavailable"), !c.ready])
      .filter(([i,text]) => Number(i) === current || text.toLowerCase().includes(search));
    const first = fallback ? "Off" : "Use the default chat route";
    const list = [["", first], ...(missing ? [["missing", model().model || model().profile || engineLabel(model().engine), true]] : []), ...entries];
    const value = current >= 0 ? String(current) : missing ? "missing" : "";
    const choose = select(title, list, value, key => {
      if (key === "missing") return;
      const c = key ? choices[Number(key)] : null;
      const effort = c?.levels.includes(c.item.default_thinking) ? c.item.default_thinking : "";
      set(c ? { ...c.model, effort } : {});
      onChange?.();
      render();
      control.querySelector("select").focus();
    });
    control.replaceChildren(field(title,choose));
    details.replaceChildren();
    if (missing || (current >= 0 && !choices[current].ready)) {
      details.append(note("This selection is unavailable. Eva will keep it and ask you to change it before sending.", "warn"));
    } else if (current >= 0) {
      const c = choices[current];
      const levels = c.levels;
      if (levels.length || model().effort) {
        const choices = [["","Model default"],...levels.map(k=>[k,k])];
        if (model().effort && !levels.includes(model().effort)) choices.push([model().effort,model().effort+" · Unavailable",true]);
        details.append(field("Reasoning",select("Reasoning",choices,model().effort || "",key=>{model().effort=key;})));
      }
      if (c.detail) details.append(sub(c.detail));
    } else if (!entries.length && search) {
      details.append(sub("No matching models."));
    } else {
      details.append(sub("Existing chats keep their route. You can change models in the composer."));
    }
  }
  filter.addEventListener("input",render);
  render();
  return el("div", { class:"agent-model-fields studio-stack" }, choices.length > 8 && filter, control, details,
    el("div",{class:"studio-row"},link("Manage models","#/models","quiet"),link("Add a local model","#/models?tab=local","quiet")));
}

// The active composer and the editor deliberately share this exact check.
// An engine default, a similarly named preset or a fresh account never match.
const explicitNative = m => m?.engine === "harness" &&
  ((!m.profile && /^lane:[^:]+$/.test(m.model)) ||
   (!m.model && /^(?:shared:.+|mc_[0-9a-f]{32})$/.test(m.profile)));
export function activeRoutes(o,agent,profile,selector,report) {
  if (agent !== "harness" || !explicitNative(o?.model) || (o.model.profile||"") !== (profile||"") ||
      (!profile && selectorOf(o.model) !== selector) ||
      (!o.fallbacks?.length && !o.worker_model?.engine)) return null;
  const name = m => {
    const entry = catalogChoices(report).find(c=>matchesModel(c.model,m));
    const label = entry?.item.model || entry?.item.model_label || m.model || m.profile;
    return (entry?.ready ? "" : "Unavailable · ") + label;
  };
  return { backups:(o.fallbacks||[]).map(name), worker:o.worker_model?.engine ? name(o.worker_model) : "" };
}

export function agentModelFields(options,report) {
  const sources = catalogChoices(report).filter(c=>explicitNative(c.model));
  const alternatives = stack();
  options.fallbacks ||= [];
  options.worker_model ||= {};
  const picked = m=>sources.findIndex(c=>matchesModel(m,c.model));
  const label = c=>c.label.replace(/^Eva Native · /,"") + (c.ready?"":" · Unavailable");
  const option = i=> {
    const c=sources[Number(i)];
    const effort=c?.levels.includes(c.item.default_thinking) ? c.item.default_thinking : "";
    return c ? {...c.model,effort} : {};
  };
  function choice(labelText,m,placeholder,change,exclude=[]) {
    const index=picked(m);
    const missing=index<0 && !!m?.engine;
    const rows=[["",placeholder]];
    if (missing) rows.push(["missing",m.model||m.profile||"Unavailable",true]);
    sources.forEach((c,i)=>{
      if (i===index || !exclude.some(x=>matchesModel(x,c.model))) rows.push([String(i),label(c),!c.ready]);
    });
    const picker=select(labelText,rows,missing?"missing":index<0?"":String(index),key=>{
      if (key==="missing") return;
      change(key?option(key):{});
      render();
      const items=alternatives.querySelectorAll("select");
      (Array.from(items).find(s=>s.getAttribute("aria-label")===labelText)||items[0])?.focus();
    });
    const line=el("div",{class:"agent-route-choice"},field(labelText,picker));
    const levels=sources[index]?.levels||[];
    if (levels.length || m?.effort) {
      const choices=[["","Default"],...levels.map(k=>[k,k])];
      if (m.effort && !levels.includes(m.effort)) choices.push([m.effort,m.effort+" · Unavailable",true]);
      line.append(field("Reasoning",select(labelText+" reasoning",choices,m.effort||"",v=>m.effort=v)));
    }
    return line;
  }
  function render() {
    const backups=options.fallbacks;
    const configured=backups.length || options.worker_model?.engine;
    alternatives.replaceChildren();
    if (!explicitNative(options.model)) {
      alternatives.append(sub("Select a specific Eva Native model to choose backups or use a different model for workers."));
      if (configured) alternatives.append(row(action("Clear alternate models",()=>{
        options.fallbacks=[];options.worker_model={};render();
      },"quiet")));
      return;
    }
    const context=el("input",{class:"studio-input",type:"number",min:2048,max:1048576,step:1,placeholder:"Auto",value:options.context_window||"",
      attrs:{"aria-label":"Working context in tokens"}});
    context.addEventListener("input",()=>{
      options.context_window=context.validity.valid ? Number(context.value||0) : context.value;
      context.setAttribute("aria-invalid",String(!context.validity.valid));
    });
    alternatives.append(field("Working context in tokens",context,
      "Auto uses 65,536 tokens for Vertex and 8,192 for unknown servers. For this model only, enter a known limit or leave it blank. A smaller detected limit takes priority."));
    alternatives.append(head("Backup models"),sub("For direct chats on this computer. If a model fails before answering or using a tool, Eva tries the next one in order."));
    const used=[options.model,...backups];
    for (const [i,entry] of backups.entries()) {
      const move=to=>{
        const item=backups.splice(i,1)[0];backups.splice(to,0,item);render();
        alternatives.querySelectorAll(".agent-backup")[to]?.querySelector("select")?.focus();
      };
      const remove=()=>{backups.splice(i,1);render();alternatives.querySelector("select")?.focus()};
      const box=stack(choice("Backup "+(i+1),entry,"Remove this backup",v=>{
        if(v.engine) backups[i]=v;else backups.splice(i,1);
      },used), row(i>0 && action("Move up",()=>move(i-1),"quiet"),
        i+1<backups.length && action("Move down",()=>move(i+1),"quiet"),
        action("Remove",remove,"quiet")));
      box.classList.add("agent-backup");
      if (matchesModel(entry,options.model)) box.prepend(note("This is the main model. Choose another backup or remove it.","warn"));
      alternatives.append(box);
    }
    if (backups.length<3) {
      if (sources.some(c=>c.ready&&!used.some(x=>matchesModel(x,c.model)))) {
        alternatives.append(choice("Add a backup",{},"Select another model…",v=>{if(v.engine)backups.push(v)},used));
      } else alternatives.append(row(sub("No more models available."),link("Add a model","#/connections","quiet")));
    }
    alternatives.append(head("Delegation"),
      choice("Worker model",options.worker_model,"Use the coordinator’s current model",v=>options.worker_model=v),
      sub("Workers receive their assignments and can read files in the project. Only the coordinator can make changes."));
    if (configured) alternatives.append(note("Backups can receive the chat history, agent notes and project context. Each model uses its own account and may use credits. Changing the chat model or reasoning pauses these routes."));
  }
  const main=modelFields(options,report,{onChange:()=>{options.context_window=0;render();}});
  render();
  return stack(main,alternatives);
}
