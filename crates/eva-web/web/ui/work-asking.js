// The mode of the Work session on screen: how much it does without asking, and the change of that
// while it runs.
import { request } from "./api.js";
import { announce } from "./dom.js";
import { ALLOW_ALL_LABEL, followAskingOff } from "./approval-session.js";
import { modeButton, rememberMode } from "./box-mode.js";

export function sessionAsking(onChange) {
  const asking = followAskingOff(onChange);
  let id = "", key = "", harness = "", access = null, saving = false, moved = 0, revision = 0;

  const send = async (options) => {
    const mine = revision;
    try {
      const data = await request("/api/local/work-sessions/" + encodeURIComponent(id) + "/access", options);
      if (mine !== revision) return;
      if (options?.body && data?.trust_mode !== options.body.trust_mode) throw new Error("Eva could not confirm the mode. Try again.");
      access = data;
      if (options?.body) {
        if (harness === "eva") rememberMode(data.trust_mode);
        announce("Mode: " + data.access);
        asking.refresh();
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
    // Called whenever the session is drawn. It asks Eva only when the session or its state changed.
    follow(session, live) {
      const next = session?.id ? session.id + (live ? " live" : "") : "";
      if (next === key) return;
      revision++;
      const other = session?.id !== id;
      key = next; id = session?.id || ""; harness = session?.harness || ""; access = null; saving = false;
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
    name: () => asking.isOff() ? ALLOW_ALL_LABEL : access?.access || "",
    // The mode of the message box. `own` names the access that nobody can change here.
    mode({ id: button, own }) {
      const known = Boolean(access?.options?.length);
      return modeButton({ id: button, options: known ? access.options : [{ id: "own", label: own, description: "Chosen when the session started", allowed: true }],
        value: known ? access.trust_mode : "own", saved: Boolean(access?.everything) && access.trust_mode === "turbo", watch: asking, note: access?.counts, saving, onPlan() {},
        onPick: (mode) => { revision++; saving = true; asking.error = ""; onChange(); send({ method: "POST", body: { trust_mode: mode } }); } });
    },
  };
}
