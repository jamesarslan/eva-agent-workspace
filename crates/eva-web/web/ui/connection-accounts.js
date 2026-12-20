// Named accounts for Work. Keep this panel independent of local model discovery.
import {
  addModelConnection, addOpenRouterExample, authorizeModelConnection, cancelModelConnection, checkModelConnection,
  completeModelConnection, fetchModelConnections, reconnectModelConnection, removeModelConnection,
  addAccountModel, setModelRouterDefault, deleteModelRouterProvider, updateModelRouterProvider,
} from "./api.js";
import { announce, el } from "./dom.js";
import { chip, customSelect, mark, notice, panel, stepWizardDialog } from "./components.js";
import { openRouterPicker } from "./openrouter-models.js";
import { guardSavedText } from "./secrets.js";
import { openRouterApproval, validApprovalCode } from "./openrouter-browser.js";
import { hasModelConnections } from "./model-connections.js";
import { syncAgentDefaults } from "./agent-profiles.js";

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

export function effortOptions(deepSeek, grok) {
  return [
    { value: "auto", label: "Auto" },
    { value: "low", label: "Low" },
    ...(!deepSeek ? [{ value: "medium", label: "Medium" }] : []),
    { value: "high", label: "High" },
    ...(!deepSeek ? [{ value: "xhigh", label: "XHigh" }] : []),
    ...(!grok ? [{ value: "max", label: "Max" }] : []),
  ];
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
function accountProblem(err) {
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
  const add = button("OpenRouter Free", () => editAccount(scope), "btn sm quiet");
  add.id = "model-account-add";
  add.title = "Add a separate OpenRouter Free account";
  const card = panel("Model connections", { id: "model-accounts", actions: [add] });
  card.el.querySelector(".panel-title").replaceChildren(
    el("span", { class: "models-wide", text: "Model connections" }),
    el("span", { class: "models-narrow", text: "API & local" }));
  card.el.hidden = true;
  const scope = { card, add, router, seq: 0, controller: new AbortController() };
  visit = scope;
  scope.initial = refresh(scope);
  return card.el;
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
  if (preview ? !choice : scope.card.el.hidden || scope.add.hidden) return false;
  editAccount(scope, null, false, label, null, choice, onBack);
  return true;
}

export function refreshConnectionAccounts() {
  if (visit) return refresh(visit);
}

async function refresh(scope, message = "", problem = false, focusId = "") {
  if (visit !== scope) return;
  const { card, add } = scope;
  let nextFocus = add;
  const seq = ++scope.seq;
  card.el.inert = true;
  card.el.setAttribute("aria-busy", "true");
  try {
    const report = await fetchModelConnections({ signal: scope.controller.signal });
    if (visit !== scope || seq !== scope.seq) return;
    scope.preview = report?.sign_in_preview === true;
    card.el.hidden = !hasModelConnections(report);
    if (card.el.hidden) return;
    if (scope.report) syncAgentDefaults(report);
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
    add.hidden = true;
    card.body.replaceChildren(notice("warn", "Could not refresh model connections.", {
      actions: [button("Try again", () => refresh(scope))],
    }));
  } finally {
    if (visit !== scope || seq !== scope.seq) return;
    card.el.inert = false;
    card.el.removeAttribute("aria-busy");
    if (visit === scope && message && document.activeElement === document.body) nextFocus.focus();
  }
}

function accountCategoryChip(account, route, parent) {
  if (parent || account.label === account.provider) return null;
  if (account.managed === true) return chip("Free only");
  const cat = String(account.category || route?.category || "").toLowerCase();
  const prov = String(account.provider || route?.provider || "");
  if (cat === "local" || account.keyless) return chip("Local");
  if (cat === "federated_api" || prov === "OpenRouter") {
    return chip(prov === "OpenRouter" ? "OpenRouter" : "Federated", "accent");
  }
  if (cat === "cloud") return chip(account.category_label || route?.category_label || "Cloud", "ok");
  if (cat === "subscription") return chip("Subscription", "ok");
  return account.shared ? chip(prov || "API") : null;
}

function showRoutes(scope) {
  const { card, add, router, report, message, problem, focusId } = scope;
  const accounts = report.model_connections;
  const routes = Array.isArray(router?.routes) ? router.routes : [];
  card.countNode.textContent = accounts.length || "";
  add.hidden = scope.preview;
  card.body.replaceChildren(el("p", { class: "model-account-intro", text: accounts.length
    ? ""
    : "Add an API account or local server to use with Eva Native, OMP or Pi." }));
  if (message) {
    card.body.append(notice(problem ? "danger" : "info", message));
    if (scope.announced !== scope.seq) {
      announce(message);
      scope.announced = scope.seq;
    }
  }
  let focus = add;
  const rows = el("div", { class: "rows" });
  // Keep the source and its models together even when new entries arrive first.
  // Only an explicit account ID indicates shared credentials or billing.
  const grouped = new Map(accounts.map(row => [row.id, []]));
  const roots = [];
  for (const row of accounts) {
    const group = row.shared && row.account_id && grouped.get("shared:" + row.account_id);
    if (group) group.push(row);
    else roots.push(row);
  }
  for (const account of roots.flatMap(row => [row, ...grouped.get(row.id)])) {
    const route = routes.find(r => r.connection_id === account.id && ["shared_provider", "api_connection"].includes(r.kind));
    const parent = account.shared && (account.account_id || route?.account_id);
    const source = account.account_label || route?.account_label;
    const selected = route && router?.active_default
      ? route.kind === router.active_default.kind && route.id === router.active_default.id
      : route ? route.active || route.is_default : account.preferred;
    const probe = button("Check", () => check(scope, account), "btn sm quiet");
    probe.title = account.provider === "OpenRouter"
      ? "Ask OpenRouter to verify the saved key."
      : "Check the saved settings. Send a message to test the model.";
    probe.setAttribute("aria-description", probe.title);
    const actions = el("div", { class: "model-account-actions" }, account.example || parent ? null : probe);
    const ready = account.ready === true;
    const isTopShared = ready && !parent && !account.managed && account.shared &&
      route?.kind === "shared_provider" && account.id === "shared:" + route.id;
    if (isTopShared && route.can_change_model !== false) {
      const edit = button("Change model", () => changeModel(scope, route, account));
      edit.setAttribute("data-change-model", account.id);
      actions.append(edit);
    }
    if (isTopShared && route.can_add_model === true) {
      const create = button("Add model", () => addModel(scope, route, account));
      create.setAttribute("data-add-model", account.id);
      actions.append(create);
    }
    if (route && !selected && ready && route.can_set_default === true) {
      actions.append(button("Make default", () => reviewDefault(scope, route, account)));
    }
    if (!parent && account.managed === true) actions.append(button("Reconnect", () => editAccount(scope, account)));
    if (account.managed === true || (account.shared && route?.kind === "shared_provider")) {
      actions.append(button(parent ? "Remove model" : "Remove",
        () => editAccount(scope, account, true, "", route), "btn sm quiet"));
    }
    if (actions.childElementCount > 2) {
      const addModelButton = actions.querySelector("[data-add-model]");
      const manage = el("summary", { class: "btn sm quiet", text: "Manage",
        attrs: { "aria-label": "Manage " + account.label } });
      const secondary = el("div", { class: "model-account-more" }, [...actions.children]);
      actions.append(el("details", { class: "model-account-manage" }, manage, secondary));
      if (addModelButton) actions.prepend(addModelButton);
    }
    const names = { harness: "Eva Native", omp: "OMP", pi: "Pi" };
    const chats = (account.chat_agents || []).map(k => names[k]).filter(Boolean);
    const effectiveModel = account.model || route?.raw_model || "";
    const isFreeShared = isTopShared && route.provider === "OpenRouter" &&
      (typeof account.free_only === "boolean" ? account.free_only : freeRouterModel(effectiveModel));
    const details = [parent && source && "Via " + source, account.billing, effectiveModel && !account.billing?.includes(effectiveModel) && effectiveModel,
      account.reasoning_effort && account.reasoning_effort !== "auto" && account.reasoning_effort + " effort",
      isFreeShared && "Free model selected · Use Change model to pick any OpenRouter model",
      !ready && account.detail, !account.managed && !account.shared && "Manage this connection in the CLI."].filter(Boolean);
    const catChip = accountCategoryChip(account, route, parent);
    const row = el("div", { class: "row model-account-row" + (selected ? " is-default" : ""), tabIndex: -1,
      attrs: { role: "group", "aria-label": account.label } },
      mark(ready ? "ok" : "warn"),
      el("div", { class: "row-main" },
        el("div", { class: "model-account-name" },
          el("span", { class: "row-title", text: account.label }),
          !parent && account.example ? chip("Example") : null,
          selected ? chip("Default", "accent") : null,
          catChip,
          !ready ? chip("Needs attention", "warn") : null),
        el("span", { class: "row-meta", text: details.join(" · ") }),
        !parent && chats.length ? el("span", { class: "row-meta account-agents", text: "Chat with " + chats.join(", ") }) : null),
      actions);
    if (parent) row.setAttribute("data-model-account", parent);
    rows.append(row);
    if (account.id === focusId) focus = actions.querySelector("summary, button") || row;
  }
  card.body.append(rows);
  return focus;
}

// Switch a saved shared account's primary model & reasoning effort without
// re-authenticating or touching the stored vault key.
function changeModel(scope, route, account) {
  if (visit !== scope || scope.dismiss || scope.card.el.inert) return;
  const deepSeek = route.provider === "DeepSeek";
  const router = route.provider === "OpenRouter";
  const grok = route.provider === "xAI";
  const currentModel = String(route.raw_model || account.model || "").trim();
  const currentEffort = String(route.reasoning_effort || account.reasoning_effort || "auto").trim().toLowerCase() || "auto";
  const wasFree = router && freeRouterModel(currentModel);
  const effort = router || grok || deepSeek || route.provider === "OpenAI-compatible"
    ? customSelect({
      id: "account-change-effort", ariaLabel: "Reasoning effort", value: currentEffort,
      options: effortOptions(deepSeek, grok), dropUp: true,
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
function addModel(scope, route, account) {
  if (visit !== scope || scope.dismiss || scope.card.el.inert) return;
  const deepSeek = route.provider === "DeepSeek";
  const router = route.provider === "OpenRouter";
  const free = router && (typeof account.free_only === "boolean"
    ? account.free_only
    : freeRouterModel(account.model || route.raw_model));
  const freeHint = "Use openrouter/free or a model ID ending in :free.";
  const grok = route.provider === "xAI";
  const effort = router || grok || deepSeek || route.provider === "OpenAI-compatible"
    ? customSelect({
      id: "account-model-effort", ariaLabel: "Reasoning effort", value: "auto",
      options: effortOptions(deepSeek, grok), dropUp: true,
    }) : null;
  const model = deepSeek ? customSelect({
    id: "account-model-id", ariaLabel: "Model", options: deepSeekModels,
    value: deepSeekModels.find(item => item.value !== route.raw_model)?.value,
  }) : el("input", {
    id: "account-model-id", type: "text", required: true,
    placeholder: free ? "provider/model:free" : router ? "provider/model or OpenRouter link" : "Exact model ID",
    attrs: { spellcheck: "false", autocapitalize: "none", autocorrect: "off" },
  });
  const label = el("input", {
    id: "account-model-label", type: "text", required: true, maxLength: 48, placeholder: "e.g. Studio fast",
  });
  const guard = guardSavedText(label, ...(deepSeek ? [] : [model]));
  const catalog = router ? openRouterPicker({
    input: model, browse: !free, example: scope.preview, select: (_, value) => { if (value) effort.setValue(value); },
  }) : null;
  const status = el("p", { class: "field-error", attrs: { role: "alert" } });
  const cancel = button("Cancel", dismiss, "btn quiet");
  const save = el("button", {
    id: "account-model-save", type: "submit", class: "btn primary", text: "Save model",
    attrs: { form: "account-model-form" },
  });
  const field = (name, id, control) => el("div", { class: "field" },
    el("label", { text: name, attrs: { for: id } }), control);
  const form = el("form", { id: "account-model-form", class: "model-account-form", attrs: { autocomplete: "off" } },
    el("p", {}, el("strong", { text: account.label }), " · " + route.provider,
      el("br"), scope.preview ? "Preview only. No sign-in, provider request or charge."
        : free ? "Free models only. This account’s limits still apply."
        : account.keyless ? "Uses the same local server. Defaults stay as they are."
        : "Uses this account’s billing and limits. Defaults stay as they are."),
    field(free ? "Free model ID" : router ? "Model ID or page link" : deepSeek ? "Model" : "Model ID", "account-model-id", model),
    catalog?.control,
    field("Name in Chat and Work", "account-model-label", label),
    effort ? field("Reasoning effort", "account-model-effort", effort) : null,
    guard.warning, status);
  const dialog = el("dialog", { id: "account-model-dialog", class: "dialog model-account-dialog",
    attrs: { "aria-labelledby": "account-model-title" } },
    el("div", { class: "dialog-head" }, el("h2", { id: "account-model-title", class: "dialog-title", text: "Add model" })),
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
    if (save.disabled || visit !== scope || scope.dismiss !== dismiss || !guard.valid()) return;
    if (catalog && !catalog.parse()) return model.reportValidity();
    const body = {
      label: label.value.trim(), model: deepSeek ? model.getValue() : model.value.trim(),
      reasoning_effort: effort?.getValue() || "auto",
    };
    if (!body.label || !body.model) {
      status.textContent = "Enter a model and a short name.";
      return (body.model ? label : model).focus();
    }
    if (free && !freeRouterModel(body.model)) {
      status.textContent = freeHint;
      return model.focus();
    }
    status.textContent = "";
    save.disabled = form.inert = true;
    cancel.textContent = "Close";
    save.textContent = "Saving…";
    try {
      const result = await addAccountModel(route.id, body);
      if (!result?.ok || !result.id || result.account_id !== route.id) throw new Error("Unconfirmed model");
      dismiss();
      await refresh(scope, "Model saved under “" + account.label + "”. Defaults unchanged.", false, "shared:" + result.id);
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
      save.textContent = "Save model";
      status.textContent = err?.code === "duplicate_label" ? "This name is taken. Choose another."
        : err?.code === "duplicate_model" ? "This model and effort are already saved on this account."
        : "Could not save this model. Check the name and model ID.";
      (err?.code === "duplicate_label" ? label : deepSeek ? model.querySelector("button") : model).focus();
    }
  });
  scope.dismiss = dismiss;
  window.addEventListener("pagehide", dismiss);
  dialog.addEventListener("close", dismiss);
  document.body.append(dialog);
  dialog.showModal();
  (deepSeek ? model.querySelector("button") : model).focus();
}

function reviewDefault(scope, route, account) {
  if (visit !== scope || scope.dismiss) return;
  const active = scope.router?.active_default;
  const current = active?.kind === "vendor_profile" ? active :
    !active && scope.report?.vendor_profiles?.find(r => r.preferred);
  if (!current) return preferAccount(scope, route, "");
  const handle = stepWizardDialog({
    id: "shared-default-confirm", title: "Replace the preferred sign-in?",
    onClose: () => { scope.dismiss = null; },
    steps: [{
      title: "Review default", nextLabel: "Use " + account.label,
      render: () => el("div", { class: "wizard-step-body" },
        el("p", { text: account.label + " will become the default for compatible agents. " +
          current.label + " will stay saved but will no longer be preferred." }),
        el("p", { text: "Chat uses this model with Eva Native, OMP and Pi. FreeHand can use it in Work only. Existing chats and saved project choices stay in place." }),
        el("p", { text: "To change just one agent, use Agents & Defaults. API usage may cost money." })),
      onNext: ({ close }) => { close(); preferAccount(scope, route, current.id); return false; },
    }],
  });
  scope.dismiss = handle.close;
}

async function preferAccount(scope, route, expected) {
  if (visit !== scope || scope.card.el.inert) return;
  scope.card.el.inert = true;
  try {
    await setModelRouterDefault({ kind: route.kind, id: route.id, expected_preferred: expected });
    if (visit !== scope) return;
    await refresh(scope, "Default changed for new sessions.", false, route.connection_id);
    window.dispatchEvent(new CustomEvent("eva:models-changed"));
  } catch (err) {
    if (visit === scope) {
      await refresh(scope, err?.status === 409
        ? "The preferred sign-in changed. Review it before trying again."
        : "Could not change the default. Check the connection.", true);
      if (err?.status === 409) window.dispatchEvent(new CustomEvent("eva:models-changed"));
    }
  }
}

async function check(scope, account) {
  scope.card.el.inert = true;
  announce("Checking " + account.label);
  let ok = false;
  let problem = "";
  try {
    const result = await checkModelConnection(account.id);
    ok = result?.ok === true;
  } catch (err) {
    if (err?.status === 402 || err?.status === 429 || err?.code === "provider_forbidden" || err?.status >= 500) {
      problem = accountProblem(err);
    }
  }
  const message = ok ? account.keyless
    ? "A local server is configured without a key. Send a message to test it."
    : account.provider !== "OpenRouter"
    ? "The saved key is available. The model server is checked when you send a message."
    : "OpenRouter accepted this API key." : account.managed || account.shared
    ? "Check failed. Reconnect this account or try again."
    : "Check failed. Review this connection in the CLI.";
  await refresh(scope, account.label + " · " + (problem || message), !ok, account.id);
}

// Accept only the provider's code flow. The daemon owns the PKCE verifier.
function providerLink(value) {
  const url = new URL(value);
  if (url.protocol !== "https:" || url.host !== "openrouter.ai" || url.pathname !== "/auth" ||
      url.username || url.password ||
      url.hash || [...url.searchParams].length !== 2 ||
      url.searchParams.get("code_challenge_method") !== "S256" ||
      !/^[a-zA-Z0-9_-]{43}$/.test(url.searchParams.get("code_challenge") || "")) {
    throw new Error("Invalid sign-in link");
  }
  return url.href;
}

function editAccount(scope, account = null, removing = false, initialLabel = "", route = null, choice = null, onBack = null) {
  if (visit !== scope || scope.dismiss) return;
  const example = scope.preview && Boolean(choice);
  const child = removing && account.shared && (account.account_id || route?.account_id);
  const attached = removing && account.shared && scope.report.model_connections.some(r => r.account_id === route?.id);
  const title = child ? "Remove model" : example ? "OpenRouter example" : removing ? "Remove account" : choice ? "Connect OpenRouter" : account ? "Reconnect account" : "Add account";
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
      if (attached) {
        cancel.textContent = "Close";
        form.append(el("p", { text: "Remove the models saved under “" + account.label + "” before removing this account." }),
          el("div", { class: "model-account-actions" }, cancel));
        return;
      }
      const source = account.account_label || route?.account_label;
      form.append(el("p", { text: child
        ? "Remove “" + account.label + "” from Eva? " + (source || "The account") +
          " and its other models stay saved. Sessions using this model may need another choice."
        : "Remove “" + account.label + "” from Eva? Sessions and projects using this account will need attention." }));
      submit.textContent = child ? "Remove model" : "Remove";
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
        submit.textContent = account ? "Reconnect" : "Add account";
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
    if (!active || busy || attached) return;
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
        result = await deleteModelRouterProvider(route.id);
      }
      else if (removing) result = await removeModelConnection(account.id);
      else if (id) result = await completeModelConnection(id, value);
      else if (account) result = await reconnectModelConnection(account.id, value);
      else result = await addModelConnection(label.value.trim(), value);
      if (!result) throw new Error("Unconfirmed change");
      dismiss();
      const message = result.defaults_changed ? "Account added. Defaults changed during sign-in, so we kept the newer choices."
        : child ? "Model removed. The account is still saved." : example ? "Example added to this preview."
        : removing ? "Account removed." : account ? "Account reconnected." : "Account added.";
      await refresh(scope, message, false, child ? "shared:" + child : removing ? "" : result.id || account?.id);
      if (typeof window !== "undefined" && typeof CustomEvent === "function") {
        window.dispatchEvent(new CustomEvent("eva:models-changed"));
      }
    } catch (err) {
      if (active) {
        show();
        status.textContent = example ? (err?.status === 409
          ? "This example name is taken. Cancel to choose another." : "Could not add this example. Cancel to check the name and model ID.")
          : id ? "Sign-in failed. Start again to get a fresh code." : accountProblem(err);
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
    choice || child ? null : chip(account?.shared ? "Shared provider" : "OpenRouter Free")), body);
  body.append(form);
  show();
  document.body.append(dialog);
  dialog.showModal();
  (removing || example ? cancel : account || choice ? signIn : label).focus();
  if (choice && !example && label.value.trim()) startSignIn();
}
