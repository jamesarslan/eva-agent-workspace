// The Eva of another computer opens here through ports that Eva keeps for it. Its page shares the
// name 127.0.0.1 with every other page of this computer, so this runs before anything else: the
// one-time code leaves the address, and all that the page keeps goes with its tab.
(function () {
  "use strict";
  // Remove a provider reply before loading the rest of the app. A response
  // is usable only with the matching tab and a pending owner sign-in.
  const reply = new URLSearchParams(location.search);
  if (reply.get("state")?.startsWith("eva-account-")) {
    history.replaceState(null, "", location.pathname + "#/plugins");
    const state = reply.get("state");
    try {
      const key = "eva.pending." + state;
      const browser = sessionStorage.getItem(key);
      sessionStorage.removeItem(key);
      window.evaAccountReply = { state, browser, code: reply.get("code") };
    } catch { window.evaAccountReply = {}; }
  }
  // The same ports as in crates/eva-daemon/src/open_eva/door.rs.
  const FIRST = 24300, LAST = 24339, KEPT = "eva.visit";
  const port = Number(location.port);
  if (location.hostname !== "127.0.0.1" || port < FIRST || port > LAST) return;

  const visit = { at: "", home: "", code: "" };
  try {
    const kept = JSON.parse(sessionStorage.getItem(KEPT)) || {};
    Object.assign(visit, { at: kept.at || "", home: kept.home || "" });
  } catch { /* The first page in this tab. */ }
  if (/^#pair=[^&]+&at=/.test(location.hash)) {
    const sent = new URLSearchParams(location.hash.slice(1));
    // The page where the app's window was before it connected again.
    const go = sent.get("go") || "";
    history.replaceState(null, "", location.pathname + (go.startsWith("#/") ? go : ""));
    const at = sent.get("at").slice(0, 80), home = sent.get("home") || "";
    // Another computer had this port before.
    if (at !== visit.at) sessionStorage.clear();
    Object.assign(visit, { at, code: sent.get("pair"), home: /^(127\.0\.0\.1|localhost|\[::1\]):\d{1,5}$/.test(home) ? home : "" });
    sessionStorage.setItem(KEPT, JSON.stringify({ at, home: visit.home }));
  }
  try { Object.defineProperty(window, "localStorage", { value: sessionStorage }); } catch { /* Then a theme stays behind, never a sign-in. */ }
  globalThis.evaVisit = visit;
  if (visit.at) document.documentElement.dataset.visit = "";
})();
