// Named accounts for Work. Keep this panel independent of local model discovery.
import {
  addModelConnection, addOpenRouterExample, authorizeModelConnection, cancelModelConnection, checkModelConnection,
  completeModelConnection, fetchModelConnections, reconnectModelConnection, removeModelConnection,
  deleteModelRouterProvider, replaceModelRouterKey, updateModelRouterProvider,
} from "./api.js";
import { announce, el } from "./dom.js";
import { chip, customSelect, mark, notice, panel } from "./components.js";
import { openRouterPicker } from "./openrouter-models.js";
import { guardSavedText } from "./secrets.js";
import { openRouterApproval, validApprovalCode } from "./openrouter-browser.js";
import { hasModelConnections } from "./model-connections.js";
import { effortLabel } from "./chat-model-picker.js";
import { accountControls, accountCount, accountDefault, repairs } from "./account-row.js";
import { menuView, refreshMenu } from "./model-store.js";

let visit = null;
export function stopConnectionAccounts() {
  if (!visit) return;
  visit.controller.abort();
  visit.dismiss?.();
  visit = null;
}

function button(text, click, className = "btn sm") {
  return el("button", { class: className, type: "button", text, on: { click } });
}

// Use the same public choices for a new connection and another model on it.
export const deepSeekModels = [
  { value: "deepseek-flash", label: "DeepSeek Flash", subtitle: "deepseek-flash" },
  { value: "deepseek-v4-pro", label: "DeepSeek V4 Pro", subtitle: "deepseek-v4-pro" },
];

// `levels` is what Eva says the service takes. A level saved earlier stays in the list, so the
// form shows what the account sends.
export function effortOptions(levels = ["low", "medium", "high", "xhigh", "max"], saved = "auto") {
  const shown = saved === "auto" || levels.includes(saved) ? levels : [...levels, saved];
  return [{ value: "auto", label: "Auto" }, ...shown.map(value => ({ value, label: effortLabel(value) }))];
}

function freeRouterModel(id) {
  return id === "openrouter/free" || id?.endsWith(":free");
}

// The device chooser owns the file until an explicit Save. Never copy a key
// into an input, a link, a status message or browser storage.
export function openRouterKeyFile(secret, id) {
  const local = ["127.0.0.1", "localhost", "[::1]", "::1"].includes(location.hostname);
  const secure = location.protocol === "https:" || (local && location.protocol === "http:");
  const chooser = el("input", {
    id, type: "file", hidden: true, accept: ".txt", disabled: !secure,
    attrs: { autocomplete: "off", "aria-label": "OpenRouter key file" },
  });
  const choose = button("Choose .txt key file", () => chooser.click());
  const remove = button("Clear file", () => { clear(); choose.focus(); }, "btn sm quiet");
  const status = el("span", { class: "hint", attrs: { role: "status" } });
  const guidance = secure
    ? "One key in a .txt file up to 8 KiB. Save sends only the key. Use a trusted device and Eva host."
    : "Open Eva over HTTPS or on this computer’s localhost to import a key file.";
  const selected = () => secure && chooser.files?.length === 1;
  let busy = false;
  function setBusy(value) {
    busy = value;
    choose.disabled = !secure || busy;
    remove.disabled = busy;
    secret.disabled = busy || selected();
  }
  function clear() {
    chooser.value = "";
    remove.hidden = true;
    status.textContent = "";
    setBusy(busy);
  }
  const eligible = (file) => file && /\.txt$/i.test(file.name)
    && file.size > 0 && file.size <= 8192;
  chooser.addEventListener("change", () => {
    if (!selected() || !eligible(chooser.files[0])) {
      clear();
      status.textContent = "Choose one nonempty .txt file up to 8 KiB.";
      return;
    }
    secret.value = "";
    remove.hidden = false;
    status.textContent = "File selected. Eva will read it when you save.";
    setBusy(busy);
  });
  async function take() {
    const file = selected() && chooser.files[0];
    clear();
    if (!eligible(file)) return "";
    let value;
    try {
      value = (await file.text()).trim();
    } catch {
      return "";
    }
    // Same prefix and character set as Eva's OpenRouter paste guard.
    if (!/^sk-or-v1-[A-Za-z0-9_-]{8,1015}$/.test(value) || value.includes("sk-or-v1-", 1)) return "";
    return value;
  }
  clear();
  const control = el("div", { class: "field" },
    el("div", { class: "actions" }, chooser, choose, remove),
    status, el("small", { class: "hint", text: guidance }));
  return { control, selected, clear, take, setBusy };
}

export const invalidKeyFile = "Choose a .txt file containing one OpenRouter API key on its own.";

// Never echo request or server error text from a credential operation.
function saveProblem(err) {
  if (err?.code === "models_attached") return "Remove this account’s saved models first.";
  if (err?.code === "storage_unavailable") return "Eva could not access account storage. Check the system vault and try again.";
  if (err?.code === "provider_unavailable") return "OpenRouter is unavailable. Try again later.";
  if (err?.code === "provider_timeout") return "OpenRouter timed out. Check your connection and try again.";
  if (err?.code === "provider_forbidden") return "OpenRouter denied access (403). Check your account permissions with OpenRouter.";
  if (err?.code === "payment_required") return "OpenRouter requires payment (402). Check your credit and spending limits before retrying.";
  if (err?.code === "reconnect_required") return "OpenRouter declined this sign-in. Use a valid API key or start sign-in again.";
  if (err?.status === 409) return "This account changed or is no longer available. Refresh and try again.";
  if (err?.status === 404) return "This account or sign-in is no longer available. Refresh and try again.";
  if (err?.code === "model_limited") {
    const seconds = err.retryAfterSeconds;
    const wait = seconds >= 3600 ? Math.ceil(seconds / 3600) + " h" :
      seconds >= 60 ? Math.ceil(seconds / 60) + " min" : seconds + " s";
    return "OpenRouter rate limit (429). Wait" + (seconds ? " at least " + wait : "") + " before retrying.";
  }
  if (err?.status === 429) return "Too many attempts. Wait before trying again.";
  if (err?.status === 400 || err?.status === 422) return "Check the account name and use a valid API key or a fresh sign-in code.";
  return "Could not confirm the change. Check your connection and refresh the accounts before trying again.";
}

export function connectionAccounts(router = null) {
  if (visit) {
    const changed = visit.router !== router;
    visit.router = router;
    if (changed && visit.report && !visit.card.el.inert) showRoutes(visit);
    return visit.card.el;
  }
  const card = panel("Model connections", { id: "model-accounts" });
  card.el.hidden = true;
  // Accounts that need a sign-in or a key. The page shows them in their own group.
  const attention = el("div", { class: "rows" });
  const scope = { card, attention, router, seq: 0, controller: new AbortController() };
  visit = scope;
  scope.initial = refresh(scope);
  return card.el;
}

export const accountsNeedingSignIn = () => visit?.attention;
// Undefined until the first account report arrives.
export const accountsAreExamples = () => visit?.preview;

function busy(scope, active) {
  scope.card.el.inert = scope.attention.inert = active;
}

export async function accountSetupPreview() {
  const scope = visit;
  await scope?.initial;
  return scope === visit ? scope?.preview : undefined;
}

export function addOpenRouterAccount(label, choice, onBack, preview) {
  const scope = visit;
  // Opening a blank form needs no model data. A background refresh can keep
  // the existing rows inert without blocking this separate dialog.
  if (!scope || scope.dismiss || !scope.card.el.isConnected || preview !== scope.preview) return false;
  if (preview ? !choice : scope.card.el.hidden || !scope.report) return false;
  editAccount(scope, null, false, label, null, choice, onBack);
  return true;
}

export function refreshConnectionAccounts() {
  if (visit) return refresh(visit);
}

// Where a key of each service belongs, as the server names it, without the scheme.
const SERVICE_HOSTS = {
  openrouter: "openrouter.ai/api/v1",
  gemini: "generativelanguage.googleapis.com/v1beta/openai",
  openai: "api.openai.com/v1",
  anthropic: "api.anthropic.com/v1",
  xai: "api.x.ai/v1",
  deepseek: "api.deepseek.com/v1",
  mistral: "api.mistral.ai/v1",
  groq: "api.groq.com/openai/v1",
  together: "api.together.ai/v1",
  kimi: "api.kimi.ai/coding/v1",
  minimax: "api.minimax.io/v1",
  huggingface: "router.huggingface.co/v1",
};

function matchesService(one, account, route) {
  if (one.kind === "openrouter" && account.managed === true) return true;
  const wantHost = SERVICE_HOSTS[one.id];
  const host = String(route?.host || "").replace(/^https:\/\//, "").replace(/\/+$/, "");
  if (wantHost && host && host === wantHost) return true;
  const pid = String(route?.provider_id || "").toLowerCase();
  if (pid && (pid === one.id || (one.id === "openai" && pid === "openai_api"))) return true;
  const pname = String(account.provider || route?.provider || "").toLowerCase();
  const oname = String(one.name || "").toLowerCase();
  if (pname && (pname === oname || pname === one.id || (one.id === "xai" && pname === "grok") || (one.id === "gemini" && pname === "gemini"))) return true;
  return false;
}

export async function serviceAccounts(one) {
  const scope = visit;
  await scope?.initial;
  if (!scope || scope !== visit || !Array.isArray(scope.report?.model_connections)) return [];
  const accounts = scope.report.model_connections;
  const routes = Array.isArray(scope.router?.routes) ? scope.router.routes : [];
  const ids = new Set(accounts.map(row => row.id));
  const isChild = row => row.shared && row.account_id && ids.has("shared:" + row.account_id);
  const out = [];
  for (const account of accounts.filter(row => !isChild(row))) {
    const route = routes.find(r => r.connection_id === account.id && ["shared_provider", "api_connection"].includes(r.kind));
    if (!matchesService(one, account, route)) continue;
    const removable = Boolean(account.managed === true || (account.shared && route?.kind === "shared_provider"));
    out.push({ id: account.id, label: account.label, ready: account.ready === true, removable });
  }
  return out;
}

export async function removeServiceAccount(accountId) {
  const scope = visit;
  await scope?.initial;
  if (!scope || scope !== visit || !Array.isArray(scope.report?.model_connections)) return false;
  const account = scope.report.model_connections.find(row => row.id === accountId);
  if (!account) return false;
  const routes = Array.isArray(scope.router?.routes) ? scope.router.routes : [];
  const route = routes.find(r => r.connection_id === account.id && ["shared_provider", "api_connection"].includes(r.kind)) || null;
  if (!(account.managed === true || (account.shared && route?.kind === "shared_provider"))) return false;
  editAccount(scope, account, true, "", route);
  return true;
}

async function refresh(scope, message = "", problem = false, focusId = "") {
  if (visit !== scope) return;
  const { card } = scope;
  let nextFocus = null;
  const seq = ++scope.seq;
  busy(scope, true);
  card.el.setAttribute("aria-busy", "true");
  try {
    const report = await fetchModelConnections({ signal: scope.controller.signal });
    if (visit !== scope || seq !== scope.seq) return;
    scope.preview = report?.sign_in_preview === true;
    card.el.hidden = !hasModelConnections(report);
    if (card.el.hidden) return scope.attention.replaceChildren();
    scope.report = report;
    scope.message = message;
    scope.problem = problem;
    scope.focusId = focusId;
    nextFocus = showRoutes(scope);
  } catch (err) {
    if (visit !== scope || seq !== scope.seq) return;
    scope.report = null;
    card.el.hidden = err?.status === 404;
    card.countNode.textContent = "";
    scope.attention.replaceChildren();
    card.body.replaceChildren(notice("warn", "Could not refresh model connections.", {
      actions: [button("Try again", () => refresh(scope))],
    }));
  } finally {
    if (visit !== scope || seq !== scope.seq) return;
    busy(scope, false);
    card.el.removeAttribute("aria-busy");
    if (visit === scope && message && document.activeElement === document.body) {
      (nextFocus || document.getElementById("models-add-provider-btn"))?.focus({ preventScroll: true });
    }
  }
}

// What kind of account this is, in a few words.
function accountKind(account, route) {
  const provider = account.provider || route?.provider || "";
  if (account.managed === true) return "OpenRouter sign-in, free models only";
  if (account.keyless) return "Model server without a key";
  if ((account.category || route?.category) === "local") return "Your own model server";
  return [provider !== account.label && provider, account.shared ? "API key" : "Connection from the command line"].filter(Boolean).join(" · ");
}

function showRoutes(scope) {
  const { card, attention, router, report, message, problem, focusId } = scope;
  const accounts = report.model_connections;
  const routes = Array.isArray(router?.routes) ? router.routes : [];
  card.body.replaceChildren();
  if (message) {
    card.body.append(notice(problem ? "danger" : "info", message));
    if (scope.announced !== scope.seq) {
      announce(message);
      scope.announced = scope.seq;
    }
  }
  let focus = null;
  const rows = el("div", { class: "rows" });
  attention.replaceChildren();
  // Models that share the key of an account are part of it. Edit models shows them.
  const ids = new Set(accounts.map(row => row.id));
  const parentOf = row => row.shared && row.account_id && ids.has("shared:" + row.account_id) ? "shared:" + row.account_id : "";
  for (const account of accounts.filter(row => !parentOf(row))) {
    const route = routes.find(r => r.connection_id === account.id && ["shared_provider", "api_connection"].includes(r.kind));
    const waiting = account.ready !== true && (account.managed || account.shared);
    const probe = button(waiting ? "Recheck" : "Check", () => check(scope, account), "btn sm quiet");
    probe.title = account.provider === "OpenRouter"
      ? "Ask OpenRouter to verify the saved key."
      : "Check the saved settings. Send a message to test the model.";
    probe.setAttribute("aria-description", probe.title);
    const ready = account.ready === true;
    const isTopShared = ready && !account.managed && account.shared &&
      route?.kind === "shared_provider" && account.id === "shared:" + route.id;
    const first = [];
    const more = [account.example ? null : probe];
    const canChange = isTopShared && route.can_change_model !== false;
    if (canChange) {
      const edit = button("Change main model", () => changeModel(scope, route, account), "btn sm quiet");
      edit.setAttribute("data-change-model", account.id);
      more.push(edit);
      if (!account.keyless && !account.key_env) {
        more.push(repairs("key", button("Change the key", () => changeKey(scope, route, account), "btn sm quiet")));
      }
    }
    if (account.managed === true) {
      if (ready) more.push(repairs("sign_in", button("Sign in again", () => editAccount(scope, account), "btn sm quiet")));
      else first.push(button("Sign in", () => editAccount(scope, account), "btn sm primary"));
    }
    if (account.managed === true || (account.shared && route?.kind === "shared_provider")) {
      more.push(button("Remove", () => editAccount(scope, account, true, "", route), "btn sm quiet"));
    }
    // A saved account is not a tested one. Only a check or a message proves the key works.
    const details = [accountKind(account, route), account.managed && account.billing, ready && account.key_env && "Key from " + account.key_env].filter(Boolean);
    const row = el("div", { class: "row model-account-row", tabIndex: -1,
      attrs: { role: "group", "aria-label": account.label } },
      mark(ready ? "ok" : "warn"),
      el("div", { class: "row-main" },
        el("div", { class: "model-account-name" },
          el("span", { class: "row-title", text: account.label }),
          account.example ? chip("Example") : null,
          accountDefault(),
          !ready ? chip("Needs attention", "warn") : null),
        el("span", { class: "row-meta", text: details.join(" · ") }), accountCount(),
        canChange && account.provider === "OpenRouter" && freeRouterModel(account.model)
          ? el("span", { class: "row-meta", text: "Free models only. Change main model, under Manage, opens the whole list." }) : null,
        !ready && account.detail ? el("span", { class: "row-meta", text: account.detail }) : null));
    (waiting ? attention : rows).append(accountControls(row, { id: account.id, label: account.label, first, more }));
    if (account.id === focusId) focus = [...row.querySelectorAll(".model-account-actions > button, summary")].find(node => !node.hidden) || row;
  }
  card.countNode.textContent = rows.childElementCount || "";
  card.body.append(rows);
  return focus;
}

/** Ask the service for its models once. The answer says what is wrong with the key or the address, or nothing. */
export async function firstLook(id) {
  await refreshMenu({ account: id });
  return menuView()?.accounts.find(account => account.id === id)?.problem || "";
}

// Put a new key in the place of the saved one. The account, its models and the chats stay.
function changeKey(scope, route, account) {
  if (visit !== scope || scope.dismiss || scope.card.el.inert) return;
  const key = el("input", { id: "account-new-key", type: "password", required: true,
    attrs: { autocomplete: "off", spellcheck: "false", autocapitalize: "none", autocorrect: "off" } });
  const status = el("p", { class: "field-error", attrs: { role: "alert" } });
  const cancel = button("Cancel", dismiss, "btn quiet");
  const save = el("button", { type: "submit", class: "btn primary", text: "Save", attrs: { form: "account-key-form" } });
  const form = el("form", { id: "account-key-form", class: "model-account-form", attrs: { autocomplete: "off" } },
    el("div", { class: "field" }, el("label", { text: "New key", attrs: { for: key.id } }), key,
      el("small", { class: "hint", text: "The old key is replaced. The models and chats of this account stay." })),
    status);
  const dialog = el("dialog", { id: "account-key-dialog", class: "dialog model-account-dialog", attrs: { "aria-labelledby": "account-key-title" } },
    el("div", { class: "dialog-head" }, el("h2", { id: "account-key-title", class: "dialog-title", text: "Key for " + account.label })),
    el("div", { class: "dialog-body" }, form),
    el("div", { class: "wizard-foot" }, cancel, save));
  function dismiss() {
    if (scope.dismiss !== dismiss) return;
    scope.dismiss = null;
    window.removeEventListener("pagehide", dismiss);
    key.value = "";
    dialog.close();
    dialog.remove();
  }
  form.addEventListener("submit", async event => {
    event.preventDefault();
    if (save.disabled || scope.dismiss !== dismiss) return;
    status.textContent = "";
    save.disabled = form.inert = true;
    save.textContent = "Saving…";
    let problem = "";
    try {
      await replaceModelRouterKey(route.id, key.value.trim());
      cancel.textContent = "Close";
      problem = scope.preview ? "" : await firstLook(account.id);
      if (problem) problem = "Saved. " + problem;
    } catch (err) {
      problem = err?.message || "The key could not be saved. Try again.";
    }
    if (scope.dismiss !== dismiss) return;
    if (!problem) {
      const msg = "The new key of " + account.label + " is saved. Send a message to test it.";
      dismiss();
      await refresh(scope, msg, false, account.id);
      if (typeof window !== "undefined" && typeof CustomEvent === "function") {
        window.dispatchEvent(new CustomEvent("eva:models-changed", { detail: { message: msg, warning: false } }));
      }
      return;
    }
    // Stay open, so another key can be pasted at once.
    save.disabled = form.inert = false;
    save.textContent = "Save";
    status.textContent = problem;
    key.value = "";
    key.focus();
  });
  scope.dismiss = dismiss;
  window.addEventListener("pagehide", dismiss);
  dialog.addEventListener("close", dismiss);
  document.body.append(dialog);
  dialog.showModal();
  key.focus();
}

// Switch a saved shared account's primary model & reasoning effort without
// re-authenticating or touching the stored vault key.
function changeModel(scope, route, account) {
  if (visit !== scope || scope.dismiss || scope.card.el.inert) return;
  const deepSeek = route.provider === "DeepSeek";
  const router = route.provider === "OpenRouter";
  const currentModel = String(route.raw_model || account.model || "").trim();
  const currentEffort = String(route.reasoning_effort || account.reasoning_effort || "auto").trim().toLowerCase() || "auto";
  const wasFree = router && freeRouterModel(currentModel);
  const levels = route.effort_choices || [];
  const effort = levels.length || currentEffort !== "auto"
    ? customSelect({
      id: "account-change-effort", ariaLabel: "Reasoning effort", value: currentEffort,
      options: effortOptions(levels, currentEffort), dropUp: true,
    }) : null;
  const model = deepSeek ? customSelect({
    id: "account-change-id", ariaLabel: "Model", options: deepSeekModels,
    value: deepSeekModels.some(item => item.value === currentModel) ? currentModel : deepSeekModels[0].value,
  }) : el("input", {
    id: "account-change-id", type: "text", required: true, value: currentModel,
    placeholder: router ? "openrouter/auto or provider/model" : "Exact model ID",
    attrs: { spellcheck: "false", autocapitalize: "none", autocorrect: "off" },
  });
  const guard = deepSeek ? null : guardSavedText(model);
  const catalog = router ? openRouterPicker({
    input: model, browse: true, example: scope.preview,
    select: (_, value) => { if (value && effort) effort.setValue(value); },
  }) : null;
  const quickAutoBtn = wasFree ? button("Switch to openrouter/auto", () => {
    model.value = "openrouter/auto";
    model.setCustomValidity("");
    model.focus();
  }, "btn sm") : null;
  const status = el("p", { class: "field-error", attrs: { role: "alert" } });
  const cancel = button("Cancel", dismiss, "btn quiet");
  const save = el("button", {
    id: "account-change-save", type: "submit", class: "btn primary", text: "Save changes",
    attrs: { form: "account-change-form" },
  });
  const field = (name, id, control) => el("div", { class: "field" },
    el("label", { text: name, attrs: { for: id } }), control);
  const form = el("form", { id: "account-change-form", class: "model-account-form", attrs: { autocomplete: "off" } },
    el("p", {}, el("strong", { text: account.label }), " · " + route.provider,
      el("br"), scope.preview ? "Preview only. No sign-in, provider request or charge."
        : wasFree ? "Currently set to a free model. Pick openrouter/auto or browse any OpenRouter model below."
        : account.keyless ? "Updates the model used on this local server. Your saved connection stays intact."
        : "Updates this account’s default model without re-signing in. Paid models may use credits."),
    quickAutoBtn ? el("div", { class: "actions" }, quickAutoBtn) : null,
    field(router ? "Model ID or page link" : deepSeek ? "Model" : "Model ID", "account-change-id", model),
    catalog?.control,
    effort ? field("Reasoning effort", "account-change-effort", effort) : null,
    guard?.warning, status);
  const dialog = el("dialog", { id: "account-change-model-dialog", class: "dialog model-account-dialog",
    attrs: { "aria-labelledby": "account-change-title" } },
    el("div", { class: "dialog-head" }, el("h2", { id: "account-change-title", class: "dialog-title", text: "Change model" })),
    el("div", { class: "dialog-body" }, form),
    el("div", { class: "wizard-foot" }, cancel, save));
  function dismiss() {
    if (scope.dismiss !== dismiss) return;
    scope.dismiss = null;
    window.removeEventListener("pagehide", dismiss);
    dialog.close();
    dialog.remove();
  }
  form.addEventListener("submit", async event => {
    event.preventDefault();
    if (save.disabled || visit !== scope || scope.dismiss !== dismiss || (guard && !guard.valid())) return;
    if (catalog && !catalog.parse()) return model.reportValidity();
    const nextModel = deepSeek ? model.getValue() : model.value.trim();
    const nextEffort = effort?.getValue() || "auto";
    if (!nextModel) {
      status.textContent = "Enter a model ID.";
      return model.focus();
    }
    status.textContent = "";
    save.disabled = form.inert = true;
    cancel.textContent = "Close";
    save.textContent = "Saving…";
    try {
      const result = await updateModelRouterProvider(route.id, {
        model: nextModel,
        reasoning_effort: nextEffort,
      });
      if (!result?.ok) throw new Error("Unconfirmed model update");
      route.raw_model = result.model || nextModel;
      route.model = result.preset_id || result.model || nextModel;
      route.reasoning_effort = result.reasoning_effort || nextEffort;
      route.free_only = result.free_only === true;
      dismiss();
      await refresh(scope, "Updated “" + account.label + "” to " + (result.model || nextModel) + ".", false, account.id);
      window.dispatchEvent(new CustomEvent("eva:models-changed"));
    } catch (err) {
      if (visit !== scope || scope.dismiss !== dismiss) return;
      if (err?.status === 404 || err?.code === "account_unavailable") {
        dismiss();
        await refresh(scope, "This account is no longer available. Choose a saved account.", true);
        window.dispatchEvent(new CustomEvent("eva:models-changed"));
        return;
      }
      save.disabled = form.inert = false;
      cancel.textContent = "Cancel";
      save.textContent = "Save changes";
      status.textContent = err?.code === "paid_models_attached"
        ? "Remove paid models saved under this account before switching to a free-only model."
        : err?.code === "effort_unavailable" ? err.message
        : err?.code === "duplicate_model"
          ? "This model and effort are already saved on this account."
          : err?.code === "managed_free_only"
            ? "OpenRouter Free accounts are capped to free models. Add an OpenRouter API account to choose any model."
            : "Could not update this model. Check the model ID and try again.";
      (deepSeek ? model.querySelector("button") : model).focus();
    }
  });
  scope.dismiss = dismiss;
  window.addEventListener("pagehide", dismiss);
  dialog.addEventListener("close", dismiss);
  document.body.append(dialog);
  dialog.showModal();
  (deepSeek ? model.querySelector("button") : model).focus();
}

// A model is just another choice on a saved account. This form cannot change
// the connection, request a key or select a default.
async function check(scope, account) {
  busy(scope, true);
  announce("Checking " + account.label);
  let ok = false;
  let problem = "";
  try {
    const result = await checkModelConnection(account.id);
    ok = result?.ok === true;
  } catch (err) {
    if (err?.status === 402 || err?.status === 429 || err?.code === "provider_forbidden" || err?.status >= 500) {
      problem = saveProblem(err);
    }
  }
  const message = ok ? account.key_env
    ? account.key_env + " is set. The model server is checked when you send a message."
    : account.keyless
    ? "A local server is configured without a key. Send a message to test it."
    : account.provider !== "OpenRouter"
    ? "The saved key is available. The model server is checked when you send a message."
    : "OpenRouter accepted this API key." : account.key_env
    ? account.key_env + " is not set where Eva runs. Set it and restart Eva."
    : account.managed
    ? "Check failed. Sign in again, or try later."
    : account.shared
    ? "Check failed. Try again, or change the key under Manage."
    : "Check failed. Review this connection in the CLI.";
  await refresh(scope, account.label + " · " + (problem || message), !ok, account.id);
}

// Accept only the provider's code flow. The daemon owns the PKCE verifier.
function providerLink(value) {
  const url = new URL(value);
  if (url.protocol !== "https:" || url.host !== "openrouter.ai" || url.pathname !== "/auth" ||
      url.username || url.password ||
      url.hash || [...url.searchParams.keys()].sort().join().replace(/,key_label$/, "") !== "code_challenge,code_challenge_method" ||
      (url.searchParams.get("key_label") ?? "Eva") !== "Eva" ||
      url.searchParams.get("code_challenge_method") !== "S256" ||
      !/^[a-zA-Z0-9_-]{43}$/.test(url.searchParams.get("code_challenge") || "")) {
    throw new Error("Invalid sign-in link");
  }
  return url.href;
}

function editAccount(scope, account = null, removing = false, initialLabel = "", route = null, choice = null, onBack = null) {
  if (visit !== scope || scope.dismiss) return;
  const example = scope.preview && Boolean(choice);
  const attached = removing && account.shared ? scope.report.model_connections.filter(r => r.account_id && r.account_id === route?.id).length : 0;
  const title = example ? "OpenRouter example" : removing ? "Remove account" : choice ? "Connect OpenRouter" : account ? "Sign in again" : "Add account";
  const dialog = el("dialog", { class: "dialog model-account-dialog", attrs: { "aria-labelledby": "model-account-title" } });
  const body = el("div", { class: "dialog-body" });
  const label = el("input", {
    id: "model-account-label", type: "text", required: true, placeholder: "e.g. Studio",
    autocomplete: "off", maxLength: 48, value: account?.label || initialLabel,
  });
  const secret = el("input", {
    id: "model-account-credential", type: "password", required: true,
    attrs: { autocomplete: "off", spellcheck: "false", autocapitalize: "none", autocorrect: "off" },
  });
  const status = el("p", { class: "field-error", attrs: { role: "alert" } });
  const form = el("form", { class: "model-account-form", attrs: { autocomplete: "off" } });
  const cancel = button("Cancel", cancelReview);
  const submit = el("button", { class: "btn primary sm", type: "submit" });
  const signIn = button("Sign in with OpenRouter", startSignIn);
  const keyFile = openRouterKeyFile(secret, "model-account-key-file");
  let approval;
  let pending = "";
  let timer;
  let busy = false;
  let active = true;
  let saving = false;

  function closeApproval() {
    approval?.close();
    approval = null;
    clearTimeout(timer);
  }

  function discardCode() {
    closeApproval();
    const id = pending;
    pending = "";
    if (id) cancelModelConnection(id).catch(() => {});
  }

  function dismiss() {
    if (!active) return;
    active = false;
    keyFile.clear();
    secret.value = "";
    discardCode();
    scope.dismiss = null;
    window.removeEventListener("pagehide", dismiss);
    dialog.close();
    dialog.remove();
  }

  // Only an explicit cancellation can return to the public model fields.
  // Never reopen the wizard after a save, navigation or owner change.
  function cancelReview() {
    const back = active && !saving && visit === scope && scope.card.el.isConnected && onBack;
    dismiss();
    if (back) back();
  }

  function setBusy(value) {
    busy = value;
    signIn.disabled = submit.disabled = label.disabled = busy;
    keyFile.setBusy(busy);
    form.setAttribute("aria-busy", String(busy));
  }

  function show(url = "") {
    status.textContent = "";
    saving = false;
    secret.value = "";
    cancel.textContent = "Cancel";
    keyFile.clear();
    setBusy(false);
    form.replaceChildren();
    if (removing) {
      form.append(el("p", { text: "Remove “" + account.label + "” from Eva? " +
        (attached ? (attached === 1 ? "The other model" : "The " + attached + " other models") + " saved for it " + (attached === 1 ? "goes" : "go") + " too. " : "") +
        "Sessions and projects using this account will need attention." }));
      submit.textContent = "Remove";
      submit.className = "btn danger sm";
    } else {
      if (choice) {
        const { model, reasoning_effort: effort, set_default: prefer } = choice;
        const free = freeRouterModel(model);
        form.append(
          el("div", { class: "account-review" },
            el("strong", { text: label.value }),
            el("span", { text: model }),
            el("span", { text: (effort === "auto" ? "Automatic" : effort) + " effort · " +
              (prefer ? "Default for compatible agents" : "Use when selected") }),
            el("span", { text: example ? "Preview only. No account login, external requests or charges."
              : free ? "Free model. Availability may vary." : "May use OpenRouter credits." })));
      } else if (account || url) {
        form.append(el("strong", { text: label.value }));
      } else {
        form.append(el("label", {}, el("span", { class: "field-label", text: "Account name" }), label));
      }
      if (example) {
        submit.textContent = "Add example account";
      } else if (url) {
        // A paid model keeps its original label, effort and default pinned
        // to the server's pending request for either approval method.
        const requestId = pending;
        approval = openRouterApproval({
          url, shared: Boolean(choice), secret, submit,
          complete: (code) => {
            if (busy || !active || !dialog.isConnected || pending !== requestId) return false;
            finish(code);
            return true;
          },
        });
        form.append(approval.element);
      } else {
        form.append(signIn);
        if (!choice) {
          form.append(el("label", {}, el("span", { class: "field-label", text: "Or paste an OpenRouter API key" }),
            secret), keyFile.control);
        }
        submit.hidden = Boolean(choice);
        submit.textContent = account ? "Save key" : "Add account";
      }
    }
    form.append(status, el("div", { class: "model-account-actions" }, cancel, submit));
  }

  async function startSignIn() {
    if (busy || pending || !active) return;
    secret.value = "";
    if (!account && !label.reportValidity()) return;
    keyFile.clear();
    setBusy(true);
    status.textContent = "";
    try {
      const response = await authorizeModelConnection(account ? { id: account.id } : { label: label.value.trim(), ...choice });
      if (!response?.request_id) throw new Error("Missing sign-in request");
      pending = response.request_id;
      if (!active) return discardCode();
      const url = providerLink(response.url);
      const ttl = Number(response.expires_in);
      if (!Number.isFinite(ttl) || ttl <= 0) throw new Error("Expired");
      timer = setTimeout(() => {
        discardCode();
        show();
        status.textContent = "Sign-in expired. Start again to get a new code.";
        signIn.focus();
      }, Math.min(ttl, 600) * 1000);
      show(url);
      form.querySelector("a").focus();
    } catch (err) {
      discardCode();
      if (!active) return;
      setBusy(false);
      status.textContent = err?.status === 400 ? "Choose a short, unused account name and try again."
        : "Could not start sign-in. Try again or paste an API key.";
    }
  }

  form.addEventListener("submit", (event) => {
    event.preventDefault();
    if (!approval?.automatic()) finish(secret.value.trim());
  });

  async function finish(value) {
    if (!active || busy) return;
    if (choice && !pending && !example) return startSignIn();
    const id = pending;
    pending = "";
    closeApproval();
    secret.value = "";
    if (id && !validApprovalCode(value)) {
      pending = id;
      discardCode();
      show();
      status.textContent = "Paste only the code from OpenRouter. Start sign-in again.";
      return;
    }
    setBusy(true);
    if (!id && !removing && keyFile.selected()) {
      value = await keyFile.take();
      if (!active || !dialog.isConnected) return;
      if (!value) {
        setBusy(false);
        status.textContent = invalidKeyFile;
        return;
      }
    }
    // The request may already have reached the server. Closing the dialog
    // here cannot undo a write.
    saving = true;
    cancel.textContent = "Close";
    submit.textContent = removing ? "Removing…" : "Saving…";
    try {
      let result;
      if (example) result = await addOpenRouterExample(label.value.trim(), choice);
      else if (removing && account.shared) {
        if (route?.connection_id !== account.id || route.kind !== "shared_provider") throw new Error("Missing provider");
        result = await deleteModelRouterProvider(route.id, { models: attached > 0 });
      }
      else if (removing) result = await removeModelConnection(account.id);
      else if (id) result = await completeModelConnection(id, value);
      else if (account) result = await reconnectModelConnection(account.id, value);
      else result = await addModelConnection(label.value.trim(), value);
      if (!result) throw new Error("Unconfirmed change");
      dismiss();
      const message = result.defaults_changed ? "Account added. Defaults changed during sign-in, so we kept the newer choices."
        : example ? "Example added to this preview."
        : removing ? "Account removed." : account ? "Account reconnected." : "Account added.";
      await refresh(scope, message, false, removing ? "" : result.id || account?.id);
      if (typeof window !== "undefined" && typeof CustomEvent === "function") {
        window.dispatchEvent(new CustomEvent("eva:models-changed", { detail: { message, warning: false } }));
      }
    } catch (err) {
      if (active) {
        show();
        status.textContent = example ? (err?.status === 409
          ? "This example name is taken. Cancel to choose another." : "Could not add this example. Cancel to check the name and model ID.")
          : id ? "Sign-in failed. Start again to get a fresh code." : saveProblem(err);
        (removing || example ? cancel : id ? signIn : secret).focus();
      }
      refresh(scope);
      if (err?.code === "models_attached") window.dispatchEvent(new CustomEvent("eva:models-changed"));
    }
  }
  scope.dismiss = dismiss;
  dialog.addEventListener("cancel", (event) => { event.preventDefault(); cancelReview(); });
  dialog.addEventListener("close", dismiss);
  window.addEventListener("pagehide", dismiss);
  dialog.append(el("div", { class: "dialog-head" },
    el("h2", { id: "model-account-title", class: "dialog-title", text: title }),
    choice ? null : chip(account?.shared ? "Shared provider" : "OpenRouter Free")), body);
  body.append(form);
  show();
  document.body.append(dialog);
  dialog.showModal();
  (removing || example ? cancel : account || choice ? signIn : label).focus();
  if (choice && !example && label.value.trim()) startSignIn();
}
