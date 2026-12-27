// Chosen weekdays ("mon,thu") and one date ("2026-12-24"), for the routine
// editor and the setup card in Chat. schedule-when.js adds the rest.
import { el } from "./dom.js";

const DAYS = ["mon","tue","wed","thu","fri","sat","sun"];
const name = (day, style) => {
  // 1 January 2024 was a Monday.
  try { return new Date(2024,0,1 + DAYS.indexOf(day)).toLocaleDateString([],{weekday:style}); } catch (_) { return day; }
};
const chosen = on => DAYS.filter(day => String(on || "").toLowerCase().split(" ")[0].split(",").includes(day));
/** Every day of the week with its name, Monday first. */
export const weekdays = style => DAYS.map(day => [day,name(day,style)]);
const pad = n => String(n).padStart(2,"0");

/** Tomorrow as YYYY-MM-DD, in this computer's time. */
export function tomorrow() {
  const d = new Date();
  d.setDate(d.getDate() + 1);
  return d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate());
}

/** The value to start with when a person picks one of these schedules. */
export function startOn(kind, on) {
  if (kind === "weekly") return chosen(on).length ? on : "mon";
  if (kind === "monthly") return /^(\d{1,2}|last day|(first|second|third|fourth|last) [a-z]{3})(,|$)/.test(on || "") ? on : "1";
  if (kind === "once") return /^\d{4}-\d{2}-\d{2}$/.test(on || "") ? on : tomorrow();
  return "";
}

/** "Mondays and Thursdays" style wording, without the time. */
export function dayWords(kind, on) {
  if (kind === "once") {
    const [y,m,d] = String(on || "").split("-").map(Number);
    const date = new Date(y,m - 1,d);
    return y && !Number.isNaN(date.getTime())
      ? "Once on " + date.toLocaleDateString([],{weekday:"short",month:"short",day:"numeric",...(y !== new Date().getFullYear() ? {year:"numeric"} : {})})
      : "Once";
  }
  const days = chosen(on).map(day => name(day,"long"));
  if (!days.length) return "Every week";
  return "Every " + (days.length > 1 ? days.slice(0,-1).join(", ") + " and " : "") + days.at(-1);
}

/** Seven day buttons, or a date field. `change` receives the new value. */
export function dayPicker(kind, on, change, disabled = false) {
  if (kind === "once") {
    const input = el("input",{ class:"studio-input schedule-date", type:"date", value:startOn(kind,on), disabled, attrs:{"aria-label":"Date"} });
    input.addEventListener("input",() => change(input.value));
    return input;
  }
  let value = chosen(startOn(kind,on));
  return el("div",{ class:"schedule-days", attrs:{role:"group","aria-label":"Days"} },...DAYS.map(day => {
    const button = el("button",{ type:"button", disabled, text:name(day,"short"),
      attrs:{"aria-pressed":String(value.includes(day)),"aria-label":name(day,"long")} });
    button.addEventListener("click",() => {
      const next = value.includes(day) ? value.filter(d => d !== day) : [...value,day];
      if (!next.length) return; // One day always stays chosen.
      value = DAYS.filter(d => next.includes(d));
      button.setAttribute("aria-pressed",String(value.includes(day)));
      change(value.join(","));
    });
    return button;
  }));
}
