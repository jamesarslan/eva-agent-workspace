// The agent cannot look at a browser now: the one press that changes it, under the answer and in
// the panel beside the chat. What the press means stands next to it.
import { el } from "./dom.js";
import { agentHref } from "./router.js";
import { connectCard } from "./plugin-connect.js";
import { smallBrowserAsk } from "./small-browser.js";
import { failure, note } from "./studio.js";

const said = text => el("div", { class: "next-steps", attrs: { role: "group", "aria-label": "Browser" } },
  text ? el("span", { class: "chat-no-answer", text }) : null);

/** What an agent does in its browser after the press, in the mode that this chat has now. */
export function browserMeans({ name, options = {}, readOnly = false, full = false, mode = "" }) {
  const what = options.screen === "desktop" ? "A separate Linux desktop, with a terminal under your account there." :
    "A separate browser with its own sign-ins.";
  return what + " " + (readOnly ? "This chat is read only: you open the pages, " + name + " reads them." :
    full ? name + " uses it without asking, except for what you left ticked." :
    mode === "strict" ? name + " asks before each page and each step there." :
    name + " opens public pages there and asks before typing, sending or buying.");
}

/** Whether this answer ends with the button for the browser. */
export const waitsForBrowser = message => Boolean(message?.notices?.some(notice => notice.kind === "screen_needed" && notice.data));

/** The screen as this chat finds it: closed, open for the person, or held by the chat. */
export const screenNow = (state, thread) => !state?.active ? "closed" : state.thread && state.thread === thread ? "held" : "open";

/**
 * The same button wherever it stands. It opens the browser if it is closed, gives this chat control
 * and lets a waiting answer go on in a new message: nothing is sent again, and the agent still knows
 * its steps. `open` does the first two and says whether the person is still in this chat.
 */
export function browserButton({ name, now, open, goOn = null, cls = "next-step" }) {
  const trouble = el("div", { class: "browser-trouble" });
  const button = el("button", { class: cls, type: "button", on: { click: async () => {
    button.disabled = true;
    button.textContent = now === "closed" ? "Opening…" : "One moment…";
    trouble.replaceChildren();
    try {
      const done = await open();
      // The first start may need something that is not here yet. Nothing has happened until it is,
      // and then the same press goes on by itself.
      if (done?.first) trouble.replaceChildren(...smallBrowserAsk(done.first, { go:() => { button.hidden = false; button.click(); } }));
      else if (done) goOn?.("Go on.");
    } catch (e) { trouble.replaceChildren(note(failure(e), "error")); }
    button.disabled = false;
    button.hidden = Boolean(trouble.querySelector(".small-browser"));
    follow(now);
  } } });
  function follow(state) {
    now = state;
    if (button.disabled) return;
    button.textContent = now === "closed" ? "Open " + name + "’s browser" : now === "held" ? "Go on" : "Give control" + (goOn ? " and go on" : "");
  }
  follow(now);
  return { button, trouble, follow };
}

// The person's own Chrome, for those who want that one. Nothing in it runs before its own button.
function ownChrome(missing, place) {
  const text = "Use my own Chrome";
  if (!missing) return null;
  if (!missing.connect) return el("a", { class: "browser-other", href: chromeStep(missing)[1], text });
  const inside = el("div");
  return el("details", { class: "browser-other", on: { toggle: ({ target }) => {
    if (target.open && !inside.firstChild) inside.append(connectCard({ connect: missing.connect }, place));
  } } }, el("summary", { text }), inside);
}

// The agent's own browser is closed, or this chat has no control of it. `place.goOn` is there for the
// last answer only. `place.browser` is there only on the computer that runs Eva.
export function screenNeeded({ text, data }, place) {
  const { goOn, browser, name = "Eva" } = place;
  const box = said(text);
  if (!goOn) return box;
  if (!browser) {
    box.append(data.first ? el("span", { class: "chat-no-answer", text: name + "’s browser opens only on the computer that runs Eva. Open this chat there." }) :
      el("button", { class: "next-step", type: "button", text: "Go on", on: { click: () => goOn("Go on.") } }));
    return box;
  }
  const { button, trouble, follow } = browserButton({ name, now: data.now || "open", open: browser.open, goOn });
  const means = el("p", { class: "browser-means", text: browser.means });
  const draw = now => { follow(now); means.hidden = now === "held"; };
  draw(data.now || "open");
  // The panel says when the screen opens, closes or changes hands.
  box.addEventListener("eva:screen", ({ detail }) => { if (detail.agent === data.agent) draw(screenNow(detail, place.thread)); });
  box.classList.add("browser-card");
  box.append(means, button, ...[ownChrome(data.chrome, place), trouble].filter(Boolean));
  return box;
}

const chromeStep = data => data.account ? ["Share my Chrome", "#/plugins?app=" + encodeURIComponent(data.account)]
  : data.agent ? ["Open its permissions", agentHref(data.agent, "tools")] : [];

// The person asked for their own Chrome. It is added, and one switch is missing.
export function chromeNeeded({ text, data }) {
  const box = said(text);
  const [label, href] = chromeStep(data);
  if (label) box.append(el("a", { class: "next-step", href, text: label }));
  return box;
}
