// Named sign-ins use the agent installed on Eva's computer. Codex and Pi can
// present device codes. Claude Code can accept a one-time code over stdin.
import { currentSessionRevision, fetchModelConnections, relayOAuthCallback, request, trialPage } from "./api.js";
import { announce, clear, el, formatDateTime } from "./dom.js";
import { chip, commandBox, customSelect, icon, mark, notice, panel } from "./components.js";
import { detectSecrets } from "./secrets.js";
import { accountControls, accountCount, accountDefault, repairs } from "./account-row.js";
import { elsewhere } from "./visit.js";
import { namedPiProfile, piSubscriptions } from "./model-connections.js";

const agents = { codex: "Codex", omp: "OMP", pi: "Pi", claude: "Claude Code", freehand: "FreeHand" };
const states = {
  pi_version: "Check version", pi_profile: "Check profile", saved: "Saved", sign_in: "Sign in", changed: "Account changed", multiple: "Multiple sign-ins",
  omp_no_oauth: "No OAuth account", omp_unverified: "Cannot verify",
  claude_update: "Check version", missing: "Agent missing", unavailable: "Unavailable", timeout: "Timed out",
};
// Agents whose own sign-in works in Chat without a linked profile.
const hostAgents = { codex: "Codex", claude: "Claude Code", agy: "Antigravity" };
const plans = { codex: "ChatGPT plan", claude: "Claude plan", agy: "Google plan", omp: "OMP’s own providers" };
const loginCommands = { codex: "codex login", claude: "claude auth login", omp: "omp login", agy: "agy login" };
const post = (body) => request("/api/local/agent-profiles", {
  method: "POST", body, redirect: "error", suppressUnauthorized: body.action === "cancel",
});
const button = (text, click, cls = "btn sm") =>
  el("button", { class: cls, type: "button", text, on: { click } });
const hint = text => el("p", { class: "hint", text });
const actions = (...items) => el("div", { class: "model-account-actions" }, items);
const valid = row => row && Object.hasOwn(agents, row.agent) && typeof row.label === "string" &&
  typeof row.id === "string" && /^vp_[a-f0-9]{32}$/.test(row.id) &&
  (row.agent !== "pi" || namedPiProfile(row)) &&
  typeof row.existing === "boolean" && typeof row.in_use === "boolean" &&
  typeof row.ready === "boolean" && typeof row.installed === "boolean";
const ready = row => row.installed && row.ready && row.state === "ready";
// A timeout or a version problem is not a missing sign-in. Those rows keep their own status.
const needsSignIn = row => row.installed && !row.ready && !row.in_use &&
  ["saved", "sign_in", "changed", "omp_no_oauth"].includes(row.state);
let visit = null;
const current = scope => visit === scope && scope.revision === currentSessionRevision();

// Older Pi-enabled daemons only support the original Codex sign-in.
function piProviders(scope) {
  const offered = scope?.agents?.pi?.providers;
  return Array.isArray(offered) ? Object.keys(piSubscriptions).filter(id => offered.includes(id))
    : ["openai-codex"];
}

export function piSignInTitle() {
  const ids = piProviders(visit);
  return ids.length > 1 ? "Pi · " + ids.map(id => piSubscriptions[id]).join(", ") : "ChatGPT with Pi";
}

export function stopAgentProfiles() {
  const prior = visit;
  visit = null;
  prior?.controller.abort();
  prior?.dismiss?.();
}

// The panel lists accounts that work. The page places the other two groups:
// accounts that need a sign-in, and sign-ins found on this computer.
export function agentProfiles(piSignIn = false, onChat = null) {
  if (visit && current(visit) && visit.piSignIn === piSignIn) return visit.panel.el;
  stopAgentProfiles();
  const refresh = button("", () => load(scope));
  refresh.classList.add("icon");
  refresh.setAttribute("aria-label", "Refresh agent sign-ins");
  refresh.title = "Refresh agent sign-ins";
  refresh.append(icon("refresh"));
  const card = panel("Agent sign-ins", { id: "agent-profiles", actions: [refresh] });
  card.el.hidden = true;
  const group = () => el("div", { class: "rows" });
  const scope = { panel: card, piSignIn, onChat, attention: group(), found: group(),
    controller: new AbortController(), revision: currentSessionRevision(), seq: 0 };
  visit = scope;
  scope.initial = load(scope);
  return card.el;
}

export const signInGroups = () => ({ attention: visit?.attention, found: visit?.found });

// Never echo the agent's output, error payload, account identity or challenge.
function problem(err, action) {
  if (err?.status === 403) return "Only the owner can manage sign-ins on this computer.";
  if (err?.status === 410) return "Sign-in expired or was cancelled. Check the profile before trying again.";
  if (err?.status === 409 && action === "add") {
    if (err.code === "agent_profile_name_taken") return "This display name is taken. Give this account another name.";
    if (err.code === "agent_profile_already_linked") return "This sign-in is already linked. Choose another profile or create a new one.";
  }
  if (err?.status === 409) return action === "add"
    ? "That name or sign-in is already linked. Choose another."
    : "This profile changed or is in use. Refresh and check it before trying again.";
  if (err?.status === 400 && action === "add") return "Check the account name and profile, then try again.";
  if (err?.status === 504) return "The agent did not respond. Check its installation on Eva’s computer.";
  if (action === "host_browser") return "The agent couldn’t confirm sign-in. Check the profile, or use its terminal command on Eva’s computer.";
  return "Couldn’t confirm the result. Refresh the profiles and check the sign-in before trying again.";
}

function loginService(row) {
  if (row.agent === "claude") return "Claude";
  if (row.provider === "xai") return "xAI";
  if (row.provider === "kimi-coding") return "Kimi";
  return "OpenAI";
}

function looksOffline(err) {
  if (err?.status === 0 || err?.status === 502 || err?.status === 504) return true;
  // The daemon contacts the provider. The browser's own network status
  // cannot distinguish a rejected sign-in from an unreachable provider.
  const text = [err?.code, err?.serverError, err?.message, err?.outputTail].filter(Boolean).join(" ");
  if (err?.status === 503 && err?.code !== "storage_unavailable" && !/storage|vault|update accounts/i.test(text)) return true;
  return /\b(offline|network|internet|dns|resolv|lookup|connect|connection|unreachable|timed?\s*out|timeout|econnrefused|enotfound|enetunreach|ehostunreach|eai_again|socket|tls|ssl|handshake|could not reach|cannot reach|couldn.?t reach)\b/i.test(text);
}

function signInStartProblem(err, row) {
  if (err?.status === 403) return "Only the owner can manage sign-ins on this computer.";
  if (looksOffline(err)) return loginService(row) + " could not be reached. Check your internet connection and try again.";
  if (row.agent === "claude") return "Claude Code couldn’t start sign-in. Check for an update on Eva’s computer.";
  return "Sign-in did not begin. You can try again.";
}

async function chooseModel(scope, row, controls, trigger) {
  trigger.disabled = true;
  const box = actions();
  const status = hint("Checking available models…");
  status.setAttribute("role", "status");
  const cancel = button("Cancel", () => {
    box.remove();
    trigger.disabled = false;
    trigger.focus();
  });
  box.append(status, cancel);
  controls.append(box);
  const active = () => current(scope) && box.isConnected;
  try {
    const { models } = await post({ action: "models", id: row.id });
    if (!active()) return;
    if (!Array.isArray(models) || !models.length) throw new Error();
    const pi = row.agent === "pi";
    const picker = customSelect({
      ariaLabel: "Model for " + row.label,
      compact: true,
      value: models.includes(row.model) ? row.model : "",
      options: [
        { value: "", label: pi ? "Choose a model" : "Codex default", disabled: pi },
        ...models.map((name) => ({ value: name, label: name })),
      ],
      onChange: value => { if (pi) save.disabled = !models.includes(value); },
    });
    picker.className += " profile-model-picker";
    status.textContent = row.model && !models.includes(row.model)
      ? "Saved model unavailable. Choose a replacement." : pi ? "Choose a model for Pi Chat." : "Use this model in Chat and Work.";
    const save = button("Save", async () => {
      if (pi && !models.includes(picker.getValue())) return;
      const btn = picker.querySelector("button");
      save.disabled = cancel.disabled = true;
      if (btn) btn.disabled = true;
      try {
        await post({ action: "set_model", id: row.id, model: picker.getValue() });
        if (active()) await load(scope, "Model saved.", false, row.id);
      } catch (e) {
        status.textContent = problem(e);
        save.disabled = cancel.disabled = false;
        if (btn) btn.disabled = false;
      }
    }, "btn sm primary");
    save.disabled = pi && !models.includes(picker.getValue());
    box.replaceChildren(status, picker, save, cancel);
    picker.querySelector("button")?.focus();
  } catch (e) {
    if (active()) status.textContent = "Couldn’t load models. Check this " + agents[row.agent] + " sign-in and retry.";
  }
}

// A closed dialog can still have a write or a cancellation in flight.
function busy(scope, active) {
  for (const group of [scope.panel.el, scope.attention, scope.found]) group.inert = active;
  if (active) scope.panel.el.setAttribute("aria-busy", "true");
  else scope.panel.el.removeAttribute("aria-busy");
}

async function load(scope, message = "", warning = false, focusId = "", report = null) {
  if (!current(scope)) return;
  const seq = ++scope.seq;
  const { panel: card } = scope;
  busy(scope, true);
  let next = null;
  try {
    report ??= await fetchModelConnections({ signal: scope.controller.signal });
    if (!current(scope) || seq !== scope.seq) return;
    const profiles = report?.vendor_profiles;
    card.el.hidden = !Array.isArray(profiles);
    if (card.el.hidden) return clearGroups(scope);
    if (!profiles.every(valid)) throw new Error();
    scope.rows = profiles;
    scope.agents = report.agent_sign_in;
    scope.preview = report.sign_in_preview === true;
    card.body.replaceChildren(...(scope.preview ? [hint("Preview only. Use example names. No account is contacted or connected.")] : []));
    if (message) {
      card.body.append(notice(warning ? "warn" : "info", message));
      announce(message);
      if (typeof window !== "undefined" && typeof CustomEvent === "function") {
        window.dispatchEvent(new CustomEvent("eva:models-changed", { detail: { message, warning } }));
      }
    }
    const rows = el("div", { class: "rows" });
    clearGroups(scope);
    for (const [agent, name] of Object.entries(agents)) {
      for (const row of profiles.filter(p => p.agent === agent)) {
        const pi = row.agent === "pi";
        const attention = needsSignIn(row);
        const checkBtn = button(attention ? "Recheck" : "Check", () => check(scope, row, checkBtn), "btn sm quiet");
        const remove = button("Remove", () => edit(scope, row), "btn sm quiet");
        const first = [];
        const more = [];
        if (!row.existing && row.installed && !row.in_use && !ready(row) && row.state !== "claude_update" &&
            !["omp_unverified", "multiple"].includes(row.state) &&
            (!pi || (scope.piSignIn && row.can_sign_in === true))) {
          first.push(button("Sign in", () => signIn(scope, row), "btn sm primary"));
        } else if (attention && row.existing) {
          first.push(button("Sign in", () => toolSignIn(scope, agent, () => check(scope, row)), "btn sm primary"));
        }
        checkBtn.disabled = remove.disabled = Boolean(row.in_use);
        if (pi && !ready(row) && row.can_sign_in) checkBtn.disabled = true;
        if ((row.agent === "codex" || (pi && scope.piSignIn)) && ready(row)) {
          const needed = pi && !row.model;
          const picker = button(needed ? "Choose model" : "Change main model", () => {
            const trigger = needed ? picker : line.querySelector("summary");
            chooseModel(scope, row, line.querySelector(".model-account-actions"), trigger);
          }, needed ? "btn sm primary" : "btn sm quiet");
          picker.disabled = Boolean(row.in_use);
          (needed ? first : more).push(picker);
        }
        // A sign-in that waits for its check shows the button. Otherwise it is one of several.
        (attention ? first : more).push(checkBtn);
        if (!row.existing && ready(row) && row.agent !== "freehand" && (!pi || (scope.piSignIn && row.can_sign_in === true))) {
          more.push(repairs("sign_in", button("Sign in again", () => signIn(scope, row), "btn sm quiet")));
        }
        else if (row.existing && ready(row) && agent === "codex") {
          more.push(repairs("sign_in", button("Sign in again", () => toolSignIn(scope, agent, () => check(scope, row)), "btn sm quiet")));
        }
        if (!row.existing && ready(row) && !scope.preview) {
          const out = button("Sign out", () => signOutModal(scope, row), "btn sm quiet");
          out.disabled = Boolean(row.in_use);
          more.push(out);
        }
        more.push(remove);
        const state = row.state === "busy" ? "Busy" : row.in_use ? "In use" : pi && ready(row) && !row.model ? "Choose a model" : ready(row) ? (scope.preview ? "Preview" : "Checked")
          : Object.hasOwn(states, row.state) ? states[row.state] : "Check needed";
        const account = agent === "omp" ? [
          row.existing && row.profile, ready(row) && row.billing === "ChatGPT via OMP" && row.billing,
        ].filter(Boolean).join(" · ") : pi && scope.preview ? piSubscriptions[row.provider] + " · Preview only" : row.billing;
        const meta = [name, (row.agent === "codex" || pi) && row.model, account,
          pi ? "Chat only · no tools" : row.existing ? "Existing sign-in" : "Separate profile"];
        let detail = ready(row) ? (pi ? "Pi checks the profile. Confirm the right account at sign-in." : "") : row.detail;
        if (row.state === "busy") detail = "This account is being updated. Refresh when it finishes.";
        else if (row.in_use) detail = "Finish the session to edit or remove this account.";
        else if (pi && !ready(row) && row.can_sign_in === true) detail = "Use a device code to connect this profile.";
        else if (!pi && ["saved", "sign_in"].includes(row.state)) {
          detail = row.existing ? "Sign in with the agent on Eva’s computer, then choose Recheck."
            : "Sign in to finish setup, or check a completed sign-in.";
        } else if (ready(row) && row.agent === "freehand" && !row.chat_allowed) {
          detail = "FreeHand runs commands without asking. Eva requires Turbo to use it.";
        }
        const line = el("div", { class: "row model-account-row",
          attrs: { role: "group", "aria-label": name + " · " + row.label } },
          mark(ready(row) ? "ok" : "warn"),
          el("div", { class: "row-main" },
            el("div", { class: "model-account-name" },
              el("span", { class: "row-title", text: row.label }),
              accountDefault(),
              state === "Checked" ? null : chip(state, ready(row) ? "ok" : "warn")),
            el("span", { class: "row-meta", text: meta.filter(Boolean).join(" · ") }), accountCount(),
            detail ? el("span", { class: "row-meta", text: detail }) : null));
        (attention ? scope.attention : rows).append(accountControls(line, { id: row.id, label: row.label, first, more }));
        if (row.id === focusId && !row.in_use) {
          next = [...line.querySelectorAll(".model-account-actions > button, summary")].find(node => !node.hidden);
        }
      }
    }
    if (!scope.preview) placeInstalled(scope, rows);
    card.countNode.textContent = rows.childElementCount || "";
    card.body.append(rows);
    if (profiles.some(p => p.agent === "codex" && ready(p))) {
      const links = [];
      if (!profiles.some(p => p.agent === "omp" && ready(p) && p.billing === "ChatGPT via OMP")) {
        links.push(button("OMP · Chat and Work", () => edit(scope, null, "omp", false)));
      }
      if (scope.piSignIn && !profiles.some(p => p.agent === "pi" && ready(p))) {
        links.push(button("Pi · Chat only", () => edit(scope, null, "pi", false)));
      }
      if (links.length) card.body.append(el("div", { class: "profile-links" },
        hint("Use ChatGPT with a separate sign-in"), ...links));
    }
  } catch (err) {
    if (!current(scope) || seq !== scope.seq) return;
    card.el.hidden = err?.status === 404;
    card.countNode.textContent = "";
    clearGroups(scope);
    card.body.replaceChildren(notice("warn", "Couldn’t load agent sign-ins. Refresh to try again."));
  } finally {
    if (current(scope) && seq === scope.seq) {
      busy(scope, false);
      if (message && document.activeElement === document.body) {
        (next || document.getElementById("models-add-provider-btn"))?.focus({ preventScroll: true });
      }
    }
  }
}

function clearGroups(scope) {
  scope.attention.replaceChildren();
  scope.found.replaceChildren();
}

// Installed agents that are not linked yet. Eva reports a sign-in only after the agent
// itself confirmed it. Opening this page never asks an agent.
function placeInstalled(scope, rows) {
  for (const id of ["codex", "claude", "agy", "omp"]) {
    const info = scope.agents?.[id];
    if (info?.installed !== true || scope.rows.some(p => p.agent === id && p.existing)) continue;
    const name = hostAgents[id] || agents[id];
    const signedIn = info.sign_in === "signed_in", signedOut = info.sign_in === "signed_out";
    if (!signedIn && scope.rows.some(p => p.agent === id && ready(p))) continue;
    const checked = info.checked_at ? "Checked " + formatDateTime(info.checked_at * 1000) : "";
    const use = id === "agy" ? scope.onChat && button("Use in Chat", () => scope.onChat("agy", "", ""))
      : button("Use", () => linkExisting(scope, id));
    // Only a daemon that reports a state can ask for a new one.
    const recheck = id !== "omp" && typeof info.sign_in === "string" &&
      button(info.checked_at ? "Recheck" : "Check", () => checkInstalled(scope, id), "btn sm quiet");
    const detail = signedIn ? "Sign-in on this computer" : signedOut ? "Signed out on this computer"
      : info.sign_in === "unclear" ? "The last check gave no clear answer" : "Sign-in not checked yet";
    (signedIn ? rows : signedOut ? scope.attention : scope.found).append(
      el("div", { class: "row model-account-row", attrs: { role: "group", "aria-label": name, "data-installed": id } },
        mark(signedIn ? "ok" : signedOut ? "warn" : "idle"),
        el("div", { class: "row-main" },
          el("div", { class: "model-account-name" }, el("span", { class: "row-title", text: name }),
            signedIn ? chip("Signed in", "ok") : signedOut ? chip("Signed out", "warn") : null),
          el("span", { class: "row-meta", text: [!signedIn && plans[id], detail, checked].filter(Boolean).join(" · ") })),
        actions(...[signedOut ? button("Sign in", () => toolSignIn(scope, id, () => checkInstalled(scope, id)), "btn sm primary") : use,
          recheck].filter(Boolean))));
  }
  const unchecked = [...scope.found.querySelectorAll("[data-installed]")].map(row => row.dataset.installed)
    .filter(id => id !== "omp" && typeof scope.agents[id].sign_in === "string" && !scope.agents[id].checked_at);
  if (unchecked.length > 1) scope.found.append(el("div", { class: "actions" },
    button("Check all sign-ins", () => checkEvery(scope, unchecked), "btn sm quiet")));
}

async function linkExisting(scope, agent) {
  if (!current(scope) || scope.panel.el.inert) return;
  busy(scope, true);
  try {
    const { profile } = await post({ action: "add", agent, label: suggestedName(scope, agent), existing: true });
    if (!valid(profile) || profile.agent !== agent) throw new Error();
    busy(scope, false);
    await check(scope, profile);
  } catch (err) {
    await load(scope, problem(err, "add"), true);
  }
}

async function checkInstalled(scope, agent) {
  if (!current(scope) || scope.panel.el.inert) return;
  busy(scope, true);
  const name = hostAgents[agent];
  announce("Checking " + name);
  try {
    const { sign_in: state } = await post({ action: "host", agent, recheck: true });
    await load(scope, name + (state === "signed_in" ? " is signed in." : state === "signed_out" ? " is signed out."
      : " did not give a clear answer. Try again."), state !== "signed_in");
  } catch (err) {
    await load(scope, problem(err), true);
  }
}

async function checkEvery(scope, agents) {
  if (!current(scope) || scope.panel.el.inert) return;
  busy(scope, true);
  announce("Checking sign-ins");
  const results = await Promise.allSettled(agents.map(agent => post({ action: "host", agent, recheck: true })));
  const signedIn = results.filter(r => r.value?.sign_in === "signed_in").length;
  await load(scope, signedIn + " of " + agents.length + " signed in.", signedIn < agents.length);
}

// The agent keeps this sign-in. Eva shows its own command and never runs it.
function toolSignIn(scope, agent, recheck) {
  if (!current(scope) || scope.panel.el.inert || scope.dismiss) return;
  const name = hostAgents[agent] || agents[agent];
  const ui = modal(scope, "Sign in to " + name);
  const command = loginCommands[agent];
  const again = button("Recheck", () => { ui.close(); recheck(); }, "btn primary sm");
  const separate = agent === "claude" && scope.agents?.claude?.manual_login === true
    ? button("Sign in with a separate profile", () => { ui.close(); addAgentProfile(agent); }) : null;
  ui.cancel.textContent = "Close";
  ui.body.append(el("div", { class: "model-account-form" },
    el("p", { text: trialPage ? "This trial has a separate home. Sign in from regular Eva, or choose an API account."
      : agent === "claude" ? "To sign in to the computer’s own Claude Code account, run this on Eva’s computer, over SSH if needed. Open the printed link in this browser. Paste the code into that terminal, then choose Recheck."
      : command ? "Run this in a terminal on Eva’s computer. " + name + " keeps the sign-in. Then choose Recheck."
      : "Sign in with " + name + " on Eva’s computer. Then choose Recheck." }),
    command && !trialPage ? commandBox(command) : null,
    actions(ui.cancel, separate, again)));
  again.focus();
}

async function check(scope, row, btn) {
  if (!current(scope) || scope.panel.el.inert || row.in_use) return;
  busy(scope, true);
  if (btn) btn.textContent = "Checking…";
  announce("Checking " + row.label);
  try {
    const { profile } = await post({ action: "check", id: row.id });
    if (!valid(profile) || profile.id !== row.id || profile.agent !== row.agent ||
        (row.agent === "pi" && profile.provider !== row.provider)) throw new Error();
    await load(scope, row.label + (ready(profile) ? (scope.preview ? " is ready in this preview." : " is signed in.")
      : needsSignIn(profile) ? " needs a sign-in." : " needs attention."), !ready(profile), row.id);
  } catch (err) {
    await load(scope, problem(err), true, row.id);
  }
}

function modal(scope, title) {
  const dialog = el("dialog", { class: "dialog model-account-dialog", id: "agent-profile-dialog",
    attrs: { "aria-labelledby": "agent-profile-title" } });
  const body = el("div", { class: "dialog-body" });
  dialog.append(el("div", { class: "dialog-head" },
    el("h2", { id: "agent-profile-title", class: "dialog-title", text: title })), body);
  const close = () => {
    if (scope.dismiss !== close) return;
    scope.dismiss = null;
    window.removeEventListener("pagehide", close);
    dialog.close();
    body.replaceChildren();
    dialog.remove();
    ui.onClose?.();
  };
  const ui = { body, close, title: dialog.querySelector(".dialog-title"),
    cancel: button("Cancel", close), live: () => current(scope) && scope.dismiss === close };
  scope.dismiss = close;
  dialog.addEventListener("cancel", e => { e.preventDefault(); close(); });
  dialog.addEventListener("close", close);
  window.addEventListener("pagehide", close);
  document.body.append(dialog);
  dialog.showModal();
  return ui;
}

// Wait for the first owner report when the user came straight from Chat or
// First steps. Closing the chooser or leaving Models cancels this intent.
export async function addAgentProfile(agent, source = null, back = null) {
  return openAgent(agent, source, back, scope => edit(scope, null, agent, false, back, true));
}

/** Sign in to a plan. An account that was signed out is signed in again, before a new one is made. */
export async function signInAgain(agent) {
  return openAgent(agent, null, null, scope => {
    const left = scope.rows.find(row => row.agent === agent && !row.existing && row.installed && !row.in_use && row.state === "sign_in");
    if (left) signIn(scope, left);
    else edit(scope, null, agent, false, null, true);
  });
}

// The agent said that it is signed in: link that sign-in, or ask it again, and offer its models.
export async function useAgentSignIn(agent) {
  return openAgent(agent, null, null, async scope => {
    const linked = scope.rows.find(row => row.agent === agent && row.existing);
    const separate = !linked && scope.agents?.[agent]?.sign_in !== "signed_in"
      ? scope.rows.find(row => row.agent === agent && ready(row)) : null;
    if (!separate) await (linked ? check(scope, linked) : linkExisting(scope, agent));
    const row = current(scope) && (separate
      ? scope.rows.find(each => each.id === separate.id)
      : scope.rows.find(each => each.agent === agent && each.existing));
    const line = row && document.querySelector('.model-account-row[data-account="' + row.id + '"]');
    if (!line) return;
    line.scrollIntoView({ block: "center" });
    const menu = line.querySelector("summary");
    if (agent === "codex" && ready(row) && !row.in_use) await chooseModel(scope, row, line.querySelector(".model-account-actions"), menu);
    else menu?.focus({ preventScroll: true });
  });
}

export async function readyProgramAccounts(agent, listed) {
  const scope = visit;
  await scope?.initial;
  const fallbackName = hostAgents[agent] || agents[agent] || agent;
  const rows = scope === visit && Array.isArray(scope?.rows) ? scope.rows : [];
  if (Array.isArray(listed)) {
    const readyOnes = listed.filter(a => a && a.ready === true).map(a => ({
      id: typeof a.id === "string" ? a.id : "",
      label: a.label || fallbackName,
      computer: !a.id || rows.some(r => r.id === a.id && r.existing),
    }));
    if (readyOnes.length) return readyOnes;
  }
  const found = rows.filter(r => r.agent === agent && ready(r)).map(r => ({
    id: r.id, label: r.label, computer: r.existing,
  }));
  if (scope === visit && scope?.agents?.[agent]?.sign_in === "signed_in" && !found.some(a => a.computer)) {
    found.unshift({ id: "", label: fallbackName, computer: true });
  }
  return found.length ? found : [{ id: "", label: fallbackName, computer: true }];
}

export async function signOutAgent({ id = "", agent = "", label = "" }) {
  const scope = visit;
  const body = id ? { action: "sign_out", id } : { action: "sign_out", agent };
  const result = await post(body);
  if (result?.ok !== true) throw new Error("Could not sign out. Try again.");
  const message = (label || hostAgents[agent] || agents[agent] || "Account") + " is signed out.";
  if (scope && current(scope)) await load(scope, message, false, id);
  else if (typeof window !== "undefined" && typeof CustomEvent === "function") {
    window.dispatchEvent(new CustomEvent("eva:models-changed", { detail: { message, warning: false } }));
  }
}

function signOutModal(scope, row) {
  if (!current(scope) || scope.panel.el.inert || scope.dismiss || row.in_use) return;
  const ui = modal(scope, "Sign out");
  const status = el("p", { class: "field-error", attrs: { role: "alert" } });
  let busyNow = false;
  const confirm = button("Sign out", async () => {
    if (!ui.live() || busyNow) return;
    busyNow = true;
    status.textContent = "";
    confirm.disabled = true;
    confirm.textContent = "Signing out…";
    ui.cancel.textContent = "Close";
    busy(scope, true);
    try {
      const result = await post({ action: "sign_out", id: row.id });
      if (result?.ok !== true) throw new Error("Could not sign out. Try again.");
      if (ui.live()) ui.close();
      await load(scope, row.label + " is signed out.", false, row.id);
    } catch (err) {
      if (!ui.live()) return load(scope, err?.serverError || err?.message || "Could not sign out. Try again.", true, row.id);
      busy(scope, false);
      busyNow = false;
      status.textContent = err?.serverError || err?.message || "Could not sign out. Try again.";
      confirm.disabled = false;
      confirm.textContent = "Sign out";
      ui.cancel.textContent = "Cancel";
      ui.cancel.focus();
    }
  }, "btn danger");
  ui.body.append(el("div", { class: "model-account-form" },
    el("p", { text: "Sign out of “" + row.label + "”? You can sign in again later." }),
    status,
    actions(ui.cancel, confirm)));
  ui.cancel.focus();
}

async function openAgent(agent, source, back, open) {
  const scope = visit;
  if (!scope || !(Object.hasOwn(agents, agent) || agent === "agy") || (agent === "pi" && !scope.piSignIn)) return false;
  await scope.initial;
  if (!current(scope) || !Array.isArray(scope.rows) || scope.panel.el.hidden ||
      scope.panel.el.inert || !scope.panel.el.isConnected || scope.dismiss ||
      (source && !source.dialog.open)) return false;
  source?.close();
  if (agent === "agy") antigravity(scope, back);
  else await open(scope);
  return true;
}

function backButton(ui, back) {
  return button("Back", () => { if (ui.live()) { ui.close(); back(); } }, "btn sm quiet");
}

// Antigravity keeps one sign-in on this computer, so there is no profile to add.
function antigravity(scope, back) {
  const ui = modal(scope, "Google Antigravity");
  if (back) ui.title.after(backButton(ui, back));
  const box = el("div", { class: "model-account-form" });
  const status = el("p", { class: "field-error", attrs: { role: "alert" } });
  const recheck = button("Recheck", async () => {
    recheck.disabled = true;
    const report = await fetchModelConnections({ signal: scope.controller.signal }).catch(() => null);
    if (!ui.live()) return;
    recheck.disabled = false;
    scope.agents = report?.agent_sign_in || scope.agents;
    paint();
    if (scope.agents?.agy?.installed !== true) status.textContent = "Antigravity still wasn’t found. Check the installation on Eva’s computer.";
  });
  function paint() {
    const info = scope.agents?.agy;
    status.textContent = "";
    if (scope.preview) {
      box.replaceChildren(el("p", { text: "Preview only. In Eva, Antigravity uses the Google account signed in on Eva’s computer." }), actions(ui.cancel));
    } else if (info?.installed !== true) {
      const guide = setupGuide("agy", info?.setup);
      box.replaceChildren(notice("warn", "Antigravity wasn’t found. Install it on Eva’s computer, then recheck.",
        { actions: guide ? [guide, recheck] : [recheck] }), status, actions(ui.cancel));
    } else {
      const chat = scope.onChat && button("Use in Chat", () => { ui.close(); scope.onChat("agy", "", ""); }, "btn sm primary");
      box.replaceChildren(el("p", { text: "Uses the Google account signed in with Antigravity on Eva’s computer. Chat only." }),
        ...(trialPage ? [] : [hint("Not signed in yet? Run this in a terminal on Eva’s computer."), commandBox(loginCommands.agy)]),
        actions(...[ui.cancel, chat].filter(Boolean)));
    }
  }
  ui.body.append(box);
  paint();
  ui.title.tabIndex = -1;
  ui.title.focus({ preventScroll: true });
}

function suggestedName(scope, id, provider) {
  const taken = new Set(scope.rows.map(row => row.label.toLowerCase()));
  const base = id === "pi" && provider && provider !== "openai-codex" ? "Pi " + piSubscriptions[provider] : agents[id];
  let label = base;
  for (let i = 2; taken.has(label.toLowerCase()); ++i) label = base + " " + i;
  return label;
}

// Only a presentation hint. A tunnel can look local, so keep every supported method.
export function preferRemoteSignIn(host = globalThis.location?.hostname) {
  return elsewhere || Boolean(host && !["localhost", "[::1]", "::1"].includes(host) && !/^127\.\d+\.\d+\.\d+$/.test(host));
}

// The desktop option is separate from sign-ins completed in this browser.
// Only offer it when the daemon can run this agent's own browser flow.
function methods(scope, id, row) {
  if (id === "pi") return [["device", "Device code"]];
  const list = [];
  if (id === "codex") {
    list.push(["browser", "Browser"], ["device", "Device code"]);
  } else {
    const desktop = row ? row.can_open_browser : scope.agents?.[id]?.host_browser;
    if (id === "claude" && (row ? row.can_sign_in : scope.agents?.claude?.manual_login) === true) {
      list.push(["claude_code", "Sign in with Claude"]);
      if (desktop === true) {
        list.push(["host_browser", "Browser on Eva’s computer"]);
        if (!preferRemoteSignIn()) list.reverse();
      }
      if (!trialPage && !scope.preview) list.push(["terminal", "Terminal command"]);
      return list;
    }
    if (desktop === true) list.push(["host_browser", id === "claude" ? "Sign in with Claude" : "Sign in with ChatGPT"]);
    if (!trialPage && !scope.preview) list.push(["terminal", "Terminal command"]);
  }
  return preferRemoteSignIn() ? list.reverse() : list;
}

// Only these public installation guides may open from a missing-agent notice.
function setupGuide(id, href) {
  const expected = {
    codex: "developers.openai.com/codex/cli/",
    omp: "github.com/can1357/oh-my-pi",
    pi: "github.com/earendil-works/pi/tree/main/packages/coding-agent",
    claude: "code.claude.com/docs/en/setup",
    freehand: "github.com/microsoft/FreeHand",
    agy: "antigravity.google/docs/getting-started/",
  };
  try {
    const url = new URL(href);
    if (url.protocol === "https:" && !url.search && !url.hash && !url.username && !url.password &&
        url.host + url.pathname === expected[id]) {
      return el("a", { class: "btn sm", href: url.href, target: "_blank", rel: "noopener noreferrer",
        referrerPolicy: "no-referrer", text: "Install guide ↗" });
    }
  } catch (_) { /* Older daemons may omit the guide. */ }
  return null;
}

function helpFor(id, existing, routes, provider) {
  const desktop = routes.some(([m]) => m === "host_browser");
  if (existing) {
    if (id === "codex") return "Link Codex already signed in on Eva’s computer. If you only use ChatGPT in a browser, choose New profile.";
    if (id === "omp") return "Choose an OMP profile with one sign-in. Leave it blank for the default. For Vertex, use Agent default.";
    return "Link the " + agents[id] + " account already signed in on Eva’s computer. Its settings stay unchanged.";
  }
  if (id === "codex") return preferRemoteSignIn()
    ? "Choose Device code to use your ChatGPT plan here. Use Browser only on Eva’s computer."
    : "Use your ChatGPT account. Choose Device code if you’re on another device. OMP and Pi sign in separately.";
  if (id === "pi") {
    const plan = provider === "xai" ? "an eligible SuperGrok or X Premium plan"
      : provider === "kimi-coding" ? "your Kimi Code plan" : "your ChatGPT plan’s Codex models";
    return "Pi 1.10.0 uses " + plan + ". Choose a model after sign-in. Chat only, without tools. Pi verifies the profile, not the signed-in person.";
  }
  if (routes.some(([m]) => m === "claude_code")) return "Choose Sign in with Claude to open the link in this browser. Paste the one-time code here to finish in Claude Code on Eva’s computer.";
  if (trialPage && !desktop) return "This trial has a separate home. Use regular Eva for terminal sign-ins, or choose an API account.";
  if (trialPage) return "Use the browser on Eva’s computer. This sign-in stays in the trial’s separate home.";
  if (id === "omp") return desktop
    ? "OMP opens ChatGPT on Eva’s computer. For a remote computer or another provider, choose Terminal command."
    : "Run the command on Eva’s computer. Choose OpenAI Codex in OMP for ChatGPT. Use one sign-in per profile.";
  return desktop ? "This opens a browser on the computer running Eva. For a remote computer, use the terminal command."
    : "Run the command in a terminal on Eva’s computer and finish sign-in with " + agents[id] + ".";
}

function edit(scope, removing = null, selected = "codex", existing = false, back = null, fixed = false) {
  if (!current(scope) || scope.panel.el.inert || scope.dismiss) return;
  const codexSimple = !removing && fixed && selected === "codex";
  const title = selected === "codex" ? "ChatGPT with Codex" : agents[selected] + " sign-in";
  const ui = modal(scope, removing ? "Remove profile" : fixed ? title : "Add sign-in");
  const form = el("form", { class: "model-account-form", attrs: { autocomplete: "off" } });
  const status = el("p", { class: "field-error", attrs: { role: "alert" } });
  const agent = customSelect({
    ariaLabel: "Agent",
    value: selected,
    options: Object.entries(agents).filter(([id]) => id !== "pi" || scope.piSignIn).map(([value, text]) => ({ value, label: text })),
    onChange: () => select(existing),
  });
  const label = el("input", { type: "text", id: "agent-profile-label",
    attrs: { autocomplete: "off", spellcheck: "false", "aria-describedby": "agent-name-hint" } });
  const nameHint = hint("");
  nameHint.id = "agent-name-hint";
  const profile = el("input", { type: "text", placeholder: "default", id: "agent-omp-profile",
    attrs: { spellcheck: "false", autocapitalize: "none" } });
  const field = (text, input) => el("label", {}, el("span", { class: "field-label", text }), input);
  const providers = piProviders(scope);
  const plan = customSelect({
    id: "agent-pi-provider", ariaLabel: "Pi subscription", value: providers[0],
    options: providers.map(value => ({
      value, label: piSubscriptions[value],
      subtitle: value === "xai" ? "SuperGrok or X Premium" : value === "openai-codex" ? "Codex models" : "Kimi Code membership",
    })),
    onChange: () => select(false),
  });
  const planField = field("Pi subscription", plan);
  const omp = field("Existing OMP profile (optional)", profile);
  const help = hint("");
  const guidance = el("div", { class: "profile-guidance" });
  const linked = button("Existing sign-in", () => select(true), "seg-btn");
  const separate = button("New profile", () => select(false), "seg-btn");
  const kind = el("div", { class: "segmented", attrs: { role: "group", "aria-label": "Profile type" } }, separate, linked);
  const methodRow = el("div", { class: "profile-methods" });
  const more = codexSimple ? el("details", { class: "profile-more", id: "agent-profile-more", open: Boolean(existing) },
    el("summary", { text: "More choices" }),
    el("div", { class: "profile-more-body" }, kind, field("Display name", label), nameHint, methodRow)) : null;
  const controls = actions();
  const submit = (method, text, disabled, cls = "primary") => el("button", {
    class: "btn " + cls, type: "submit", text, disabled,
    attrs: { "data-method": method },
  });
  let submitting = false;
  async function recheck(id, trigger) {
    if (!ui.live() || submitting || trigger.disabled) return;
    trigger.disabled = true;
    trigger.textContent = "Checking…";
    try {
      const report = await fetchModelConnections({ signal: scope.controller.signal });
      if (!ui.live() || submitting || agent.getValue() !== id || !trigger.isConnected) return;
      if (typeof report?.agent_sign_in?.[id]?.installed !== "boolean") throw new Error();
      scope.agents = report.agent_sign_in;
      if (!scope.agents[id].installed) {
        status.textContent = agents[id] + " still wasn’t found. Check the installation on Eva’s computer.";
        return;
      }
      select(existing);
      announce(agents[id] + " detected.");
      if (more && !more.open) controls.querySelector(".btn.primary")?.focus();
      else label.focus();
    } catch (_) {
      if (ui.live() && trigger.isConnected) status.textContent = "Couldn’t check installation. Try again.";
    } finally {
      trigger.textContent = "Recheck";
      trigger.disabled = false;
    }
  }
  function select(value) {
    const id = agent.getValue();
    const pi = id === "pi";
    if (pi && providers.length > 1) {
      if (!planField.isConnected) kind.after(planField);
    } else planField.remove();
    kind.hidden = pi;
    existing = !pi && value;
    linked.setAttribute("aria-pressed", String(existing));
    separate.setAttribute("aria-pressed", String(!existing));
    omp.hidden = !existing || id !== "omp";
    profile.disabled = omp.hidden;
    const duplicate = existing && id !== "omp" && scope.rows.find(p => p.agent === id && p.existing);
    const missing = scope.agents?.[id]?.installed === false;
    const available = methods(scope, id);
    const suggested = suggestedName(scope, id, plan.getValue());
    label.placeholder = suggested;
    nameHint.textContent = !scope.preview && !existing && scope.rows.some(row => row.agent === id)
      ? "This is only a label. Confirm the right account at sign-in."
      : "Leave blank for the suggested name. No keys or codes.";
    help.textContent = duplicate ? "This sign-in is already linked as “" + duplicate.label + "”. Choose New profile for another account."
      : helpFor(id, existing, available, plan.getValue());
    if (id === "freehand") help.textContent += " FreeHand requires Turbo and can run commands without asking. On Windows, use WSL.";
    if (scope.preview && !duplicate) {
      help.textContent = "Preview only. Use an example name. This simulates " +
        (existing ? "linking a profile" : "sign-in") + " without contacting a provider.";
    }
    if (missing && !duplicate) {
      const guide = setupGuide(id, scope.agents[id].setup);
      const retry = button("Recheck", e => recheck(id, e.currentTarget));
      const name = id === "pi" ? "Pi 1.10.0" : agents[id];
      guidance.replaceChildren(scope.preview
        ? notice("info", "This preview simulates a computer without " + name + ". Save an example name for later.")
        : notice("warn", agents[id] + " wasn’t found. Install " + name + " on Eva’s computer, then recheck.",
          { actions: guide ? [guide, retry] : [retry] }));
    } else if (codexSimple && !existing && !duplicate) {
      const chosenName = label.value.trim() || suggested;
      const via = available[0]?.[0] === "device" ? "device code" : "browser";
      guidance.replaceChildren(el("p", { class: "profile-summary", text: "New profile “" + chosenName + "” via " + via + "." }), help);
    } else guidance.replaceChildren(help);
    if (codexSimple) {
      if (missing) {
        methodRow.replaceChildren();
        controls.replaceChildren(ui.cancel, submit("save", "Save for later", Boolean(duplicate), "primary"));
      } else if (existing) {
        methodRow.replaceChildren();
        controls.replaceChildren(ui.cancel, submit("check", "Link and check", Boolean(duplicate), "primary"));
      } else {
        const primaryMethod = available[0]?.[0] || "browser";
        methodRow.replaceChildren(
          el("span", { class: "field-label", text: "Sign-in method" }),
          el("div", { class: "profile-method-buttons" },
            ...available.map(([method, text]) => submit(method, text, Boolean(duplicate), "sm"))),
        );
        controls.replaceChildren(ui.cancel, submit(primaryMethod, "Continue to OpenAI", Boolean(duplicate), "primary"));
      }
    } else {
      const options = missing ? [["save", "Save for later"]] : existing ? [["check", "Link and check"]] : available;
      controls.replaceChildren(ui.cancel, ...options.map(([method, text], i) =>
        submit(method, text, Boolean(duplicate), i ? "secondary" : "primary")));
    }
    status.textContent = "";
  }
  if (removing) {
    form.append(el("p", { text: "Remove “" + removing.label + "” from Eva? This keeps the agent’s sign-in and history. Chats or projects that use this profile may need a new choice." }));
    controls.append(ui.cancel, submit("remove", "Remove profile", false, "danger"));
  } else {
    if (back) {
      const previous = button("Back", () => {
        if (submitting || !ui.live()) return;
        ui.close();
        back();
      }, "btn sm quiet");
      ui.title.after(previous);
    }
    if (!fixed) form.append(field("Agent", agent));
    if (codexSimple) form.append(guidance, more);
    else form.append(kind, guidance, omp, field("Display name", label), nameHint);
    select(existing);
    for (const input of [label, profile]) {
      input.addEventListener("input", () => {
        if (detectSecrets(input.value).length) {
          input.value = "";
          status.textContent = "Enter a name only. Keep keys and codes out of this field.";
          input.setCustomValidity(status.textContent);
        } else {
          input.setCustomValidity("");
          status.textContent = "";
        }
        if (codexSimple && input === label && !existing) {
          const summary = guidance.querySelector(".profile-summary");
          const via = methods(scope, "codex")[0]?.[0] === "device" ? "device code" : "browser";
          if (summary) summary.textContent = "New profile “" + (label.value.trim() || label.placeholder) + "” via " + via + ".";
        }
      });
    }
  }
  form.append(status, controls);
  ui.body.append(form);
  if (removing) ui.cancel.focus();
  else if (codexSimple) {
    const primary = controls.querySelector(".btn.primary:not(:disabled)");
    (primary || ui.cancel).focus({ preventScroll: true });
  } else {
    ui.title.tabIndex = -1;
    ui.title.focus({ preventScroll: true });
  }
  form.addEventListener("submit", async event => {
    event.preventDefault();
    const target = event.submitter || controls.querySelector("button[type=submit]");
    const validTarget = target && (controls.contains(target) || more?.contains(target));
    if (!ui.live() || submitting || !validTarget || target.disabled) return;
    const method = target.dataset.method;
    const name = label.value.trim() || label.placeholder;
    const ompName = omp.hidden ? "" : profile.value.trim();
    if (!removing && ([...name].length > 48 || !/[\p{L}\p{N}]/u.test(name) ||
        !/^[\p{L}\p{N} _.'’()·-]+$/u.test(name) || /^[.-]/.test(name) || detectSecrets(name).length)) {
      status.textContent = "Choose a short display name with letters or numbers.";
      if (more) more.open = true;
      label.focus();
      return;
    }
    if (!removing && ompName && (!/^[a-z0-9][a-z0-9_.-]{0,63}$/.test(ompName) ||
        ompName.startsWith("eva-") || ompName.endsWith(".") || detectSecrets(ompName).length)) {
      status.textContent = "Use an OMP profile name in lowercase, or leave it blank for the default.";
      profile.focus();
      return;
    }
    const body = removing ? { action: "remove", id: removing.id } : { action: "add", agent: agent.getValue(), label: name, existing };
    if (!removing && ompName && ompName !== "default") body.profile = ompName;
    if (body.agent === "pi") {
      if (!piProviders(scope).includes(plan.getValue())) {
        status.textContent = "This Pi option changed. Close and reopen the form.";
        return;
      }
      if (plan.getValue() !== "openai-codex") body.provider = plan.getValue();
    }
    status.textContent = "";
    submitting = true;
    const oldText = target.textContent;
    const inputs = form.querySelectorAll("input:not(:disabled),button:not(:disabled)");
    for (const input of inputs) if (input !== ui.cancel) input.disabled = true;
    target.textContent = removing ? "Removing…" : "Saving…";
    busy(scope, true);
    ui.cancel.textContent = "Close";
    try {
      const result = await post(body);
      const row = result?.profile;
      if (removing ? result?.removed !== true : !valid(row) || row.agent !== body.agent ||
          row.label !== name || row.existing !== existing ||
          (row.agent === "pi" && row.provider !== (body.provider || "openai-codex")) ||
          (row.agent === "omp" && row.profile !== (existing ? ompName || "default" : "eva-" + row.id.slice(3)))) {
        throw new Error();
      }
      // A late save can finish after cancellation, but it never starts a
      // provider login or probes an identity without the original dialog.
      const continueSetup = ui.live() && !removing && row.installed && !row.in_use && method !== "save";
      if (ui.live()) ui.close();
      if (continueSetup && method === "check" && existing) {
        busy(scope, false);
        return check(scope, row);
      }
      if (continueSetup && !existing && row.state === "saved" && !row.ready &&
          (row.agent !== "pi" || row.can_sign_in === true) &&
          methods(scope, row.agent, row).some(([m]) => m === method)) {
        busy(scope, false);
        return signIn(scope, row, method);
      }
      await load(scope, removing ? "Profile removed from Eva." : "Profile saved. Sign-in hasn’t started.", false, row?.id);
    } catch (err) {
      if (!ui.live()) return load(scope, problem(err, body.action), true, removing?.id);
      busy(scope, false);
      submitting = false;
      status.textContent = problem(err, body.action);
      for (const input of inputs) input.disabled = false;
      target.textContent = oldText;
      ui.cancel.textContent = "Cancel";
      const linkedAlready = err?.status === 409 && err.code === "agent_profile_already_linked";
      const field = linkedAlready && existing ? (omp.hidden ? separate : profile) : label;
      if (!removing && more) more.open = true;
      (removing ? ui.cancel : field).focus();
    }
  });
}

// Existing OMP callback relay is opt-in and separate from desktop sign-in.
function ompRelay(ui) {
  let relayBusy = false;
  let relayMsg = "";
  let relayErr = "";
  const relayStatus = el("div", { class: "wizard-relay-status" });
  const relayInput = el("input", {
    type: "password",
    id: "wizard-oauth-relay-url",
    placeholder: "Local redirect link",
    attrs: { "aria-label": "OAuth redirect callback URL", autocomplete: "off", spellcheck: "false" },
  });
  const paintRelayStatus = () => {
    clear(relayStatus);
    if (relayErr) relayStatus.append(notice("danger", relayErr));
    else if (relayMsg) relayStatus.append(notice("ok", relayMsg));
  };
  const relayBtn = el("button", {
    type: "button",
    class: "btn sm",
    id: "wizard-oauth-relay-btn",
    text: "Deliver callback link",
    on: {
      click: async () => {
        const relayUrl = relayInput.value.trim();
        if (relayBusy || !relayUrl) return;
        relayInput.value = "";
        relayBusy = true;
        relayErr = "";
        relayMsg = "";
        relayBtn.disabled = true;
        relayBtn.textContent = "Delivering…";
        paintRelayStatus();
        try {
          await relayOAuthCallback(relayUrl);
          relayMsg = "Link delivered. Check OMP to confirm sign-in.";
        } catch {
          relayErr = "Could not deliver the link. Start a new sign-in on this computer and try again.";
        } finally {
          relayBusy = false;
          relayBtn.disabled = false;
          relayBtn.textContent = "Deliver callback link";
          paintRelayStatus();
        }
      },
    },
  });

  return el("details", { class: "wizard-relay" },
    el("summary", { text: "Using OMP over SSH?" }),
    el("p", { class: "muted", text: "Start the command above on the computer running Eva. If OMP can’t finish there, deliver only the final localhost redirect from that attempt." }),
    el("a", { class: "btn sm", href: "#/terminal", text: "Open terminal",
      on: { click: () => ui.close() } }),
    el("div", { class: "field" },
      el("label", { attrs: { for: "wizard-oauth-relay-url" }, text: "Redirect link from this sign-in" }),
      el("div", { class: "proj-inline" }, relayInput, relayBtn),
    ),
    relayStatus,
  );
}

function signIn(scope, row, direct = "") {
  if (!current(scope) || scope.panel.el.inert || scope.dismiss || row.existing || row.in_use || !row.installed) return;
  const ui = modal(scope, "Sign in with " + agents[row.agent]);
  const box = el("div", { class: "model-account-form" }, el("strong", { text: row.label }));
  ui.body.append(box);
  const routes = methods(scope, row.agent, row);
  const start = method => {
    if (scope.preview) return previewSignIn(scope, ui, box, row, method);
    if (method === "terminal") return terminal(scope, ui, box, row, Boolean(direct));
    return requestLogin(scope, ui, box, row, method);
  };
  if (direct) return start(direct);
  if (routes.length === 1 && routes[0][0] === "terminal") return start("terminal");
  const buttons = routes.map(([method, text], i) =>
    button(text, () => start(method), i ? "btn" : "btn primary"));
  box.append(hint(scope.preview ? "Preview only. Try a sample sign-in without contacting a provider."
    : helpFor(row.agent, false, routes, row.provider)),
    actions(ui.cancel, ...buttons));
  (buttons[0] || ui.cancel).focus();
}

// Only the embedded preview accepts this action. It never uses the real
// sign-in protocol, links, device codes, terminal commands or account status.
function previewSignIn(scope, ui, box, row, method) {
  ui.title.textContent = method === "device" ? "Device code preview" : "Browser sign-in preview";
  ui.onClose = () => load(scope, "Preview cancelled. The example profile was saved.", false, row.id);
  const finish = button("Finish preview", async () => {
    if (!ui.live() || finish.disabled) return;
    finish.disabled = true;
    ui.onClose = null;
    ui.close();
    busy(scope, true);
    try {
      const { profile } = await post({ action: "preview_sign_in", id: row.id });
      if (!valid(profile) || profile.id !== row.id || !ready(profile) ||
          (row.agent === "pi" && profile.provider !== row.provider)) throw new Error();
      await load(scope, row.label + " is ready in this preview." +
        (row.agent === "pi" ? " Choose a model to try Pi Chat." : ""), false, row.id);
    } catch (_) {
      await load(scope, "Couldn’t update the example profile. Refresh to try again.", true, row.id);
    }
  }, "btn primary");
  box.replaceChildren(el("strong", { text: row.label + " · " + agents[row.agent] +
    (row.agent === "pi" ? " · " + piSubscriptions[row.provider] : "") }),
    el("p", { text: method === "device" ? "In Eva, you would enter a device code on the provider’s page."
      : "In Eva, you would approve this sign-in in a browser on the computer running Eva." }),
    hint("This preview uses a sample account. No sign-in page opens and no provider is contacted."),
    actions(ui.cancel, finish));
  finish.focus();
}

function terminal(scope, ui, box, row, fresh) {
  if (fresh) ui.onClose = () => load(scope, "Profile saved. Choose Check after signing in.", false, row.id);
  ui.cancel.textContent = "Close";
  box.replaceChildren(el("strong", { text: row.label }));
  const command = "eva accounts login " + row.id;
  const feedback = el("span", { class: "hint", attrs: { role: "status" } });
  const copy = button("Copy", async () => {
    try {
      await navigator.clipboard.writeText(command);
      feedback.textContent = "Command copied.";
    } catch (_err) {
      feedback.textContent = "Select the command and copy it manually.";
    }
  });
  box.append(hint(row.agent === "omp"
    ? "Run this on the computer running Eva. For ChatGPT, choose OpenAI Codex in OMP. Finish sign-in, then choose Check."
    : row.agent === "claude" ? "Run this on Eva’s computer, over SSH if needed. Open the printed link in this browser. Paste the code into that terminal, then choose Check."
    : "Run this in a terminal on the computer running Eva. Finish sign-in with the agent, then choose Check."),
    el("div", { class: "cmd-box" }, el("div", { class: "cmd-row" }, el("code", { text: command }), copy), feedback),
    ...(row.agent === "omp" ? [ompRelay(ui)] : []),
    actions(ui.cancel, button("Check", () => { ui.onClose = null; ui.close(); check(scope, row); }, "btn primary sm")));
  copy.focus();
}

// Match the local Codex app-server flow. Challenge details live only in this
// dialog. Never open a provider page until the user chooses the link.
function challengeURL(result, method, row) {
  if (result.method !== method || typeof result.url !== "string" || result.url.length > 8192 ||
      /[\s\\]/.test(result.url) || !Number.isFinite(result.expires_in) || result.expires_in <= 0 ||
      (method === "device" && (typeof result.user_code !== "string" || !/^[a-zA-Z0-9-]{4,32}$/.test(result.user_code)))) throw new Error();
  const url = new URL(result.url);
  if (row.agent === "claude") {
    const params = url.searchParams;
    const callback = params.get("redirect_uri");
    const back = new URL(callback);
    const page = url.host + url.pathname;
    const validCallback = back.protocol === "https:" && callback === back.origin + back.pathname &&
      ["platform.claude.com", "console.anthropic.com"].includes(back.host) && back.pathname === "/oauth/code/callback";
    if (method !== "claude_code" || "user_code" in result ||
        url.protocol !== "https:" || result.url.split("?")[0] !== url.origin + url.pathname ||
        !["claude.com/cai/oauth/authorize", "claude.ai/oauth/authorize"].includes(page) ||
        result.url.includes("#") || /[^!-~]/.test(result.url) ||
        [...params].length !== 8 || params.get("code") !== "true" || params.get("response_type") !== "code" ||
        !validCallback ||
        params.get("code_challenge_method") !== "S256" || !/^[a-zA-Z0-9:_ -]+$/.test(params.get("scope") || "") ||
        ["state", "client_id", "code_challenge"].some(k => !/^[a-zA-Z0-9_-]{8,512}$/.test(params.get(k) || ""))) throw new Error();
    return url.href;
  }
  if (row.agent === "pi") {
    const page = { "openai-codex": "auth.openai.com/codex/device", xai: "accounts.x.ai/oauth2/device", "kimi-coding": "www.kimi.com/code" };
    if (method !== "device" || !namedPiProfile(row) || url.protocol !== "https:" ||
        url.host + url.pathname !== page[row.provider] || result.url !== url.origin + url.pathname) throw new Error();
    return url.href;
  }
  if (url.protocol !== "https:" || !["auth.openai.com", "chatgpt.com"].includes(url.host) ||
      url.username || url.password || url.hash ||
      [...url.searchParams.keys()].some(k => /^(code|access_token|id_token|refresh_token|client_secret)$/i.test(k))) {
    throw new Error();
  }
  return url.href;
}

async function requestLogin(scope, ui, box, row, method) {
  if (!ui.live() || ui.onClose) return;
  busy(scope, true);
  let id = "", timer, expiry, codeField;
  const clear = () => {
    clearTimeout(timer);
    clearTimeout(expiry);
    if (codeField) codeField.value = "";
    const pending = id;
    id = "";
    return pending;
  };
  const cancel = async (request_id, message = "Sign-in cancelled. Check the profile before using it.") => {
    if (!request_id || scope.revision !== currentSessionRevision()) return;
    try {
      const result = await post({ action: "cancel", request_id });
      if (result?.state === "complete") message = "Sign-in finished before cancellation. Check the profile.";
      else if (result?.state !== "cancelled") throw new Error();
      await load(scope, message, false, row.id);
    } catch (err) {
      await load(scope, problem(err), true, row.id);
    }
  };
  ui.onClose = () => cancel(clear());
  ui.cancel.textContent = "Cancel sign-in";
  box.replaceChildren(el("p", { attrs: { role: "status" }, text: "Starting " + agents[row.agent] + "…" }), actions(ui.cancel));
  ui.cancel.focus();
  async function poll() {
    if (!id || !ui.live()) return;
    try {
      const res = await post({ action: "poll", request_id: id });
      if (!id || !ui.live()) return;
      if (res?.state === "pending") {
        timer = setTimeout(poll, 1800);
        return;
      }
      if (res?.state !== "complete" || !valid(res.profile) || res.profile.id !== row.id ||
          res.profile.agent !== row.agent || !ready(res.profile) ||
          (row.agent === "pi" && res.profile.provider !== row.provider)) throw new Error();
      clear();
      ui.close();
      await load(scope, row.label + (row.agent === "pi" ? " is signed in. Choose a model to start chatting." : " is signed in."), false, row.id);
    } catch (err) {
      if (!ui.live()) return;
      const pending = clear();
      ui.close();
      // A terminal daemon response consumes the flow. Only cancel an uncertain result.
      if (err?.code === "agent_profile" || err?.status === 410) await load(scope, problem(err, method), true, row.id);
      else await cancel(pending, "Couldn’t confirm sign-in. Check the profile.");
    }
  }
  try {
    const result = await post({ action: "sign_in", id: row.id, method });
    if (typeof result?.request_id !== "string" || !/^[a-f0-9]{32}$/.test(result.request_id)) throw new Error();
    id = result.request_id;
    if (!ui.live()) return cancel(clear());
    box.replaceChildren(el("strong", { text: row.label }));
    let focus = ui.cancel;
    if (method === "host_browser") {
      if (result.method !== method || "url" in result || "user_code" in result ||
          !Number.isFinite(result.expires_in) || result.expires_in <= 0) throw new Error();
      box.append(el("p", { text: "Continue in the browser on the computer running Eva. Check the account before you approve." }),
        hint("If the browser doesn’t open, cancel and check the profile." + (trialPage ? "" : " You can use the terminal command instead.")));
    } else {
      const href = challengeURL(result, method, row);
      const service = loginService(row);
      const text = "Continue to " + service;
      focus = el("a", { class: "btn primary", href, target: "_blank", rel: "noopener noreferrer", referrerPolicy: "no-referrer", text: text + " ↗",
        attrs: { "aria-label": text + " in a new tab" } });
      box.append(focus);
      if (method === "claude_code") {
        const code = el("input", { type: "password", id: "agent-claude-code",
          attrs: { autocomplete: "one-time-code", autocapitalize: "none", spellcheck: "false" } });
        codeField = code;
        const status = el("p", { class: "field-error", attrs: { role: "alert" } });
        const send = button("Submit code", async () => {
          if (!ui.live() || !id || send.disabled) return;
          const value = code.value.trim();
          code.value = "";
          if (value.length > 512 || !/^(?!sk-)[a-zA-Z0-9_-]{8,512}(?:#[a-zA-Z0-9_-]{8,512})?$/.test(value) ||
              (value.includes("#") && value.split("#")[1] !== new URL(href).searchParams.get("state"))) {
            status.textContent = "Paste only the one-time code from this Claude sign-in.";
            code.focus();
            return;
          }
          status.textContent = "";
          send.disabled = code.disabled = true;
          try {
            const result = await post({ action: "submit_claude_code", request_id: id, code: value });
            if (!ui.live() || !id) return;
            if (result?.state !== "pending") throw new Error();
            box.replaceChildren(el("p", { attrs: { role: "status" }, text: "Claude Code is checking the sign-in…" }), actions(ui.cancel));
            ui.cancel.focus();
          } catch (_) {
            if (!ui.live() || !id) return;
            const pending = clear();
            ui.close();
            await cancel(pending, "Couldn’t confirm the code. Check the profile and try signing in again.");
          }
        }, "btn");
        code.addEventListener("keydown", event => { if (event.key === "Enter") send.click(); });
        box.append(hint("Approve this sign-in in the new tab. Paste only the one-time code Claude shows you. Never enter an API key."),
          el("label", {}, el("span", { class: "field-label", text: "Claude sign-in code" }), code), status, send);
      }
      if (method === "device") {
        box.append(hint("Enter this code only on the " + service + " sign-in page. Never share it."),
          el("code", { class: "device-code", text: result.user_code }));
      }
    }
    box.append(el("p", { attrs: { role: "status" }, text: "Keep this dialog open until sign-in finishes." }),
      actions(ui.cancel));
    focus.focus();
    expiry = setTimeout(() => {
      const pending = clear();
      ui.close();
      cancel(pending, "Sign-in expired. Start again for a new link.");
    }, Math.min(result.expires_in, 600) * 1000);
    timer = setTimeout(poll, 1200);
  } catch (err) {
    if (!ui.live()) return load(scope, problem(err, method), true, row.id);
    const pending = clear();
    if (pending) {
      ui.close();
      await cancel(pending, agents[row.agent] + " returned an invalid sign-in link. Try again.");
      return;
    }
    busy(scope, false);
    ui.onClose = () => load(scope, "", false, row.id);
    ui.cancel.textContent = "Cancel";
    const retry = button("Try again", () => {
      ui.onClose = null;
      requestLogin(scope, ui, box, row, method);
    }, "btn primary");
    box.replaceChildren(
      el("strong", { text: row.label }),
      notice("danger", signInStartProblem(err, row)),
      actions(ui.cancel, retry),
    );
    retry.focus();
  }
}
