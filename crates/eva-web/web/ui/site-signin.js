// Signing in to the sites an agent should use. The person does it by hand, in an ordinary browser
// window with the agent's own profile. Afterwards Eva opens each site and sees whether it still asks.
import { el } from "./dom.js";
import { screensHere } from "./agent-screen.js";
import { signInBrowserFirst } from "./sign-in-browser.js";
import { smallBrowserFirst } from "./small-browser.js";
import { action, failure, loading, note, row, send, sub } from "./studio.js";

const STATES = {
  new: "Not opened yet",
  open: "Open in the sign-in window",
  signed_in: "Signed in",
  asks: "Still asks for a sign-in",
  unknown: "Eva could not tell",
  refused: "Cannot be opened",
};

// Every site Eva knows for the agent, and a field for another one. `onChange` hears when all of
// them are signed in, or no longer are, and when the window opens or closes.
export function siteSignIns({ agent, onChange = () => {} }) {
  const url = "/api/agents/" + encodeURIComponent(agent.id) + "/screen";
  const box = el("div", { class:"site-signins" });
  const other = el("input", { type:"text", class:"studio-input", placeholder:"mail.example.com", autocomplete:"off", spellcheck:false,
    attrs:{ "aria-label":"Another site to sign in to", inputmode:"url", autocapitalize:"none" } });
  let rows = [];
  let open = false, busy = "", problem = "";

  const done = () => rows.length > 0 && rows.every(r => r.state === "signed_in");
  const merge = found => {
    for (const now of found || []) {
      const at = rows.findIndex(r => r.host === now.host);
      if (at >= 0) rows[at] = { ...now, site:rows[at].site };
      else rows.push(now);
    }
  };
  async function ask(what, op, sites) {
    if (busy) return;
    const before = done() + "/" + open;
    busy = what; problem = ""; draw();
    try {
      if (op === "sign_in") {
        await smallBrowserFirst();
        // An open window goes on in the browser it has.
        if (!open) await signInBrowserFirst();
      }
      const answer = await send(url, { op, ...(sites ? { sites } : {}) });
      open = Boolean(answer.signing_in);
      merge(answer.sites);
      if (op === "sign_in") other.value = "";
    } catch (e) { problem = failure(e); }
    busy = ""; draw();
    if (before !== done() + "/" + open) onChange({ open, done:done() });
  }
  const show = sites => ask("Opening the browser window…", "sign_in", sites);
  const button = (text, press, kind = "") => {
    const b = action(text, press, kind);
    b.disabled = Boolean(busy);
    return b;
  };

  function draw() {
    if (!screensHere) {
      box.replaceChildren(sub("Open Eva on the computer that runs it to sign in there."));
      return;
    }
    const left = rows.filter(r => !["signed_in", "refused"].includes(r.state)).map(r => r.site);
    const list = rows.length > 0 && el("ul", {}, ...rows.map(r => {
      const again = button(r.state === "new" ? "Open" : "Open again", () => show([r.site]), "quiet");
      again.setAttribute("aria-label", again.textContent + " " + r.host);
      return el("li", { class:r.state },
        el("div", {}, el("strong", { text:r.host }), sub(STATES[r.state] || ""), r.note && sub(r.note)),
        r.state !== "refused" && again);
    }));
    const opened = open || rows.some(r => r.state === "open");
    const asks = rows.some(r => r.state === "asks");
    const next = busy ? loading(busy)
      : opened || rows.some(r => ["asks", "unknown"].includes(r.state))
        ? row(button(opened ? "I’ve signed in" : "Check again", () => ask("Checking each site…", "signed_in", left.length ? left : rows.map(r => r.site)), opened ? "primary" : ""))
        : left.length > 0 && row(button("Open sign-in window", () => show(left), "primary"));
    const add = !busy && el("form", { class:"studio-row" }, other, el("button", { class:"studio-action", type:"submit", text:"Open" }));
    if (add) add.onsubmit = event => {
      event.preventDefault();
      if (other.value.trim()) void show([other.value.trim()]);
    };
    box.replaceChildren(...[
      list,
      opened && !busy && sub("A browser window is open for " + agent.name + ". Sign in there and stay signed in if the site offers it. Then press I’ve signed in, also when you closed the window yourself."),
      !opened && asks && !busy && sub("If you did sign in, open the site again and choose to stay signed in."),
      next, add, problem && note(problem, "error"),
    ].filter(Boolean));
  }
  // What Eva knows already, also after the page was closed in between.
  function known(answer) {
    open = Boolean(answer?.signing_in);
    merge(answer?.sites);
    draw();
  }
  draw();
  return { box, known };
}
