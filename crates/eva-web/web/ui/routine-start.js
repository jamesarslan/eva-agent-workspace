// What starts a routine besides a time: another routine, a web page or a folder. Eva looks at
// pages and folders itself, without a model. The words, the fields and the notes are the same on
// the setup card, in Routines and in Agents.
import { el } from "./dom.js";
import { list, select, sub } from "./studio.js";
import { live, setups } from "./setup-steps.js";

export const STARTS = [["after_routine","After another routine"],["page_changes","When a web page changes"],["new_files","When a file arrives, changes or is deleted in a folder"]];
export const startsItself = kind => STARTS.some(([known]) => known === kind);
const site = address => String(address || "").replace(/^https?:\/\/(www\.)?/,"").replace(/\/$/,"");
export const homePath = path => String(path || "").replace(/^(\/Users\/|\/home\/|[A-Z]:\\Users\\)[^/\\]+/i,"~");

// "After Tender scout". `place` is the name of the routine before it, which the ID does not say.
export function startWords(kind, on, place) {
  if (kind === "after_routine") return place ? "After " + place : "After a routine that was deleted";
  if (kind === "page_changes") return "When " + (site(on) || "a page") + " changes";
  if (kind === "new_files") return "When a file arrives, changes or is deleted in " + (place || homePath(on) || "a folder");
  return "";
}

const hours = n => n === 1 ? "every hour" : "every " + n + " hours";

// One sentence on what that means, for a card and for the form.
export function startNote({ schedule, hours:every, place }, newFolder = "") {
  if (schedule === "after_routine") return "It gets each result of " + (place || "that routine") + " as material to work on. When there is nothing new, it does not start.";
  if (schedule === "page_changes") return "Eva looks there " + hours(every || 3) + " by itself, without a model. The first look only remembers the page.";
  if (schedule === "new_files") return "Eva looks there by itself, without a model. Only what is new, changes or is deleted from now on counts. It gets the names, and the text of text files. A run that got such text does not use the web." +
    (newFolder ? " Setting it up also adds this folder to your projects." : "");
  return "";
}

// The fields for one of these starts. `change` gets the field and its new value.
export function startFields({ kind, on, hours:every, self = "", routines = [], disabled = false, invalid = false }, change) {
  const bad = invalid ? { "aria-invalid":"true" } : {};
  if (kind === "after_routine") {
    const others = routines.filter(r => r.id !== self), known = others.some(r => r.id === on);
    const box = select("The routine before it",[...(known ? [] : [["", others.length ? "Choose a routine" : "There is no other routine yet"]]),
      ...others.map(r => [r.id,r.name])],known ? on : "",v => change("on",v));
    box.id = "routine-field-schedule-on"; box.disabled = disabled;
    return [box];
  }
  const text = el("input",{ id:"routine-field-schedule-on", class:"studio-input routine-start-input", type:"text", value:kind === "new_files" ? homePath(on) : on || "", disabled,
    placeholder:kind === "page_changes" ? "example.com/tenders" : "~/inbox",
    attrs:{ "aria-label":kind === "page_changes" ? "Address of the page" : "Folder", autocapitalize:"off", spellcheck:"false", ...bad } });
  text.addEventListener("input",() => change("on",text.value.trim()));
  if (kind !== "page_changes") return [text];
  const steps = [1,3,6,12,24], now = Number(every) || 3;
  const often = select("How often Eva looks",(steps.includes(now) ? steps : [...steps,now].sort((a,b) => a - b)).map(n => [String(n),n === 24 ? "Once a day" : "Look " + hours(n)]),
    String(now),v => change("hours",Number(v)));
  often.disabled = disabled;
  return [text,often];
}

const moment = at => {
  const then = new Date(at), today = then.toDateString() === new Date().toDateString();
  return then.toLocaleString([],{ ...(today ? {} : { weekday:"short",month:"short",day:"numeric" }), hour:"numeric",minute:"2-digit" });
};

// The last hand-over of a saved routine, or what Eva saw last at its page or folder.
export function lastStart(routine) {
  const { name, handed, seen } = routine;
  if (handed) {
    const other = handed.from === name ? handed.to || "a routine that was deleted" : handed.from, at = moment(handed.at);
    const gave = handed.from === name;
    if (handed.state === "started") return (gave ? "Last result went to " : "Got the last result of ") + other + ", " + at;
    if (handed.state === "waiting") return (gave ? "Its result waits for " : "Waits to start with the result of ") + other;
    return (gave ? "The last result did not start " + other : "Did not start with the last result of " + other) + (handed.reason ? ": " + handed.reason.replace(/\.$/,"") : "") + ", " + at;
  }
  if (!seen) return "";
  if (seen.problem) return "Last look failed: " + seen.problem.replace(/\.$/,"") + ", " + moment(seen.checked_at);
  return seen.changed_at ? "Seen last: " + seen.text + ", " + moment(seen.changed_at) : "Nothing new so far. Last look " + moment(seen.checked_at);
}

// Everyone who works one after another with this routine, first to last. Those who start after the
// same one stand together.
function chain(routines, id) {
  const seen = new Set();
  let first = id;
  while (routines[first]?.after && routines[routines[first].after] && !seen.has(first)) { seen.add(first); first = routines[first].after; }
  const levels = [], done = new Set();
  for (let level = [first]; level.length; level = Object.keys(routines).filter(k => level.includes(routines[k].after) && !done.has(k))) {
    level.forEach(k => done.add(k));
    levels.push(level);
  }
  return levels;
}

// "Works in a team: Tender scout → Tender analyst". Hidden for an agent that works alone.
export const teamLine = (agent, routine = "") => live("studio team-line", "team " + agent + "/" + routine, () => {
  const { routines, agents } = setups();
  const own = routine || Object.keys(routines).find(id => routines[id].agent === agent && chain(routines,id).length > 1);
  const levels = own && routines[own] ? chain(routines,own) : [];
  if (levels.length < 2) return [];
  const name = id => agents[routines[id].agent]?.name || routines[id].name;
  return [sub("Works in a team: " + levels.map(level => list(level.map(name))).join(" → "))];
});
