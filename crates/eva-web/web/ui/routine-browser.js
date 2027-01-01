// Where a routine reads its websites: in the agent's own browser or in the person's own Chrome.
// The choice with its terms, the steps Chrome needs, and the button that ends it for one routine.
import { el, announce } from "./dom.js";
import { commandBox, copyText } from "./components.js";
import { createPluginAccount, fetchLocalPlugins, updatePluginAccount } from "./api.js";
import { screensHere } from "./agent-screen.js";
import { CHROME_ADDRESS, MY_CHROME, newMyChrome } from "./plugin-my-chrome.js";
import { action, flash, list, row, send, sub } from "./studio.js";

const setup = body => send("/api/agents/setup", body);
export const elsewhere = () => sub("Open Eva on the computer running it to do this.");

/** Chat has to know the new settings of an agent before the next message, or Eva refuses it. */
export async function agentChanged(before, now) {
  if (before === now) return;
  const saved = {};
  window.dispatchEvent(new CustomEvent("eva:setup", { detail:saved }));
  await saved.read;
}

/** The browser of a new routine when the person named none. */
export const usualBrowser = hasChrome => screensHere && hasChrome ? "my_chrome" : "own";

/** What the routine form sends. It showed this choice only here, and only with websites. */
export const chosenBrowser = ({ sites, browser }) => screensHere && sites?.trim() && ["own", "my_chrome"].includes(browser) ? { browser } : {};

const terms = sites => el("p", { class:"browser-terms", text:"This routine may open " + (list(sites) || "the websites you list") +
  " in your own Chrome, with the sign-ins you have there. It only opens and reads them, in tabs of its own that it closes again. " +
  "It cannot click, type, send or open other websites. The text of those pages goes to the model of this agent, and your other tabs never reach it. " +
  "You can end this on the routine’s page at any time, or for every routine with Stop sharing in Connectors." });

/** Both browsers as one choice. Choosing Chrome shows what the person agrees to. */
export function browserChoice({ key, value, sites, hasChrome, owner, disabled = false, onChange }) {
  const option = (id, title, hint) => el("label", { class:"studio-check" },
    el("input", { type:"radio", name:"browser-" + key, value:id, checked:value === id, disabled, on:{ change:() => onChange(id) } }),
    el("span", {}, el("span", { text:title }), sub(hint)));
  return el("fieldset", { class:"browser-choice" }, el("legend", { text:"Where it reads them" }),
    (hasChrome || value === "my_chrome") && option("my_chrome", "Use my Chrome", "Uses the sign-ins you already have there. Chrome has to be open when the routine runs."),
    option("own", "Use " + owner + "’s own browser", "You sign in there once. It also works while your Chrome is closed. The agent needs a screen."),
    value === "ended" && sub("You ended reading in your Chrome for this routine. It waits until you choose again."),
    value === "my_chrome" && terms(sites),
    !hasChrome && value !== "my_chrome" && sub("To use your own Chrome, install Chrome 144 or newer on this computer and open it once."));
}

const STEPS = {
  share: ["Share My Chrome with Eva", "Eva can then connect to your Chrome. Chats with Eva Native can ask to use it as well. " +
    "The first time, this installs Google’s connector for Chrome on this computer."],
  open: ["Open Chrome on this computer", "Eva does not start your Chrome by itself."],
  update: ["Update Chrome", "Eva needs Chrome 144 or newer. In Chrome, open Help, then About Google Chrome."],
  switch: ["Turn on remote debugging in Chrome", "Paste this address into Chrome’s address bar and turn on “Allow remote debugging for this browser instance”."],
  connect: ["Connect Chrome", "Chrome asks whether it may be controlled. Choose Allow there. It asks again after Chrome or Eva was started again."],
  choose: ["Choose where it reads", "You ended reading in your Chrome for this routine."],
};

async function share() {
  const { plugins } = await fetchLocalPlugins({ fresh:true });
  const plugin = (plugins || []).find(p => p.id === MY_CHROME);
  if (!plugin) throw new Error("This Eva does not know My Chrome. Update Eva and try again.");
  let account = plugin.accounts?.[0];
  if (!account) {
    if (plugin.setup?.missing_launcher) throw new Error("My Chrome needs Node.js LTS with npm on this computer. Install it and try again.");
    account = (await createPluginAccount(newMyChrome(plugin))).account;
  }
  await updatePluginAccount(account.id, { enabled_harnesses:["eva"] });
  await setup({ op:"check" });
}

const parts = r => ({ chrome:r.steps.find(s => s.kind === "chrome"), sites:r.steps.filter(s => s.kind === "chrome_site") });
const done = step => step.state === "done";

// Say what happens in Chrome while Eva waits for it.
async function inChrome(view, text, body) {
  view.state.doing = text;
  view.draw();
  try { await setup(body); } finally { view.state.doing = ""; }
}
const openSites = (view, id, r) => inChrome(view, "Eva opens " + list(r.sites) + " in your Chrome. Choose Allow there if Chrome asks.", { op:"chrome_sites", routine:id });
const connect = (view, id, r) => {
  const { sites } = parts(r);
  // Websites that were fine before do not have to be opened again after a restart of Chrome.
  return sites.length && sites.every(done) ? inChrome(view, "Chrome asks for your permission now. Choose Allow there.", { op:"chrome" }) : openSites(view, id, r);
};

const ask = (view, asking) => () => { view.state.asking = asking; view.draw(); };

/** An open sign-in in the agent's own browser can be done in the person's Chrome instead. */
export const chromeInstead = (r, hasChrome) => Boolean(screensHere && hasChrome && r?.browser === "own" &&
  r.steps.some(s => s.kind === "sign_in" && !done(s)));
export const chromeOffer = (view, id, r, who) => view.state.asking ? change(view, id, r, who)
  : [action("Use my Chrome", ask(view, true), "primary")];

/** The other choices for a routine that is saved already. */
function change(view, id, r, who, hasChrome) {
  const choose = (browser, said) => async () => {
    const { agents } = await setup({ op:"browser", routine:id, browser });
    await agentChanged(who.revision, agents[r.agent]?.revision);
    view.state.asking = false;
    announce(r.name + said);
  };
  if (view.state.asking) return [terms(r.sites), row(
    view.button("Use my Chrome for this routine", choose("my_chrome", " reads in your Chrome now."), "primary"), action("Cancel", ask(view, false), "quiet"))];
  return [row(
    r.browser !== "my_chrome" && hasChrome && action("Use my Chrome", ask(view, true)),
    r.browser !== "own" && view.button("Use " + who.name + "’s own browser", choose("own", " reads in the agent’s own browser now."), "quiet"),
    r.browser === "my_chrome" && view.button("Stop reading in my Chrome", choose("ended", " no longer reads in your Chrome."), "quiet"))];
}

/** What is left to do for a routine that reads in Chrome, as buttons for one line or one step. */
export function chromeButtons(view, id, r, who, hasChrome) {
  if (!screensHere) return [elsewhere()];
  const { chrome } = parts(r), again = view.button("Check again", () => setup({ op:"check" }));
  switch (chrome?.next) {
    case "share": return [view.button("Share with Eva", share, "primary")];
    case "open": case "update": return [again];
    case "switch": return [action("Copy the address", async () => { flash(await copyText(CHROME_ADDRESS) ? "Copied. Paste it into Chrome’s address bar." : "Could not copy it."); }), again];
    case "connect": return [view.button("Connect Chrome", () => connect(view, id, r), "primary")];
    case "choose": return change(view, id, r, who, hasChrome);
    default: return [view.button("Open and check", () => openSites(view, id, r), "primary")];
  }
}

/** The steps with their state, title and content. */
export function chromeSteps(view, id, r, who, hasChrome) {
  const { chrome, sites } = parts(r), out = [];
  if (!chrome) return out;
  const open = sites.filter(s => !done(s)), all = !open.length && !chrome.next;
  const buttons = () => row(...chromeButtons(view, id, r, who, hasChrome));
  if (chrome.next) {
    const [title, text] = STEPS[chrome.next];
    const then = chrome.next === "connect" && !(sites.length && sites.every(done)) ? " Eva then opens " + list(r.sites) + " and tells you whether you are signed in." : "";
    out.push([false, title, sub(view.state.doing || text + then), chrome.next === "switch" && commandBox(CHROME_ADDRESS), buttons()]);
  } else {
    out.push([true, "Your Chrome is connected", sub("Chrome asks again after Chrome or Eva was started again."),
      all && view.state.doing && sub(view.state.doing),
      all && screensHere && row(view.button("Check the websites", () => openSites(view, id, r), "quiet"))]);
  }
  if (chrome.next === "choose") return out;
  if (open.length) {
    const names = list(open.map(s => s.what)), why = open.find(s => s.note);
    out.push([false, "Be signed in to " + names + " in your Chrome", sub(chrome.next ? "Eva looks at this once Chrome is connected."
      : view.state.doing || (!why ? "Eva opens " + names + " there and looks."
        : (open.length > 1 ? why.what + ": " : "") + why.note)),
      !chrome.next && buttons()]);
  }
  for (const step of sites.filter(done)) out.push([true, "Looked at " + step.what + " in your Chrome", sub(step.note || "It opens without asking for a sign-in.")]);
  return out;
}

/** Which browser a saved routine reads in, and the button that changes or ends it. */
export function readsIn(view, id, r, who, hasChrome) {
  const chrome = r.browser === "my_chrome";
  if (!r.sites?.length || r.browser === "ended" || chromeInstead(r, hasChrome) || !chrome && !(hasChrome && screensHere)) return [];
  return [el("p", { text:"Reads " + list(r.sites) + (chrome ? " in your Chrome. It only opens and reads them, in tabs of its own." : " in " + who.name + "’s own browser.") }),
    ...(screensHere ? change(view, id, r, who, hasChrome) : [elsewhere()])];
}
