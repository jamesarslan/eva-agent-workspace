// The card under a reply that prepared an agent or a schedule. Eva creates
// nothing until Set it up is pressed. The person can change it first, and
// the same card then shows what is left for them to do.
import { el, announce } from "./dom.js";
import { action, chip, failure, field, link, list, loading, note, row, select, send, stack, sub } from "./studio.js";
import { dayWords } from "./schedule-days.js";
import { nextLine, pickKind, shownKind, TIMED, whenFields } from "./schedule-when.js";
import { discardSuggestions, listSuggestions, suggestionAccessError } from "./agent-suggestions.js";
import { browserChoice, usualBrowser } from "./routine-browser.js";
import { startFields, startNote, startsItself, startWords, STARTS } from "./routine-start.js";
import { routineModelName } from "./routine-model.js";
import { teamChip, teamDone, teamPlan } from "./team-card.js";
import { changeInChat, follow, live, refreshSetups, routineBrowser, setupList, setups } from "./setup-steps.js";

// Chat redraws often. Keep each card, with its edits, between redraws.
const cards = new Map();
const kinds = [["daily","Every day"],["weekdays","Weekdays"],["weekly","Every week"],["weeks","Every few weeks"],["monthly","Every month"],["once","One time"],["every_hours","Every few hours"],
  ...STARTS,["after_run","After a Work run"],["manual","Only when I start it"]];
const words = value => value.split(/[\s,]+/).map(v => v.trim()).filter(Boolean);

const soon = at => {
  const then = new Date(at), time = then.toLocaleTimeString([],{hour:"numeric",minute:"2-digit"});
  const days = Math.round((new Date(then).setHours(0,0,0,0) - new Date().setHours(0,0,0,0)) / 86400000);
  return (days === 0 ? "today" : days === 1 ? "tomorrow" :
    then.toLocaleDateString([],{weekday:"long",...(days > 6 ? {month:"short",day:"numeric"} : {})})) + " at " + time;
};

// `seen` holds the name of what it starts after, and Eva's own words for its times, which her reply
// has too.
export function scheduleSentence(r, { place, words } = {}) {
  // A date reads better in the person's own form.
  if (words && r.schedule !== "once") return words;
  if (startsItself(r.schedule)) return startWords(r.schedule, r.on, place);
  if (r.schedule === "daily") return "Every day at " + r.time;
  if (r.schedule === "weekdays") return "Weekdays at " + r.time;
  if (r.schedule === "weekly" || r.schedule === "once") return dayWords(r.schedule, r.on) + " at " + r.time;
  if (r.schedule === "every_hours") return r.hours === 1 ? "Every hour" : "Every " + r.hours + " hours";
  if (r.schedule === "after_run") return r.when === "failed" ? "When a Work run fails" :
    r.when === "done" ? "When a Work run finishes well" : "After each Work run";
  return "Only when you start it";
}

// Keep the end of the chat in view while the card grows, as Chat does for a reply. A reader who
// scrolled back stays where they are.
export function keepEnd(change) {
  const view = document.getElementById("view-host");
  const atEnd = view && view.scrollHeight - view.clientHeight - view.scrollTop < 52;
  change();
  if (atEnd) view.scrollTop = view.scrollHeight;
}

const when = (r, seen) => r.paused ? "Paused" : scheduleSentence(r, seen);
// A run that did not work: nothing about it is green, also when all steps of the setup are done.
const failed = r => r?.enabled !== false && r?.last?.outcome !== "running" && Boolean(r?.steps?.some(s => s.kind === "first_run" && s.state === "failed"));
const before = r => setups()?.routines[r.after]?.name || "the routine before it";
const state = r => r.enabled === false ? r.name + " is paused." : r.last?.outcome === "running" ? r.name + " is running now."
  : r.waits ? r.waits + ". It starts by itself afterwards."
  : r.after ? r.name + " starts when " + before(r) + " has a result."
  : r.watches ? r.name + " starts when something is new at " + r.watches + "."
  : r.next_run_at ? r.name + " is on. Next run: " + soon(r.next_run_at) + "."
  : r.manual ? r.name + " is ready. It runs when you start it." : r.name + " is on.";

export function setupCard(agent, message) {
  const key = agent.id + "/" + message;
  if (!cards.has(key)) {
    if (cards.size > 30) cards.delete(cards.keys().next().value);
    cards.set(key, build(agent, message));
  }
  for (const part of cards.get(key).querySelectorAll(".setup-now, .setup-list, .setup-browser")) follow(part);
  return cards.get(key);
}

function build(agent, message) {
  const box = el("section", { class:"studio setup-card", attrs:{ "aria-label":"Setup from this reply" } });
  const url = "/api/agents/" + encodeURIComponent(agent.id) + "/suggestions";
  const open = new Set();
  let item, plan, editing = false, busy = false, problem = "";
  let missing = "A newer card replaced this one, or it is too old. Look in Agents and Routines to see what is set up.";

  const line = (label, ...value) => el("div", { class:"setup-line" }, el("span",{text:label}), el("div",{},...value));
  // Text the agent or routine follows, with the saved text that would go.
  const before = old => old && el("div",{class:"setup-before"},sub("Until now"),el("p",{text:old}));
  const textLine = (label, now, old) => line(label,el("p",{text:now}),before(old));
  const button = (text, fn, kind) => {
    const b = action(text, fn, kind);
    b.disabled = busy;
    return b;
  };
  const task = async (work) => {
    if (busy) return;
    busy = true; problem = ""; draw();
    try { await work(); } catch (e) { problem = failure(e); }
    busy = false; draw();
  };

  const latest = async () => {
    const result = await listSuggestions(agent.id,message);
    if (result.hosted) {
      missing = "Open this reply on the computer running Eva to review the setup or start the work.";
      return null;
    }
    return result.items.find(i => i.draft.kind === "setup" || i.draft.from_run);
  };

  // The plan with the browser that the card shows as chosen, so a click sends what was seen.
  const proposed = () => {
    const setup = structuredClone(item.draft.setup);
    if (setup.team) return setup;
    if (setup.routine) setup.routine.browser = item.preview.browser || usualBrowser(item.preview.has_chrome);
    return setup;
  };
  const browsers = () => browserChoice({ key:message, value:plan.routine.browser, sites:plan.routine.sites, hasChrome:item.preview.has_chrome,
    owner:plan.agent?.name || item.preview.agent, disabled:busy, onChange:v => { plan.routine.browser = v; draw(); } });

  async function read() {
    box.replaceChildren(loading("Reading the setup…"));
    try {
      item = await latest();
      plan = item?.draft.setup && proposed();
      keepEnd(draw);
    } catch (e) {
      const denied = suggestionAccessError(e);
      box.replaceChildren(note(denied || failure(e),"error"));
      if (!denied) box.append(row(action("Try again",read)));
    }
  }

  function draw() {
    if (!item) {
      box.replaceChildren(sub(missing));
      return;
    }
    box.classList.toggle("done", Boolean(item.done));
    box.replaceChildren(...(item.done ? finished() : !plan ? folderTask() : plan.team ? team() : editing ? form() : summary()),
      ...(problem ? [note(problem,"error")] : []));
  }

  const saveLabel = () => busy ? "Setting up…" : item.preview.changes ? "Save the change" : "Set it up";

  const refuse = () => button("Not now",()=>task(async()=>{ await discardSuggestions(agent.id,[item.id]);
    item=null; missing="Discarded. Eva changed nothing."; }),"quiet");

  // What a run proposes while nobody watched. The texts can come from pages it read.
  const from = () => item.draft.from_run && chip("Proposed by " + item.draft.from_run);
  const readFirst = () => item.draft.from_run && sub(item.draft.from_run + " wrote this by itself, after reading pages or files. Read it before you press.");

  // A task for a project folder. Work asks for the tool and the rights before it starts.
  function folderTask() {
    const [job] = item.draft.jobs;
    const start = async () => {
      const { reviewWorkPlan } = await import("./work-plan.js");
      reviewWorkPlan({ agent, item, onStarted:() => task(async () => {
        await discardSuggestions(agent.id,[item.id]);
        item = null; missing = "Started in Work.";
      }) });
    };
    return [el("header",{},el("strong",{text:item.draft.title}),from()),line("Folder",el("strong",{text:job.project})),line("Task",el("p",{text:job.task})),
      readFirst(),row(button("Review in Work",start,"primary"),refuse())];
  }

  function team() {
    return [el("header",{},el("strong",{text:item.draft.title}),chip(teamChip(item.preview))),
      ...teamPlan(plan.team,item.preview,when,open),row(button(saveLabel(),create,"primary"),refuse()),
      sub("To change it, say what in this chat.")];
  }

  function summary() {
    const { agent:who, routine } = plan, seen = item.preview, was = seen.was;
    const reads = [...(routine?.sites || []), ...seen.apps];
    const model = routine?.model || who?.model;
    const inChrome = routine?.sites?.length > 0 && routine.browser === "my_chrome";
    return [
      el("header",{},el("strong",{text:item.draft.title}),from() ||
        chip(!seen.changes ? "Not started yet" : routine ? "Changes a saved routine" : "Changes a saved agent")),
      // A change shows what changes. The rest stays as it is saved.
      (!seen.changes || was.agent || !routine) && line("Who", el("strong",{text:seen.new_agent ? who.name : seen.agent}),
        sub(seen.new_agent ? who.role || "A new agent" : "Your existing agent"),
        was.agent && sub("Until now this routine belonged to " + was.agent)),
      who?.role && !seen.new_agent && textLine("Its job",who.role,was.role),
      who?.instructions && textLine("How it works",who.instructions,was.instructions),
      was.name && textLine("Name",routine.name,was.name),
      routine && line("When", el("strong",{text:when(routine,seen)}),
        seen.next?.length > 1 && sub(nextLine(seen.next,routine.time)),
        was.timing && sub("Until now: " + when(was.timing,was.timing)),
        startsItself(routine.schedule) && sub(startNote({ ...routine,place:seen.place },seen.new_folder)),
        !routine.paused && routine.schedule !== "manual" && sub("While Eva is running on this computer")),
      routine && (!seen.changes || was.request) && textLine("What",routine.request,was.request),
      model && line("Model", el("strong",{},routineModelName(model))),
      (reads.length > 0 || was.reads) && line("Reads", reads.length > 0 && el("strong",{text:list(reads)}),
        was.reads && sub("No longer reads " + list(was.reads)),
        reads.length > 0 && sub("It can open and read these. It cannot click, type, send or buy on a schedule."),
        routine?.sites?.length > 0 && browsers()),
      !routine?.sites?.length && who && who.screen !== "off" && line("Screen",
        el("strong",{text:who.screen === "desktop" ? "Its own Linux desktop" : "Its own browser"}),
        sub("Separate from your everyday browser")),
      seen.no_internet && line("Internet", el("strong",{text:"Off"}), sub("You can turn it on in Agents, under Access.")),
      (plan.sign_in?.length || seen.connect.length || inChrome) && line("You will",
        inChrome && el("strong",{text:"Connect your Chrome"}),
        inChrome && sub("This card shows each step after you set it up. Chrome asks you to allow the connection."),
        plan.sign_in?.length > 0 && el("strong",{text:(inChrome ? "Be signed in to " : "Sign in to ") + list(plan.sign_in)}),
        plan.sign_in?.length > 0 && sub(inChrome ? "Eva opens the website there and tells you if it still asks. Eva never sees your password."
          : "Once, in the agent’s own browser window. Eva never sees your password." +
          (seen.keeps_signins ? " The sign-in stays in that browser until you turn it off." : "")),
        seen.connect.length > 0 && el("strong",{text:"Connect " + list(seen.connect)})),
      seen.capabilities?.note && (seen.capabilities.warning
        ? note(seen.capabilities.note, "warn")
        : sub(seen.capabilities.note)),
      readFirst(),
      row(button(saveLabel(),create,"primary"),
        button("Change",()=>{editing=true;draw();}),
        refuse()),
    ].filter(Boolean);
  }

  function form() {
    const { agent:who, routine } = plan, out = [], where = el("div",{class:"setup-where"});
    const choose = () => where.replaceChildren(...(routine.sites?.length ? [browsers()] : []));
    const text = (value, change, more = {}) => {
      const node = el(more.rows ? "textarea" : "input", { class:"studio-input", value, ...more });
      if (more.rows) node.value = value;
      node.addEventListener("input",()=>change(node.value));
      return node;
    };
    out.push(el("header",{},el("strong",{text:"Change this setup"})));
    if (who && item.preview.new_agent) {
      out.push(field("Agent name",text(who.name,v=>{who.name=v;},{type:"text",maxLength:80})));
    }
    if (who && (item.preview.new_agent || who.role)) {
      out.push(field("Its job",text(who.role || "",v=>{who.role=v;},{type:"text",maxLength:260})));
    }
    if (who && (item.preview.new_agent || who.instructions)) {
      const old = before(item.preview.was.instructions);
      out.push(field("How it works",text(who.instructions || "",v=>{who.instructions=v;},{rows:6,maxLength:16000})),...(old ? [old] : []));
    }
    if (routine) {
      const extra = routine.schedule === "every_hours"
        ? text(String(routine.hours || 6),v=>{routine.hours=Number(v)||undefined;},{type:"number",min:1,max:168,attrs:{"aria-label":"Hours between runs"}})
        : routine.schedule === "after_run" ? select("Which runs",[["any","Each run"],["failed","Only failed runs"],["done","Only finished runs"]],
          routine.when || "any",v=>{routine.when=v;})
        : startsItself(routine.schedule) ? el("div",{class:"routine-start"},...startFields({ kind:routine.schedule,on:routine.on,hours:routine.hours,self:routine.change,
          routines:Object.entries(setups()?.routines || {}).map(([id,r]) => ({ id,name:r.name })) },(key,v)=>{routine[key]=v;})) : null;
      out.push(field("Name",text(routine.name,v=>{routine.name=v;},{type:"text",maxLength:80})),
        el("div",{class:"studio-field"},el("span",{text:"When"}),row(select("When",kinds,shownKind(routine.schedule,routine.on),v=>{
          const { kind, on } = pickKind(v,routine.on);
          routine.schedule=kind; routine.on=on;
          if (v === "every_hours") routine.hours ||= 6;
          if (TIMED.includes(kind)) routine.time ||= "08:00";
          if (startsItself(v)) void refreshSetups();
          if (v === "after_run") routine.when ||= "any";
          draw();
        }),extra),TIMED.includes(routine.schedule) && el("div",{class:"schedule-when"},
          ...whenFields({ kind:routine.schedule,time:routine.time,on:routine.on,id:routine.change,disabled:busy },(key,v)=>{routine[key]=v;}))),
        field("What it should do",text(routine.request,v=>{routine.request=v;},{rows:5})),
        field("Websites it may read",text((routine.sites||[]).join(", "),v=>{routine.sites=words(v);choose();},
          {type:"text",placeholder:"news.example.com",attrs:{autocapitalize:"off",spellcheck:"false"}}),"Public site names, separated by commas."), where);
      choose();
    }
    out.push(field("Websites you will sign in to",text((plan.sign_in||[]).join(", "),v=>{plan.sign_in=words(v);},
      {type:"text",placeholder:"mail.example.com",attrs:{autocapitalize:"off",spellcheck:"false"}})));
    out.push(row(button(saveLabel(),create,"primary"),
      button("Undo changes",()=>{plan=proposed();editing=false;problem="";draw();},"quiet")));
    return out;
  }

  const create = () => task(async () => {
    // A routine without websites has no browser to choose.
    if (plan.routine && !plan.routine.sites?.length) delete plan.routine.browser;
    const changed = JSON.stringify(plan) !== JSON.stringify(item.draft.setup);
    try {
      item.done = await send(url,{ op:"apply", id:item.id, was:item.preview.was, ...(changed ? { setup:plan } : {}) });
    } catch (e) {
      // Show what is saved now next to the reason, so the next press is about the right text.
      const now = await latest().catch(() => null);
      if (now) item.preview = now.preview;
      throw e;
    }
    item.draft.setup = plan;
    editing = false;
    announce(item.draft.title + (item.preview.changes ? " is saved." : " is set up."));
    // Chat reads the agent's new settings first. Until then the next message would be refused.
    const saved = {};
    window.dispatchEvent(new CustomEvent("eva:setup",{detail:saved}));
    await saved.read;
    // The finished card shows what is saved, so the new agent and routine have to be known first.
    await refreshSetups(true);
  });

  // How it stands now, and the steps the person still has to take. Both live with the agent and
  // the routine, so an old card shows today's state.
  function finished() {
    if (item.done.members) return [live("setup-now", "team " + message, () => {
      const known = setups(), all = item.done.members.map(m => known && m.routine ? known.routines[m.routine.id] : m.routine);
      const todo = all.some(r => r?.missing) || all.some((r,at) => !r && item.done.members[at].routine);
      const bad = all.some(failed);
      box.classList.toggle("todo", Boolean(todo || bad));
      return [el("header",{},el("strong",{text:item.draft.title}),chip(todo ? "Setup not finished" : bad ? "A run failed" : "Set up",todo || bad ? "warn" : "ok")),
        ...teamDone(item.done.members,state)];
    }, true)];
    const { agent:was, routine:made } = item.done;
    const steps = setupList(was.id, made?.id), reads = made && routineBrowser(was.id, made.id);
    return [live("setup-now", "card " + message, () => {
      const known = setups(), who = known?.agents[was.id] || was, routine = known && made ? known.routines[made.id] : made;
      const gone = made && !routine ? made.name + " was deleted." : known && !known.agents[was.id] ? was.name + " is archived. Restore it in Agents, under Archived." : "";
      const missing = gone ? "" : made ? routine.missing : who.missing;
      const bad = failed(routine);
      box.classList.toggle("todo", Boolean(missing || gone || bad));
      return [
        el("header",{},el("strong",{text:item.draft.title}),gone ? chip(made && !routine ? "Deleted" : "Archived")
          : missing ? chip("Setup not finished","warn") : bad ? chip("The last run failed","warn") : chip(routine?.enabled === false ? "Saved, paused" : "Set up","ok")),
        sub(gone || (!made ? who.name + " is ready in Agents." : state(routine))), !gone && steps, !gone && reads,
        row(!gone && changeInChat(was.id, made?.id),
          was.id !== agent.id && link("Open " + who.name,"#/agents?id=" + encodeURIComponent(was.id),"quiet"),
          made && link("Open Routines","#/routines","quiet")),
      ];
    }, true)];
  }

  void read();
  return box;
}
