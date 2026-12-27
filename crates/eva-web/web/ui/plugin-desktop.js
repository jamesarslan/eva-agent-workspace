// Local manual actions and an explicitly requested, single-turn Native review.
import { currentSessionRevision, trialPage } from "./api.js";
import { chip, icon, notice } from "./components.js";
import { el } from "./dom.js";
import { detectSecrets } from "./secrets.js";
import { localControlHint } from "./device-checks.js";
import { appPicker, validApp } from "./plugin-desktop-apps.js";
import { follow, inOneLine, installation, installingView, learn, learnFromList, post } from "./plugin-desktop-install.js";

const local = ["127.0.0.1", "localhost", "[::1]"].includes(globalThis.location?.hostname) &&
  !globalThis.navigator?.userAgentData?.mobile && !/android|iphone|ipad|ipod|mobile|windows phone/i.test(globalThis.navigator?.userAgent || "") &&
  !(globalThis.navigator?.platform === "MacIntel" && globalThis.navigator?.maxTouchPoints > 1);
export const desktopEntry = {
  id: "dsh-desktop", label: "DeepSeek Computer Use", category: "automation",
  summary: local ? "Use /desktop in Chat" : "Available on the computer running Eva",
};
const names = { count_windows: "Count windows", activate: "Bring to front" };
const space = "Allow 2 GiB free for setup. It takes about 740 MB on a Mac. The size on Windows varies.";
const runtime = "Requires Node.js 24.22.3 or later in the 24 series, or 26.13.1 or later, with npm.";
let active;
let receipt;
const composers = new WeakMap();
const usage = "Try /desktop count Calculator or /desktop front Calendar.";
const askExample = "With Eva Native, try /desktop ask How many windows does Calculator have?";
const choose = "Choose Eva Native, Chat mode and a saved model account. Use the Eva assistant outside a sandboxed project.";
// The pages of System Settings where a person can switch a missing permission on.
const settings = { desktop_accessibility: ["accessibility", "Accessibility"], desktop_screen_recording: ["screen_recording", "Screen Recording"] };

export function isDesktopCommand(text) {
  return /^\/desktop(?=$|[^a-z0-9])/i.test(String(text || "").trim());
}

// Never pass on a raw provider message, a script or the slash command.
function desktopResult(kind, name, data) {
  const field = kind === "count_windows" ? "windows" : "dispatched";
  if (data?.ok !== true || Object.keys(data).some(k => !["ok", field, "partial_sandbox"].includes(k)) ||
      (data.partial_sandbox !== undefined && typeof data.partial_sandbox !== "boolean")) return null;
  if (field === "windows") {
    if (!Number.isInteger(data.windows) || data.windows < 0 || data.windows > 4294967295) return null;
    const count = data.windows + (data.windows === 1 ? " window" : " windows");
    return { message: name + " · " + count, summary: "Computer Use reported " + count + " in “" + name + "”." };
  }
  if (typeof data.dispatched !== "boolean") return null;
  return {
    message: data.dispatched ? "Sent the request to bring " + name + " forward." : "Could not bring " + name + " forward.",
    summary: "Computer Use " + (data.dispatched ? "sent" : "could not send") + " a request to bring “" + name + "” forward.",
  };
}

function parseCommand(value) {
  const command = value.trim();
  if (/^\/desktop$/i.test(command)) return {};
  const ask = command.match(/^\/desktop +ask +([^/\s].*)$/i);
  if (ask && ask[1].length <= 500 && !detectSecrets(ask[1]).length && !ask[1].includes("$$")) {
    return { question: ask[1] };
  }
  const match = command.match(/^\/desktop +(count|count_windows|front|activate) +(.+)$/i);
  if (!match || !validApp(match[2])) return null;
  return { kind: /^count/i.test(match[1]) ? "count_windows" : "activate", name: match[2] };
}

function setDraft(input, value) {
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

// The app can replace the textarea on refresh. Only the same local draft,
// project, conversation and destination may receive a late desktop response.
function currentComposer(owner) {
  const input = document.getElementById("chat-input");
  return input && !input.readOnly && input.value === owner.draft &&
    composers.get(input)?.() === owner.scope ? input : null;
}

export function desktopChatPanel(input, scope, { agent, project, unavailable }) {
  if (!scope) return null;
  const key = () => JSON.stringify([currentSessionRevision(), scope(), agent, project]);
  function invalidate() {
    if (active?.owner && (unavailable || key() !== active.owner.scope || input.value !== active.owner.draft)) {
      closeDesktopReview();
    }
    if (receipt && (unavailable || key() !== receipt.scope)) receipt = null;
  }
  invalidate();
  if (unavailable) return null;
  composers.set(input, key);
  const panel = el("div", { id: "desktop-chat", class: "desktop-chat", hidden: true });
  function draw() {
    invalidate();
    panel.replaceChildren();
    panel.hidden = true;
    if (isDesktopCommand(input.value)) {
      panel.hidden = false;
      const request = parseCommand(input.value);
      panel.append(hint(!local ? "Open Eva on the computer running it." :
        request?.question ? "Eva Native · Review one message before sending" :
          request?.kind ? names[request.kind] + " · Review on this computer" : usage + " " + askExample));
      return;
    }
    if (!receipt) return;
    const saved = receipt;
    const add = button("Add to draft", () => {
      if (saved !== receipt || key() !== saved.scope || input.value || !input.isConnected) return;
      receipt = null;
      setDraft(input, saved.summary);
      input.focus();
    });
    add.disabled = !!input.value;
    panel.hidden = false;
    panel.append(el("div", { class: "desktop-chat-copy", attrs: { role: "status" } },
      el("strong", { text: saved.message }), hint("Local only · Not sent to a model"),
      saved.partial ? hint("File sandbox protection is partial on this computer.") : null),
    actions(add, button("Dismiss", () => {
      if (saved !== receipt) return;
      receipt = null;
      draw();
      input.focus();
    })));
  }
  input.addEventListener("input", draw);
  draw();
  return panel;
}

export function openDesktopChat(supported, input, destination) {
  const scope = composers.get(input);
  if (active || !scope || !input.isConnected || !isDesktopCommand(input.value)) return;
  const preset = parseCommand(input.value);
  receipt = null;
  if (preset && !preset.kind && !preset.question) setDraft(input, "");
  const owner = { scope: scope(), draft: input.value };
  if (!currentComposer(owner)) return;
  if (!preset?.question) return openDesktopReview(supported, owner, preset);
  return new Promise(resolve => {
    openDesktopReview(supported, owner, { ...preset, destination, resolve });
  });
}

// `state` is what the list of apps says about the last installation.
export function desktopRow(state) {
  const meta = el("span", { class: "row-meta", text: desktopEntry.summary });
  const description = el("span", { class: "row-main" },
    el("span", { class: "row-title", text: desktopEntry.label }), meta);
  if (local) {
    learnFromList(state);
    follow(meta, () => { meta.textContent = inOneLine(desktopEntry.summary); });
  }
  if (!local) return el("div", { class: "row" }, description);
  return el("div", { class: "disclosure-row" },
    el("button", {
      type: "button", class: "disclosure-summary is-no-mark desktop-launcher", id: "desktop-launcher",
      attrs: { "aria-haspopup": "dialog" }, on: { click: () => openDesktopReview() },
    }, description, chip("Beta")));
}

export function closeDesktopReview() {
  receipt = null;
  active?.onClose?.();
  active?.abort();
  active?.dialog.close();
  active?.dialog.remove();
  active = null;
}

function button(label, fn, primary = false) {
  return el("button", {
    class: primary ? "btn primary" : "btn", type: "button", text: label,
    on: { click: ev => { if (ev.currentTarget.isConnected) fn(); } },
  });
}
const actions = (...nodes) => el("div", { class: "desktop-actions" }, nodes);
const hint = text => el("p", { class: "hint", text });

// Only an event on this tab's explicitly opted-in stream can open a review.
// Assistant text, replayed history and general approval cards never reach it.
export function desktopStream(ask, signal, current) {
  let seen = false;
  const session = currentSessionRevision();
  const finish = () => {
    if (active?.turn === ask) closeDesktopReview();
  };
  const receive = payload => {
    if (!local || seen || signal.aborted || session !== currentSessionRevision()) return;
    seen = true;
    const { request_id, proposal, model, profile } = payload || {};
    if (profile !== ask.profile || typeof request_id !== "string" || !/^[a-f0-9]{32}$/.test(request_id) || typeof model !== "string" ||
        !/^[a-zA-Z0-9 ._:/+-]{1,128}$/.test(model) || !Object.hasOwn(names, proposal?.action) ||
        typeof proposal?.app !== "string" || !validApp(proposal.app) || Object.keys(proposal).length !== 2) return;
    const respond = (approve, abort) => post({ action: "respond", request_id, proposal, approve }, abort);
    if (!current() || active || document.hidden) {
      respond(false).catch(() => {});
      return;
    }
    openDesktopReview(true, null, { turn: ask, model, proposal, respond, current });
    signal.addEventListener("abort", finish, { once: true });
  };
  return { receive, finish };
}

function openDesktopReview(supported = true, owner = null, preset = {}) {
  if (active) return;
  const session = currentSessionRevision();
  const controller = new AbortController();
  const body = el("div", { class: "dialog-body" });
  const title = el("h2", { id: "desktop-title", class: "dialog-title", text: "Computer Use" });
  const dialog = el("dialog", { id: "desktop-review", class: "dialog desktop-review",
    attrs: { "aria-labelledby": title.id } },
    el("div", { class: "dialog-head" }, title,
      el("button", { class: "btn icon quiet", type: "button",
        attrs: { "aria-label": "Close Computer Use" }, on: { click: closeDesktopReview } }, icon("close"))),
    body);
  active = { dialog, owner, abort: () => controller.abort(), onClose: () => preset?.resolve?.(null) };
  const current = () => active?.dialog === dialog && currentSessionRevision() === session &&
    (!owner || currentComposer(owner)) && (!preset?.turn || preset.current());
  const show = (...nodes) => {
    body.replaceChildren(...nodes.filter(Boolean));
    body.scrollTop = 0;
    (body.querySelector("input,button") || dialog.querySelector("button")).focus({ preventScroll: true });
  };
  dialog.addEventListener("cancel", e => { e.preventDefault(); closeDesktopReview(); });
  document.body.append(dialog);
  dialog.showModal();
  if (!local || !supported) {
    show(el("p", { text: local ? "Update Eva on this computer to use Computer Use."
      : "Open Eva directly on the Mac or Windows PC you want to control." }));
    return;
  }
  if (!preset) {
    show(el("p", { text: usage }), hint("Use one exact app name. Paths and extra instructions aren’t supported."),
      hint(askExample),
      actions(button("Back to Chat", closeDesktopReview)));
    return;
  }
  if (preset.question && !preset.destination) {
    show(el("p", { text: choose }), actions(button("Back to Chat", closeDesktopReview)));
    return;
  }
  if (preset.turn) {
    const { turn, model, proposal, respond } = preset;
    title.textContent = "Review desktop request";
    let waiting = false;
    const hide = () => { if (document.hidden) closeDesktopReview(); };
    const timer = setTimeout(closeDesktopReview, 110000);
    document.addEventListener("visibilitychange", hide);
    active.turn = turn;
    active.onClose = () => {
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", hide);
      if (!waiting && currentSessionRevision() === session) respond(false).catch(() => {});
    };
    const approve = async () => {
      if (waiting) return;
      if (!current() || document.hidden) return closeDesktopReview();
      waiting = true;
      show(el("p", { attrs: { role: "status" }, text: "Confirm once on this desktop. Deny the prompt to cancel." }),
        button("Stop waiting", closeDesktopReview));
      try {
        await respond(true, controller.signal);
        if (current()) closeDesktopReview();
      } catch (error) {
        if (!current()) return;
        // The reply can end before the person has read this.
        active.turn = null;
        show(trouble(error), actions(button("Close", closeDesktopReview)));
      }
    };
    show(el("strong", { text: names[proposal.action] + " · " + proposal.app }),
      el("p", { text: "Return the result to Eva Native · " + turn.label + " · " + model + " in this chat." }),
      hint("For this one step the helper DeepSeek Computer Use may open, see and control the app."),
      actions(button("Decline", closeDesktopReview), button("Request approval", approve, true)));
    return;
  }

  let setup, listed = false;
  const app = appPicker(preset.name);
  const action = el("select", { id: "desktop-action" },
    Object.entries(names).map(([value, text]) => el("option", { value, text })));
  if (preset.kind) action.value = preset.kind;
  const label = (name, control) => el("label", { class: "field" },
    el("span", { class: "field-label", text: name }), control);
  const permissions = () => setup.platform === "macos"
    ? "Needs macOS 14 or later. To act in an app, DSH Computer Use, the helper program that Eva installs, may need Accessibility and Screen Recording in Privacy & Security."
    : "Use an unlocked x64 Windows desktop. Elevated apps may be inaccessible.";
  const safety = () => hint("Every request needs your approval on this computer. No app access is saved.");
  const product = () => hint("DeepSeek Harness " + setup.version + " · Beta");
  const management = () => el("details", { class: "desktop-management" },
    el("summary", { text: "Setup and permissions" }),
    product(), hint(permissions()), hint(localControlHint(setup.platform)), hint(runtime), hint(space),
    actions(button("Check tools", () => send("check")),
      setup.npm && setup.node ? button("Repair", () => confirmSetup("repair")) : null,
      button("Remove", () => confirmSetup("remove"))));

  // One request that shows whether it works, through the same review as every other.
  const tryIt = () => notice("ok", "Computer Use is installed. Try it.", { actions: [
    button("Count the windows of Calculator", () => {
      app.set("Calculator");
      action.value = "count_windows";
      preview();
    }, true)] });

  function trouble(error) {
    const page = settings[error.code];
    const help = page ? button("Open " + page[1] + " settings", () => openSettings(page[0])) :
      error.code === "desktop_repair" && setup ? button("Repair", () => confirmSetup("repair")) : null;
    return notice("warn", error.serverError || error.message || "Could not finish the request.", { actions: help ? [help] : [] });
  }

  async function openSettings(page) {
    try { await post({ action: "open_settings", page }, controller.signal); }
    catch (error) { if (current()) body.prepend(trouble(error)); }
  }

  function installing() {
    title.textContent = "Installing Computer Use";
    const view = installingView(end => {
      if (!current()) return;
      send("status", "", end ? null : notice("info", "The installation was stopped. Eva removed the unfinished copy."));
    });
    show(view.node);
    view.start();
  }

  async function listApps() {
    listed = true;
    try { app.fill((await post({ action: "apps" }, controller.signal)).apps); }
    catch { listed = false; }
  }

  function render(note) {
    title.textContent = "Computer Use";
    const job = installation();
    if (!note && job?.problem) note = notice("warn", job.problem);
    if (!setup || !["macos", "windows"].includes(setup.platform)) {
      show(note || el("p", { text: setup?.platform === "preview"
        ? "Desktop actions are unavailable in this preview."
        : "Computer Use needs macOS 14 or later, or an x64 Windows desktop." }));
      return;
    }
    if (!setup.installed || !setup.node) {
      const repair = setup.damaged;
      const canInstall = setup.node && setup.npm && !setup.installed;
      show(note, product(),
        el("p", { text: repair ? "The installation is incomplete." :
          "Count an app’s windows or bring it to the front. Start here or type /desktop in Chat." }),
        safety(),
        canInstall ? null : notice("warn", "Install Node.js with npm, then restart Eva."),
        !setup.installed ? hint(space) : null,
        trialPage ? hint("This copy lives in your trial folder.") : null,
        el("details", { class: "desktop-management", open: !canInstall },
          el("summary", { text: "Requirements" }), hint(runtime), hint(permissions()),hint(localControlHint(setup.platform))),
        actions(canInstall ? button(repair ? "Review repair" : "Review installation",
          () => confirmSetup(repair ? "repair" : "install"), true) : null,
        repair || setup.installed ? button("Remove", () => confirmSetup("remove")) : null));
      return;
    }
    const trying = !note && job?.ready;
    const form = el("form", { class: "desktop-form", on: { submit: preview } },
      app.node, label("Action", action),
      actions(el("button", { class: trying ? "btn" : "btn primary", type: "submit", text: "Review action" })));
    show(trying ? tryIt() : note, form, safety(), management());
    if (!listed) listApps();
  }

  function confirmSetup(kind) {
    const remove = kind === "remove";
    const verb = { install: "Install", repair: "Repair", remove: "Remove" }[kind];
    title.textContent = verb + " Computer Use?";
    show(product(), el("p", { text: remove
      ? "Remove Eva’s private copy. System privacy settings and other installations stay as they are."
      : "Eva will download the official DeepSeek package and its pinned dependencies from npm into its own folder. This grants no app access." }),
    !remove ? hint(space) : null,
    actions(button("Back", () => render()), button(verb, () => send(kind), true)));
  }

  function preview(event) {
    event?.preventDefault();
    const { name, problem, said } = app.choice();
    if (said) return app.input.focus();
    if (problem || !Object.hasOwn(names, action.value)) {
      const note = notice("warn", problem || "Choose an action.");
      render(note);
      app.input.addEventListener("input", () => note.remove(), { once: true });
      return;
    }
    const kind = action.value;
    title.textContent = "Review action";
    show(el("strong", { text: names[kind] + " · " + name }),
      el("p", { text: "For this one step the helper DeepSeek Computer Use may open, see and control the app." }),
      hint("Confirm once on this desktop. The connection closes after the request."),
      owner ? hint("Only this Chat tab sees the result. Add it to a draft if you want to share it.") : null,
      actions(button("Back", () => render()), button("Request approval", () => send(kind, name), true)));
  }

  async function send(kind, name, note = null) {
    if (!current()) return;
    title.textContent = "Computer Use";
    const progress = { status: "Checking setup…", install: "Starting the installation…",
      repair: "Starting the repair…", remove: "Removing the private copy…",
      check: "Checking the tools without opening an app…" };
    show(el("p", { attrs: { role: "status" }, text: progress[kind] || "Look for a confirmation on this desktop. Deny it to cancel." }),
      name ? button("Stop waiting", closeDesktopReview) : null);
    try {
      const data = await post(name ? { action: kind, app: name } : { action: kind }, controller.signal);
      if (!current()) return;
      if (!name && data?.setup) {
        setup = data.setup;
        learn(data.job);
      }
      if (name && installation()?.ready) learn(null);
      if (kind === "status" && preset.question) {
        const { question, destination, resolve } = preset;
        if (setup && !["macos", "windows"].includes(setup.platform)) {
          render();
          return;
        }
        if (!data.model_review || !setup?.installed || !setup.node) {
          show(notice("warn", installation()?.installing ? "Computer Use is still being installed. Ask again when it is ready."
            : "Set up Computer Use in Plugins on this computer first. Update Eva if it’s already installed."),
            actions(button("Back to Chat", closeDesktopReview)));
          return;
        }
        title.textContent = "Ask Eva Native once?";
        show(el("strong", { text: destination.label }), el("p", { text: question }),
          hint("Send this question with the usual chat context. The model can propose one action for an app you name. You’ll review it here and confirm on this computer."),
          actions(button("Cancel", closeDesktopReview), button("Ask model", () => {
            if (!current() || document.hidden) return;
            resolve({ question, label: destination.label, profile: destination.profile });
            closeDesktopReview();
          }, true)));
        return;
      }
      if (installation()?.installing) return installing();
      if (kind === "status" && preset.kind && setup?.installed && setup.node &&
          ["macos", "windows"].includes(setup.platform)) {
        preview();
        return;
      }
      const result = name ? desktopResult(kind, name, data) : null;
      if (name && !result) {
        render(notice("warn", "Couldn’t verify the desktop result."));
        return;
      }
      const message = result?.message || {
        remove: "Removed the private copy.", check: "Three DeepSeek tools found. App permissions remain separate.",
      }[kind];
      const warning = data.partial_sandbox || data.dispatched === false;
      if (name && owner) {
        const input = currentComposer(owner);
        if (!input) return;
        closeDesktopReview();
        receipt = { scope: owner.scope, ...result, partial: data.partial_sandbox === true };
        setDraft(input, "");
        input.focus({ preventScroll: true });
        return;
      }
      render(message ? notice(warning ? "warn" : "ok", message +
        (data.partial_sandbox ? " File sandbox protection is partial on this computer." : "")) : note);
    } catch (error) {
      if (current()) render(trouble(error));
    }
  }
  send("status");
}
