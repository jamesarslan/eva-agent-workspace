// A draft from the Chat composer. It stays in the tab until Review, and
// the second click is bound to the exact setup the owner saw.
import { localTaskModels } from "./agent-model.js";
import { styles, dreamModels, dreamHint } from "./companions.js";
import { draftCustomRoutine, fetchModelConnections, request } from "./api.js";
import { chatHref } from "./chat-references.js";
import { icon } from "./components.js";
import { el } from "./dom.js";
import { routineModel } from "./routine-model.js";
import { weekdays } from "./schedule-days.js";
import { protectedDraftText } from "./secrets.js";

const repeat = /\b(?:every|each)\s+(day|morning|evening|night|weekday|monday|tuesday|wednesday|thursday|friday|saturday|sunday)s?\b|\b(?:daily|weekly|on weekdays|weekdays at|on (?:monday|tuesday|wednesday|thursday|friday|saturday|sunday)s)\b/i;

// Leave questions about routines, changes to saved work and quoted examples
// to normal Chat. The + menu offers the editor for any other wording.
const makeBot = /^(?:(?:can|could|would) you )?(?:please )?(?:create|make|set ?up) (?:me )?(?:(?:a|an) )?(?:new )?(?:bot|assistant|agent)\b/i;
export function assistantIntent(text) {
  text = text.trim();
  return text.length <= 1600 && makeBot.test(text) && !repeat.test(text)
    && !/[\n\r\x60"“”]|\b(?:example|script|prompt|instead|every|each|hourly|monthly|tomorrow|at \d|schedule|never|don't|do not)\b/i.test(text);
}

export function scheduleIntent(text) {
  text = text.trim();
  if (text.length > 1600 || /^[\/@>"'“]|[\n\r\x60"“”]/.test(text) || !repeat.test(text)) return false;
  const question = /^(?:why|when|where|how|what|do I|does|is|are|should|did|can I|could I|explain|imagine|translate|rewrite|I (?:usually|already|check|run|read)|my)\b/i;
  const example = /\b(?:example|(?:draft|write|generate|build) (?:a |an )?(?:message|email|script|function|test|prompt|cron job|workflow|program))\b/i;
  const change = /\b(?:instead|already|cancel|pause|stop|delete|reschedule|disable|resume|skip|do not|don't|don’t|never|no longer|just once|only once|today only)\b/i;
  if (question.test(text) || example.test(text) || change.test(text)) return false;
  const setup = /\b(?:set up|create|make) (?:a |an )?(?:new )?(?:agent|bot|routine|schedule)\b/i;
  const action = /\b(?:run|track|summari[sz]e|check|monitor|watch|search|scan|brief|report|collect|look (?:up|for|at)|prepare|gather|schedule|(?:give|tell|send|remind|notify|update|email) me)\b/i;
  const followUp = /\b(?:do|repeat|send|keep doing) (?:it|this|that|the same|these|those)\b/i;
  return makeBot.test(text) || setup.test(text) || action.test(text) || followUp.test(text);
}

const button = (text, click, style = "") => el("button", { class:"btn " + style, type:"button", text, on:{ click } });
const hint = text => el("small", { class:"hint", text });
const field = (text, node) => el("label", {}, el("span", { text }), node);
const option = (value, text) => el("option", { value, text });

export function openSchedule({ text, source, thread, agents, current, sendOnce, created, useAgent, assistant = false, localAdvice = false, paired = [], project = null }) {
  if (document.querySelector("#chat-schedule")) return;
  const news = /\b(?:news|headlines)\b/i.test(text);
  const title = el("h2", { id:"schedule-title", class:"dialog-title", text:"Who should run this?" });
  const body = el("div", { class:"dialog-body" });
  const footer = el("div", { class:"schedule-buttons" });
  const status = el("div", { class:"schedule-status", attrs:{ role:"alert" } });
  const close = button("", () => dialog.close(), "quiet");
  close.setAttribute("aria-label", "Close");
  close.append(icon("close"));
  const dialog = el("dialog", { class:"dialog chat-schedule", id:"chat-schedule", attrs:{ "aria-labelledby":title.id } },
    el("div", { class:"dialog-head" }, title, close), body, status, footer);
  const time = "08:00";
  const owner = el("select", {}, agents.map(a => option(a.id, a.name || a.id)));
  owner.value = source;
  const taken = new Set(agents.map(a => a.name?.toLowerCase()));
  let suggestedName = project ? (project.name + " helper").slice(0, 64) : news ? "News desk" : "";
  const base = suggestedName;
  for (let n = 2; suggestedName && taken.has(suggestedName.toLowerCase()); n++) suggestedName = base.slice(0, 56) + " " + n;
  if (!owner.value && agents.length) owner.selectedIndex = 0;
  const fresh = el("input", { type:"text", value:suggestedName, maxLength:64, placeholder:"Agent name" });
  const saved = button("Existing agent", () => choose(false));
  const make = button("New agent", () => choose(true));
  const guidance = el("div", { class:"schedule-guidance" });
  const who = el("div");
  saved.disabled = !agents.length;
  let isNew, busy = false, model = "";
  function choose(create) {
    isNew = create;
    saved.setAttribute("aria-pressed", String(!create));
    make.setAttribute("aria-pressed", String(create));
    who.replaceChildren(field(create ? "New agent name" : "Agent", create ? fresh : owner));
  }
  choose(!owner.value);
  if (assistant) choose(true);
  const name = el("input", { type:"text", value:news ? (time < "12:00" ? "Morning news" : "News briefing") :
    text.replace(repeat, "").trim().split(/\s+/).slice(0, 6).join(" ").slice(0, 60), maxLength:80, placeholder:"Routine name" });
  const task = el("textarea", { rows:3, value:text, placeholder:"What should the agent do each time?" });
  if (assistant) {
    task.placeholder = "What should this assistant help with?";
    task.value = text.replace(makeBot, "").replace(/^\s*(?:that|which|to|for|who)\s+/i, "").trim();
  }
  const role = el("input", { type:"text", maxLength:64, placeholder:"What this assistant handles",
    value:assistant ? task.value.split(/[.!?]/)[0].slice(0, 60).trim() : "" });
  if (project) {
    role.value = "Project assistant";
    task.value = "Use the project notes to help me decide what to do next. Respect the latest corrections. Give one practical next step and how to verify it.";
  }
  const dream = el("input", { type:"checkbox" });
  const tone = el("select", {}, styles.map(([id, label]) => option(id, label)));
  tone.value = "concise";
  const local = el("input", { type:"checkbox", checked:!!project });
  const reviewer = el("select", {}, dreamModels.map(([id,label]) => option(id,label)));
  const reviewHint = hint("");
  const dreamField = field("Dream model", reviewer);
  dreamField.append(reviewHint);
  function showDream() {
    reviewer.options[0].disabled = local.checked;
    if (local.checked && reviewer.value === "neon") reviewer.value = "muse";
    reviewHint.textContent = dreamHint(reviewer.value);
    dreamField.hidden = !dream.checked;
  }
  dream.onchange = reviewer.onchange = showDream;
  const localModels = el("select");
  const days = el("select", {}, option("daily", "Every day"), option("weekdays", "Weekdays"),
    weekdays("long").map(([id, label]) => option(id, label)));
  days.value = "daily";
  const clock = el("input", { type:"time", value:time });
  const free = el("input", { type:"checkbox", checked:news || /\b(?:web|search|internet|online)\b/i.test(text) });
  const modelField = routineModel({ compact:true, value:model, onChange:value => { model = value; } });
  const modelBox = el("div", {}, el("span", { text:assistant ? "Chat model" : "Eva Native model for this routine" }), modelField);
  const localBox = field("Local model", localModels);
  localBox.append(hint("Only this model on your computer or local network. No cloud fallback or web search."));
  let loading = false;
  let catalog;
  const modelsHere = () => catalog ||= fetchModelConnections().catch(err => { catalog = null; throw err; });
  const neon = button("Use Gemini 4 Neon · High", () => {
    model = neon.dataset.route;
    modelBox.replaceChildren(el("span", { text:"Chat model" }),
      routineModel({ compact:true, value:model, onChange:value => { model = value; } }));
  }, "quiet");
  if (assistant) modelsHere().then(report => {
    const ready = report.catalog?.find(c => c.kind === "lane" && c.engine === "harness" && c.ready &&
      c.can_use_in_chat && c.model === "gemini-4-neon" && c.thinking_levels?.includes("high"));
    if (!ready || !dialog.open) return;
    neon.dataset.route = ready.selector + ":high";
    modelBox.append(neon);
  }).catch(() => {});

  function showModels() {
    showDream();
    localBox.hidden = !local.checked;
    modelBox.hidden = local.checked;
    free.disabled = local.checked;
    if (!local.checked) return;
    free.checked = false;
    if (loading || localModels.value) return;
    loading = true;
    localModels.replaceChildren(option("", "Finding local models…"));
    modelsHere().then(report => {
      const models = localTaskModels(report);
      const picks = models.map(c => option(c.model.model || "lane:" + c.model.profile.replace(/^shared:/, ""), c.label));
      if (models.length !== 1) picks.unshift(option("", models.length ? "Choose a local model" : "No local model available"));
      localModels.replaceChildren(...picks);
    }).catch(() => localModels.replaceChildren(option("", "Could not load models")))
      .finally(() => { loading = false; });
  }
  local.onchange = showModels;
  if (assistant) showModels();
  const form = el("div", { class:"schedule-fields" }, guidance,
    project && el("div", {}, el("strong", { text:project.name }), hint("Uses this project’s notes. No Work messages or attachments are copied.")),
    !assistant && el("div", { class:"schedule-choices" }, saved, make),
    el("div", { class:"schedule-time" }, who, assistant ? field("Role shown to other chats", role) : field("Routine", name)), field("Instructions", task),
    !assistant && el("div", { class:"schedule-time" }, field("Repeat", days), field("Local time", clock)),
    assistant && field("How should it reply?", tone),
    assistant && el("label", { class:"schedule-web" }, local, "Use a local model only"),
    assistant && localBox, modelBox,
    assistant && el("label", { class:"schedule-web" }, dream, "Dream mode"),
    assistant && dreamField,
    el("label", { class:"schedule-web" }, free, assistant ? "Allow web access in chat" : el("span", {}, "Use free web search only",
      hint("Search public sources without a paid search service. Model charges may still apply."))));
  const post = data => request("/api/agents/" + encodeURIComponent(source) + "/schedule",
    { method:"POST", body:data, redirect:"error", headers:{ "X-Eva-Agent":"active" } });
  async function run(work) {
    if (busy) return;
    if (!current()) {
      status.textContent = "The chat changed. Reopen this from your draft.";
      return;
    }
    busy = close.disabled = body.inert = footer.inert = true;
    status.textContent = "";
    try { await work(); }
    catch (e) { status.textContent = e.message || "Could not reach Eva. Check Routines before trying again."; }
    finally { busy = close.disabled = body.inert = footer.inert = false; }
  }
  function show(heading, content, ...buttons) {
    title.textContent = heading;
    body.replaceChildren(content);
    body.scrollTop = 0;
    status.textContent = "";
    footer.replaceChildren(...buttons);
  }
  function edit() {
    show(assistant ? "Create a chat assistant" : sendOnce ? "Recurring task" : "Schedule a routine", form,
      sendOnce ? button("Send as chat", () => { dialog.close(); sendOnce(); }, "quiet") : button("Cancel", () => dialog.close(), "quiet"),
      button(assistant ? "Review assistant" : "Review schedule", () => run(review), "primary"));
  }
  function viewRoutine(routine, label = "View existing routine") {
    return button(label, () => {
      dialog.close();
      location.hash = "#/routines?routine=" + encodeURIComponent(routine.id);
    }, "quiet");
  }
  async function review() {
    const weekly = days.value !== "daily" && days.value !== "weekdays";
    const data = { thread_id:thread, agent_id:isNew ? "" : owner.value, new_name:isNew ? fresh.value.trim() : "",
      name:name.value.trim(), request:task.value.trim(), schedule:weekly ? "weekly" : days.value, on:weekly ? days.value : "",
      time:clock.value, model, free_search:free.checked };
    if (assistant) {
      Object.assign(data, { role:role.value.trim(), name:"", schedule:"manual", time:"", on:"",
        style:tone.value, dream:dream.checked, dream_mode:dream.checked ? reviewer.value : "review", project:project?.id || "", local_only:local.checked });
      if (local.checked) {
        data.model = localModels.value;
        if (!data.model) throw new Error("Choose a local model first.");
      }
      if (!data.new_name || !data.request) throw new Error("Enter a name and instructions for the assistant.");
    }
    if (referenceOnly && data.request === text) {
      throw new Error("Routines start without chat history. Use the earlier request or describe the task in Instructions.");
    }
    if (!assistant && (!data.name || !data.request || !data.time || !(isNew ? data.new_name : data.agent_id))) {
      throw new Error("Choose an agent and fill in the routine name, instructions and time.");
    }
    if ([data.new_name, data.name, data.request].some(v => protectedDraftText(v) !== v)) {
      throw new Error("Remove private keys from the routine before continuing.");
    }
    const { preview } = await post({ ...data, confirm:false });
    if (!dialog.open || !current()) return;
    const line = (label, value) => el("div", {}, el("dt", { text:label }), el("dd", { text:value }));
    if (assistant) {
      const create = button("Create assistant", () => run(async () => {
        const { done } = await post({ ...data, confirm:true, was:preview });
        created(done.agent.id);
        if (!dialog.open) return;
        show("Assistant ready", hint(done.agent.name + " is saved in Agents" +
          (preview.project ? " for " + preview.project.name : "") + ". No routine was scheduled."),
          button("View in Agents", () => { dialog.close(); location.hash = "#/agents?focus=" + encodeURIComponent(done.agent.id); }, "quiet"),
          button("Done", () => dialog.close(), "quiet"),
          button("Open chat", () => { dialog.close(); location.hash = chatHref(done.agent.id, done.thread_id); }, "primary"));
      }), "primary");
      show("Review assistant", el("div", {}, el("dl", { class:"schedule-summary" },
        line("Assistant", preview.agent), line("Role", preview.role), line("Style", tone.selectedOptions[0].textContent),
        preview.project && line("Project", preview.project.name + " · " + preview.project.folder),
        line("Model", preview.model_label + (preview.local_only ? " · Local only" : "")), line("Instructions", preview.request),
        line("Dream mode", preview.dream ? dreamModels.find(([key])=>key===preview.dream_mode)?.[1] || "Review first" : "Off"),
        line("Web", preview.web_available ? "Allowed" : "Off")),
        preview.project && !preview.local_only && hint("The chat model may receive project notes outside this computer."),
        hint("Read-only. Starts with no connected apps, chat history or schedule.")),
        button("Back", edit, "quiet"), create);
      return;
    }
    const modelName = m => m.model && !m.label.includes(m.model) ? m.label + " · " + m.model : m.label;
    const rows = el("dl", { class:"schedule-summary" },
      line("Agent", preview.agent + (preview.new_agent ? " · New, read-only" : "")),
      line("When", days.selectedOptions[0].textContent + " · " + preview.time + " local time"),
      Boolean(preview.next?.length) && line("Next", preview.next[0].slice(0, 10)),
      line("Model", preview.models?.length ? modelName(preview.models[0]) : preview.model_label || "Agent default"),
      preview.models?.length > 1 && line("Backups", preview.models.slice(1).map(modelName).join(", ")),
      preview.worker && line("Worker", preview.worker),
      line("Web", !preview.web_available ? "Unavailable" : preview.free_search ? "Free search only" : "Agent settings"),
      line("Task", preview.request));
    const concurrent = preview.same_time || [];
    const reminder = el("div", { class:"schedule-guidance" });
    if (concurrent.length) {
      reminder.append(el("strong", { text:preview.agent + " already has work at this time" }));
      for (const routine of concurrent) {
        reminder.append(el("div", {}, hint(routine.name), viewRoutine(routine,
          concurrent.length === 1 ? "View existing routine" : "View " + routine.name)));
      }
    }
    const action = isNew ? "Create agent and schedule" : concurrent.length ? "Schedule another" : "Schedule";
    const create = button(action, () => run(async () => {
      const { done } = await post({ ...data, confirm:true, was:preview });
      created();
      show("Scheduled", el("div", {}, el("strong", { text:done.routine.name }),
        el("p", { text:done.agent.name + " · " + days.selectedOptions[0].textContent + " · " + preview.time + " local time" }),
        hint("Keep Eva running on this computer. You can pause the routine or check its results in Routines.")),
        button("Done", () => dialog.close(), "quiet"),
        button("Open routines", () => { dialog.close(); location.hash = "#/routines"; }, "primary"));
    }), "primary");
    show(preview.name, el("div", {}, reminder, rows,
      preview.new_agent && hint((preview.model ? "The new agent will also use this model in Chat. " : "") +
        (preview.free_search ? "Its chats can use the web with your usual settings. Only the routine is limited to free search." : "Its chats start with web access off.")),
      hint("Runs while Eva is open on this computer. Results appear in Routines.")),
      button("Back", edit, "quiet"), create);
    if (preview.blockers?.length) {
      create.disabled = true;
      status.textContent = preview.blockers.join(" ");
    }
  }
  // Bind an optional second opinion to this particular draft. A slow model
  // must never change an edited selection or an already reviewed request.
  const followUp = /\b(?:that|this|it|same|those|these|again)\b/i.test(text);
  const referenceOnly = /^(?:please )?(?:do|repeat|send|keep doing) (?:it|this|that|the same|these|those)\s+(?:every|each|daily|weekly|on)\b/i.test(text);
  function offerEarlier(earlier) {
    if (!followUp || !earlier || earlier === text || protectedDraftText(earlier) !== earlier) return;
    const use = button("Use earlier request", () => {
      if (task.value !== text) {
        status.textContent = "Your instructions changed. Copy the parts you want from the earlier request.";
        return;
      }
      status.textContent = "";
      task.value = earlier;
      if (/\b(?:news|headlines?|free (?:public )?(?:web |online )?search(?:es)?)\b/i.test(earlier)) free.checked = true;
      task.focus();
      row.remove();
    }, "quiet");
    const row = el("div", { class:"schedule-earlier" }, hint(earlier), use);
    guidance.append(row);
  }
  function showMatch(match, similar, why, local) {
    owner.value = match.id;
    choose(false);
    guidance.replaceChildren(el("strong", { text:local
      ? "Local Muse suggests " + (match.name || match.id)
      : "Use " + (match.name || match.id) + " or create a new agent?" }));
    if (why && !similar?.id) guidance.append(hint(why));
    if (similar?.id) {
      const note = similar.enabled
        ? "Already runs “" + similar.name + "”" + (similar.same_time ? " at this time." : ".")
        : "Has a paused routine called “" + similar.name + "”.";
      guidance.append(hint(similar.time_only ? "Also scheduled at this time — “" + similar.name + "”." : note),
        viewRoutine(similar));
    }
  }
  async function askMuse(fallback, wantsNew) {
    if (!localAdvice || !text || (fallback?.named && !followUp)) return;
    const pending = hint(thread ? "Local Muse is checking this chat…" : "Local Muse is checking agent roles…");
    pending.setAttribute("role", "status");
    guidance.append(pending);
    const controller = new AbortController();
    const signal = controller.signal;
    const cancel = () => { controller.abort(); pending.remove(); };
    for (const event of ["pointerdown", "input", "change", "click", "submit"]) {
      dialog.addEventListener(event, cancel, { signal, capture:true });
    }
    dialog.addEventListener("close", cancel, { signal });
    try {
      const advice = await request("/api/agents/" + encodeURIComponent(source) + "/schedule/suggest", {
        method:"POST", headers:{ "X-Eva-Agent":"active" }, redirect:"error", signal,
        body:{ text, thread_id:thread, free_search:free.checked,
          ...(paired.length ? {paired_titles:paired.map(r => r.title)} : {}) },
      });
      if (!advice || signal.aborted || busy || !current() || !dialog.open || !form.isConnected) return;
      const other = Number.isInteger(advice.paired_index) && paired[advice.paired_index];
      if (other && !assistant && !fallback?.named) {
        guidance.replaceChildren(el("strong", {text:"Local Muse found a similar routine on " + other.computer}),
          hint(other.title + " · " + other.schedule),
          hint("Check its current status before scheduling another copy."),
          button("View paired routines", () => {
            if (!current()) return;
            dialog.close();
            location.hash = "#/routines";
          }, "quiet"));
        return;
      }
      const match = agents.find(a => a.id === advice.id);
      if (assistant && match) {
        guidance.replaceChildren(hint("Local Muse found a similar assistant. " + (advice.why || "")));
        if (useAgent) guidance.append(button("Open " + match.name, () => {
          dialog.close(); useAgent(match.id);
        }, "quiet"));
        return;
      }
      if (match && !wantsNew && (!fallback?.named || fallback.id === match.id)) {
        const previous = fallback?.id === match.id ? fallback.routine : null;
        const suggested = advice.routine;
        const preferPrevious = previous && (suggested?.time_only || (previous.same_time && previous.enabled));
        const similar = preferPrevious ? previous : suggested || previous;
        showMatch(match, similar, advice.why, true);
      } else if (advice.new_name && !fallback?.named && !taken.has(advice.new_name.toLowerCase())) {
        fresh.value = advice.new_name;
        choose(true);
        guidance.replaceChildren(el("strong", { text:"Local Muse suggests a new agent" }),
          hint(advice.why || "This task looks different from the work your agents already do."));
      }
      if (referenceOnly && (match || isNew) && advice.earlier) {
        const subject = isNew ? fresh.value : match.name;
        if (subject) name.value = (subject + " · " + days.selectedOptions[0].textContent).slice(0, 80);
      }
      offerEarlier(advice.earlier);
    } catch {
      // The local model is optional. The ordinary editor is already usable.
    } finally { cancel(); }
  }
  document.body.append(dialog);
  dialog.addEventListener("cancel", e => { if (busy) e.preventDefault(); });
  dialog.addEventListener("close", () => dialog.remove(), { once:true });
  // Use exactly the same clock, weekday and time parser as the Routines page.
  // Never collapse a more complex schedule to a single day without asking.
  if (assistant) {
    if (!project) guidance.append(hint("This assistant runs when you chat with it. To automate a task, choose Schedule a routine from the + menu."));
    edit();
    dialog.showModal();
    if (text) askMuse(null, true);
    return;
  }
  if (!text) {
    edit();
    dialog.showModal();
    return;
  }
  title.textContent = "Reading the schedule…";
  dialog.showModal();
  draftCustomRoutine(text, { suggestOwner:true, freeSearch:free.checked }).then(({ routine, suggestion, cannot }) => {
    if (!dialog.open) return;
    if (!current()) return dialog.close();
    const match = agents.find(a => a.id === suggestion?.id);
    const wantsNew = /\b(?:new (?:bot|agent)|(?:create|make|set up) (?:a bot|an agent))\b/i.test(text);
    if (match && !wantsNew) {
      showMatch(match, suggestion.routine, suggestion.named ? "You named this agent in your request." :
        suggestion.routine ? "" : match.role, false);
    } else {
      if (wantsNew) choose(true);
      guidance.append(el("strong", { text:agents.length ? "Use an existing agent or create one for this task?" : "Create an agent for this task?" }),
        hint("New agents start with read-only access. You can review the schedule before saving."));
    }
    const schedule = routine?.schedule || {};
    const day = schedule.kind === "weekly" ? schedule.on : schedule.kind;
    const supported = !cannot && schedule.time && [...days.options].some(o => o.value === day);
    if (!supported) clock.value = "";
    if (supported) {
      days.value = day;
      clock.value = schedule.time;
    }
    if (!news && routine?.name) name.value = routine.name;
    if (referenceOnly) name.value = "Recurring task";
    if (news && clock.value >= "12:00") name.value = "News briefing";
    edit();
    if (!supported) status.textContent = "Check the repeat setting and choose a time. More schedules are available in Routines.";
    (isNew ? make : saved).focus();
    askMuse(suggestion, wantsNew);
  }, () => {
    if (!dialog.open) return;
    edit();
    clock.value = "";
    status.textContent = "Choose a day and time. Eva couldn’t read the schedule.";
  });
}
