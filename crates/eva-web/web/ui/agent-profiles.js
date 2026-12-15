// Named sign-ins use the agent installed on Eva's computer. Codex and Pi can
// present device codes. Other sign-ins run in a local terminal.
import { currentSessionRevision, fetchModelConnections, request, trialPage } from "./api.js";
import { announce, el } from "./dom.js";
import { chip, customSelect, icon, mark, notice, panel } from "./components.js";

const agents = { codex: "Codex", claude: "Claude Code", omp: "OMP", freehand: "FreeHand", pi: "Pi" };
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
  (row.agent !== "pi" || (row.existing === false && row.provider === "openai-codex")) &&
  typeof row.existing === "boolean" && typeof row.in_use === "boolean" &&
  typeof row.ready === "boolean" && typeof row.installed === "boolean";
const ready = row => row.installed && row.ready && row.state === "ready";
let visit = null;
const current = scope => visit === scope && scope.revision === currentSessionRevision();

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
  load(scope);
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
    scope.apiDefault = hasApiDefault(report);
    card.countNode.textContent = profiles.length ? String(profiles.length) : "";
    add.hidden = false;
    card.body.replaceChildren(el("p", { class: "model-account-intro",
      text: "Plan limits apply. OpenRouter and other APIs bill separately.",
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
        const state = row.state === "busy" ? "Busy" : row.in_use ? "In use" : pi && ready(row) && !row.model ? "Choose a model" : ready(row) ? "Checked"
          : Object.hasOwn(states, row.state) ? states[row.state] : "Check needed";
        const account = agent === "omp" ? [
          row.existing && row.profile, ready(row) && row.billing === "ChatGPT via OMP" && row.billing,
        ].filter(Boolean).join(" · ") : row.billing;
        const meta = [name, (row.agent === "codex" || pi) && row.model, account, pi ? "Chat only · no tools" : row.existing ? "Existing sign-in" : "Separate profile"];
        let detail = ready(row) ? (pi ? "Pi checks the profile. Confirm the right account at sign-in." : "") : row.detail;
        if (row.state === "busy") detail = "This account is being updated. Refresh when it finishes.";
        else if (row.in_use) detail = "Finish the session to edit or remove this account.";
        else if (pi && !ready(row) && row.can_sign_in === true) detail = "Use a device code to connect this profile.";
        else if (!pi && ["saved", "sign_in"].includes(row.state)) {
          detail = row.existing ? "Sign in with the agent on Eva’s computer, then choose Check."
            : "Sign in to finish setup, or check a completed sign-in.";
        }
        rows.append(el("div", { class: "row model-account-row" + (row.preferred ? " is-default" : ""),
          attrs: { role: "group", "aria-label": name + " · " + row.label } },
          mark(ready(row) ? "ok" : "warn"),
          el("div", { class: "row-main" },
            el("div", { class: "model-account-name" },
              el("span", { class: "row-title", text: row.label }),
              row.preferred ? chip("Default", "accent") : null,
              row.preferred && state === "Checked" ? null : chip(state, ready(row) ? "ok" : "warn")),
            el("span", { class: "row-meta", text: meta.filter(Boolean).join(" · ") }),
            detail ? el("span", { class: "row-meta", text: detail }) : null),
          controls));
      }
    }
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
    if (!valid(profile) || profile.id !== row.id) throw new Error();
    await load(scope, row.label + (ready(profile) ? " is signed in." : " needs attention."), !ready(profile), row.id);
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
  const ui = { body, close, cancel: button("Cancel", close), live: () => current(scope) && scope.dismiss === close };
  scope.dismiss = close;
  dialog.addEventListener("cancel", e => { e.preventDefault(); close(); });
  dialog.addEventListener("close", close);
  window.addEventListener("pagehide", close);
  document.body.append(dialog);
  dialog.showModal();
  return ui;
}

// Open the same editor from the provider picker. Never guess which button
// belongs to a profile or fall back to a different agent during a refresh.
export function addAgentProfile(agent) {
  const scope = visit;
  if (!scope || !current(scope) || !Object.hasOwn(agents, agent) || (agent === "pi" && !scope.piSignIn) ||
      !Array.isArray(scope.rows) || scope.panel.el.hidden ||
      scope.panel.el.inert || !scope.panel.el.isConnected || scope.dismiss) return false;
  edit(scope, null, agent);
  return true;
}

function edit(scope, removing = null, selected = "codex", existing = true) {
  if (!current(scope) || scope.panel.el.inert || scope.dismiss) return;
  const ui = modal(scope, removing ? "Remove profile" : "Add agent profile");
  const form = el("form", { class: "model-account-form", attrs: { autocomplete: "off" } });
  const status = el("p", { class: "field-error", attrs: { role: "alert" } });
  const submit = el("button", { class: removing ? "btn danger sm" : "btn primary sm", type: "submit",
    text: removing ? "Remove profile" : "Save profile" });
  const agent = customSelect({
    ariaLabel: "Agent",
    value: selected,
    options: Object.entries(agents).filter(([id]) => id !== "pi" || scope.piSignIn).map(([value, text]) => ({ value, label: text })),
    onChange: () => select(existing),
  });
  const label = el("input", { type: "text", required: true, placeholder: "e.g. Studio", id: "agent-profile-label" });
  const profile = el("input", { type: "text", placeholder: "default", id: "agent-omp-profile",
    attrs: { spellcheck: "false", autocapitalize: "none" } });
  const field = (text, input) => el("label", {}, el("span", { class: "field-label", text }), input);
  const omp = field("Existing OMP profile (optional)", profile);
  const help = hint("");
  const linked = button("Existing sign-in", () => select(true), "seg-btn");
  const separate = button("New profile", () => select(false), "seg-btn");
  const kind = el("div", { class: "segmented", attrs: { role: "group", "aria-label": "Profile type" } }, linked, separate);
  function select(value) {
    const pi = agent.getValue() === "pi";
    kind.hidden = pi;
    existing = !pi && value;
    linked.setAttribute("aria-pressed", String(existing));
    separate.setAttribute("aria-pressed", String(!existing));
    const currentAgent = agent.getValue();
    omp.hidden = !existing || currentAgent !== "omp";
    const duplicate = existing && currentAgent !== "omp" && scope.rows.some(p => p.agent === currentAgent && p.existing);
    submit.disabled = duplicate;
    help.textContent = duplicate ? "This agent’s existing sign-in is already linked. Choose New profile for another account."
      : existing ? "Use the agent’s sign-in on Eva’s computer without changing it. Choose Check after saving."
      : "Save a separate profile on Eva’s computer. Sign in after saving to keep the agent’s usual account unchanged.";
    if (pi) help.textContent = "Create a separate Pi profile. Sign in with a device code, then choose a model. Chat only, without plugins or file access.";
    if (currentAgent === "omp") help.textContent = existing
      ? "Leave blank for OMP’s default profile. Keep one sign-in per profile and choose Check after saving. For Vertex, use Agent default."
      : "Save the profile, then choose Sign in. For ChatGPT, select OpenAI Codex in OMP. This sign-in works in Chat and Work.";
    if (currentAgent === "freehand") help.textContent += " FreeHand runs commands without asking. On Windows, run Eva and FreeHand together in WSL.";
    status.textContent = "";
  }
  if (removing) {
    form.append(el("p", { text: "Remove “" + removing.label + "” from Eva? This keeps the agent’s sign-in and history. Chats or projects that use this profile may need a new choice." }));
  } else {
    form.append(field("Agent", agent),
      kind,
      help, omp, field("Display name", label), hint("Up to 48 characters. Keep keys and codes out of this field."));
    select(existing);
  }
  form.append(status, actions(ui.cancel, submit));
  ui.body.append(form);
  (removing ? ui.cancel : agent.querySelector("button") || label).focus();
  form.addEventListener("submit", async event => {
    event.preventDefault();
    if (!ui.live() || submit.disabled) return;
    const name = label.value.trim();
    const ompName = omp.hidden ? "" : profile.value.trim();
    if (!removing && ([...name].length > 48 || !/[\p{L}\p{N}]/u.test(name) ||
        !/^[\p{L}\p{N} _.'’()·-]+$/u.test(name) || /^[.-]/.test(name))) {
      status.textContent = "Choose a short display name with letters or numbers.";
      label.focus();
      return;
    }
    if (!removing && ompName && (!/^[a-z0-9][a-z0-9_.-]{0,63}$/.test(ompName) || ompName.startsWith("eva-") || ompName.endsWith("."))) {
      status.textContent = "Use an OMP profile name in lowercase, or leave it blank for the default.";
      profile.focus();
      return;
    }
    const body = removing ? { action: "remove", id: removing.id } : { action: "add", agent: agent.getValue(), label: name, existing };
    if (!removing && ompName && ompName !== "default") body.profile = ompName;
    status.textContent = "";
    const agentBtn = agent.querySelector("button");
    submit.disabled = linked.disabled = separate.disabled = label.disabled = profile.disabled = true;
    if (agentBtn) agentBtn.disabled = true;
    submit.textContent = removing ? "Removing…" : "Saving…";
    busy(scope, true);
    ui.cancel.textContent = "Close";
    try {
      const result = await post(body);
      const row = result?.profile;
      if (removing ? result?.removed !== true : !valid(row) || row.agent !== body.agent ||
          row.label !== name || row.existing !== existing ||
          (row.agent === "omp" && row.profile !== (existing ? ompName || "default" : "eva-" + row.id.slice(3)))) {
        throw new Error();
      }
      if (ui.live()) ui.close();
      await load(scope, removing ? "Profile removed from Eva." : "Profile saved. " +
        (existing ? "Choose Check to verify this sign-in." : "Sign in with the agent to finish setup."), false, row?.id);
    } catch (err) {
      if (!ui.live()) return load(scope, problem(err, body.action), true, removing?.id);
      busy(scope, false);
      status.textContent = problem(err, body.action);
      submit.disabled = linked.disabled = separate.disabled = label.disabled = profile.disabled = false;
      if (agentBtn) agentBtn.disabled = false;
      submit.textContent = removing ? "Remove profile" : "Save profile";
      ui.cancel.textContent = "Cancel";
      const linkedAlready = err?.status === 409 && err.code === "agent_profile_already_linked";
      const field = linkedAlready && existing ? (omp.hidden ? separate : profile) : label;
      (removing ? ui.cancel : field).focus();
    }
  });
}

function signIn(scope, row) {
  if (!current(scope) || scope.panel.el.inert || scope.dismiss || row.existing || row.in_use || !row.installed) return;
  const ui = modal(scope, "Sign in with " + agents[row.agent]);
  const box = el("div", { class: "model-account-form" }, el("strong", { text: row.label }));
  ui.body.append(box);
  if (row.agent === "codex" || row.agent === "pi") {
    const browser = button("Browser", () => start("browser"));
    const device = button("Device code", () => start("device"));
    const start = method => signInWithOpenAI(scope, ui, box, row, method);
    if (row.agent === "pi") {
      box.append(hint("Choose the ChatGPT account you want to use with Pi. Eva checks the Pi profile, so verify your account on the sign-in page."),
        actions(ui.cancel, device));
      device.focus();
      return;
    }
    box.append(hint("Choose Browser if you’re on the computer running Eva. For a remote computer or phone, choose Device code."),
      hint("Use the original ChatGPT account if you have checked this profile before."),
      actions(ui.cancel, browser, device));
    browser.focus();
    return;
  }
  if (trialPage) {
    box.append(hint("This trial has a separate home. Use regular Eva for terminal sign-ins, or choose a shared API account with a compatible agent."),
      actions(ui.cancel));
    ui.cancel.focus();
    return;
  }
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
    actions(ui.cancel, button("Check", () => { ui.close(); check(scope, row); }, "btn primary sm")));
  copy.focus();
}

// Match the local Codex app-server flow. Challenge details live only in this
// dialog. Never open a provider page until the user chooses the link.
function challengeURL(result, method, pi) {
  if (result.method !== method || typeof result.url !== "string" || result.url.length > 8192 ||
      /[\s\\]/.test(result.url) || !Number.isFinite(result.expires_in) || result.expires_in <= 0 ||
      (method === "device" && (typeof result.user_code !== "string" || !/^[a-zA-Z0-9-]{4,32}$/.test(result.user_code)))) throw new Error();
  const url = new URL(result.url);
  if (url.protocol !== "https:" || !["auth.openai.com", "chatgpt.com"].includes(url.host) ||
      url.username || url.password || url.hash ||
      [...url.searchParams.keys()].some(k => /^(code|access_token|id_token|refresh_token|client_secret)$/i.test(k))) {
    throw new Error();
  }
  if (pi && (method !== "device" || url.host !== "auth.openai.com" || url.pathname !== "/codex/device" || url.search)) throw new Error();
  return url.href;
}

async function signInWithOpenAI(scope, ui, box, row, method) {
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
          res.profile.agent !== row.agent || !ready(res.profile)) throw new Error();
      clear();
      ui.close();
      await load(scope, row.label + (row.agent === "pi" ? " is signed in. Choose a model to start chatting." : " is signed in."), false, row.id);
    } catch (err) {
      if (!ui.live()) return;
      const pending = clear();
      ui.close();
      // A terminal daemon response consumes the flow. Only cancel an uncertain result.
      if (err?.code === "agent_profile") await load(scope, problem(err), true, row.id);
      else await cancel(pending, "Couldn’t confirm sign-in. Check the profile.");
    }
  }
  try {
    const result = await post({ action: "sign_in", id: row.id, method });
    if (typeof result?.request_id !== "string" || !/^[a-f0-9]{32}$/.test(result.request_id)) throw new Error();
    id = result.request_id;
    if (!ui.live()) return cancel(clear());
    const href = challengeURL(result, method, row.agent === "pi");
    const link = el("a", { class: "btn primary", href, target: "_blank", rel: "noopener noreferrer", text: "Continue to OpenAI ↗",
      attrs: { "aria-label": "Continue to OpenAI in a new tab" } });
    box.replaceChildren(el("strong", { text: row.label }), link);
    if (method === "device") {
      box.append(hint("Enter this code only on the OpenAI sign-in page. Never share it."),
        el("code", { class: "device-code", text: result.user_code }));
    }
    box.append(el("p", { attrs: { role: "status" }, text: "Keep this dialog open until sign-in finishes." }),
      actions(ui.cancel));
    link.focus();
    expiry = setTimeout(() => {
      const pending = clear();
      ui.close();
      cancel(pending, "Sign-in expired. Start again for a new link.");
    }, Math.min(result.expires_in, 600) * 1000);
    timer = setTimeout(poll, 1200);
  } catch (err) {
    if (!ui.live()) return load(scope, problem(err), true, row.id);
    const pending = clear();
    ui.close();
    if (pending) await cancel(pending, agents[row.agent] + " returned an invalid sign-in link. Try again.");
    else await load(scope, problem(err), true, row.id);
  }
}
