// Open the whole Eva of another computer: the menu of the computer in the side bar, the button on
// its card, and the question that `eva machines open NAME` brings here.
import { announce } from "./dom.js";
import { inMacApp } from "./api.js";
import { action, failure, loading, note, send, sheet } from "./studio.js";
import { elsewhere } from "./visit.js";

const AT = "/api/local/open-eva";

/** Only the Eva of the computer a person sits at opens another one. */
export const mayOpen = ["127.0.0.1", "localhost", "[::1]"].includes(globalThis.location?.hostname) && !elsewhere;

// The browser lets a page open a tab only while the press lasts, so an empty one waits for the address.
function newTab(name) {
  const tab = window.open("about:blank", "_blank");
  if (!tab) return null;
  tab.opener = null;
  tab.document.title = "Eva on " + name;
  tab.document.body.textContent = "Opening Eva on " + name + "…";
  return tab;
}

/** Open the Eva of the computer `name` in a tab of its own, or in this one (`here`). */
export async function openComputer(name, { here = false } = {}) {
  // The app opens a window of its own and says itself what went wrong.
  if (inMacApp()) return void globalThis.webkit.messageHandlers.eva.postMessage(JSON.stringify({ open: name }));
  const tab = here ? window : newTab(name);
  if (!tab) return problem(name, { message: "This browser did not allow a new tab. Allow it for this page, then try again." });
  announce("Opening Eva on " + name);
  try {
    const { url } = await send(AT, { name });
    tab.location.replace(url);
  } catch (error) {
    if (!here) tab.close();
    problem(name, error, here);
  }
}

function problem(name, error, here = false) {
  const ui = sheet("Eva on " + name + " did not open", { center: true });
  const open = label => action(label, () => { ui.close(); void openComputer(name, { here }); }, "primary");
  const say = (error, ...buttons) => {
    ui.body.replaceChildren(note(failure(error), "warn"));
    ui.foot.replaceChildren(action("Close", ui.close, "quiet"), ...buttons);
  };
  const start = action("Start it", async () => {
    ui.body.replaceChildren(loading("Starting Eva on " + name + "…"));
    ui.foot.replaceChildren();
    try {
      await send(AT + "/start", { name });
      ui.name.textContent = "Eva runs on " + name;
      ui.body.replaceChildren();
      ui.foot.replaceChildren(open("Open"));
    } catch (error) { say(error, start); }
  }, "primary");
  say(error, error.code === "not_running" ? start : open("Try again"));
}

/** Ask before the Eva of `name` opens here. A link can bring a page this far, only a press goes on. */
export function askToOpen(name) {
  const ui = sheet("Open Eva on " + name + "?", { center: true });
  const go = action("Open", () => {
    ui.body.replaceChildren(loading("Connecting to " + name + "…"));
    ui.foot.replaceChildren();
    void openComputer(name, { here: true }).finally(ui.close);
  }, "primary");
  ui.foot.append(action("Cancel", ui.close, "quiet"), go);
  go.focus();
}
