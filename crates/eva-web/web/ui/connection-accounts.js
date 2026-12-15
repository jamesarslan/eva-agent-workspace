// Named accounts for Work. Keep this panel independent of local model discovery.
import {
  addModelConnection, authorizeModelConnection, cancelModelConnection, checkModelConnection,
  completeModelConnection, fetchModelConnections, reconnectModelConnection, removeModelConnection,
  setModelRouterDefault, deleteModelRouterProvider,
} from "./api.js";
import { announce, el } from "./dom.js";
import { chip, mark, notice, panel, stepWizardDialog } from "./components.js";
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
  refresh(scope);
  return card.el;
}

export function addOpenRouterAccount(label, choice = null) {
  const scope = visit;
  // Opening a blank form needs no model data. A background refresh can keep
  // the existing rows inert without blocking this separate dialog.
  if (!scope || scope.dismiss || !scope.card.el.isConnected || scope.card.el.hidden || scope.add.hidden) return false;
  editAccount(scope, null, false, label, null, choice);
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

function showRoutes(scope) {
  const { card, add, router, report, message, problem, focusId } = scope;
  const accounts = report.model_connections;
  const routes = Array.isArray(router?.routes) ? router.routes : [];
  card.countNode.textContent = accounts.length || "";
  add.hidden = false;
  card.body.replaceChildren(el("p", { class: "model-account-intro", text: accounts.length
    ? "Defaults apply to new chats. Existing chats keep their account."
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
  for (const account of accounts) {
    const route = routes.find(r => r.connection_id === account.id && ["shared_provider", "api_connection"].includes(r.kind));
    const selected = route && router?.active_default
      ? route.kind === router.active_default.kind && route.id === router.active_default.id
      : route ? route.active || route.is_default : account.preferred;
    const probe = button("Check", () => check(scope, account), "btn sm quiet");
    probe.title = account.provider === "OpenRouter"
      ? "Ask OpenRouter to verify the saved key."
      : "Check the saved settings. Send a message to test the model.";
    probe.setAttribute("aria-description", probe.title);
    const actions = el("div", { class: "model-account-actions" }, probe);
    if (account.id === focusId) focus = actions.firstElementChild;
    const ready = account.ready === true;
    if (route && !selected && ready && route.can_set_default === true) {
      actions.append(button("Make default", () => reviewDefault(scope, route, account)));
    }
    if (account.managed === true) actions.append(button("Reconnect", () => editAccount(scope, account)));
    if (account.managed === true || (account.shared && route?.kind === "shared_provider")) {
      actions.append(button("Remove", () => editAccount(scope, account, true, "", route), "btn sm quiet"));
    }
    const names = { harness: "Eva Native", omp: "OMP", pi: "Pi" };
    const chats = (account.chat_agents || []).map(k => names[k]).filter(Boolean);
    const details = [account.billing, !account.shared && account.model,
      account.reasoning_effort && account.reasoning_effort !== "auto" && account.reasoning_effort + " effort",
      !ready && account.detail, !account.managed && !account.shared && "Manage this connection in the CLI."].filter(Boolean);
    rows.append(el("div", { class: "row model-account-row" + (selected ? " is-default" : ""),
      attrs: { role: "group", "aria-label": account.label } },
      mark(ready ? selected ? "ok" : "idle" : "warn"),
      el("div", { class: "row-main" },
        el("div", { class: "model-account-name" },
          el("span", { class: "row-title", text: account.label }),
          selected ? chip("Default", "accent") : null,
          !ready ? chip("Needs attention", "warn") : !selected ? chip("Saved") : null),
        el("span", { class: "row-meta", text: details.join(" · ") }),
        chats.length ? el("span", { class: "row-meta account-agents", text: "Chat with " + chats.join(", ") }) : null),
      actions));
  }
  card.body.append(rows);
  return focus;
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
    : account.provider === "OpenAI-compatible"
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

function editAccount(scope, account = null, removing = false, initialLabel = "", route = null, choice = null) {
  if (visit !== scope || scope.dismiss) return;
  const title = removing ? "Remove account" : choice ? "Connect OpenRouter" : account ? "Reconnect account" : "Add account";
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
  const cancel = button("Cancel", dismiss);
  const submit = el("button", { class: "btn primary sm", type: "submit" });
  const signIn = button("Sign in with OpenRouter", startSignIn);
  const keyFile = openRouterKeyFile(secret, "model-account-key-file");
  let approval;
  let pending = "";
  let timer;
  let busy = false;
  let active = true;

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

  function setBusy(value) {
    busy = value;
    signIn.disabled = submit.disabled = label.disabled = busy;
    keyFile.setBusy(busy);
    form.setAttribute("aria-busy", String(busy));
  }

  function show(url = "") {
    status.textContent = "";
    secret.value = "";
    cancel.textContent = "Cancel";
    keyFile.clear();
    setBusy(false);
    form.replaceChildren();
    if (removing) {
      form.append(el("p", { text: "Remove “" + account.label + "” from Eva? Sessions and projects using this account will need attention." }));
      submit.textContent = "Remove";
      submit.className = "btn danger sm";
    } else {
      if (choice) {
        const { model, reasoning_effort: effort, set_default: prefer } = choice;
        const free = model === "openrouter/free" || model.endsWith(":free");
        form.append(
          el("div", { class: "account-review" },
            el("strong", { text: label.value }),
            el("span", { text: model }),
            el("span", { text: (effort === "auto" ? "Automatic" : effort) + " effort · " +
              (prefer ? "Default for compatible agents" : "Use when selected") }),
            el("span", { text: free ? "Free model. Availability may vary." : "May use OpenRouter credits." })));
      } else if (account || url) {
        form.append(el("strong", { text: label.value }));
      } else {
        form.append(el("label", {}, el("span", { class: "field-label", text: "Account name" }), label));
      }
      if (url) {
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
    if (!active || busy) return;
    if (choice && !pending) return startSignIn();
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
    cancel.textContent = "Close";
    submit.textContent = removing ? "Removing…" : "Saving…";
    try {
      let result;
      if (removing && account.shared) {
        if (route?.connection_id !== account.id || route.kind !== "shared_provider") throw new Error("Missing provider");
        result = await deleteModelRouterProvider(route.id);
      }
      else if (removing) result = await removeModelConnection(account.id);
      else if (id) result = await completeModelConnection(id, value);
      else if (account) result = await reconnectModelConnection(account.id, value);
      else result = await addModelConnection(label.value.trim(), value);
      if (!result) throw new Error("Unconfirmed change");
      dismiss();
      const message = removing ? "Account removed." : account ? "Account reconnected." : "Account added.";
      await refresh(scope, message, false, removing ? "" : result.id || account?.id);
      if (typeof window !== "undefined" && typeof CustomEvent === "function") {
        window.dispatchEvent(new CustomEvent("eva:models-changed"));
      }
    } catch (err) {
      if (active) {
        show();
        status.textContent = id ? "Sign-in failed. Start again to get a fresh code." : accountProblem(err);
        (removing ? cancel : id ? signIn : secret).focus();
      }
      refresh(scope);
    }
  }
  scope.dismiss = dismiss;
  dialog.addEventListener("cancel", (event) => { event.preventDefault(); dismiss(); });
  dialog.addEventListener("close", dismiss);
  window.addEventListener("pagehide", dismiss);
  dialog.append(el("div", { class: "dialog-head" },
    el("h2", { id: "model-account-title", class: "dialog-title", text: title }),
    choice ? null : chip(account?.shared ? "Shared provider" : "OpenRouter Free")), body);
  body.append(form);
  show();
  document.body.append(dialog);
  dialog.showModal();
  (removing ? cancel : account || choice ? signIn : label).focus();
  if (choice && label.value.trim()) startSignIn();
}
