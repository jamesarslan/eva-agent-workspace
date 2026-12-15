// Named sign-ins use the agent installed on Eva's computer. Only Codex can
// present a sign-in challenge here. The other agents run in a local terminal.
import { currentSessionRevision, fetchModelConnections, request } from "./api.js";
import { announce, el } from "./dom.js";
import { chip, customSelect, icon, mark, notice, panel } from "./components.js";

const agents = { codex: "Codex", claude: "Claude Code", omp: "OMP", freehand: "FreeHand" };
const states = {
  saved: "Saved", sign_in: "Sign in", changed: "Account changed", multiple: "Multiple sign-ins",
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

export function agentProfiles() {
  if (visit && current(visit)) return visit.panel.el;
  stopAgentProfiles();
  const add = button("Add profile", () => edit(scope), "btn sm primary");
  add.id = "agent-profile-add";
  const refresh = button("", () => load(scope));
  refresh.classList.add("icon");
  refresh.setAttribute("aria-label", "Refresh agent sign-ins");
  refresh.title = "Refresh agent sign-ins";
  refresh.append(icon("refresh"));
  const card = panel("Agent sign-ins", { id: "agent-profiles", actions: [refresh, add] });
  card.el.hidden = true;
  const scope = { panel: card, add, controller: new AbortController(), revision: currentSessionRevision(), seq: 0 };
  visit = scope;
  load(scope);
  return card.el;
}

// Never echo the agent's output, error payload, account identity or challenge.
function problem(err, action) {
  if (err?.status === 403) return "Only the owner can manage sign-ins on this computer.";
  if (err?.status === 410) return "Sign-in expired or was cancelled. Check the profile before trying again.";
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
    const picker = customSelect({
      ariaLabel: "Model for " + row.label,
      compact: true,
      value: models.includes(row.model) ? row.model : "",
      options: [
        { value: "", label: "Codex default" },
        ...models.map((name) => ({ value: name, label: name })),
      ],
    });
    picker.className += " profile-model-picker";
    status.textContent = row.model && !models.includes(row.model)
      ? "Saved model unavailable. Choose a replacement." : "Use this model in Chat and Work.";
    const save = button("Save", async () => {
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
    box.replaceChildren(status, picker, save, cancel);
    picker.querySelector("button")?.focus();
  } catch (e) {
    if (active()) status.textContent = "Couldn’t load models. Check this Codex sign-in and retry.";
  }
}

// A closed dialog can still have a write or a cancellation in flight.
function busy(scope, active) {
  scope.panel.el.inert = active;
  if (active) scope.panel.el.setAttribute("aria-busy", "true");
  else scope.panel.el.removeAttribute("aria-busy");
}

async function load(scope, message = "", warning = false, focusId = "") {
  if (!current(scope)) return;
  const seq = ++scope.seq;
  const { panel: card, add } = scope;
  busy(scope, true);
  let next = add;
  try {
    const report = await fetchModelConnections({ signal: scope.controller.signal });
    if (!current(scope) || seq !== scope.seq) return;
    const profiles = report?.vendor_profiles;
    card.el.hidden = !Array.isArray(profiles);
    if (card.el.hidden) return;
    if (!profiles.every(valid)) throw new Error();
    scope.rows = profiles;
    card.countNode.textContent = String(profiles.length);
    add.hidden = false;
    card.body.replaceChildren(el("p", { class: "model-account-intro",
      text: "Choose a default for new chats and projects without a saved choice. Existing chats keep their account. Model order applies separately to Eva’s own replies. OpenRouter API keys stay separate. Plan limits apply.",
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
        const checkBtn = button("Check", () => check(scope, row, checkBtn));
        const remove = button("Remove", () => edit(scope, row), "btn sm quiet");
        const controls = actions();
        if (!row.existing && row.installed && !row.in_use && !ready(row) && row.state !== "claude_update") {
          controls.append(button("Sign in", () => signIn(scope, row), "btn sm primary"));
        }
        checkBtn.disabled = remove.disabled = Boolean(row.in_use);
        if (row.agent === "codex" && ready(row)) {
          const picker = button("Choose model", () => chooseModel(scope, row, controls, picker));
          picker.disabled = Boolean(row.in_use);
          controls.append(picker);
        }
        if (row.preferred || (ready(row) && row.chat_allowed !== false)) {
          const prefer = button(row.preferred ? "Clear default" : "Make default", async () => {
            prefer.disabled = true;
            try {
              await post({action: "prefer", id: row.id, enabled: !row.preferred});
              await load(scope, row.preferred ? "Agent default restored." : "Default saved for new chats and projects.", false, row.id);
            } catch (e) { await load(scope, problem(e), true, row.id); }
          });
          controls.append(prefer);
        }
        controls.append(checkBtn, remove);
        if (row.id === focusId) next = row.in_use ? add : controls.firstElementChild;
        const state = row.state === "busy" ? "Busy" : row.in_use ? "In use" : ready(row) ? "Checked"
          : Object.hasOwn(states, row.state) ? states[row.state] : "Check needed";
        const account = agent === "omp" ? (row.existing && row.profile) : row.billing;
        const meta = [name, row.preferred && "Default", row.agent === "codex" && (row.model || "Codex default model"), account, row.existing ? "Existing sign-in" : "Separate profile"];
        let detail = ready(row) ? "" : row.detail;
        if (row.state === "busy") detail = "This account is being updated. Refresh when it finishes.";
        else if (row.in_use) detail = "Finish the session to edit or remove this account.";
        else if (["saved", "sign_in"].includes(row.state)) {
          detail = row.existing ? "Sign in with the agent on Eva’s computer, then choose Check."
            : "Sign in to finish setup, or check a completed sign-in.";
        }
        rows.append(el("div", { class: "row model-account-row", attrs: { role: "group", "aria-label": name + " · " + row.label } },
          mark(ready(row) ? "ok" : "warn"),
          el("div", { class: "row-main" },
            el("div", { class: "model-account-name" },
              el("span", { class: "row-title", text: row.label }),
              chip(state, ready(row) ? "ok" : "warn")),
            el("span", { class: "row-meta", text: meta.filter(Boolean).join(" · ") }),
            detail ? el("span", { class: "row-meta", text: detail }) : null),
          controls));
      }
    }
    card.body.append(rows);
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
  if (!scope || !current(scope) || !Object.hasOwn(agents, agent) ||
      !Array.isArray(scope.rows) || scope.panel.el.hidden ||
      scope.panel.el.inert || !scope.panel.el.isConnected || scope.dismiss) return false;
  edit(scope, null, agent);
  return true;
}

function edit(scope, removing = null, selected = "codex") {
  if (!current(scope) || scope.panel.el.inert || scope.dismiss) return;
  const ui = modal(scope, removing ? "Remove profile" : "Add agent profile");
  const form = el("form", { class: "model-account-form", attrs: { autocomplete: "off" } });
  const status = el("p", { class: "field-error", attrs: { role: "alert" } });
  const submit = el("button", { class: removing ? "btn danger sm" : "btn primary sm", type: "submit",
    text: removing ? "Remove profile" : "Save profile" });
  let existing = true;
  const agent = customSelect({
    ariaLabel: "Agent",
    value: selected,
    options: Object.entries(agents).map(([value, text]) => ({ value, label: text })),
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
  function select(value) {
    existing = value;
    linked.setAttribute("aria-pressed", String(existing));
    separate.setAttribute("aria-pressed", String(!existing));
    const currentAgent = agent.getValue();
    omp.hidden = !existing || currentAgent !== "omp";
    const duplicate = existing && currentAgent !== "omp" && scope.rows.some(p => p.agent === currentAgent && p.existing);
    submit.disabled = duplicate;
    help.textContent = duplicate ? "This agent’s existing sign-in is already linked. Choose New profile for another account."
      : existing ? "Use the agent’s sign-in on Eva’s computer without changing it. Choose Check after saving."
      : "Save a separate profile on Eva’s computer. Sign in after saving to keep the agent’s usual account unchanged.";
    if (currentAgent === "omp") help.textContent += " OMP needs exactly one signed-in provider account.";
    if (currentAgent === "freehand") help.textContent += " FreeHand runs commands without asking. On Windows, run Eva and FreeHand together in WSL.";
    status.textContent = "";
  }
  if (removing) {
    form.append(el("p", { text: "Remove “" + removing.label + "” from Eva? This keeps the agent’s sign-in and history. Chats or projects that use this profile may need a new choice." }));
  } else {
    form.append(field("Agent", agent),
      el("div", { class: "segmented", attrs: { role: "group", "aria-label": "Profile type" } }, linked, separate),
      help, omp, field("Display name", label), hint("Up to 48 characters. Use a short name only. Keep keys and codes out of this field."));
    select(true);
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
      (removing ? ui.cancel : label).focus();
    }
  });
}

function signIn(scope, row) {
  if (!current(scope) || scope.panel.el.inert || scope.dismiss || row.existing || row.in_use || !row.installed) return;
  const ui = modal(scope, "Sign in with " + agents[row.agent]);
  const box = el("div", { class: "model-account-form" }, el("strong", { text: row.label }));
  ui.body.append(box);
  if (row.agent === "codex") {
    const browser = button("Browser", () => start("browser"));
    const device = button("Device code", () => start("device"));
    const start = method => codex(scope, ui, box, row, method);
    box.append(hint("Choose Browser if you’re on the computer running Eva. For a remote computer or phone, choose Device code."),
      hint("Use the original ChatGPT account if you have checked this profile before."),
      actions(ui.cancel, browser, device));
    browser.focus();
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
  box.append(hint("Run this in a terminal on the computer running Eva. Finish sign-in with the agent, then choose Check."),
    el("div", { class: "cmd-box" }, el("div", { class: "cmd-row" }, el("code", { text: command }), copy), feedback),
    actions(ui.cancel, button("Check", () => { ui.close(); check(scope, row); }, "btn primary sm")));
  copy.focus();
}

// Match the local Codex app-server flow. Challenge details live only in this
// dialog. Never open a provider page until the user chooses the link.
function challengeURL(result, method) {
  if (result.method !== method || typeof result.url !== "string" || result.url.length > 8192 ||
      /[\s\\]/.test(result.url) || !Number.isFinite(result.expires_in) || result.expires_in <= 0 ||
      (method === "device" && (typeof result.user_code !== "string" || !/^[a-zA-Z0-9-]{4,32}$/.test(result.user_code)))) throw new Error();
  const url = new URL(result.url);
  if (url.protocol !== "https:" || !["auth.openai.com", "chatgpt.com"].includes(url.host) ||
      url.username || url.password || url.hash ||
      [...url.searchParams.keys()].some(k => /^(code|access_token|id_token|refresh_token|client_secret)$/i.test(k))) {
    throw new Error();
  }
  return url.href;
}

async function codex(scope, ui, box, row, method) {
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
  box.replaceChildren(el("p", { attrs: { role: "status" }, text: "Starting Codex…" }), actions(ui.cancel));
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
          res.profile.agent !== "codex" || !ready(res.profile)) throw new Error();
      clear();
      ui.close();
      await load(scope, row.label + " is signed in.", false, row.id);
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
    const href = challengeURL(result, method);
    const link = el("a", { class: "btn primary", href, target: "_blank", rel: "noopener noreferrer", text: "Continue to OpenAI ↗",
      attrs: { "aria-label": "Continue to OpenAI in a new tab" } });
    box.replaceChildren(el("strong", { text: row.label }), link);
    if (method === "device") {
      box.append(hint("Enter this code only on the OpenAI sign-in page. Never share it."),
        el("code", { class: "device-code", text: result.user_code }));
    }
    box.append(el("p", { attrs: { role: "status" }, text: "Keep this dialog open while you sign in. Codex waits up to 10 minutes." }),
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
    if (pending) await cancel(pending, "Codex returned an invalid sign-in link. Try again.");
    else await load(scope, problem(err), true, row.id);
  }
}
