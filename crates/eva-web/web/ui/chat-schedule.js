// A draft from the Chat composer. It stays in the tab until Review, and
// the second click is bound to the exact setup the owner saw.
import { draftCustomRoutine, request } from "./api.js";
import { icon } from "./components.js";
import { el } from "./dom.js";
import { routineModel } from "./routine-model.js";
import { weekdays } from "./schedule-days.js";
import { protectedDraftText } from "./secrets.js";

const repeat = /\b(?:every|each)\s+(day|morning|evening|night|weekday|monday|tuesday|wednesday|thursday|friday|saturday|sunday)s?\b|\bdaily\b/i;

// Leave questions about routines, changes to saved work and quoted examples
// to normal Chat. The + menu offers the editor for any other wording.
export function scheduleIntent(text) {
  return text.length <= 1600 && !/^[\/@>"'“]|[\n\r\x60]/.test(text) && repeat.test(text)
    && !/^(?:why|when|where|how|what|do I|does|is|explain|imagine|translate|rewrite)\b|\b(?:example|instead|already|cancel|pause|stop|delete|reschedule|do not|don't|don’t)\b/i.test(text)
    && /\b(?:summari[sz]e|check|monitor|watch|search|scan|brief|report|collect|look (?:up|for|at)|prepare|gather|schedule|give me|tell me|send me|remind me)\b/i.test(text);
}

const button = (text, click, style = "") => el("button", { class:"btn " + style, type:"button", text, on:{ click } });
const hint = text => el("small", { class:"hint", text });
const field = (text, node) => el("label", {}, el("span", { text }), node);
const option = (value, text) => el("option", { value, text });

export function openSchedule({ text, source, thread, agents, current, sendOnce, created }) {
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
  const fresh = el("input", { type:"text", value:news ? "News desk" : "", maxLength:64, placeholder:"Agent name" });
  const saved = button("Existing agent", () => choose(false));
  const make = button("New agent", () => choose(true));
  const who = el("div");
  let isNew, busy = false, model = "";
  function choose(create) {
    isNew = create;
    saved.setAttribute("aria-pressed", String(!create));
    make.setAttribute("aria-pressed", String(create));
    who.replaceChildren(field(create ? "New agent name" : "Agent", create ? fresh : owner));
  }
  choose(!owner.value);
  const name = el("input", { type:"text", value:news ? (time < "12:00" ? "Morning news" : "News briefing") :
    text.replace(repeat, "").trim().split(/\s+/).slice(0, 6).join(" ").slice(0, 60), maxLength:80, placeholder:"Routine name" });
  const task = el("textarea", { rows:3, value:text, placeholder:"What should the agent do each time?" });
  const days = el("select", {}, option("daily", "Every day"), option("weekdays", "Weekdays"),
    weekdays("long").map(([id, label]) => option(id, label)));
  days.value = "daily";
  const clock = el("input", { type:"time", value:time });
  const free = el("input", { type:"checkbox", checked:news || /\b(?:web|search|internet|online)\b/i.test(text) });
  const modelField = routineModel({ compact:true, value:model, onChange:value => { model = value; } });
  const form = el("div", { class:"schedule-fields" },
    el("div", { class:"schedule-choices" }, saved, make),
    el("div", { class:"schedule-time" }, who, field("Routine", name)), field("Instructions", task),
    el("div", { class:"schedule-time" }, field("Repeat", days), field("Local time", clock)),
    el("div", {}, el("span", { text:"Model for this routine" }), modelField),
    el("label", { class:"schedule-web" }, free, el("span", {}, "Use free web search only",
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
    show("Who should run this?", form,
      sendOnce ? button("Send as chat", () => { dialog.close(); sendOnce(); }, "quiet") : button("Cancel", () => dialog.close(), "quiet"),
      button("Review schedule", () => run(review), "primary"));
  }
  async function review() {
    const weekly = days.value !== "daily" && days.value !== "weekdays";
    const data = { thread_id:thread, agent_id:isNew ? "" : owner.value, new_name:isNew ? fresh.value.trim() : "",
      name:name.value.trim(), request:task.value.trim(), schedule:weekly ? "weekly" : days.value, on:weekly ? days.value : "",
      time:clock.value, model, free_search:free.checked };
    if (!data.name || !data.request || !data.time || !(isNew ? data.new_name : data.agent_id)) {
      throw new Error("Choose an agent and fill in the routine name, instructions and time.");
    }
    if ([data.new_name, data.name, data.request].some(v => protectedDraftText(v) !== v)) {
      throw new Error("Remove private keys from the routine before continuing.");
    }
    const { preview } = await post({ ...data, confirm:false });
    if (!dialog.open || !current()) return;
    const line = (label, value) => el("div", {}, el("dt", { text:label }), el("dd", { text:value }));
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
    const create = button(isNew ? "Create agent and schedule" : "Schedule", () => run(async () => {
      const { done } = await post({ ...data, confirm:true, was:preview });
      created();
      show("Scheduled", el("div", {}, el("strong", { text:done.routine.name }),
        el("p", { text:done.agent.name + " · " + days.selectedOptions[0].textContent + " · " + preview.time + " local time" }),
        hint("Keep Eva running on this computer. You can pause the routine or check its results in Routines.")),
        button("Done", () => dialog.close(), "quiet"),
        button("Open routines", () => { dialog.close(); location.hash = "#/routines"; }, "primary"));
    }), "primary");
    show(preview.name, el("div", {}, rows,
      preview.new_agent && hint((preview.model ? "The new agent will also use this model in Chat. " : "") +
        (preview.free_search ? "Its chats can use the web with your usual settings. Only the routine is limited to free search." : "Its chats start with web access off.")),
      hint("Runs while Eva is open on this computer. Results appear in Routines.")),
      button("Back", edit, "quiet"), create);
    if (preview.blockers?.length) {
      create.disabled = true;
      status.textContent = preview.blockers.join(" ");
    }
  }
  document.body.append(dialog);
  dialog.addEventListener("cancel", e => { if (busy) e.preventDefault(); });
  dialog.addEventListener("close", () => dialog.remove(), { once:true });
  // Use exactly the same clock, weekday and time parser as the Routines page.
  // Never collapse a more complex schedule to a single day without asking.
  if (!text) {
    edit();
    dialog.showModal();
    return;
  }
  title.textContent = "Reading the schedule…";
  dialog.showModal();
  draftCustomRoutine(text).then(({ routine }) => {
    if (!dialog.open) return;
    const schedule = routine?.schedule || {};
    const day = schedule.kind === "weekly" ? schedule.on : schedule.kind;
    const supported = schedule.time && [...days.options].some(o => o.value === day);
    if (!supported) clock.value = "";
    if (supported) {
      days.value = day;
      clock.value = schedule.time;
    }
    if (!news && routine?.name) name.value = routine.name;
    if (news && clock.value >= "12:00") name.value = "News briefing";
    edit();
    if (!supported) status.textContent = "Choose a day and time. More schedules are available in Routines.";
    saved.focus();
  }, () => {
    if (!dialog.open) return;
    edit();
    clock.value = "";
    status.textContent = "Choose a day and time. Eva couldn’t read the schedule.";
  });
}
