// The browser for the window in which a person signs in for an agent on a Mac. macOS sends a clicked
// link to the Chrome that is open, so it can land in that window. Google Chrome for Testing is an app
// of its own. Eva offers it before the window opens and gets it only after a press here.
import { request } from "./api.js";
import { action, sheet, sub } from "./studio.js";
import { smallBrowserBox } from "./small-browser.js";

const AT = "/api/local/sign-in-browser";
// Said once, it holds until the page is loaded again.
let without = false;

// Before a sign-in window opens. Goes on at once where there is nothing to offer, and where Eva
// cannot say.
export async function signInBrowserFirst() {
  if (without) return;
  const state = await request(AT, { method:"POST", body:{ action:"status" } }).catch(() => null);
  if (!state || state.installed) return;
  const goOn = await new Promise(done => {
    const view = sheet("A browser for signing in", { center:true, onClose:() => done(false) });
    const end = () => { done(true); view.close(); };
    view.body.append(
      sub(state.usual
        ? "The sign-in window is an ordinary browser. While your own is closed, a link you click in another app can open in that window."
        : "This Mac has no browser that can show the sign-in window."),
      sub("With Google Chrome for Testing " + (state.usual ? "your links stay out of it" : "Eva can show it, and your links stay out of it") +
        ". Eva gets it from Google, keeps it in her own folder, where it takes about 380 MB, and uses it only for signing in."),
      smallBrowserBox(state, { at:AT, get:"Get the sign-in browser", ready:"The browser for signing in is ready.", ended:end,
        moved:busy => { view.foot.hidden = busy; } }));
    view.foot.append(state.usual ? action("Go on without it", () => { without = true; end(); }, "quiet") : action("Not now", view.close, "quiet"));
  });
  if (!goOn) throw Error("The sign-in window was not opened.");
}
