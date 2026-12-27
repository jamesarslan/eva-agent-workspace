// Signing in to another computer: first its key, then the keys that already work, then a password
// that is used once. The same steps serve "Add a computer" and "Sign in again".
import { el } from "./dom.js";
import { commandBox, panel } from "./components.js";
import { currentSessionRevision } from "./api.js";
import { action, failure, field, flash, loading, note, row, send, sheet, stack, sub } from "./studio.js";
import { openDraft, takeDraft } from "./drafts.js";

const base = "/api/local/computers/";
export const computers = (what, body = {}) => send(base + what, body);

/** Computers are added and changed only in a browser on the computer Eva runs on. */
export const atHome = ["127.0.0.1", "localhost", "[::1]"].includes(globalThis.location?.hostname);

const placeOf = target => String(target).split("@").pop();
const words = text => el("p", { text });

const macOS = ["macOS", "System Settings, General, Sharing, Remote Login"];
const linux = ["Linux", "On Ubuntu and Debian the service is called ssh.", "sudo systemctl enable --now sshd"];
const windows = [
  "Windows",
  "Settings, System, Optional features: add OpenSSH Server. Then open PowerShell as administrator and run:",
  "Start-Service sshd; Set-Service sshd -StartupType Automatic",
];

function switches({ system = "", os = "" } = {}) {
  if (os === "windows") return [windows];
  if (/^mac/i.test(system)) return [macOS];
  if (system) return [linux];
  return os ? [macOS, linux] : [macOS, linux, windows];
}

/** What to look at when a computer does not answer. `machine` is what is known about it. */
export function whatToCheck(machine, onlySsh = false) {
  const places = switches(machine).map(([name, where, command]) => el("li", {},
    el("strong", { text: name }), sub(where), command ? commandBox(command) : null));
  return el("div", { class: "computer-help" },
    onlySsh ? null : el("ul", {},
      el("li", { text: "Is it on and awake?" }),
      el("li", { text: "Is it in the same network, or in the same VPN?" }),
      el("li", { text: "Does a firewall there let SSH in? One that drops everything looks like a computer that is off." }),
      el("li", { text: "Is SSH switched on there?" })),
    el("ul", { class: "computer-switches" }, places));
}

const LINE_PAUSE = 10_000;
const LINE_LIMIT = 600_000;
const LOOKING = "Eva looks every few seconds and goes on by herself.";
const WAIT_THROUGH = new Set(["no_answer", "ssh_off", "paused", "name_not_found"]);

const stepsOf = step => Array.isArray(step.steps) && step.steps.length
  ? el("ol", { class: "computer-do" }, step.steps.map(one => el("li", { text: one })))
  : null;
const lineBox = (step, on) => commandBox(step.line, step.program ? { hint: "On " + on + ", in " + step.program } : {});

const titles = {
  new_key: "First time: check that this is your computer",
  changed_key: "This may be another computer",
  add_key: "May Eva add her key?",
  sign_in: "Sign in with a password",
  wrong_password: "Sign in with a password",
  no_answer: "No answer",
  ssh_off: "SSH is switched off there",
  name_not_found: "Name not found",
  no_ssh: "OpenSSH is missing here",
  paused: "Wait a moment",
  failed: "That did not work",
};

/**
 * Take the steps inside `box`. `wanted` says which computer. `leave(message)` goes back, `done(step)`
 * runs once the computer is connected, and `run` wraps each request.
 */
function signIn(box, wanted, { machine, leave, done, run = work => work() }) {
  const revision = currentSessionRevision();
  const ours = () => revision === currentSessionRevision();
  let going = false, timer = 0, watchId = 0, onStop = null;

  function stopWatch() {
    watchId++;
    clearTimeout(timer);
    timer = 0;
    onStop?.();
    onStop = null;
  }

  function show(title, nodes, ...buttons) {
    stopWatch();
    const heading = title ? el("h3", { text: title, tabindex: -1 }) : null;
    const actions = buttons.length ? row(...buttons) : null;
    box.replaceChildren(...[heading, ...nodes, actions].filter(Boolean));
    if (box.isConnected) (box.querySelector("input") || heading)?.focus({ preventScroll: true });
    return actions;
  }
  const back = (label = "Back") => action(label, () => { stopWatch(); leave(); }, "quiet");
  const again = (label = "Try again") => action(label, () => void take(), "primary");

  async function take(more = {}) {
    if (going) return;
    going = true;
    show("", [loading("Signing in to " + placeOf(wanted.address) + "…")]);
    try {
      const step = await run(() => computers("connect", { ...wanted, ...more }), done => done?.state === "connected");
      if (!ours()) return;
      if (step.state === "connected") done(step);
      else draw(step);
    } catch (error) {
      if (ours()) leave(failure(error));
    } finally {
      going = false;
    }
  }

  function watch(actions, watching, on, later) {
    stopWatch();
    const mine = watchId, end = Date.now() + LINE_LIMIT;
    let waited = 0, stillLine = 0, shownLater = false;
    const dialog = box.closest("dialog");
    const stop = () => stopWatch();
    window.addEventListener("hashchange", stop);
    dialog?.addEventListener("close", stop);
    onStop = () => {
      window.removeEventListener("hashchange", stop);
      dialog?.removeEventListener("close", stop);
    };
    const schedule = () => {
      if (watchId !== mine || !ours() || !box.isConnected) return stopWatch();
      if (waited >= LINE_LIMIT || Date.now() >= end) {
        stopWatch();
        watching.textContent = "Eva stopped looking on her own.";
        actions.append(action("Look again", () => void take({ pasted: true }), "primary"));
        return;
      }
      timer = window.setTimeout(poll, LINE_PAUSE);
    };
    const poll = async () => {
      timer = 0;
      if (watchId !== mine || !ours() || !box.isConnected) return stopWatch();
      if (going) return;
      waited += LINE_PAUSE;
      going = true;
      let step;
      try {
        step = await run(() => computers("connect", { ...wanted, pasted: true }), done => done?.state === "connected");
      } catch (error) {
        going = false;
        if (watchId === mine && ours() && box.isConnected) {
          stopWatch();
          leave(failure(error));
        }
        return;
      }
      going = false;
      if (watchId !== mine || !ours() || !box.isConnected) return stopWatch();
      if (step.state === "line") {
        if (watching.textContent !== LOOKING) watching.textContent = LOOKING;
        stillLine++;
        later = step.later || later;
        if (stillLine >= 3 && later && !shownLater) {
          shownLater = true;
          watching.after(note(later, "warn"));
        }
        return schedule();
      }
      if (WAIT_THROUGH.has(step.state)) {
        const away = on + " does not answer right now. The line stays good, and Eva goes on looking.";
        if (watching.textContent !== away) watching.textContent = away;
        return schedule();
      }
      stopWatch();
      if (step.state === "connected") done(step);
      else draw(step);
    };
    schedule();
  }

  function password(step) {
    const place = placeOf(step.target);
    const input = el("input", { type: "password", class: "studio-input", required: true, maxLength: 512,
      attrs: { autocomplete: "off", autocapitalize: "none", spellcheck: "false" } });
    const form = el("form", { class: "computer-password", attrs: { autocomplete: "off" } },
      field("Password of " + step.user + " on " + place + (step.windows ? " (not the PIN)" : ""), input),
      row(back(), action("No password? Paste a line", () => void take({ line: true }), "quiet"),
        el("button", { type: "submit", class: "studio-action primary", text: "Sign in once" })));
    form.addEventListener("submit", event => {
      event.preventDefault();
      const once = input.value;
      // It is on its way now and stays nowhere on the page.
      input.value = "";
      if (once) void take({ password: once });
    });
    return form;
  }

  function draw(step) {
    const place = placeOf(step.target), title = titles[step.state] || titles.failed;
    const where = "On " + place + ", in " + (step.windows ? "PowerShell" : "a terminal");
    switch (step.state) {
      case "new_key": {
        const on = step.on || place;
        const body = step.line
          ? [words(step.text), el("code", { class: "computer-key", text: step.fingerprint }), stepsOf(step),
            lineBox(step, on), step.carry ? sub(step.carry) : null,
            sub("Not the same? Then stop here. Another computer is answering.")]
          : [words(step.text), el("code", { class: "computer-key", text: step.fingerprint }),
            commandBox(step.command, { hint: where }),
            sub("Not the same? Then stop here. Another computer is answering.")];
        return show(title, body,
          back(), action("Yes, it is the same", () => {
            wanted = { ...wanted, confirmed: step.fingerprint };
            // The line stood here already, so what counts now is whether it has worked.
            void take(step.line ? { pasted: true } : {});
          }, "primary"));
      }
      case "changed_key":
        return show(title, [note(step.text, "warn"), stepsOf(step),
          step.command ? commandBox(step.command, { hint: "On this computer, in a terminal" }) : null],
        back(), step.command?.includes("\n") ? null : again());
      case "add_key":
        return show(title, [words(step.text), stepsOf(step)],
          back("Not now"), action("Yes, add the key", () => void take({ yes: step.stamp }), "primary"));
      case "sign_in":
        return show(title, [words(step.text), stepsOf(step), password(step)]);
      case "wrong_password":
        return show(title, [note(step.text, "error"), stepsOf(step), password(step)]);
      case "line": {
        const on = step.on || place;
        const watching = el("p", { class: "studio-sub", text: LOOKING, attrs: { role: "status" } });
        const actions = show("Paste one line on " + on, [
          words(step.text),
          stepsOf(step),
          lineBox(step, on),
          step.carry ? sub(step.carry) : null,
          watching,
        ], back());
        return watch(actions, watching, on, step.later);
      }
      case "no_answer":
      case "ssh_off":
        return show(title, [words(step.text), whatToCheck(machine, step.state === "ssh_off")], back(), again());
      default:
        return show(title, [words(step.text), stepsOf(step)], back(), again());
    }
  }

  void take();
}

/** Sign in again to a computer that is saved. */
export function signInAgain(machine, onDone) {
  const ui = sheet("Sign in to " + machine.name, { center: true });
  const box = el("div", { class: "computer-steps" });
  ui.body.append(box);
  signIn(box, { address: machine.target, again: true }, {
    machine,
    leave: message => message ? box.replaceChildren(note(message, "error"), row(action("Close", ui.close))) : ui.close(),
    done: () => {
      ui.close();
      flash(machine.name + " is connected.");
      onDone(machine.name);
    },
  });
}

function suggested(address) {
  const host = address.trim().replace(/^ssh:\/\//, "").replace(/^.*@/, "").replace(/(:\d*)?\/?$/, "");
  return /^[\d.]*$/.test(host) ? "" : host.split(".")[0];
}

const origin = found => found.from === "ssh"
  ? ["From your SSH settings", found.detail].filter(Boolean).join(" · ")
  : ["Tailscale", found.detail, found.online === true ? "online" : found.online === false ? "offline" : ""].filter(Boolean).join(" · ");

function lookFor(choose) {
  const list = el("div", { class: "computer-found", attrs: { "aria-live": "polite" } });
  const press = action("Look for computers", async () => {
    press.disabled = true;
    list.replaceChildren(sub("Reading your SSH settings and Tailscale…"));
    try {
      const { found } = await computers("look");
      list.replaceChildren(...found.length ? found.map(one => el("div", { class: "studio-line" },
        stack(el("strong", { text: one.name }), sub(origin(one))), action("Choose", () => choose(one))))
        : [sub("Nothing found in your SSH settings or in Tailscale. Type the address.")]);
    } catch (error) {
      list.replaceChildren(note(failure(error), "error"));
    }
    press.disabled = false;
  }, "quiet", "search");
  return el("div", { class: "computer-look" }, row(press, sub("In your SSH settings and Tailscale. Eva does not search the network.")), list);
}

// The page is drawn again while a check runs. The form stays the same one, so nothing typed is lost.
let adding = null;

/** The panel "Add a computer", or nothing while nobody wants it. */
export function addComputer({ wanted, onDone, onCancel }) {
  if (adding?.unfinished.live() && adding.revision === currentSessionRevision()) {
    if (wanted || adding.unfinished.changed()) return adding.el;
    adding.unfinished.done();
  }
  const typed = takeDraft("machine")?.data;
  adding = null;
  if (!wanted && !typed) return null;

  const input = (id, placeholder, more = {}) => el("input", { type: "text", class: "studio-input", id, placeholder, maxLength: 255,
    ...more, attrs: { autocomplete: "off", autocapitalize: "none", autocorrect: "off", spellcheck: "false" } });
  const address = input("machine-target", "gpu-box or 192.0.2.10", { required: true });
  const user = input("machine-user", "Your user name there", { maxLength: 64 });
  const name = input("machine-name", "", { maxLength: 80 });
  const said = el("div", { attrs: { role: "alert" } });
  const steps = el("div", { class: "computer-steps" });
  const box = panel("Add a computer");
  const revision = currentSessionRevision();

  const suggest = () => { name.placeholder = suggested(address.value) || "Taken from the computer"; };
  if (typed) [address.value, user.value, name.value] = [typed.address || typed.target || "", typed.user || "", typed.name || ""];
  address.addEventListener("input", suggest);
  suggest();

  const form = el("form", { class: "machine-add", attrs: { autocomplete: "off" } },
    field("Address", address),
    field("User name", user, "The name of your account on that computer. On Windows, whoami shows it behind the backslash. Empty: the name you use here."),
    field("Name", name),
    row(onCancel ? action("Cancel", () => { unfinished.discard(); onCancel(); }, "quiet") : null,
      el("button", { type: "submit", class: "studio-action primary", text: "Connect" })));
  const look = lookFor(one => {
    address.value = one.address;
    name.value = "";
    suggest();
    user.focus();
  });
  const first = [form, said, look];
  const unfinished = openDraft("machine", { label: "Add a computer", root: box.el,
    snapshot: () => ({ address: address.value, user: user.value, name: name.value }) });

  form.addEventListener("submit", event => {
    event.preventDefault();
    said.replaceChildren();
    box.body.replaceChildren(steps);
    signIn(steps, { address: address.value.trim(), user: user.value.trim(), name: name.value.trim() }, {
      run: async (work, finished) => {
        let step;
        return unfinished.submit(async () => step = await work(), () => finished(step));
      },
      leave: message => {
        box.body.replaceChildren(...first);
        if (message) said.replaceChildren(note(message, "error"));
        address.focus();
      },
      done: step => {
        adding = null;
        const label = step.machine?.name || placeOf(step.target);
        flash(label + " is connected.");
        onDone(label);
      },
    });
  });
  box.el.classList.add("studio");
  box.body.append(...first);
  adding = { el: box.el, unfinished, revision };
  return box.el;
}
