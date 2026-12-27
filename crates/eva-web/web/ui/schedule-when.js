// The days and times of a routine that follows the clock, for the routine editor and the setup card
// in Chat. The computer that runs Eva puts a schedule in words and works out when it starts next.
import { el } from "./dom.js";
import { action, failure, select, send } from "./studio.js";
import { dayPicker, startOn, weekdays } from "./schedule-days.js";

export const TIMED = ["daily","weekdays","weekly","monthly","once"];
const MOST = 24, PLACES = ["first","second","third","fourth","last"];
const rhythm = on => / every (\d+) weeks(?: from ([\d-]+))?$/.exec(on || "");
const pad = n => String(n).padStart(2,"0");

/** Whether only Eva's own words say this schedule: days of a month, every few weeks, several times a day. */
export const ownWords = (kind, { time, on }) => kind === "monthly" || String(time || "").includes(",") || kind === "weekly" && Boolean(rhythm(on));

/** What the list of schedules shows for a saved one. "weeks" is a weekly schedule that leaves weeks out. */
export const shownKind = (kind, on) => kind === "weekly" && rhythm(on) ? "weeks" : kind;

/** The schedule to start with when a person picks one from that list. */
export function pickKind(shown, on) {
  if (shown !== "weekly" && shown !== "weeks") return { kind:shown, on:startOn(shown,on) };
  const days = startOn("weekly",on).split(" ")[0];
  return { kind:"weekly", on:shown === "weeks" ? days + " every 2 weeks" : days };
}

/** "Next: Mon, Jan 4 · Mon, Feb 1 · Mon, Mar 1", in the time of the computer that runs Eva. A single
 *  time is the schedule itself, so it is not said again. */
export function nextLine(next, time) {
  let day = "";
  return next.length < 2 ? "" : "Next: " + next.map(at => {
    const date = at.slice(0,10), clock = at.slice(11,16), [y,m,d] = date.split("-"), again = date === day;
    day = date;
    // The schedule names the only time of the day already.
    return [!again && new Date(y,m - 1,d).toLocaleDateString([],{weekday:"short",month:"short",day:"numeric"}),
      clock !== time && clock].filter(Boolean).join(", ");
  }).join(" · ");
}

// A few values of one kind, each with its own field.
function several({ name, more, most, disabled, make, added }, values, change) {
  const box = el("div",{ class:"schedule-several" });
  const draw = (focus = -1) => {
    const say = () => change(values.join(","));
    box.replaceChildren(...values.map((value,at) => el("span",{ class:"schedule-one" },make(value,now => { values[at] = now; say(); },at),
      values.length > 1 && el("button",{ type:"button",class:"studio-action quiet square",disabled,text:"×",attrs:{ "aria-label":"Remove this " + name },
        on:{ click:() => { values.splice(at,1); say(); draw(Math.max(at - 1,0)); } } }))));
    if (!disabled && values.length < most) box.append(action(more,() => { values.push(added(values.at(-1))); say(); draw(values.length - 1); },"quiet"));
    box.children[focus]?.querySelector("select, input")?.focus();
  };
  draw();
  return box;
}

const ordinal = n => n + (n % 10 === 1 && n !== 11 ? "st" : n % 10 === 2 && n !== 12 ? "nd" : n % 10 === 3 && n !== 13 ? "rd" : "th");

// "15", "last day" or "first mon".
function monthDay(value, disabled, change) {
  let [place,name] = value.split(" ");
  if (name === "day") [place,name] = ["last day",""];
  const say = () => { days.hidden = !PLACES.includes(place); change(days.hidden ? place : place + " " + (name ||= "mon")); };
  const days = select("Day of the week",weekdays("long"),name || "mon",v => { name = v; say(); });
  const group = (label, options) => el("optgroup",{ attrs:{ label } },options.map(([v,text]) => el("option",{ value:v,text })));
  const places = el("select",{ class:"studio-input",disabled,attrs:{ "aria-label":"Day of the month" } },
    group("Day of the month",[...Array.from({ length:31 },(_,at) => [String(at + 1),ordinal(at + 1)]),["last day","Last day"]]),
    group("Day of the week",PLACES.map(v => [v,v[0].toUpperCase() + v.slice(1)])));
  places.value = place;
  places.addEventListener("change",() => { place = places.value; say(); });
  days.disabled = disabled;
  days.hidden = !PLACES.includes(place);
  return [places,days];
}

// The last answer, so drawing the same form again asks nothing.
let last = { key:"" };

/** The fields for the day and the time, and when that starts next. `change` gets "on" or "time" and the new value. */
export function whenFields({ kind, time, on, id = "", disabled = false, invalid = false }, change) {
  const now = { kind, time:time || "08:00", ...(["weekly","monthly","once"].includes(kind) ? { on:startOn(kind,on) } : {}) };
  const note = el("small",{ class:"hint schedule-next",attrs:{ role:"status" } }), parts = [];
  const first = el("input",{ class:"studio-input schedule-date",type:"date",disabled,attrs:{ "aria-label":"First day" } });
  let timer = 0;
  const show = ({ said, problem }) => {
    note.textContent = problem || nextLine(said.next,now.time);
    first.value = rhythm(said?.schedule.on)?.[2] || first.value;
  };
  const look = wait => {
    const key = JSON.stringify([id,now]);
    clearTimeout(timer);
    if (last.key === key && Date.now() - last.at < 60000) return show(last);
    timer = setTimeout(async () => {
      const answer = { key,at:Date.now() };
      try { answer.said = await send("/api/routines/custom/when",{ ...now,...(id ? { id } : {}) }); }
      catch (e) { answer.problem = failure(e); }
      if (key !== JSON.stringify([id,now])) return;
      if (!answer.problem) last = answer;
      show(answer);
    },wait);
  };
  const set = (key, value) => { now[key] = value; change(key,value); look(300); };

  if (kind === "weekly") {
    const every = rhythm(now.on);
    let days = now.on.split(" ")[0], weeks = every?.[1], from = every?.[2];
    const say = () => set("on",days + (weeks ? ` every ${weeks} weeks${from ? ` from ${from}` : ""}` : ""));
    if (weeks) {
      const steps = [2,3,4,...(weeks > 4 ? [Number(weeks)] : [])];
      const often = select("How often",steps.map(n => [String(n),"Every " + n + " weeks"]),weeks,v => { weeks = v; say(); });
      often.disabled = disabled;
      parts.push(often);
      first.value = from || "";
      first.addEventListener("change",() => { from = first.value; say(); });
    }
    parts.push(dayPicker(kind,now.on,v => { days = v; say(); },disabled));
    if (weeks) parts.push(el("label",{ class:"schedule-from" },"Starting",first));
  }
  if (kind === "monthly") parts.push(several({ name:"day",more:"Add a day",most:MOST,disabled,make:(v,say) => monthDay(v,disabled,say),
    added:v => /^\d+$/.test(v) && v < 15 ? "15" : "last day" },now.on.split(","),v => set("on",v)));
  if (kind === "once") parts.push(dayPicker(kind,now.on,v => set("on",v),disabled));
  parts.push(several({ name:"time",more:"Add a time",most:kind === "once" ? 1 : MOST,disabled,make:(v,say,at) => {
    const input = el("input",{ id:at ? "" : "routine-field-schedule-time",class:"studio-input schedule-time",type:"time",value:v,disabled,
      attrs:{ "aria-label":"Time of day",...(invalid ? { "aria-invalid":"true" } : {}) } });
    input.addEventListener("input",() => say(input.value));
    return input;
  },added:v => pad(Math.min(Number(v.slice(0,2) || 8) + 3,23)) + ":" + (v.slice(3,5) || "00") },now.time.split(",").map(v => v.padStart(5,"0")),v => set("time",v)));
  look(0);
  return [...parts,note];
}
