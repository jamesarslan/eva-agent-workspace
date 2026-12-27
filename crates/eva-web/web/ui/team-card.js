// A team on the card of the reply that prepared it: who does what, when, and who gets the result.
// One press sets up all of it. To change it, the person says so in the chat.
import { el } from "./dom.js";
import { chip, link, list, row, sub } from "./studio.js";
import { changeInChat, setupList, setups } from "./setup-steps.js";
import { startNote } from "./routine-start.js";
import { nextLine } from "./schedule-when.js";
import { routineModelName } from "./routine-model.js";

const line = (label, ...value) => el("div",{class:"setup-line"},el("span",{text:label}),el("div",{},...value));
const before = old => old && el("div",{class:"setup-before"},sub("Until now"),el("p",{text:old}));

// Who gets the result stands on the card of that one: "After EV writer". So it is said here only for
// others, and the model only when it is not the usual one.
function member({ agent:who, routine, sign_in }, seen, when, open, names) {
  const { was } = seen, reads = [...(routine?.sites || []),...seen.apps], model = routine?.model || who?.model;
  const role = who?.role, asks = [sign_in?.length && "Sign in to " + list(sign_in),seen.connect.length && "Connect " + list(seen.connect)].filter(Boolean);
  const others = seen.hands_to.filter(name => !names.has(name)), follows = routine?.schedule === "after_routine" && names.has(seen.place);
  const more = el("details",{class:"team-more",open:open.has(seen.member)},el("summary",{text:"What it does"}),
    routine && el("p",{text:routine.request}),before(was.request),
    who?.instructions && el("p",{text:who.instructions}),before(was.instructions),
    reads.length > 0 && sub("Reads " + list(reads) + ". It cannot click, type, send or buy on a schedule."));
  more.addEventListener("toggle",() => more.open ? open.add(seen.member) : open.delete(seen.member));
  return el("li",{class:"team-member"},
    el("div",{class:"team-who"},el("strong",{text:seen.member}),!seen.new_agent && chip(Object.keys(seen.was).length ? "Changes" : seen.changes ? "Stays as it is" : "Gets a new routine")),
    role && el("p",{class:"team-job",text:role}),was.role && sub("Until now: " + was.role),
    routine && line("When",el("strong",{text:when(routine,seen)}),seen.next?.length > 1 && sub(nextLine(seen.next,routine.time)),
      was.timing && sub("Until now: " + when(was.timing,was.timing)),
      !follows && startNote({ ...routine,place:seen.place },seen.new_folder) && sub(startNote({ ...routine,place:seen.place },seen.new_folder))),
    others.length > 0 && line("Hands on",el("strong",{text:"Each result to " + list(others)})),
    (model || was.model !== undefined) && line("Model",model ? el("strong",{},routineModelName(model)) : el("span",{text:"Your default model"}),
      was.model !== undefined && el("span",{class:"studio-sub"},"Until now: ",was.model ? routineModelName(was.model) : "your default model")),
    asks.length > 0 && line("You will",...asks.map(text => el("strong",{text}))),
    more);
}

// The rows before the press. `when` puts a schedule in words, `open` remembers what is unfolded.
export function teamPlan(team, preview, when, open) {
  const names = new Set(preview.team.map(seen => seen.member));
  return [el("ol",{class:"team-members"},...preview.order.map(at => member(team[at],preview.team[at],when,open,names))),
    sub("Each one gets the result of the one before it. They start while Eva is running on this computer.")];
}

const changed = seen => Object.keys(seen.was).length > 0 || !seen.changes;

// "3 agents, not started yet", or what is new next to saved ones.
export function teamChip({ team }) {
  const fresh = team.filter(s => s.new_agent).length, other = team.filter(s => !s.new_agent && changed(s)).length;
  if (fresh === team.length) return fresh + " agents, not started yet";
  return [fresh && fresh + " new",other && other + " changed"].filter(Boolean).join(", ") || "No changes";
}

// Each member after the press, with what is still missing for it.
export function teamDone(members, state) {
  const known = setups();
  return [el("ul",{class:"team-members"},...members.map(({ agent, routine }) => {
    const now = known && routine ? known.routines[routine.id] : routine, who = known?.agents[agent.id] || agent;
    return el("li",{class:"team-member"},el("strong",{text:who.name}),
      sub(routine && !now ? routine.name + " was deleted." : now ? state(now) : who.name + " is ready in Agents."),
      known && now && setupList(agent.id,routine?.id));
  })),
  row(changeInChat(members[0].agent.id,members[0].routine?.id),link("Open Agents","#/agents","quiet"),link("Open Routines","#/routines","quiet"))];
}
