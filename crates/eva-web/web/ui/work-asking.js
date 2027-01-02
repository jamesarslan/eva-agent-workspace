// The mode of the Work session on screen: how much it does without asking, and the change of that
// while it runs.
import { request } from "./api.js";
import { announce } from "./dom.js";
import { ALLOW_ALL_LABEL, followAskingOff } from "./approval-session.js";
import { fullTrust, modeButton } from "./box-mode.js";

export function sessionAsking(onChange) {
  const asking = followAskingOff(onChange);
  let id = "", key = "", access = null, saving = false, moved = 0, revision = 0;
  const effective = () => access?.effective_trust_mode || access?.trust_mode;

  const send = async (options) => {
    // An access_changed event may arrive before the save returns. Only its
    // confirmation may unlock Send, and an older lookup cannot replace it.
    if (saving && !options?.body) return;
    const mine = ++revision;
    try {
      const data = await request("/api/local/work-sessions/" + encodeURIComponent(id) + "/access", options);
      if (mine !== revision) return;
      if (options?.body && data?.trust_mode !== options.body.trust_mode) throw new Error("Eva could not confirm the mode. Try again.");
      if (data?.options?.some(option => fullTrust(option.id))) {
        data.options = data.options.filter(option => !fullTrust(option.id));
      }
      access = data;
      if (options?.body) {
        announce("This session: " + data.access);
        if (asking.state) asking.state = { ...asking.state, asking_off: false };
        await asking.refresh();
      }
    } catch (err) {
      // Looking never shows an error: an older Eva has no such page.
      if (mine === revision && options?.body) asking.error = err?.message || "Could not change the mode. Try again.";
    } finally {
      if (mine === revision) { saving = false; onChange(); }
    }
  };

  return {
    asking,
    busy: () => saving || asking.busy,
    readOnly: session => (effective() || session?.trust_mode) === "read_only",
    // Called whenever the session is drawn. It asks Eva only when the session or its state changed.
    follow(session, live) {
      const next = session?.id ? session.id + (live ? " live" : "") : "";
      if (next === key) return;
      revision++;
      const other = session?.id !== id;
      key = next; id = session?.id || ""; access = null; saving = false;
      asking.follow(id ? { session_id: id } : null);
      if (id && !other) asking.refresh();
      if (id && live) send();
    },
    // What the session itself reports.
    heard(state) {
      if (state === "asking") asking.refresh();
      else if (state === "access_changed") send();
      else if (state === "auto_allowed" && !moved) moved = setTimeout(() => { moved = 0; asking.refresh(); }, 1000);
    },
    // The mode in words, once Eva has told it.
    name: () => asking.isOff() && effective() !== "read_only" ? ALLOW_ALL_LABEL : access?.access || "",
    // The mode of the message box. `own` names the access that nobody can change here.
    mode({ id: button, own, live, level }) {
      const known = Boolean(access?.options?.length);
      const current = effective();
      // Some programs call several modes “own settings”. Show what the server
      // enforces, not an Eva approval policy the program cannot use.
      const value = !known ? "own" : access.options.some(option => option.id === current) ? current
        : access.options.find(option => option.label === access.access)?.id || current;
      const limited = known && current !== access.trust_mode;
      const note = [known && "Changes apply only to this session.", limited && "The computer limits the selected mode.", access?.counts].filter(Boolean).join(" ");
      const watch = live ? { ...asking, refresh: () => Promise.all([asking.refresh(), send()]) } : asking;
      // A redraw can show the new mode before the allowance check returns.
      // Keep the picker locked with Send until both parts of the change finish.
      return modeButton({ id: button, options: known ? access.options : [{ id: "own", label: access?.access || own, description: "Chosen when the session started", allowed: true }],
        level: known ? access.level || level : "", value, usual: limited, saved: value === "turbo", watch, note, saving, disabled: saving, onPlan() {},
        onPick: (mode) => { if (saving || asking.busy) return; saving = true; asking.error = ""; onChange(); send({ method: "POST", body: { trust_mode: mode } }); } });
    },
  };
}
