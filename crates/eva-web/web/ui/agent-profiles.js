// Named sign-ins use the agent installed on Eva's computer. Codex and Pi can
// present device codes. Desktop agents own their own browser and callbacks.
import { currentSessionRevision, fetchModelConnections, relayOAuthCallback, request, trialPage } from "./api.js";
import { announce, clear, el } from "./dom.js";
import { chip, customSelect, icon, mark, notice, panel } from "./components.js";
import { detectSecrets } from "./secrets.js";
import { namedPiProfile, piSubscriptions } from "./model-connections.js";

const agents = { codex: "Codex", omp: "OMP", pi: "Pi", claude: "Claude Code", freehand: "FreeHand" };
const states = {
  pi_version: "Check version", pi_profile: "Check profile", saved: "Saved", sign_in: "Sign in", changed: "Account changed", multiple: "Multiple sign-ins",
  omp_no_oauth: "No OAuth account", omp_unverified: "Cannot verify",
  claude_update: "Check version", missing: "Agent missing", unavailable: "Unavailable", timeout: "Timed out",
};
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

export function agentProfiles(piSignIn = false) {
  if (visit && current(visit) && visit.piSignIn === piSignIn) return visit.panel.el;
  stopAgentProfiles();
  const add = button("Add sign-in", () => edit(scope), "btn sm quiet");
  add.id = "agent-profile-add";
  const refresh = button("", () => load(scope));
  refresh.classList.add("icon");
  refresh.setAttribute("aria-label", "Refresh agent sign-ins");
  refresh.title = "Refresh agent sign-ins";
  refresh.append(icon("refresh"));
  const card = panel("Agent sign-ins", { id: "agent-profiles", actions: [refresh, add] });
  card.el.hidden = true;
  const scope = { panel: card, piSignIn, add, controller: new AbortController(), revision: currentSessionRevision(), seq: 0 };
  visit = scope;
  scope.initial = load(scope);
  return card.el;
}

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
  scope.panel.el.inert = active;
  if (active) scope.panel.el.setAttribute("aria-busy", "true");
  else scope.panel.el.removeAttribute("aria-busy");
}

// A new API default can replace an agent sign-in. Use the same read that
// refreshed the API rows, and leave open dialogs and sign-in checks alone.
export function syncAgentDefaults(report) {
  const scope = visit;
  if (!scope || !current(scope) || scope.dismiss || scope.panel.el.inert ||
      !Array.isArray(report?.vendor_profiles)) return;
  const preferred = rows => rows?.find(row => row?.preferred)?.id;
  if (preferred(scope.rows) !== preferred(report.vendor_profiles) ||
      scope.apiDefault !== hasApiDefault(report)) load(scope, "", false, "", report);
}

function hasApiDefault(report) {
  return Object.values(report.default_harnesses || {}).some(d => d?.connection_id || d?.model_connection);
}

async function load(scope, message = "", warning = false, focusId = "", report = null) {
  if (!current(scope)) return;
  const seq = ++scope.seq;
  const { panel: card, add } = scope;
  busy(scope, true);
  let next = add;
  try {
    report ??= await fetchModelConnections({ signal: scope.controller.signal });
    if (!current(scope) || seq !== scope.seq) return;
    const profiles = report?.vendor_profiles;
    card.el.hidden = !Array.isArray(profiles);
    if (card.el.hidden) return;
    if (!profiles.every(valid)) throw new Error();
    scope.rows = profiles;
    scope.agents = report.agent_sign_in;
    scope.preview = report.sign_in_preview === true;
    scope.apiDefault = hasApiDefault(report);
    card.countNode.textContent = profiles.length ? String(profiles.length) : "";
    add.hidden = false;
    card.body.replaceChildren(el("p", { class: "model-account-intro",
      text: scope.preview ? "Preview only. Use example names. No account is contacted or connected."
        : "Plan limits apply. OpenRouter and other APIs bill separately.",
    }));
    if (message) {
      card.body.append(notice(warning ? "warn" : "info", message));
      announce(message);
      if (typeof window !== "undefined" && typeof CustomEvent === "function") {
        window.dispatchEvent(new CustomEvent("eva:models-changed"));
      }
    }
    const rows = el("div", { class: "rows" });
    for (const [agent, name] of Object.entries(agents)) {
      for (const row of profiles.filter(p => p.agent === agent)) {
        const pi = row.agent === "pi";
        const checkBtn = button("Check", () => check(scope, row, checkBtn), "btn sm quiet");
        const remove = button("Remove", () => edit(scope, row), "btn sm quiet");
        const controls = actions();
        if (!row.existing && row.installed && !row.in_use && !ready(row) && row.state !== "claude_update" &&
            !["omp_unverified", "multiple"].includes(row.state) &&
            (!pi || (scope.piSignIn && row.can_sign_in === true))) {
          controls.append(button("Sign in", () => signIn(scope, row), "btn sm primary"));
        }
        checkBtn.disabled = remove.disabled = Boolean(row.in_use);
        if (pi && !ready(row) && row.can_sign_in) checkBtn.disabled = true;
        if ((row.agent === "codex" || (pi && scope.piSignIn)) && ready(row)) {
          const picker = button("Choose model", () => chooseModel(scope, row, controls, picker),
            pi && !row.model ? "btn sm primary" : "btn sm");
          picker.disabled = Boolean(row.in_use);
          controls.append(picker);
        }
        if (row.preferred || (ready(row) && (pi ? row.chat_allowed === true && row.model : row.chat_allowed !== false))) {
          const apply = async () => {
            if (!current(scope) || scope.panel.el.inert || !prefer.isConnected) return;
            prefer.disabled = true;
            try {
              await post({action: "prefer", id: row.id, enabled: !row.preferred});
              await load(scope, row.preferred ? "Agent default restored." : pi ? "Default saved for new chats." : "Default saved for new chats and projects.", false, row.id);
            } catch (e) { await load(scope, problem(e), true, row.id); }
          };
          const prefer = button(row.preferred ? "Clear default" : "Make default", () => {
            // A single profile in an empty installation has nothing to replace.
            const replacing = profiles.some(p => p.preferred) || scope.apiDefault;
            if (row.preferred || !replacing) return apply();
            if (!current(scope) || scope.panel.el.inert || scope.dismiss) return;
            const ui = modal(scope, "Change your default?");
            const save = button("Use " + row.label, () => {
              if (!ui.live()) return;
              ui.close();
              apply();
            }, "btn sm primary");
            ui.body.append(el("div", { class: "model-account-form" },
              el("p", { text: row.label + " · " + name + (pi ? " for new chats." : " for new chats and projects without a saved choice.") }),
              hint("This replaces the current default and " + name + "’s API choice. Other agents keep their separate defaults. Existing chats keep their account."),
              actions(ui.cancel, save)));
            ui.cancel.focus();
          });
          controls.append(prefer);
        }
        controls.append(checkBtn, remove);
        if (row.id === focusId) next = row.in_use ? add : controls.firstElementChild;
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
          detail = row.existing ? "Sign in with the agent on Eva’s computer, then choose Check."
            : "Sign in to finish setup, or check a completed sign-in.";
        } else if (ready(row) && row.agent === "freehand" && !row.chat_allowed) {
          detail = "FreeHand runs commands without asking. Eva requires Turbo to use it.";
        }
        rows.append(el("div", { class: "row model-account-row" + (row.preferred ? " is-default" : ""),
          attrs: { role: "group", "aria-label": name + " · " + row.label } },
          mark(ready(row) ? "ok" : "warn"),
          el("div", { class: "row-main" },
            el("div", { class: "model-account-name" },
              el("span", { class: "row-title", text: row.label }),
              row.preferred ? chip("Default", "accent") : null,
              chip("Subscription"),
              row.preferred && state === "Checked" ? null : chip(state, ready(row) ? "ok" : "warn")),
            el("span", { class: "row-meta", text: meta.filter(Boolean).join(" · ") }),
            detail ? el("span", { class: "row-meta", text: detail }) : null),
          controls));
      }
    }
    card.body.append(rows);
    if (!scope.preview && scope.agents && typeof scope.agents === "object") {
      const detected = ["omp", "claude", "codex"].filter((id) =>
        scope.agents?.[id]?.installed === true &&
        !profiles.some((p) => p.agent === id && p.existing === true));
      if (detected.length) {
        const quickLinks = detected.map((id) =>
          button("Link " + agents[id], () => edit(scope, null, id, true), "btn sm"));
        card.body.append(el("div", { class: "profile-links", id: "agent-profile-detected" },
          hint("Use an existing sign-in on this computer"), ...quickLinks));
      }
    }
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
    add.hidden = true;
    card.body.replaceChildren(notice("warn", "Couldn’t load agent sign-ins. Refresh to try again."));
  } finally {
    if (current(scope) && seq === scope.seq) {
      busy(scope, false);
      if (message && document.activeElement === document.body) next.focus();
    }
  }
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
    await load(scope, row.label + (ready(profile) ? (scope.preview ? " is ready in this preview." : " is signed in.") : " needs attention."), !ready(profile), row.id);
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
  const scope = visit;
  if (!scope || !Object.hasOwn(agents, agent) || (agent === "pi" && !scope.piSignIn)) return false;
  await scope.initial;
  if (!current(scope) || !Array.isArray(scope.rows) || scope.panel.el.hidden ||
      scope.panel.el.inert || !scope.panel.el.isConnected || scope.dismiss ||
      (source && !source.dialog.open)) return false;
  source?.close();
  edit(scope, null, agent, false, back, true);
  return true;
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
  return Boolean(host && !["localhost", "[::1]", "::1"].includes(host) && !/^127\.\d+\.\d+\.\d+$/.test(host));
}

// The desktop option is separate from Codex's link and Pi's device code.
// Only offer it when the daemon can run this agent's own browser flow.
function methods(scope, id, row) {
  if (id === "pi") return [["device", "Device code"]];
  const list = [];
  if (id === "codex") {
    list.push(["browser", "Browser"], ["device", "Device code"]);
  } else {
    const desktop = row ? row.can_open_browser : scope.agents?.[id]?.host_browser;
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

function helpFor(id, existing, desktop, provider) {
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
      label.focus();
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
    label.placeholder = suggestedName(scope, id, plan.getValue());
    nameHint.textContent = !scope.preview && !existing && scope.rows.some(row => row.agent === id)
      ? "This is only a label. Confirm the right account at sign-in."
      : "Leave blank for the suggested name. No keys or codes.";
    help.textContent = duplicate ? "This sign-in is already linked as “" + duplicate.label + "”. Choose New profile for another account."
      : helpFor(id, existing, available.some(([m]) => m === "host_browser"), plan.getValue());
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
    } else guidance.replaceChildren(help);
    const options = missing ? [["save", "Save for later"]] : existing ? [["check", "Link and check"]] : available;
    controls.replaceChildren(ui.cancel, ...options.map(([method, text], i) =>
      submit(method, text, Boolean(duplicate), i ? "secondary" : "primary")));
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
    form.append(kind, guidance, omp, field("Display name", label), nameHint);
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
      });
    }
  }
  form.append(status, controls);
  ui.body.append(form);
  if (removing) ui.cancel.focus();
  else {
    ui.title.tabIndex = -1;
    ui.title.focus({ preventScroll: true });
  }
  form.addEventListener("submit", async event => {
    event.preventDefault();
    const target = event.submitter || controls.querySelector("button[type=submit]");
    if (!ui.live() || submitting || !target || target.disabled || !controls.contains(target)) return;
    const method = target.dataset.method;
    const name = label.value.trim() || label.placeholder;
    const ompName = omp.hidden ? "" : profile.value.trim();
    if (!removing && ([...name].length > 48 || !/[\p{L}\p{N}]/u.test(name) ||
        !/^[\p{L}\p{N} _.'’()·-]+$/u.test(name) || /^[.-]/.test(name) || detectSecrets(name).length)) {
      status.textContent = "Choose a short display name with letters or numbers.";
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
    : helpFor(row.agent, false, row.can_open_browser === true, row.provider)),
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
  let id = "", timer, expiry;
  const clear = () => {
    clearTimeout(timer);
    clearTimeout(expiry);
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
      const service = row.provider === "xai" ? "xAI" : row.provider === "kimi-coding" ? "Kimi" : "OpenAI";
      const text = "Continue to " + service;
      focus = el("a", { class: "btn primary", href, target: "_blank", rel: "noopener noreferrer", text: text + " ↗",
        attrs: { "aria-label": text + " in a new tab" } });
      box.append(focus);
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
    ui.close();
    if (pending) await cancel(pending, agents[row.agent] + " returned an invalid sign-in link. Try again.");
    else await load(scope, problem(err, method), true, row.id);
  }
}
