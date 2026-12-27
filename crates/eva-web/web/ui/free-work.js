// Work that goes on without questions between the owner's computers. Both have to agree: here the
// owner says what may start from here, and there what may arrive.
import { el } from "./dom.js";
import { boxesFor, confirmAllowAll, followAskingOff } from "./approval-session.js";
import { note, sub } from "./studio.js";

const ALLOW_HERE = "Let my other Evas work freely here";

// What still stops while it is on.
function stillAsks(state) {
  const { in_my_name: name, deletes } = boxesFor(state);
  if (name && deletes) return "Still asks before paying or publishing in your name, and before deleting outside the project.";
  if (name) return "Still asks before paying, or sending and publishing in your name.";
  if (deletes) return "Still asks before deleting outside the project.";
  return "Only wiping and Eva's own settings still stop.";
}

// One line with its switch. The switch moves when Eva has saved the choice, and only turning it on
// asks first.
function lever(key, label, line, watch, words) {
  const on = watch.isOff();
  const box = el("input", { type: "checkbox", checked: on, disabled: !on && !watch.state.offered, attrs: { role: "switch", "data-key": key } });
  box.addEventListener("click", (ev) => {
    ev.preventDefault();
    if (watch.busy) return;
    if (on) void watch.end();
    else confirmAllowAll(watch, watch.start, { ...words, yes: "Work freely" });
  });
  return [
    el("label", { class: "free-work" }, el("span", {}, label, line && sub(line)), el("span", { class: "your-plugin-switch" }, box)),
    watch.error && note(watch.error, "error"),
  ].filter(Boolean);
}

let here = null;
const own = followAskingOff(drawHere, "Your other Evas work freely here.");
let looked = 0;

function drawHere() {
  const focused = here.contains(document.activeElement);
  here.hidden = !own.state;
  if (!own.state) return;
  const line = own.isOff() ? stillAsks(own.state) : own.state.offered
    ? "What they start on this computer then runs without a question." : own.state.reason;
  here.replaceChildren(el("h2", { id: "free-work-here", text: "This computer" }),
    ...lever("free work here", ALLOW_HERE, line, own, {
      title: ALLOW_HERE + "?", covers: "It covers what they start from now on. You turn it off here, or with eva machines free-work off.",
    }));
  if (focused) here.querySelector("input").focus({ preventScroll: true });
}

/** The panel "This computer" at the top of the page Computers. It draws itself again, so the page
 * and what somebody types there stay as they are. */
export function freeWorkHere() {
  here ||= el("section", { class: "free-work-here studio", hidden: true, attrs: { "aria-labelledby": "free-work-here" } });
  own.follow({ other_evas: true });
  // Another window or the terminal may have changed it.
  if (own.state && Date.now() - looked > 5000) {
    own.error = "";
    drawHere();
    void own.refresh();
  }
  looked = Date.now();
  return here;
}

const there = new Map();

/** It is on here, and as far as this page knows not on that computer. */
export const waitsForYes = name => !!there.get(name)?.waits;

/**
 * The switch on the card of another computer, or null. `eva` is its entry of /api/local/other-evas.
 * The card is drawn again often, also by `redraw`, so what was chosen is kept outside the node, and
 * each control has a `data-key` of its own that brings the focus back. `ask` asks that Eva anew: the
 * owner may have allowed it there a moment ago.
 */
export function freeWorkSwitch(eva, redraw, ask) {
  const { name, overview } = eva;
  if (!there.has(name)) there.set(name, { watch: followAskingOff(() => redraw(), "Eva works freely on " + name + ".") });
  const one = there.get(name), { watch } = one;
  watch.follow({ computer: name });
  // Each answer of that Eva is a new object. The computer may also be another one by now.
  if (one.eva && one.eva !== eva) void watch.refresh();
  one.eva = eva;
  // An older Eva cannot work freely, and why it is not on offer stands above, on this computer.
  const on = watch.isOff();
  if (on && one.on === false) setTimeout(ask);
  if (watch.state) one.on = on;
  one.waits = on && !overview?.free_work;
  // That computer did not hear yet that the owner turned it off.
  const late = !on && watch.state?.note;
  if (!watch.state || (!on && !late && !(watch.state.offered && overview?.level))) return null;
  const allow = "“" + ALLOW_HERE + "”";
  const line = !on ? late || "Eva asks before commands there. In a project she edits files alone."
    : overview?.free_work ? stillAsks(watch.state)
    : !overview?.level ? "Not yet: update the Eva on " + name + "."
    : overview.level === "safe" ? "Not yet: " + name + " is at the Safe level, where Eva always asks."
    : "Not yet: turn on " + allow + " on " + name + ".";
  return el("div", { class: "free-work-there" }, ...lever("free work " + name, el("span", {}, "Works freely", el("span", { class: "sr-only", text: " on " + name })), line, watch, {
    title: "Let Eva work freely on " + name + "?",
    covers: "It covers work that starts on this computer. " + name + " has to allow it too.",
  }));
}
