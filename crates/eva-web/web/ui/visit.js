// This page shows the Eva of another computer, opened from the Eva of the computer a person sits
// at. visit-boot.js read the address. The sign-in stays in this page's memory (see api.js).
import { $, el } from "./dom.js";

const { evaVisit } = globalThis;
delete globalThis.evaVisit;

/** This page came through a port that leads to another computer. */
export const elsewhere = Boolean(evaVisit);
/** The name of that computer here, or "". */
export const visiting = evaVisit?.at || "";

/** What the pages call the computer whose Eva they show. */
export const shownComputer = visiting || "This computer";

const owner = visiting ? "Eva on " + visiting : "The Eva of another computer";

/** The title of the window. It begins with the other computer, so that no two are mixed up. */
export const pageTitle = title => visiting ? owner + " · " + title : title + " · Eva";

/** Sign in with the one-time code that came with the address, once. A person pressed Open for it a
 * moment ago. Gives false when there was none, and calls `refused` when it did not work. */
export async function arrive({ claim, signIn, refused }) {
  const code = evaVisit?.code;
  if (!code) return false;
  evaVisit.code = "";
  try { await signIn((await claim(code)).token); } catch { refused(); }
  return true;
}

/** In place of the form that asks for a token: the way back to the Eva that can open this one again.
 * `bind` is the address of the Eva that answers here, in case she uses such a port herself. */
export function visitCard(bind = "") {
  if (!elsewhere || !visiting && bind.endsWith(":" + location.port)) return;
  document.documentElement.dataset.visit = "";
  $("signin-title").textContent = owner;
  const app = globalThis.webkit?.messageHandlers?.eva;
  const again = visiting && evaVisit.home && el("a", { class: "btn primary", id: "visit-again", text: "Open again",
    href: location.protocol + "//" + evaVisit.home + "/app/#/machines?open=" + encodeURIComponent(visiting),
    on: { click: event => { if (app) { event.preventDefault(); app.postMessage(JSON.stringify({ open: visiting })); } } } });
  $("signin-lede").replaceChildren("The sign-in ended with the page, because it is never kept on this computer.",
    el("span", { class: "actions" }, again || "Open it again from your own Eva, under Computers."));
}

let looking = 0;

/** While the other computer does not answer, say so, `look` for it and go on when it is `back`. */
export function theWay(state, { look, back }) {
  if (!visiting) return;
  const lost = state === "down";
  if (lost === Boolean(looking)) return;
  if (lost) {
    looking = setInterval(look, 3000);
    document.body.append(el("p", { id: "visit-lost", role: "status", text: visiting + " does not answer. Eva keeps trying." }));
  } else {
    looking = clearInterval(looking) || 0;
    $("visit-lost")?.remove();
    back();
  }
}

if (visiting) {
  for (const name of document.querySelectorAll(".brand-name")) name.textContent = visiting;
  document.body.append(el("div", { id: "visit-name", text: visiting, attrs: { "aria-hidden": "true" } }));
  // Another tab would not be signed in.
  document.addEventListener("click", event => event.target.closest?.('a[target="_blank"][href^="#"]')?.removeAttribute("target"), true);
}
