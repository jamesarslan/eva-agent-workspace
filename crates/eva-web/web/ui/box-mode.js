// The mode of a chat or a Work session: how much Eva does without asking, as the control of the
// message box shows it.
import { ALLOW_ALL_LABEL, boxesFor, confirmAllowAll } from "./approval-session.js";

// The same words as in Eva's own rules; a test compares them.
const LINES = {
  strict: ["Ask for everything", "Asks before each change, command and web page."],
  ask: ["Ask for changes", "Looks and tests alone. Asks before changes and other commands."],
  edits: ["Accept edits", "Edits files in the project and tests alone. Asks before other commands."],
  smart: ["Smart", "Works in the project alone. Asks before risky steps and what leaves this computer."],
};
const EVERYTHING = "Skips routine approvals here. Ticked groups and protected actions can still ask.";
const NAME = "What the agent does without asking";
const clock = (at) => new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

export const modeLabel = (id) => LINES[id]?.[0] || "";

// Older hosts may still list Turbo as a mode. It is not an ordinary choice:
// a new grant goes through the warning and the session's own allowance.
export const fullTrust = raw => ["turbo", "bypass", "bypass_all", "full_auto"].includes(String(raw || "").trim().toLowerCase());

// Only an explicit Chat → Work review carries an ordinary mode across.
export const toWorkTrust = (id) => {
  const mode = String(id || "").trim().toLowerCase();
  if (mode === "smart" || mode === "auto" || mode === "experienced_engineer") return "experienced_engineer";
  return ["strict", "ask", "edits"].includes(mode) ? mode : "";
};

// The modes of a chat with Eva Native. `reason` says why only the first one is there.
export const chatModes = (reason) => Object.entries(LINES).map(([id, [label, description]]) =>
  ({ id, label, description, allowed: !reason || id === "strict", reason }));

// The mode when nobody chose one: Smart when allowed, else the highest allowed mode.
export const usualMode = (options) => options.findLast((option) => option.allowed).id;

/**
 * The button and its list, for `listButton`.
 *
 * `options`: { id, label, description, allowed, reason }, `value` the one that counts and `onPick(id)`.
 * `watch` follows "Allow everything" of this chat or session, see `followAskingOff`, and `saved` says
 * that the settings of the agent or session allow everything. `usual`: nobody chose `value`. `plan`: "Plan first" is on, and
 * `onPlan(false)` ends it. `note` says from when a change counts.
 */
export function modeButton({ id, work = null, options, value, watch = null, saved = false, usual = false, plan = false, canPlan = false, planLocked = false, level = options[0]?.level, onPick, onPlan, note = "", saving = false, disabled = false }) {
  const reading = value === "read_only";
  const all = !reading && (saved || Boolean(watch?.isOff()));
  const state = watch?.state;
  const unplanned = (go) => async (...args) => {
    if (await go?.(...args) !== false && plan) onPlan(false);
  };
  const entries = () => {
    const startWork = work?.();
    const busy = saving || Boolean(watch?.busy);
    const row = (option) => ({
      id: option.id, icon: "shield", text: option.label, line: option.description, checked: !plan && !all && option.id === value,
      disabled: !option.allowed || busy, reason: option.reason,
      pick: unplanned(all || (usual && options.length > 1) || option.id !== value ? () => onPick(option.id) : null),
    });
    // Show the whole range together, including the modes that ask more often.
    const rest = options.map(row);
    // An agent that never asks Eva has nothing to allow.
    const hosted = options[0]?.hosted && options[0].canAllow && state?.hosted_full;
    const everything = (all || hosted || (options.length > 2 && (state?.offered || state?.reason))) && {
      id: "everything", icon: "shield", text: ALLOW_ALL_LABEL, tone: "warning", checked: !plan && all, title: state?.never,
      line: !saved ? EVERYTHING : value === "turbo" ? "Turbo allows routine actions in this session. Choose another mode to turn it off."
        : "The agent’s settings allow routine actions. Choose another mode to turn it off here.",
      disabled: reading || !(all || state.offered) || busy, reason: reading ? "Leave Read only first." : state?.reason,
      pick: all ? unplanned(null) : state.confirmed ? unplanned(() => watch.start(boxesFor(state)))
        : () => confirmAllowAll(watch, unplanned(watch.start)),
      boxes: all && watch?.isOff() && state?.boxes?.map((box) => ({ id: "box-" + box.id, text: box.label, on: box.ticked, disabled: busy,
        pick: (on) => watch.start({ ...boxesFor(state), [box.id]: on }) })),
    };
    const count = state?.allowed_count || 0;
    const desktopGrant = !all && !state?.hosted_full && state?.chat_mode_here === false && state.asking_off;
    const ran = count > 0 && {
      id: "ran", icon: "list", text: "Ran without a question", note: String(count),
      more: { title: "Ran without a question", entries: () => [
        ...state.allowed.map((row, index) => ({ id: "step-" + index, text: row.what || row.tool, note: clock(row.at), stay: true, pick() {} })),
        count > state.allowed.length && { id: "earlier", text: "And " + (count - state.allowed.length) + " earlier ones", line: "The audit log has them all", stay: true, pick() {} },
      ] },
    };
    return [
      (canPlan || plan) && { id: "plan", icon: "list", text: "Plan first", line: "Read only. Makes a plan without changing files.",
        checked: plan, disabled: busy || !canPlan || planLocked, pick: () => { if (!plan) onPlan(true); } },
      ...rest, everything, "-",
      startWork && { ...startWork, dom: "mode-open-work", text: "Start Work…",
        line: "Review this draft in a separate session. Previous messages stay here." },
      desktopGrant && { id: "turn-off", icon: "reset", text: "Turn off desktop allowance", line: "Eva asks again on the computer running this chat.", disabled: busy, pick: watch.end },
      all && { id: "turn-off", icon: "reset", text: "Turn off", line: "Eva asks again", disabled: busy, pick: saved ? () => onPick(usualMode(options)) : watch.end }, ran,
    ];
  };
  const chosen = plan ? "Plan first" : all ? ALLOW_ALL_LABEL : options.find((option) => option.id === value)?.label || "Mode";
  const failed = watch?.error || "";
  const levelName = { safe: "Safe", balanced: "Balanced", turbo: "Turbo" }[level];
  const caption = [levelName && ("Computer level · " + levelName + ". " + (level === "turbo"
    ? "Turbo still follows the selected mode." : "The computer can limit these choices.")), note].filter(Boolean).join(" ");
  return {
    id, kind: "is-mode", icon: plan ? "list" : "shield", text: chosen, value: plan ? "plan" : all ? "everything" : value, disabled,
    // Until Eva has said whether everything is allowed here, no other mode is shown.
    tone: failed ? "problem" : watch?.loading ? "loading" : all && !plan ? "warning" : "",
    name: "Mode: " + chosen + (failed ? ". " + failed : ""), title: [failed, chosen, note].filter(Boolean).join(". "),
    list: { label: NAME, side: "trigger", caption, entries, onOpen: watch && ((redraw) => watch.refresh().then(redraw)) },
  };
}
