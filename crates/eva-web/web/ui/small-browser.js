// The small browser of the agents on a Mac. They never use the Chrome of its owner, so without it
// they open no page. The first screen asks once. Health offers it as well.
import { request } from "./api.js";
import { announce, el } from "./dom.js";
import { action, failure, note, row, send, sheet, sub } from "./studio.js";

const SMALL = "/api/local/small-browser";
const here = (act, at = SMALL) => request(at, { method:"POST", body:{ action:act } });

const STEPS = { checking:"Checking the download…", starting:"Trying it once…" };

// One button that turns into the progress. The download goes on when this leaves the page.
// `ended` hears that the browser is there. `moved` hears when a download begins or ends.
// `at`, `get` and `ready` are the address and the words of another browser that Eva can get.
export function smallBrowserBox(state, { machine = "", ended, moved = () => {}, at = SMALL, get = "Get it", ready = "The small browser is ready." }) {
  const box = el("div", { class:"small-browser", attrs:{ "aria-live":"polite" } });
  const size = state.megabytes + " MB";
  const bar = values => el("progress", { attrs:{ "aria-label":"Download", ...values } });
  function draw(now) {
    const job = now.job?.installing, problem = now.job?.problem;
    moved(!!job);
    if (now.installed) {
      announce(ready);
      return ended();
    }
    if (!job) {
      box.replaceChildren(...[problem && note(problem, "error"),
        row(action((problem ? "Try again" : get) + ", " + size, () => step("get"), "primary"))].filter(Boolean));
      return;
    }
    const whole = job.of_megabytes;
    const cancel = action("Cancel", () => step("cancel"), "quiet");
    cancel.disabled = job.stopping;
    box.replaceChildren(bar(whole && job.step === "getting" ? { max:whole, value:job.megabytes } : {}),
      row(sub(job.stopping ? "Stopping…" : STEPS[job.step] || (whole ? job.megabytes + " of " + whole + " MB" : "Getting it…")), cancel));
    setTimeout(() => { if (box.isConnected && cancel.isConnected) void step("status"); }, 700);
  }
  // Another Mac gets it itself and answers when it has it.
  function there() {
    moved(true);
    box.replaceChildren(bar({}), sub("That Mac is getting " + size + ". This can take a few minutes."));
    return send("/api/agents/screen-setup", { op:"browser", target:machine, get:true });
  }
  async function step(act) {
    try { draw(await (machine ? there() : here(act, at))); }
    catch (e) { draw({ job:{ problem:failure(e) } }); }
  }
  draw(state);
  return box;
}

// Before an agent's browser starts. Goes on at once where nothing is missing.
export async function smallBrowserFirst(known = null, machine = "") {
  const state = known || await here("status");
  if (!state || state.installed) return;
  const got = await new Promise(done => {
    const view = sheet("A small browser for your agents", { center:true, onClose:() => done(false) });
    view.body.append(sub("Your agents work in a browser without a window. This one from Google is theirs alone, so your own Chrome stays yours."),
      smallBrowserBox(state, { machine, ended:() => { done(true); view.close(); }, moved:busy => { view.foot.hidden = busy; } }));
    view.foot.append(action("Not now", view.close, "quiet"));
  });
  if (!got) throw Error("Without the small browser your agents open no pages. Get it here or under Settings, Health checks.");
}

// The same question on the card with the one press. `go` presses again.
export const smallBrowserAsk = (state, { go }) => [sub(state.text), smallBrowserBox(state, { ended:go })];

// The same under Health, next to its row.
export function smallBrowserRow(ended) {
  const box = el("div", { class:"doctor-fix" });
  here("status").then(state => { if (state && !state.installed) box.replaceChildren(smallBrowserBox(state, { ended })); },
    e => box.replaceChildren(note(failure(e), "error")));
  return box;
}
