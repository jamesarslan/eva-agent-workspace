// Settings, Health checks: the results of `eva doctor`, and a Fix button for each repair Eva can
// make safely. The daemon decides what can be repaired and checks again afterwards.

import { fetchLocalDoctor, repairDoctorCheck } from "./api.js";
import { notice, panel, skeleton } from "./components.js";
import { announce, clear, el, formatDateTime } from "./dom.js";
import { smallBrowserRow } from "./small-browser.js";
import { doctorRow } from "./view-computer.js";

const URGENCY = { fail: 0, warn: 1 };
const RESULT_KIND = { repaired: "ok", failed: "danger" };

const newState = () => ({ report: null, loading: false, error: "", repairing: "", result: null, redraw: null });
let state = newState();

export function clearDiagnostics() {
  state = newState();
}

async function check(fresh) {
  const own = state;
  own.loading = true;
  own.error = "";
  own.redraw?.();
  try {
    own.report = await fetchLocalDoctor({ fresh });
  } catch (err) {
    own.error = err?.message || "Eva could not run the checks.";
  }
  own.loading = false;
  own.redraw?.();
}

async function repair(row, onRepaired) {
  const own = state;
  own.repairing = row.id;
  own.result = null;
  own.redraw?.();
  try {
    own.result = await repairDoctorCheck(row.id, row.repair);
    announce(own.result.title + ": " + own.result.outcome + ".");
  } catch (err) {
    own.result = { title: row.title, outcome: "failed", reason: err?.message || "The repair did not run." };
  }
  own.repairing = "";
  onRepaired();
  await check(true);
}

function resultNotice(result) {
  const kept = (result.kept || []).map((path) => " Eva kept the old file: " + path);
  return notice(RESULT_KIND[result.outcome] || "info", result.reason + kept.join(""), {
    title: result.title + ": " + result.outcome,
  });
}

function repairBox(row, onRepaired) {
  return el("div", { class: "doctor-fix" + (row.status === "fail" ? " is-fail" : "") },
    el("p", { class: "doctor-fix-text", text: "Fix does this: " + row.repair }),
    el("button", {
      class: "btn sm",
      type: "button",
      text: state.repairing === row.id ? "Fixing…" : "Fix",
      disabled: Boolean(state.repairing || state.loading),
      attrs: { "aria-label": "Fix: " + row.title, "data-doctor-fix": row.id },
      on: { click: () => repair(row, onRepaired) },
    }));
}

/** The panel, and `show(visible)`: the checks run the first time someone looks at them. */
export function diagnosticsPanel({ canRepair, onRepaired }) {
  const again = el("button", {
    class: "btn sm", id: "diagnostics-check", type: "button", text: "Check again",
    on: { click: () => { state.result = null; check(true); } },
  });
  const view = panel("Health checks", { id: "settings-diagnostics-panel", actions: [again] });
  view.el.dataset.level = "chat";
  const content = el("div", { class: "diagnostics", attrs: { "aria-live": "polite" } });
  view.body.append(content);

  const missingBrowser = (item) => item.id === "small-browser" && item.status !== "ok";
  const row = (item) => doctorRow(item, !canRepair ? null
    : missingBrowser(item) ? smallBrowserRow(() => check(true))
    : item.repair ? repairBox(item, onRepaired) : null);
  const draw = () => {
    clear(content);
    again.disabled = Boolean(state.loading || state.repairing);
    if (state.result) content.append(resultNotice(state.result));
    if (state.error) content.append(notice("danger", state.error));
    if (!state.report) {
      if (state.loading) content.append(skeleton(3, "health checks"));
      return;
    }
    const rows = Array.isArray(state.report.rows) ? state.report.rows : [];
    const wrong = rows.filter((r) => r.status in URGENCY).sort((a, b) => URGENCY[a.status] - URGENCY[b.status]);
    // Eva sends people here for the small browser, so it is never folded away.
    const offered = rows.filter((r) => !(r.status in URGENCY) && missingBrowser(r));
    const rest = rows.filter((r) => !(r.status in URGENCY) && !missingBrowser(r));
    content.append(el("p", { class: "hint", text:
      (wrong.length ? (wrong.length === 1 ? "1 check needs" : wrong.length + " checks need") + " attention." : "Nothing needs attention.") +
      " Checked " + formatDateTime(state.report.checked_at) + "." }));
    if (wrong.length + offered.length) content.append(el("div", { class: "rows" }, [...wrong, ...offered].map(row)));
    if (rest.length) {
      content.append(el("details", { class: "diagnostics-rest" },
        el("summary", { text: "Other checks (" + rest.length + ")" }),
        el("div", { class: "rows" }, rest.map(row))));
    }
  };
  state.redraw = draw;
  draw();
  return {
    el: view.el,
    show(visible) {
      if (visible && !state.report && !state.loading && !state.error) check(false);
    },
  };
}
