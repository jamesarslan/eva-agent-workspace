// The page "Computers": other computers that Eva can use over SSH, one calm card for each.
import { agingText, clear, el, formatClockTime, formatDateTime } from "./dom.js";
import { commandBox, kv, mark, notice, panel, setMark, skeleton } from "./components.js";
import { action, check, failure, field, flash, link, loading, note, sheet, stack, sub } from "./studio.js";
import { menuFor, moreButton } from "./menu.js";
import { screenSetup } from "./screen-setup.js";
import { remoteSessions } from "./remote-watch.js";
import { ask, askedBefore, evaOf, evaOnCard, forgetEva, whereabouts } from "./other-evas.js";
import { setNames } from "./computer-names.js";
import { freeWorkHere } from "./free-work.js";
import { addComputer, atHome, computers, signInAgain, whatToCheck } from "./add-computer.js";
import { connectComputers } from "./connect-computers.js";

// What a failed check means, in few words on the card and in one sentence below it.
const troubles = {
  no_answer: ["No answer", "It did not answer.", { help: true }],
  ssh_off: ["SSH is off", "It is on, but SSH is switched off there.", { help: true }],
  name_not_found: ["Name not found", "No computer has this name now. Check its name, or use its IP address."],
  sign_in: ["Sign-in refused", "It refused Eva's key.", { sign: "Sign in again" }],
  new_key: ["Not confirmed", "Check once that this is your computer.", { sign: "Sign in again" }],
  changed_key: ["Key changed", "It shows another key than before. It can be another computer, or its system was installed again.",
    { sign: "Sign in again" }],
  paused: ["Wait a moment", "It takes no connections from this computer for a moment, because sign-ins failed. Check again in a minute."],
  no_ssh: ["Not connected", "Eva found no OpenSSH on this computer."],
};

function checkedText(at) {
  const when = formatDateTime(at);
  return "Online" + (when ? ", checked " + when.replace("Just", "just") : "");
}

function status(machine, checking) {
  const last = machine.last_check;
  if (checking) return { state: "busy", text: "Checking…" };
  if (!last || typeof last.reachable !== "boolean") return { state: "idle", text: "Not checked yet" };
  const when = formatDateTime(last.checked_at);
  const title = formatClockTime(last.checked_at);
  if (last.reachable) {
    const live = when ? () => checkedText(last.checked_at) : null;
    return { state: "ok", text: when ? "Online, checked " + when.replace("Just", "just") : "Online", live, title };
  }
  const [text, about, more = {}] = troubles[last.cause] || ["Not connected", last.error || "The check failed."];
  return { state: "down", text, title, about, ...more };
}

const address = ({ target, port }) => port ? target + ":" + port : target;

function keyExchange(last) {
  if (!last || last.reachable === false || typeof last.pq_kex !== "boolean") return "Known after a check that worked";
  return el("div", { class: "kex-cell" },
    el("span", { class: "kex-label", text: last.pq_kex ? "Protected against future quantum computers" : "Standard" }),
    last.kex_algorithm ? el("code", { class: "kex-alg", text: last.kex_algorithm }) : null);
}

function details(machine) {
  const ui = sheet(machine.name, { center: true });
  const last = machine.last_check;
  ui.body.append(kv([
    ["Address", el("code", { text: address(machine) })],
    ["Answers now at", machine.now_at ? el("code", { text: machine.now_at }) : ""],
    ["System", machine.system || (machine.os === "windows" ? "Windows" : "")],
    ["Eva there", machine.eva_version],
    ["Last check", last?.checked_at ? formatDateTime(last.checked_at) : "Not checked yet"],
    ["What it said", last?.reachable === false ? last.error : ""],
    ["Key exchange", keyExchange(last)],
    ["Quantum protection", machine.require_pq_kex ? "Required for this computer" : "Not required"],
  ]));
  if (machine.pair_command) ui.body.append(commandBox(machine.pair_command, { hint: "Signs in to this computer from a terminal." }));
  ui.foot.append(action("Close", ui.close, "primary"));
}

export function renameComputer(machine, onDone = () => {}) {
  const ui = sheet("Names of " + machine.name, { center: true });
  const eva = evaOf(machine.name), before = (eva?.nicknames || []).join(", ");
  const nicknames = el("input", { type: "text", class: "studio-input", maxLength: 130, value: before });
  const name = el("input", { type: "text", class: "studio-input", required: true, maxLength: 80, value: machine.name });
  const said = el("div", { attrs: { role: "alert" } });
  const save = el("button", { type: "submit", class: "studio-action primary", text: "Save" });
  const form = el("form", { class: "studio-stack" }, field("Name", name),
    eva && field("Nicknames", nicknames, "Up to three, with commas between them. Write one in a chat, and the agent knows which computer you mean."), said);
  save.setAttribute("form", form.id = "computer-rename");
  form.addEventListener("submit", async event => {
    event.preventDefault();
    save.disabled = true;
    try {
      const next = name.value.trim();
      if (nicknames.value !== before) await setNames(machine.name, { nicknames: nicknames.value.split(",") });
      if (next !== machine.name) await computers("rename", { target: machine.target, name: next });
      ui.close();
      forgetEva(machine.name);
      onDone(next);
    } catch (error) {
      said.replaceChildren(note(failure(error), "error"));
      save.disabled = false;
    }
  });
  ui.body.append(form);
  ui.foot.append(action("Cancel", ui.close, "quiet"), save);
  name.select();
}

function remove(machine, onDone) {
  const ui = sheet("Remove " + machine.name + "?", { center: true });
  let key = true;
  const cancel = action("Cancel", ui.close, "quiet");
  const go = action("Remove", async () => {
    ui.body.replaceChildren(loading("Removing " + machine.name + "…"));
    ui.foot.replaceChildren();
    try {
      const { note: left } = await computers("remove", { target: machine.target, key });
      forgetEva(machine.name);
      onDone();
      if (!left) {
        ui.close();
        flash(machine.name + " is removed.");
        return;
      }
      ui.name.textContent = machine.name + " is removed";
      ui.body.replaceChildren(note(left, "warn"));
    } catch (error) {
      ui.body.replaceChildren(note(failure(error), "error"));
    }
    ui.foot.replaceChildren(action("Close", ui.close, "primary"));
  }, "danger");
  ui.body.append(el("p", { text: "Eva forgets this computer and deletes its key for it. Nothing else changes there." }),
    check("Also take Eva's key off that computer", key, on => { key = on; }, "It has to be online for this."));
  ui.foot.append(cancel, go);
}

// What the menu of each card offers. A card that was drawn again has a new entry.
const menus = new WeakMap();
menuFor(".machine-card", card => menus.get(card)?.());

function machineCard(machine, { checking, error, onCheck, onChanged }) {
  const now = status(machine, checking);
  // Its Eva is asked only after a check that worked: a server counts every sign-in it refuses.
  const runCheck = async () => {
    const seen = await onCheck(machine.name);
    if (seen?.last_check?.reachable && askedBefore(machine.name)) void ask(machine.name);
  };
  const again = () => signInAgain(machine, onChanged);
  const posix = machine.os !== "windows";

  const dot = mark(now.state), online = el("span", { text: now.text, attrs: now.title ? { title: now.title } : undefined });
  const said = el("span", { class: "computer-eva" });
  const buttons = el("div", { class: "studio-row" });
  const more = el("div", { class: "computer-more" });
  const sign = atHome && now.sign ? action(now.sign, again, "primary") : null;
  const next = checking ? action("Checking…", () => {}) : sign || (now.state !== "ok" ? action("Check now", runCheck) : null);
  if (checking) next.disabled = true;
  // What this computer needs before anything else. One whose Eva answers needs nothing.
  const first = answers => answers && !checking ? null : next;
  const repair = now.state === "down" ? machine.repair : null;
  const about = repair?.text || now.about;
  const trouble = el("div", { class: "computer-trouble" }, [
    about ? (repair?.yours === false ? sub(about) : note(about, "warn")) : null,
    now.sign && !atHome ? sub("Open Eva on the computer it runs on to sign in again.") : null,
    now.help ? el("details", { class: "studio-details" }, el("summary", { text: "What to check" }), whatToCheck(machine, machine.last_check.cause === "ssh_off")) : null,
  ].filter(Boolean));

  const card = el("article", { class: "machine-card" },
    el("div", { class: "machine-card-head" },
      dot,
      el("div", { class: "machine-card-ident" },
        el("h2", { class: "machine-card-name", text: machine.name || "Computer" }),
        el("p", { class: "machine-card-line" },
          ...whereabouts({ ...machine, address: address(machine) }).map(text => el("span", { text, class: text === address(machine) ? "computer-address" : "" })),
          online, said)),
      el("div", { class: "machine-card-actions" }, buttons, moreButton("More for " + machine.name))),
    trouble,
    error ? note(error, "error") : null,
    more);

  menus.set(card, () => ({ name: "Options for " + machine.name, items: [
    { label: "Check now", run: runCheck, disabled: checking },
    atHome && { label: "Sign in again", run: again },
    posix && { label: "Screen setup", run: () => screenSetup(machine) },
    posix && { label: "Remote sessions", run: () => remoteSessions({ target: machine.target }) },
    "-",
    atHome && { label: "Name and nicknames", run: () => renameComputer(machine, onChanged) },
    { label: "Details", run: () => details(machine) },
    atHome && "-",
    atHome && { label: "Remove", danger: true, run: () => remove(machine, onChanged) },
  ] }));
  // Its Eva was asked after the check: true when it answered, false when the computer was gone.
  const heard = answers => {
    const keep = checking || answers === null;
    const [state, text] = keep ? [now.state, now.text] : answers ? ["ok", "Online"] : ["warn", "Does not answer"];
    setMark(dot, state);
    if (keep && now.live) agingText(online, now.live);
    else {
      agingText(online, null);
      online.textContent = text;
    }
    trouble.hidden = answers === true || !trouble.childElementCount;
  };
  return evaOnCard(card, machine, { said, buttons, more, first, heard });
}

let wantsForm = false;

export function renderMachines(root, { loading: busy, error, data, checkingNames, checkErrors, canAdd, onCheckMachine, onRetry, onRedraw }) {
  clear(root);
  const machines = Array.isArray(data?.machines) ? data.machines : [];
  const ready = !error && Boolean(data);
  const form = ready && canAdd && atHome ? addComputer({
    wanted: wantsForm || !machines.length,
    onCancel: machines.length ? () => { wantsForm = false; onRedraw(); } : null,
    onDone: async name => {
      wantsForm = false;
      await onRetry();
      void ask(name);
    },
  }) : null;

  const online = machines.some(m => m.last_check?.reachable === true);
  const page = el("div", { class: "view computers" },
    el("div", { class: "page-head" },
      el("div", { class: "page-head-main" },
        el("h1", { class: "title", text: "Computers", tabindex: -1 }),
        el("p", { class: "lede", text: "Other computers that Eva can use. It signs in over SSH with a key of its own." })),
      ready && canAdd && atHome && !form ? el("div", { class: "page-head-actions" },
        online ? action("Connect all my computers with each other", () => connectComputers(() => onRetry()), "quiet") : null,
        action("Add a computer", () => { wantsForm = true; onRedraw(); }, "primary", "plus")) : null));
  root.append(page);

  if (error) {
    page.append(notice("danger", error, { title: "Could not load your computers",
      actions: [el("button", { class: "btn sm primary", type: "button", text: "Try again", on: { click: onRetry } })] }));
    return;
  }
  if (busy && !data) {
    const waiting = panel("Loading computers");
    waiting.body.append(skeleton(3, "computers"));
    page.append(waiting.el);
    return;
  }
  const here = freeWorkHere(onRedraw);
  if (here) page.append(here);
  if (form) page.append(form);
  else if (!atHome || !canAdd) {
    const elsewhere = panel("Add a computer");
    elsewhere.body.append(el("p", { text: "Open Eva on the computer it runs on to add one here. Or use a terminal there:" }),
      commandBox(data?.add_command || "eva machines add <name> <user@host>"));
    page.append(elsewhere.el);
  }
  page.append(el("div", { class: "machine-grid studio" }, machines.map(machine => machineCard(machine, {
    checking: Boolean(checkingNames?.has(machine.name)),
    error: checkErrors?.[machine.name] || "",
    onCheck: onCheckMachine,
    onChanged: () => onRetry(),
  }))));
}
