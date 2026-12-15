// Named accounts for Work. Keep this panel independent of local model discovery.
import {
  addModelConnection, authorizeModelConnection, cancelModelConnection, checkModelConnection,
  completeModelConnection, fetchModelConnections, reconnectModelConnection, removeModelConnection,
} from "./api.js";
import { announce, el } from "./dom.js";
import { chip, mark, notice, panel } from "./components.js";
import { hasModelConnections } from "./model-connections.js";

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
    ? "Choose one OpenRouter key in a .txt file up to 8 KiB. Saving sends only the key to Eva. Use a trusted device and server. HTTPS cannot protect a key on a compromised device or server."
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

export function connectionAccounts() {
  if (visit) return visit.card.el;
  const add = button("Add account", () => editAccount(scope), "btn sm primary");
  add.id = "model-account-add";
  const card = panel("Model connections", { id: "model-accounts", actions: [add] });
  card.el.hidden = true;
  const scope = { card, add, controller: new AbortController() };
  visit = scope;
  refresh(scope);
  return card.el;
}

export function addOpenRouterAccount(label) {
  const scope = visit;
  // Opening a blank form needs no model data. A background refresh can keep
  // the existing rows inert without blocking this separate dialog.
  if (!scope || scope.dismiss || !scope.card.el.isConnected || scope.card.el.hidden || scope.add.hidden) return false;
  editAccount(scope, null, false, label);
  return true;
}

export function refreshConnectionAccounts() {
  if (visit) return refresh(visit);
}

async function refresh(scope, message = "", problem = false, focusId = "") {
  if (visit !== scope) return;
  const { card, add } = scope;
  let nextFocus = add;
  card.el.inert = true;
  card.el.setAttribute("aria-busy", "true");
  try {
    const report = await fetchModelConnections({ signal: scope.controller.signal });
    if (visit !== scope) return;
    card.el.hidden = !hasModelConnections(report);
    if (card.el.hidden) return;
    const accounts = report.model_connections;
    card.countNode.textContent = accounts.length;
    add.hidden = false;
    card.body.replaceChildren(el("p", {
      class: "model-account-intro",
      text: "Add account connects OpenRouter Free. To select a model or another provider, choose Add account or provider above. External providers receive prompts and tool results. Agent subscriptions stay separate.",
    }));
    if (accounts.length) {
      card.body.append(el("p", {
        class: "hint",
        text: "Saved means configured. Check verifies an OpenRouter key or checks the saved settings for another server.",
      }));
    }
    if (message) {
      card.body.append(notice(problem ? "danger" : "info", message));
      announce(message);
    }
    const rows = el("div", { class: "rows" });
    for (const account of accounts) {
      const actions = el("div", { class: "model-account-actions" },
        button("Check", () => check(scope, account)));
      if (account.id === focusId) nextFocus = actions.firstElementChild;
      if (account.managed === true) {
        actions.append(
          button("Reconnect", () => editAccount(scope, account)),
          button("Remove", () => editAccount(scope, account, true), "btn sm quiet"),
        );
      }
      const ready = account.ready === true;
      const details = [account.billing, !account.shared && account.model, !ready && account.detail,
        !account.managed && !account.shared && "Manage this connection in the CLI."].filter(Boolean);
      rows.append(el("div", { class: "row model-account-row", attrs: { role: "group", "aria-label": account.label } },
        mark(ready ? "ok" : "warn"),
        el("div", { class: "row-main" },
          el("div", { class: "model-account-name" },
            el("span", { class: "row-title", text: account.label }),
            chip(ready ? "Saved" : "Needs attention", ready ? "ok" : "warn")),
          el("span", { class: "row-meta", text: details.join(" · ") })),
        actions));
    }
    card.body.append(rows);
    for (const [id, label] of [["omp", "OMP"], ["freehand", "FreeHand"]]) {
      const support = report.connection_support[id];
      if (support && !support.supported) {
        const detail = support.detail || "Unavailable here.";
        card.body.append(el("p", { class: "hint", text: detail.includes(label) ? detail : label + " · " + detail }));
      }
    }
  } catch (err) {
    if (visit !== scope) return;
    card.el.hidden = err?.status === 404;
    card.countNode.textContent = "";
    add.hidden = true;
    card.body.replaceChildren(notice("warn", "Could not refresh model connections.", {
      actions: [button("Try again", () => refresh(scope))],
    }));
  } finally {
    card.el.inert = false;
    card.el.removeAttribute("aria-busy");
    if (visit === scope && message && document.activeElement === document.body) nextFocus.focus();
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

function editAccount(scope, account = null, removing = false, initialLabel = "") {
  if (visit !== scope || scope.dismiss) return;
  const title = removing ? "Remove account" : account ? "Reconnect account" : "Add account";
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
  let pending = "";
  let timer;
  let busy = false;
  let active = true;

  function discardCode() {
    clearTimeout(timer);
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
      if (account || url) {
        form.append(el("strong", { text: label.value }));
      } else {
        form.append(el("label", {}, el("span", { class: "field-label", text: "Account name" }), label));
      }
      if (url) {
        form.append(
          el("a", {
            class: "btn sm", href: url, target: "_blank", rel: "noopener noreferrer",
            text: "Continue to OpenRouter ↗",
            attrs: { "aria-label": "Continue to OpenRouter in a new tab" },
          }),
          el("p", { text: "Approve access there, then paste the single-use code here within 10 minutes." }),
        );
      } else {
        form.append(signIn);
      }
      form.append(el("label", {},
        el("span", { class: "field-label", text: url ? "Authorization code" : "Or paste an OpenRouter API key" }),
        secret));
      if (!url) form.append(keyFile.control);
      submit.textContent = url ? "Complete sign-in" : account ? "Reconnect" : "Add account";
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
      const response = await authorizeModelConnection(account ? { id: account.id } : { label: label.value.trim() });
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

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (!active || busy) return;
    const id = pending;
    pending = "";
    clearTimeout(timer);
    let value = secret.value.trim();
    secret.value = "";
    if (id && (!value || value.length > 2048 || /[:?#&\s]/.test(value))) {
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
      if (removing) result = await removeModelConnection(account.id);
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
  });
  scope.dismiss = dismiss;
  dialog.addEventListener("cancel", (event) => { event.preventDefault(); dismiss(); });
  dialog.addEventListener("close", dismiss);
  window.addEventListener("pagehide", dismiss);
  dialog.append(el("div", { class: "dialog-head" },
    el("h2", { id: "model-account-title", class: "dialog-title", text: title }), chip("OpenRouter Free")), body);
  body.append(form);
  show();
  document.body.append(dialog);
  dialog.showModal();
  (removing ? cancel : account ? signIn : label).focus();
}
