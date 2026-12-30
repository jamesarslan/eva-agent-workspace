// A named agent can pin a route for new chats. The selector and account are
// independent. Never substitute a similar model or the first available account.
import { el } from "./dom.js";
import { request } from "./api.js";
import { action, check, failure, field, head, link, note, row, select, stack, sub } from "./studio.js";
import { directChatAccounts } from "./model-connections.js";
import { ACP_ENGINE_LABELS, effortLabel } from "./chat-model-picker.js";
import { modelMenu } from "./model-menu.js";
import { findRow, menuView, watchMenu, withLevel } from "./model-store.js";

export { ACP_ENGINE_LABELS };

export const engineLabel = (key) => ({
  harness: "Eva Native", omp: "OMP", pi: "Pi", claude: "Claude Code",
  codex: "Codex", agy: "Antigravity", antigravity: "Antigravity", freehand: "FreeHand",
  classic: "Classic", ...ACP_ENGINE_LABELS,
}[key] || key || "Chat default");

export function selectorOf(model) {
  return withLevel(model?.model || "", model?.effort || "");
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

export function localTaskModels(report) {
  return catalogChoices(report).filter(c => c.ready && c.model.engine === "harness" &&
    c.item.category === "local" && ["lane","shared_provider"].includes(c.item.kind));
}

// On your own server an empty level means the one Eva asks for, so there it stays empty.
const usualLevel = c => c?.levels.includes("default") || !c?.levels.includes(c.item.default_thinking) ? "" : c.item.default_thinking;
function levelRows(c, first) {
  const levels = c?.levels || [], own = levels.includes("default");
  const usual = own && c.item.default_thinking;
  return [["", usual ? "Default · " + usual : first], ...levels.map(k => [k, k === "default" ? effortLabel(k) : k])];
}

// The model new chats of an agent start with, from the same menu as in Chat.
function mainModel(options, { onChange }) {
  const hint = el("div");
  const usual = {name:"Use the default chat route",detail:"The model of Chat, whatever it is at that time"};
  const values = () => {
    const m=options.model;
    return {
      value:m?.engine ? {engine:m.engine,profile:m.profile,model:selectorOf(m)} : null,
      fallback:m?.engine ? {name:m.model||m.profile||engineLabel(m.engine),effort:m.effort} : {name:usual.name},
      extra:[{...usual,active:!m?.engine,shown:{name:usual.name},onPick:()=>set({})}],
    };
  };
  const set = model => {
    const {engine="",profile="",model:name=""}=options.model||{};
    options.model=model;
    trigger.update(values());
    render();
    // Another level is still the same model.
    onChange(engine!==(model.engine||"") || profile!==(model.profile||"") || name!==(model.model||""));
  };
  const trigger=modelMenu({id:"agent-model-pick",place:"chat",wide:true,label:"Model for new chats",...values(),
    onPick:({chat,effort})=>{
      const model=!effort ? chat.model : chat.model==="thinking:"+effort ? "" : chat.model.slice(0,-(effort.length+1));
      set({engine:chat.engine,profile:chat.profile,model,effort});
    }});
  function render() {
    const m=options.model;
    hint.replaceChildren(m?.engine && menuView() && !findRow(values().value)
      ? note("This selection is unavailable. Eva will keep it and ask you to change it before sending.","warn")
      : sub("Existing chats keep their route. You can change models in the composer."));
  }
  render();
  let shown=false;
  const stop=watchMenu(()=>{
    shown||=hint.isConnected;
    if (shown&&!hint.isConnected) return stop();
    render();
  });
  return {node:stack(field("Model for new chats",trigger),hint),set,trigger};
}

// The active composer and the editor deliberately share this exact check.
// An engine default, a similarly named preset or a fresh account never match.
// The account of Codex or a saved sign-in of it takes any of its models.
const signIn = profile => /^(?:codex|vp_[0-9a-f]{32})$/.test(profile || "");
const explicitNative = m => m?.engine === "harness" &&
  ((!m.profile && /^lane:[^:]+$/.test(m.model)) || signIn(m.profile) ||
   (!m.model && /^(?:shared:.+|mc_[0-9a-f]{32})$/.test(m.profile)));
export function activeRoutes(o,agent,profile,selector,report) {
  if (agent !== "harness" || !explicitNative(o?.model) || (o.model.profile||"") !== (profile||"") ||
      ((!profile || signIn(profile)) && selectorOf(o.model) !== selector) ||
      (!o.fallbacks?.length && !o.worker_model?.engine)) return null;
  const name = m => {
    const entry = catalogChoices(report).find(c=>matchesModel(c.model,m));
    const label = entry?.item.model || entry?.item.model_label || m.model || m.profile;
    return (entry?.ready ? "" : "Unavailable · ") + label;
  };
  return { backups:(o.fallbacks||[]).map(name), worker:o.worker_model?.engine ? name(o.worker_model) : "" };
}

// Copy a snapshot into the editor. Only the normal agent save can persist it.
// A preset names file lanes, never a provider account with a similar label.
function presetPicker(options, sources, main) {
  const panel = stack();
  const open = action("Copy a Native preset", load);
  const close = action("Close preview", () => { panel.replaceChildren(row(open)); open.focus(); }, "quiet");
  panel.append(row(open));
  async function load() {
    open.disabled = true;
    panel.replaceChildren(row(open, sub("Loading presets…")));
    try {
      const { presets, lanes, active } = await request("/api/local/native-presets", { redirect:"error" });
      if (!presets.length) {
        panel.replaceChildren(row(open, sub("No saved presets. Create one in Models.")));
        return;
      }
      const lane = id => lanes.filter(l => l.id === id).length === 1 && sources.find(c =>
        c.ready && c.item.kind === "lane" && c.model.model === "lane:" + id);
      const describe = (id, c) => {
        if (!c) return id + " · Unavailable";
        const name = c.item.model_label;
        return name && name !== id ? name + " · " + id : id;
      };
      const names = presets.map(p => [p.name, p.name + (p.name === active ? " · Default" : "")]);
      const picker = select("Native preset", names, active || presets[0].name, preview);
      const details = el("div", {role:"status"});
      const copy = action("Copy models", apply, "primary");
      function preview() {
        const { primary, worker, routes } = presets.find(p => p.name === picker.value);
        const first = lane(primary);
        const separate = !!worker && worker !== primary;
        const other = separate && lane(worker);
        copy.disabled = !first || (separate && !other);
        details.replaceChildren(sub("Main · " + describe(primary, first)),
          sub("Worker · " + (separate ? describe(worker, other) : "Same as main")));
        if (Object.keys(routes || {}).length) {
          details.append(sub("Copy models pins only the main and worker. To keep all roles and tools, save Automatic and choose Native preset on the agent card."));
        }
        if (copy.disabled) return;
        const promoted = options.fallbacks.findIndex(m => matchesModel(m, first.model));
        if (promoted >= 0) {
          details.append(sub("Backup " + (promoted + 1) + " becomes the main model. Other backups stay in order."));
        } else if (options.fallbacks.length) details.append(sub("Your backup models stay in order."));
        if (options.context_window && !matchesModel(options.model, first.model)) {
          details.append(sub("Working context resets to Auto for the new main model."));
        }
        return {first,other,promoted};
      }
      function apply() {
        const roles = preview();
        if (!roles) return;
        const {first,other,promoted} = roles;
        const choose = (c, current) => matchesModel(c.model, current) ? current : {...c.model, effort:usualLevel(c)};
        const primary = promoted >= 0 ? options.fallbacks.splice(promoted,1)[0] : choose(first, options.model);
        if (!other || !matchesModel(other.model, options.worker_model)) options.offer_worker = false;
        options.worker_model = other ? choose(other, options.worker_model) : {};
        main.set(primary);
        main.trigger.focus();
      }
      preview();
      const focused = document.activeElement === open || document.activeElement === document.body;
      panel.replaceChildren(field("Native preset", picker), details, row(copy, close),
        sub("You can edit these models before saving. The shared preset stays unchanged."));
      if (focused && picker.isConnected) picker.focus();
    } catch (error) {
      panel.replaceChildren(row(open), note(failure(error), "error"));
    } finally { open.disabled = false; }
  }
  return panel;
}

export function agentModelFields(options,report) {
  const sources = catalogChoices(report).filter(c=>explicitNative(c.model));
  const alternatives = stack();
  const localPin = options.local_model_only && options.model;
  options.fallbacks ||= [];
  options.worker_model ||= {};
  const picked = m=>sources.findIndex(c=>matchesModel(m,c.model));
  const label = c=>c.label.replace(/^Eva Native · /,"") + (c.ready?"":" · Unavailable");
  const option = i=> {
    const c=sources[Number(i)];
    return c ? {...c.model,effort:usualLevel(c)} : {};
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
      const choices=levelRows(sources[index],"Default");
      if (m.effort && !levels.includes(m.effort)) choices.push([m.effort,m.effort+" · Unavailable",true]);
      line.append(field("Reasoning",select(labelText+" reasoning",choices,m.effort||"",v=>m.effort=v)));
    }
    return line;
  }
  function render() {
    const backups=options.fallbacks;
    const configured=backups.length || options.worker_model?.engine;
    alternatives.replaceChildren();
    if (!options.local_model_only) alternatives.append(presetPicker(options,sources,main));
    if (!explicitNative(options.model)) {
      alternatives.append(sub("Select a specific Eva Native model to choose backups or use a different model for workers."));
      if (configured) alternatives.append(row(action("Clear alternate models",()=>{
        options.fallbacks=[];options.worker_model={};options.offer_worker=false;render();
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
      "Leave blank for Eva to find the size. For your own server, Eva starts with 32,768 tokens if the size is unknown. If your server quietly cuts off long requests, enter the size you loaded. A smaller limit that Eva finds takes priority."));
    if (localPin && matchesModel(localPin, options.model)) {
      alternatives.append(sub("Eva will use this model only while it stays local. Choose a different main model to add backups or a separate worker."));
      return;
    }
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
      } else alternatives.append(row(sub("No more models available."),link("Add a model","#/models","quiet")));
    }
    alternatives.append(head("Delegation"),
      choice("Worker model",options.worker_model,"Use the coordinator’s current model",v=>{options.worker_model=v;options.offer_worker=false;}),
      sub("Workers receive their assignments and can read files in the project. Only the coordinator can make changes."));
    if (options.worker_model.engine) {
      alternatives.append(check("Let Eva decide when to ask this worker", !!options.offer_worker,
        v=>options.offer_worker=v,
        "Applies to Native Chat and routines that allow delegation. A worker can use credits. Leave off to ask for helpers yourself."));
    }
    if (configured) alternatives.append(note("Backups can receive the chat history, agent notes and project context. Each model uses its own account and may use credits. Changing the chat model or reasoning pauses these routes."));
  }
  const main=mainModel(options,{onChange:changed=>{if(changed) {options.context_window=0;options.offer_worker=false;}render();}});
  render();
  return stack(main.node,alternatives);
}
