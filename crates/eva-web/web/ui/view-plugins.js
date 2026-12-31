// Plugins and Starter kits view: grouped plugins with search, and starter kits with folded skills.

import { videoAbility } from "./video-watch.js";
import { pluginSetupButton } from "./plugin-start.js";
import { desktopEntry, desktopRow } from "./plugin-desktop.js";
import { browserControls, browserState } from "./plugin-browser.js";
import { MY_CHROME, myChromeBody } from "./plugin-my-chrome.js";
import { accountHub } from "./account-hub.js";
import { appsChanged, connectBox } from "./plugin-connect.js";
import { appHref, yourPlugins } from "./plugin-rows.js";
import { appPage, leaveAppPage, noSuchApp } from "./app-page.js";
import { reviewProjects } from "./plugin-sharing.js";
import { missingLauncher } from "./chat-plugins.js";
import { checkGithubLogin, checkNotionLogin, currentSessionRevision, trialPage } from "./api.js";
import { clear, el } from "./dom.js";
import { guardSavedText } from "./secrets.js";
import { chip, commandBox, empty, icon, mark, notice, panel, skeleton } from "./components.js";
import {
  adapterActions, configNotice, launcherIssue, launcherNotice, offerAdapter, pluginCategory, pluginGroups, pluginSetupGuide,
} from "./plugin-setup.js";

function pluginStateInfo(plugin) {
  const accounts = plugin.accounts || [];
  // An app nobody connected yet can start with a sign-in, which needs no program.
  const missing = accounts.length ? accounts.map(a => missingLauncher(plugin, a)).find(Boolean)
    : !plugin.sign_in && plugin.setup?.missing_launcher;
  if (missing) {
    return { label: launcherIssue(missing), chipKind: "warn", markState: "warn" };
  }
  if (plugin.added && plugin.key_state === "unknown") {
    return { label: "Key unverified", chipKind: "warn", markState: "warn" };
  }
  if (plugin.added && plugin.needs_key) {
    return { label: plugin.preview ? "Offline example" : accounts.length && accounts.every(a => a.signed_in) ? "Needs a sign-in" : "Needs a key", chipKind: "warn", markState: "warn" };
  }
  if (plugin.added) {
    return { label: "Added", chipKind: "ok", markState: "ok" };
  }
  return { label: "Not added", chipKind: "", markState: "idle" };
}

function pluginCommandSentence(plugin) {
  const name = plugin.label || plugin.id || "this plugin";
  if (plugin.id === MY_CHROME) {
    return "Run this in your terminal to add My Chrome. Then come back here to share it. The command line cannot turn sharing on.";
  }
  if (plugin.added && plugin.needs_key) {
    return "Run this in your terminal to finish setting up " + name + " and store its key.";
  }
  if (plugin.added) {
    return "Run this in your terminal to connect another " + name + " account to Eva.";
  }
  return "Run this in your terminal to connect " + name + " to Eva.";
}

export function pluginAccountId(plugin) {
  if (!plugin || typeof plugin !== "object") return "";
  if (typeof plugin.account_id === "string" && plugin.account_id.trim()) {
    return plugin.account_id.trim();
  }
  if (Array.isArray(plugin.accounts) && plugin.accounts.length) {
    const ready = plugin.accounts.find(
      (a) => a && a.ready && typeof a.id === "string" && a.id.trim(),
    );
    const first =
      ready || plugin.accounts.find((a) => a && typeof a.id === "string" && a.id.trim());
    if (first) return first.id.trim();
  }
  if (typeof plugin.account === "string" && plugin.account.trim()) {
    return plugin.account.trim();
  }
  if (typeof plugin.id === "string" && plugin.id.trim()) {
    return plugin.id.trim();
  }
  return "";
}

export function pluginAccountsList(plugin) {
  if (!plugin || typeof plugin !== "object") return [];
  if (Array.isArray(plugin.accounts) && plugin.accounts.length) {
    return plugin.accounts.filter((a) => a && typeof a.id === "string" && a.id.trim());
  }
  if (plugin.added) {
    const id = pluginAccountId(plugin);
    if (id) {
      return [
        {
          id,
          label: plugin.label || id,
          name: plugin.id || id,
          ready: !plugin.needs_key,
          needs_key: Boolean(plugin.needs_key),
          key_state: plugin.key_state || (plugin.needs_key ? "needed" : "ready"),
          read_only: false,
          allowed_tools: [],
          fields: {},
          enabled_harnesses: [],
          enabled_projects: [],
          _synthetic: true,
        },
      ];
    }
  }
  return [];
}

function defaultAccountForm(plugin, existingAccount, labels) {
  const fields = {};
  const secrets = {};
  const catalogFields = !plugin.preview && Array.isArray(plugin.fields) ? plugin.fields : [];
  for (const f of catalogFields) {
    if (!f || !f.key) continue;
    if (f.secret) {
      secrets[f.key] = "";
    } else if (existingAccount && existingAccount.fields && existingAccount.fields[f.key] !== undefined) {
      fields[f.key] = String(existingAccount.fields[f.key] || "");
    } else {
      fields[f.key] = typeof f.default === "string" ? f.default : "";
    }
  }
  let label = existingAccount ? String(existingAccount.label || existingAccount.name || "")
    : plugin.id ? plugin.id + "-main" : "default";
  for (let n = 2; !existingAccount && labels.has(label.toLowerCase()); n++) label = plugin.id + "-" + n;
  return { label, fields, secrets };
}

function notionId(raw) {
  if (typeof raw !== "string") return "";
  const id = raw.trim();
  return /^(?:[a-f\d]{32}|[a-f\d]{8}-(?:[a-f\d]{4}-){3}[a-f\d]{12})$/i.test(id)
    ? id.replaceAll("-", "").toLowerCase() : "";
}

function notionPageLink(value) {
  try {
    const link = new URL(value);
    if (link.protocol !== "https:" || link.username || link.password || link.port ||
        !/(^|\.)notion\.(so|site)$/i.test(link.hostname)) return "";
    const slug = link.pathname.split("/").filter(Boolean).at(-1) || "";
    return notionId(slug) || notionId(slug.match(/-([a-f\d]{32})$/i)?.[1] || "");
  } catch { return ""; }
}

function fillInput(input, text) {
  input.value = text;
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

// The CLI can contact its provider. Never do this during page load and
// never replace a workspace or identity that changed while the check ran.
function cliLoginControl(input, saving, notion) {
  const provider = notion ? "Notion" : "GitHub";
  const message = el("small", { class: "hint", attrs: { role: "status" } });
  const button = el("button", {
    class: "btn sm", type: "button", text: "Check " + provider + " sign-in",
    disabled: Boolean(saving), attrs: { ["data-check-" + provider.toLowerCase() + "-login"]: "" },
    on: { click: async () => {
      const session = currentSessionRevision();
      const connection = notion ? input.form?.querySelector('[id$="-f-connection_id"]') : null;
      const workspace = input.value.trim();
      const previous = connection?.value.trim();
      if (notion && (!connection || (workspace && !notionId(workspace)))) {
        message.textContent = "Enter a workspace ID or leave it blank to check the default.";
        return;
      }
      button.disabled = true;
      message.textContent = "Checking " + provider + " on the computer running Eva…";
      try {
        const result = await (notion ? checkNotionLogin(workspace) : checkGithubLogin());
        if (!input.isConnected || session !== currentSessionRevision()) return;
        if (notion) {
          if (!result?.ok || !notionId(result.workspace_id) || !notionId(result.connection_id) ||
              (workspace && notionId(workspace) !== notionId(result.workspace_id))) throw new Error();
          if (workspace !== input.value.trim() || connection.value.trim() !== previous ||
              (previous && notionId(previous) !== notionId(result.connection_id))) {
            message.textContent = "Your entries were kept. Clear the connection ID and check again to use the active sign-in.";
            return;
          }
          fillInput(input, result.workspace_id);
          fillInput(connection, result.connection_id);
          message.textContent = result.workspace_name
            ? "Connected to " + result.workspace_name + "." : "Workspace and connection verified.";
          return;
        }
        const login = result?.login;
        if (!result?.ok || typeof login !== "string" || !/^[a-z0-9-]{1,39}$/i.test(login)) throw new Error();
        if (!input.value.trim()) fillInput(input, login);
        message.textContent = login === input.value.trim()
          ? "Signed in as " + login + "."
          : "Active login is " + login + ". Your entry was kept.";
      } catch {
        message.textContent = trialPage
          ? "No verified sign-in in this trial. Open your regular Eva installation to check your usual account."
          : "Couldn’t verify a login. Sign in with " + (notion ? "ntn login" : "gh auth login") +
            " on the computer running Eva and try again.";
      } finally {
        button.disabled = false;
      }
    } },
  });
  input.addEventListener("input", () => { message.textContent = ""; });
  return el("div", { class: "field" }, input,
    trialPage ? el("small", { class: "hint", text: "This trial uses a separate home folder. Your usual " + provider + " sign-in may be unavailable." }) : null,
    el("div", { class: "plugin-guide-meta" }, button, message));
}

// Opening or closing a form rebuilds the directory. Move keyboard focus
// to the new form or back to the action that opened it.
function focusAccountControl(key, action) {
  const selector = action === "form" ? "account-form" : action;
  const node = document.querySelector('[data-plugin-' + selector + '="' + CSS.escape(key) + '"]');
  const target = action === "form" ? node?.querySelector("input:not(:disabled), select:not(:disabled)") : node;
  target?.focus({ preventScroll: true });
  target?.scrollIntoView({ block: "center" });
}

function buildPluginAccountForm({
  plugin,
  existingAccount = null,
  draft = null,
  saving = false,
  error = "",
  onChangeDraft,
  onSubmit,
  onCancel,
}) {
  const isEdit = Boolean(existingAccount);
  const preview = plugin.preview === true;
  const install = !preview && !isEdit && offerAdapter(plugin);
  const githubCli = plugin.id === "github-cli";
  const notionCli = plugin.id === "notion-cli";
  const fixedScope = (githubCli || notionCli) && isEdit;
  const needsLauncher = Boolean((install || githubCli || notionCli ||
    ["neptune-memory", "firecrawl-local"].includes(plugin.id)) && plugin.setup?.missing_launcher);
  const formKey = isEdit ? "edit:" + existingAccount.id : "add:" + plugin.id;
  const labels = new Set(pluginAccountsList(plugin).filter(a => !a._synthetic)
    .map(a => String(a.label || "").trim().toLowerCase()));
  const state = draft || defaultAccountForm(plugin, existingAccount, labels);
  const catalogFields = !preview && Array.isArray(plugin.fields) ? plugin.fields : [];
  const steps = !preview && !plugin.setup && Array.isArray(plugin.setup_steps) ? plugin.setup_steps.filter(Boolean) : [];
  const prefix = "plugin-form-" + (isEdit ? existingAccount.id : plugin.id);
  let nameGuard;

  const notify = () => {
    if (onChangeDraft) onChangeDraft(formKey, state);
  };

  const form = el("form", {
    class: "plugin-setup-form wrap",
    attrs: {
      "data-plugin-account-form": isEdit ? existingAccount.id : plugin.id,
      novalidate: "",
    },
    on: {
      submit: async (ev) => {
        ev.preventDefault();
        if (saving || !onSubmit || needsLauncher || (nameGuard && !nameGuard.valid())) return;
        const cleanLabel = String(state.label || "").trim();
        if (!isEdit && !cleanLabel) {
          onSubmit(formKey, { _validationError: "Enter an account name first." });
          return;
        }
        // Catch a known conflict before asking the host to download an adapter.
        // The host still checks the current account list when it saves.
        if (!isEdit && labels.has(cleanLabel.toLowerCase())) {
          const label = form.querySelector('input[id$="-label"]');
          label.setCustomValidity("This plugin already has an account with that name. Choose another.");
          label.reportValidity();
          return;
        }
        for (const f of catalogFields) {
          if (!f || !f.key || !f.required) continue;
          if (f.secret) {
            if (!isEdit && !String((state.secrets && state.secrets[f.key]) || "").trim()) {
              onSubmit(formKey, { _validationError: "Enter " + (f.label || f.key) + " before saving." });
              return;
            }
          } else if (!String((state.fields && state.fields[f.key]) || "").trim()) {
            onSubmit(formKey, { _validationError: "Enter " + (f.label || f.key) + " before saving." });
            return;
          }
        }
        if (notionCli && !isEdit && ["workspace_id", "connection_id", "page_id"].some(key => !notionId(state.fields?.[key] || ""))) {
          onSubmit(formKey, { _validationError: "Check your Notion sign-in and enter a valid page ID or paste a Notion page link." });
          return;
        }
        const cleanFields = {};
        for (const [k, v] of Object.entries(preview || fixedScope ? {} : state.fields || {})) {
          // Omitting a saved setting keeps it. Only an explicit edit can clear it.
          if (typeof v === "string" && (v.trim() || state.clearedFields?.has(k))) {
            cleanFields[k] = v.trim();
          }
        }
        const cleanSecrets = {};
        for (const [k, v] of Object.entries(preview ? {} : state.secrets || {})) {
          if (typeof v === "string" && v.trim()) cleanSecrets[k] = v.trim();
        }
        // The managed install is only attached to the visible install action.
        const savedId = await onSubmit(formKey, {
          ...(install ? { install_adapter: true } : {}),
          service: plugin.id,
          accountId: isEdit ? existingAccount.id : "",
          label: cleanLabel || (existingAccount && existingAccount.label) || plugin.id,
          fields: cleanFields,
          secrets: cleanSecrets,
        });
        // A new account opens its page, which says what it may do.
        if (!isEdit && savedId) window.location.hash = appHref(savedId);
      },
    },
  });

  if (isEdit) form.append(el("strong", {
    text: "Edit " + (existingAccount.label || existingAccount.name || plugin.label || "account"),
  }));

  if (fixedScope) form.append(el("p", {
    class: "hint", text: notionCli ? "To change the workspace, connection or page, add another account." :
      "To change the login or repository, add another account.",
  }));
  if (!preview && plugin.id === "github") form.append(el("p", {
    class: "hint", text: "For file questions, give your token read access to Contents on the repositories you choose.",
  }));
  if (!isEdit && steps.length) {
    const ol = el("ol", { class: "plugin-setup-steps" });
    for (const step of steps) {
      ol.append(el("li", { text: String(step) }));
    }
    form.append(ol);
  }

  const grid = el("div", { class: "plugin-setup-grid" });

  if (!isEdit) {
    const labelId = prefix + "-label";
    grid.append(
      el(
        "div",
        { class: "field" },
        el("label", { class: "field-label", attrs: { for: labelId }, text: preview ? "Example name" : "Account name" }),
        el("input", {
          type: "text",
          id: labelId,
          value: state.label || "",
          disabled: Boolean(saving),
          placeholder: "work",
          required: true,
          attrs: { autocomplete: "off", spellcheck: "false", maxlength: preview ? 48 : null },
          on: {
            input: (ev) => {
              ev.target.setCustomValidity("");
              state.label = ev.target.value;
              notify();
            },
          },
        }),
      ),
    );
    if (preview) {
      nameGuard = guardSavedText(grid.querySelector("input"));
      grid.append(nameGuard.warning);
    }
  }

  for (const field of catalogFields) {
    if (!field || !field.key) continue;
    const inputId = prefix + "-f-" + field.key;
    const isSecret = Boolean(field.secret);
    const example = plugin.id === "blender" && field.key === "blender_path" && {
      macos: "/Applications/Blender.app",
      windows: "C:\\Program Files\\Blender Foundation\\Blender 5.3",
      linux: "/usr/bin/blender",
    }[plugin.setup?.host_os];
    const val = isSecret
      ? (state.secrets && state.secrets[field.key]) || ""
      : (state.fields && state.fields[field.key]) || "";

    const inp = el("input", {
      type: isSecret ? "password" : "text",
      id: inputId,
      value: val,
      disabled: Boolean(saving),
      readOnly: fixedScope,
      required: Boolean(!fixedScope && field.required && !(isSecret && isEdit)),
      placeholder:
        isSecret && isEdit
          ? "Leave blank to keep"
          : example || field.placeholder || (typeof field.default === "string" ? field.default : ""),
      attrs: { autocomplete: "off", spellcheck: "false" },
      on: {
        input: (ev) => {
          if (fixedScope) return;
          if (isSecret) {
            state.secrets = { ...(state.secrets || {}), [field.key]: ev.target.value };
          } else {
            state.fields = { ...(state.fields || {}), [field.key]: ev.target.value };
            if (!field.required && existingAccount?.fields?.[field.key]?.trim()) {
              state.clearedFields ??= new Set();
              if (ev.target.value.trim()) state.clearedFields.delete(field.key);
              else state.clearedFields.add(field.key);
            }
          }
          notify();
        },
      },
    });

    let inputControl = inp;
    if (!isEdit && !needsLauncher && ((githubCli && field.key === "login") || (notionCli && field.key === "workspace_id"))) {
      inputControl = cliLoginControl(inp, saving, notionCli);
    }
    if (notionCli && !isEdit) {
      const page = field.key === "page_id";
      if (page) inp.placeholder = "Paste the page link or ID";
      inp.addEventListener("paste", (event) => {
        const pasted = event.clipboardData?.getData("text/plain")?.trim() || "";
        if (!pasted) return;
        event.preventDefault();
        const id = notionId(pasted) || (page && notionPageLink(pasted));
        if (id) fillInput(inp, id);
        else {
          inp.setCustomValidity(page ? "Paste a Notion page link or a page ID." : "Use an ID, or check your sign-in.");
          inp.reportValidity();
        }
      });
      inp.addEventListener("input", () => inp.setCustomValidity(""));
      if (field.key === "connection_id") inp.addEventListener("input", (event) => {
        if (event.isTrusted) {
          const message = form.querySelector(".plugin-guide-meta [role=status]");
          if (message) message.textContent = "";
        }
      });
    }
    if (githubCli && field.key === "repository" && !isEdit) {
      inp.addEventListener("paste", (event) => {
        const match = /^https:\/\/github\.com\/([A-Za-z0-9-]+\/[A-Za-z0-9_.-]+)\/?$/i.exec(
          event.clipboardData?.getData("text/plain")?.trim() || "");
        if (!match) return;
        event.preventDefault();
        fillInput(inp, match[1].replace(/\.git$/, ""));
      });
    }
    if (isSecret) {
      const toggleBtn = el("button", {
        class: "btn sm quiet",
        type: "button",
        text: "Show",
        attrs: { "aria-pressed": "false", "aria-controls": inputId },
        on: {
          click: () => {
            const showing = inp.type === "text";
            inp.type = showing ? "password" : "text";
            toggleBtn.textContent = showing ? "Show" : "Hide";
            toggleBtn.setAttribute("aria-pressed", String(!showing));
          },
        },
      });
      inputControl = el("div", { class: "plugin-secret-row" }, inp, toggleBtn);
    }

    grid.append(
      el(
        "div",
        { class: "field" },
        el(
          "label",
          { class: "field-label", attrs: { for: inputId } },
          field.label || field.key,
          field.required && !(isSecret && isEdit)
            ? el("span", { class: "plugin-req-mark", text: " *" })
            : null,
        ),
        inputControl,
        example ? el("small", { class: "hint" },
          "Optional. Leave blank for documentation or if Eva can find Blender. Example on this host ", el("code", { text: example })) :
          field.help ? el("small", { class: "hint", text: field.help }) : null,
      ),
    );
  }

  form.append(grid);

  if (error) {
    form.append(notice("danger", error));
  }

  form.append(
    el(
      "div",
      { class: "plugin-setup-actions" },
      el("button", {
        class: "btn sm primary",
        type: "submit",
        disabled: Boolean(saving || needsLauncher),
        text: isEdit ? (saving ? "Saving…" : "Save changes")
          : preview ? (saving ? "Saving…" : "Add example")
          : install ? (saving ? "Installing and connecting…" : "Install & connect")
          : saving ? "Saving and connecting…" : "Save & Connect",
        attrs: { "data-plugin-save-account": isEdit ? existingAccount.id : plugin.id },
      }),
      onCancel
        ? el("button", {
            class: "btn sm quiet",
            type: "button",
            disabled: Boolean(saving),
            text: "Cancel",
            on: { click: () => {
              onCancel(formKey);
              if (!isEdit) focusAccountControl(plugin.id, "add-open");
            } },
          })
        : null,
    ),
  );

  if (saving && install && plugin.id === "firecrawl-local") {
    form.append(el("p", { class: "hint", attrs: { role: "status" },
      text: "Building on the Eva host. This can take several minutes. You can keep using Eva in this tab." }));
  }
  return form;
}

function buildPluginsSection({
  category, showCatalog, onRetry,
  plugins, desktopJob,
  transferredPlugins,
  searchQuery,
  expandedPluginIds,
  pluginFormOpenIds = null,
  pluginFormDrafts = {},
  pluginFormSavingKey = "",
  pluginFormErrors = {},
  pluginAccountNotice = "",
  onTogglePlugin,
  onSearchChange,
  onOpenAddAccount,
  onCloseAccountForm,
  onChangeAccountDraft,
  onSubmitAccountForm,
  onInstallAdapter,
}) {
  const wrap = el("div", { class: "plugin-directory" });
  const catalog = el("div", { class: "plugin-catalog", id: "plugin-catalog" });
  const categories = [...new Set(plugins.map(pluginCategory))].sort();
  const examples = plugins.some(p => p.preview === true);
  const select = el("select", {
    id: "plugins-filter", attrs: { "aria-label": "Filter plugins" },
    on: { change: () => onSearchChange(searchQuery) },
  }, el("option", { value: "", text: "All plugins" }),
    transferredPlugins ? el("option", { value: "transfer", text: "From transfer" }) : null,
    el("option", { value: "saved", text: examples ? "Saved examples" : "Connected" }),
    el("option", { value: "new", text: "Available" }),
    el("optgroup", { attrs: { label: "Categories" } }, categories.map(name =>
      el("option", { value: "category:" + name, text: name }))));
  if (category && [...select.options].some(o => o.value === category)) select.value = category;
  const scope = select.value;
  select.title = select.selectedOptions[0].textContent;
  const query = String(searchQuery || "").trim().toLowerCase();
  const list = plugins;
  const results = !query ? list : list.filter(p => {
    const words = pluginAccountsList(p).flatMap(a => [
      a.label, a.name, a.id, ...(a.allowed_tools || []),
    ]);
    return [p.label, p.id, p.summary, p.category, pluginCategory(p), ...words]
      .filter(Boolean).join(" ").toLowerCase().includes(query);
  });
  const filtered = !scope ? results : results.filter(p => {
    if (scope === "transfer") return transferredPlugins?.ids.includes(p.id);
    const saved = p.added || p.accounts?.length;
    return scope === "saved" ? saved : scope === "new" ? !saved : scope === "category:" + pluginCategory(p);
  });

  wrap.append(el("div", { class: "plugins-search-bar" },
    el("input", {
      type: "search", id: "plugins-search-input", class: "plugins-search-input",
      placeholder: "Search plugins", value: searchQuery || "",
      attrs: { "aria-label": "Search plugins, accounts and tools" },
      on: { input: ev => onSearchChange(ev.target.value) },
    }), select));
  if (examples) wrap.append(el("p", {
    id: "plugins-preview-note", class: "hint",
    text: "Preview only. Use example names to try accounts and what they may do. No sign-in or service connection occurs.",
  }));
  if (pluginAccountNotice) wrap.append(notice("ok", pluginAccountNotice));
  const reset = () => {
    select.value = "";
    onSearchChange("");
    document.getElementById("plugins-search-input")?.focus({ preventScroll: true });
  };
  const noResults = message => empty(message, [
    el("button", { class: "btn sm", type: "button", text: "Clear search", on: { click: reset } }),
  ]);
  const review = (id) => {
    showCatalog();
    if (!filtered.some((plugin) => plugin.id === id)) reset();
    onTogglePlugin?.(id, true);
    window.requestAnimationFrame(() => {
      const row = Array.from(document.querySelectorAll("[data-plugin-id]")).find((node) => node.dataset.pluginId === id);
      row?.scrollIntoView({ block: "start" });
      row?.querySelector("summary")?.focus({ preventScroll: true });
    });
  };
  wrap.append(catalog);
  if (!list.length) catalog.append(empty("No plugins available"));
  else if (!filtered.length) catalog.append(noResults(query
    ? "No plugins match “" + searchQuery.trim() + "”" : "No plugins in this view."));

  // "Your apps" above already shows the connected ones.
  const listed = query || scope ? filtered : filtered.filter(p => !p.accounts?.length || expandedPluginIds?.has(p.id));
  for (const [category, items, quick] of pluginGroups(listed.filter(p => !["gmail-read","gmail-imap-read","outlook-read","icloud-read"].includes(p.id) || p.accounts?.length), !query && !scope)) {
    const rows = el("div", { class: category === "Quick picks" ? "rows plugin-quick-tasks" : "rows" });
    catalog.append(el("section", { class: "plugin-group" },
      el("h2", { class: "plugin-list-heading" }, category, el("span", { text: String(items.length) })), rows));
    for (const plugin of items) {
      if (plugin === desktopEntry) {
        rows.append(desktopRow(desktopJob));
        continue;
      }
      const st = pluginStateInfo(plugin);
      const pluginId = plugin.id || plugin.label || "plugin";
      const accounts = pluginAccountsList(plugin);
      // For a new account this one offers the sign-in too. Neither can repair a sign-in.
      const unfinished = plugin.added && plugin.needs_key;
      const noCommand = unfinished && accounts.some(a => a.signed_in && a.needs_key);
      const addCmd = plugin.sign_in && !unfinished ? "eva mcp add " + plugin.id : "eva plugins add " + (plugin.id || "<plugin>") + " <account>";
      const isOpen = Boolean(expandedPluginIds && expandedPluginIds.has(pluginId));
      const addFormKey = "add:" + pluginId;
      const addFormOpen = Boolean(
        (pluginFormOpenIds && pluginFormOpenIds.has(pluginId)) || (!plugin.added && isOpen),
      );

      const body = el("div", { class: "disclosure-body" });

      if (isOpen && plugin.id === MY_CHROME && !accounts.length) {
        body.append(myChromeBody({
          plugin, savingKey: pluginFormSavingKey, formErrors: pluginFormErrors, onRetry,
          onAdd: async (...form) => { const id = await onSubmitAccountForm(...form); if (id) window.location.hash = appHref(id); },
        }));
      } else if (isOpen) {
        const signIn = signInCard(plugin, addFormOpen);
        // The page of a connected app has its own setup.
        if (!plugin.preview && plugin.setup && !signIn && (addFormOpen || !accounts.length)) {
          body.append(pluginSetupGuide(plugin, onRetry, list, review));
        }
        for (const account of accounts) body.append(el("a", { class: "plugin-account-link", href: appHref(account.id) },
          el("span", { text: account.label || account.name || plugin.label }), icon("chevron")));

        // Add / Configure button & inline setup form
        const supported = plugin.setup?.missing_launcher !== "unsupported";
        if (signIn) {
          body.append(signIn);
          if (plugin.added && addFormOpen) body.append(el("div", { class: "plugin-add-bar" }, el("button", {
            class: "btn sm quiet", type: "button", text: "Close", on: { click: () => onCloseAccountForm(addFormKey) },
          })));
        } else if (supported && addFormOpen) {
          if (plugin.sign_in && !plugin.preview) body.append(el("div", { class: "plugin-add-bar" }, el("button", {
            class: "btn sm quiet", type: "button", text: "Sign in with the browser instead",
            on: { click: () => { byKey.delete(pluginId); onOpenAddAccount(plugin); } },
          })));
          body.append(
            buildPluginAccountForm({
              plugin,
              existingAccount: null,
              draft: pluginFormDrafts[addFormKey] || null,
              saving: pluginFormSavingKey === addFormKey,
              error: pluginFormErrors[addFormKey] || "",
              onChangeDraft: onChangeAccountDraft,
              onSubmit: onSubmitAccountForm,
              onCancel: plugin.added ? onCloseAccountForm : null,
            }),
          );
        } else if (supported && plugin.id !== MY_CHROME) {
          body.append(
            el(
              "div",
              { class: "plugin-add-bar" },
              el("button", {
                class: "btn sm",
                type: "button",
                text: plugin.preview ? "Add another example" : plugin.added ? "Add another account" : "Configure",
                attrs: { "data-plugin-add-open": pluginId },
                on: { click: () => {
                  onOpenAddAccount?.(plugin);
                  focusAccountControl(pluginId, "form");
                } },
              }),
            ),
          );
        }
      }

      // Secondary collapsible CLI helper + Terminal jump (kept in disclosure body
      // so native <details> hides it while closed and tests/assistive tools can read it).
      // My Chrome takes one account, so its command has nothing left to do once added.
      if (!trialPage && !plugin.preview && !noCommand && plugin.setup?.missing_launcher !== "unsupported" &&
          !(plugin.id === MY_CHROME && plugin.added)) body.append(
        el(
          "details",
          { class: "plugin-cli-helper" },
          el("summary", { class: "plugin-cli-summary", text: "Command-line setup" }),
          el("p", { class: "disclosure-desc", text: pluginCommandSentence(plugin) }),
          commandBox(addCmd),
          el(
            "div",
            { class: "actions" },
            el("a", {
              class: "btn sm quiet",
              href: "#/terminal?preset=eva-plugins-list",
              text: "Open in Terminal",
            }),
          ),
        ),
      );

      const hint = quick?.get(plugin.id);
      const names = accounts.map(a => a.label || a.name).filter(Boolean).join(", ");
      const summary = !isOpen && accounts.length && names !== plugin.label ? names : !isOpen && hint || plugin.summary;
      const needsSetup = st.chipKind === "warn";
      const details = el("details", {
        class: "disclosure-row",
        attrs: { "data-plugin-id": pluginId, ...(isOpen ? { open: "" } : {}) },
      }, el("summary", {
        class: "disclosure-summary is-no-mark",
        attrs: !plugin.added && plugin.setup?.missing_launcher !== "unsupported" ? { "data-plugin-setup": pluginId } : {},
      },
      el("div", { class: "row-main" },
        el("span", { class: "row-title", text: plugin.label || plugin.id || "Plugin" }),
        summary ? el("span", { class: "row-meta", text: summary }) : null),
      el("span", { class: "plugin-row-state" },
        needsSetup ? chip(st.label, "warn") : accounts.length > 1 ? chip(accounts.length + " accounts") :
          plugin.preview || isOpen ? null : el("span", { class: "plugin-row-action", text: accounts.length ? "Connected" : "Connect" }))), body);
      if (onTogglePlugin) {
        // Native toggle runs in a later task. A pending tools refresh can
        // replace this row first, losing the user's click or key press.
        let reported = isOpen;
        const syncOpen = () => {
          if (!details.isConnected || details.open === reported) return;
          reported = details.open;
          onTogglePlugin(pluginId, reported);
        };
        details.querySelector("summary").addEventListener("click", event => {
          if (event.defaultPrevented || !details.isConnected) return;
          event.preventDefault();
          details.open = !details.open;
          syncOpen();
        });
        details.addEventListener("toggle", syncOpen);
      }
      rows.append(details);
    }
  }

  return wrap;
}

function buildKitsSection({ kits, expandedKitIds, onToggleKit }) {
  const list = Array.isArray(kits) ? kits : [];
  if (!list.length) {
    const emptyPanel = panel("Starter kits", { count: 0 });
    emptyPanel.body.append(empty("No starter kits available"));
    return emptyPanel.el;
  }

  const p = panel("Starter kits", { count: list.length, id: "plugin-kits" });
  const rows = el("div", { class: "rows" });
  for (const kit of list) {
    const skills = Array.isArray(kit.skills) ? kit.skills : [];
    const skillCount = skills.length;
    const kitId = kit.id || kit.name || "kit";
    const kitName = kit.name || kit.id || "Starter kit";
    const planCmd = "eva kits plan " + (kit.id || "<kit>") + " <folder>";
    const isOpen = Boolean(expandedKitIds && expandedKitIds.has(kitId));

    const body = el(
      "div",
      { class: "disclosure-body" },
      el("p", {
        class: "disclosure-desc",
        text: trialPage ? "In this trial, you can review the included skills." : "Run this in your terminal to preview adding the " + kitName + " starter kit to a project folder.",
      }),
      trialPage ? null : commandBox(planCmd),
    );

    if (skillCount) {
      const skillList = el("ul", { class: "kit-skills-list" });
      for (const skill of skills) {
        skillList.append(
          el(
            "li",
            { class: "kit-skill-item" },
            el("span", { class: "kit-skill-name", text: skill.name || "Skill" }),
            skill.description
              ? el("span", { class: "kit-skill-desc", text: skill.description })
              : null,
          ),
        );
      }
      body.append(
        el("div", { class: "group-label kit-skills-label", text: "Included skills" }),
        skillList,
      );
    }

    const details = el(
      "details",
      {
        class: "disclosure-row",
        attrs: isOpen ? { open: "" } : undefined,
      },
      el(
        "summary",
        { class: "disclosure-summary is-no-mark" },
        el(
          "div",
          { class: "row-main" },
          el("span", { class: "row-title", text: kitName }),
          kit.summary ? el("span", { class: "row-meta", text: kit.summary }) : null,
        ),
        el(
          "div",
          { class: "row-end" },
          chip(skillCount === 1 ? "1 skill" : skillCount + " skills"),
        ),
      ),
      body,
    );
    if (onToggleKit) {
      details.addEventListener("toggle", () => onToggleKit(kitId, details.open));
    }
    rows.append(details);
  }
  p.body.append(rows);
  return p.el;
}

function formatMcpTransport(transport) {
  if (!transport || typeof transport !== "object") return "Unknown transport";
  if (transport.kind === "http") {
    return "HTTP/SSE: " + (transport.url || "");
  }
  const cmd = String(transport.command || "").trim();
  const args = Array.isArray(transport.args) ? transport.args.filter(Boolean) : [];
  return "Local command: " + (args.length ? cmd + " " + args.join(" ") : cmd);
}

function formatMcpValidationTarget(transport) {
  if (!transport || typeof transport !== "object") return "";
  if (transport.kind === "http") {
    return String(transport.url || "").trim();
  }
  const cmd = String(transport.command || "").trim();
  const args = Array.isArray(transport.args) ? transport.args.filter(Boolean) : [];
  return args.length ? cmd + " " + args.join(" ") : cmd;
}

function buildCustomMcpSection({
  mcpLoading = false,
  mcpUnavailable = false,
  mcpError = "",
  mcpServers = [],
  mcpForm = {},
  mcpAdding = false,
  mcpFormError = "",
  mcpNotice = "",
  mcpTogglingId = "",
  mcpDeletingId = "",
  mcpConfirmValidateId = "",
  mcpValidatingId = "",
  mcpValidationById = {},
  mcpValidationErrorById = {},
  mcpActionErrorById = {},
  onMcpFormChange,
  onMcpKindChange,
  onMcpAddSubmit,
  onMcpToggleEnabled,
  onMcpRequestValidate,
  onMcpCancelValidate,
  onMcpConfirmValidate,
  onMcpDelete,
}) {
  const list = Array.isArray(mcpServers) ? mcpServers : [];
  const sectionPanel = panel("Custom MCP servers", {
    count: mcpUnavailable ? null : list.length,
    id: "custom-mcp-servers-panel",
  });

  if (mcpLoading && !list.length && !mcpUnavailable) {
    sectionPanel.body.append(skeleton(3, "custom MCP servers"));
    return sectionPanel.el;
  }

  if (mcpUnavailable) {
    sectionPanel.body.append(
      empty("Custom MCP servers are not available on this daemon yet.", {
        detail: "Update the daemon to manage local command and HTTP/SSE MCP servers here.",
      }),
    );
    return sectionPanel.el;
  }

  sectionPanel.body.append(
    el("p", { class: "hint", text: "Eva Native and default FreeHand Chat can use enabled servers when agent policy permits. FreeHand can call the whole server without asking." }),
    el("details", { class: "plugin-setup-more" },
      el("summary", { text: "Agent limits" }),
      el("p", { class: "hint", text: "FreeHand excludes custom servers in Safe or Plan mode, sandboxed projects and read-only or draft agents. OMP, Pi, Codex and Claude Chat only receive shared catalog tools from Eva." })));

  if (mcpError) {
    sectionPanel.body.append(notice("danger", mcpError));
  }

  if (mcpNotice) {
    sectionPanel.body.append(notice("ok", mcpNotice));
  }

  if (list.length) {
    const ul = el("ul", { class: "mcp-server-list", attrs: { "data-mcp-server-list": "true" } });
    for (const server of list) {
      if (!server || !server.id) continue;
      const id = server.id;
      const isEnabled = Boolean(server.enabled);
      const isToggling = mcpTogglingId === id;
      const isDeleting = mcpDeletingId === id;
      const isConfirming = mcpConfirmValidateId === id;
      const isValidating = mcpValidatingId === id;
      const busy = isToggling || isDeleting || isValidating;
      const validation = mcpValidationById[id] || null;
      const valError = mcpValidationErrorById[id] || "";
      const actionError = mcpActionErrorById[id] || "";
      const targetText = formatMcpValidationTarget(server.transport);
      const isHttp = server.transport && server.transport.kind === "http";

      const card = el(
        "li",
        { class: "mcp-server-card", attrs: { "data-mcp-server-id": id } },
        el(
          "div",
          { class: "mcp-server-head" },
          el(
            "div",
            { class: "mcp-server-title-group" },
            el("span", { class: "mcp-server-name", text: server.name || id }),
            el("span", { class: "mcp-server-id", text: id }),
          ),
          el(
            "div",
            { class: "session-row-badges" },
            chip(isHttp ? "HTTP/SSE" : "Local command"),
            isEnabled ? chip("Enabled", "ok") : chip("Disabled"),
          ),
        ),
        el("div", { class: "mcp-server-transport", text: formatMcpTransport(server.transport) }),
        el(
          "div",
          { class: "mcp-server-actions" },
          el("button", {
            class: "btn sm",
            type: "button",
            disabled: busy,
            text: isToggling ? "Updating…" : isEnabled ? "Disable" : "Enable",
            attrs: {
              "data-mcp-action": "toggle",
              "data-mcp-id": id,
              "aria-pressed": String(isEnabled),
            },
            on: { click: () => onMcpToggleEnabled(id, !isEnabled) },
          }),
          el("button", {
            class: "btn sm",
            type: "button",
            disabled: busy,
            text: isValidating ? "Testing…" : "Test in sandbox",
            attrs: { "data-mcp-action": "test", "data-mcp-id": id },
            on: { click: () => onMcpRequestValidate(id) },
          }),
          el("button", {
            class: "btn sm quiet",
            type: "button",
            disabled: busy,
            text: isDeleting ? "Removing…" : "Remove",
            attrs: { "data-mcp-action": "remove", "data-mcp-id": id },
            on: { click: () => onMcpDelete(id) },
          }),
        ),
      );

      if (actionError) {
        card.append(notice("danger", actionError));
      }

      if (isConfirming) {
        card.append(
          el(
            "div",
            {
              class: "mcp-confirm-box",
              attrs: { "data-mcp-confirm": id, role: "region", "aria-label": "Confirm sandbox test" },
            },
            el("div", {
              class: "mcp-confirm-title",
              text: isHttp
                ? "Approve connecting to this HTTP/SSE endpoint in the sandbox?"
                : "Approve running this local command in the sandbox?",
            }),
            el("div", {
              text: "Eva will run the server with a clean environment (no host secrets) to list its tools:",
            }),
            el("div", { class: "mcp-confirm-target", text: targetText }),
            el(
              "div",
              { class: "mcp-confirm-actions" },
              el("button", {
                class: "btn sm primary",
                type: "button",
                disabled: isValidating,
                text: isValidating ? "Testing…" : "Approve & run test",
                attrs: { "data-mcp-action": "confirm-validate", "data-mcp-id": id },
                on: { click: () => onMcpConfirmValidate(id) },
              }),
              el("button", {
                class: "btn sm",
                type: "button",
                disabled: isValidating,
                text: "Cancel",
                attrs: { "data-mcp-action": "cancel-validate", "data-mcp-id": id },
                on: { click: () => onMcpCancelValidate() },
              }),
            ),
          ),
        );
      }

      if (valError) {
        card.append(notice("danger", valError));
      }

      if (validation) {
        const tools = Array.isArray(validation.tools) ? validation.tools : [];
        const resultBox = el(
          "div",
          { class: "mcp-tools-result", attrs: { "data-mcp-validation-result": id } },
          el(
            "div",
            { class: "mcp-tools-result-head" },
            el("span", {
              text:
                "Sandbox test passed" +
                (validation.server_name ? " · " + validation.server_name : "") +
                (typeof validation.elapsed_ms === "number" ? " (" + validation.elapsed_ms + " ms)" : ""),
            }),
            el("span", {
              text: tools.length === 1 ? "1 tool discovered" : tools.length + " tools discovered",
            }),
          ),
        );
        if (tools.length) {
          const toolsUl = el("ul", { class: "mcp-discovered-tools" });
          for (const tool of tools) {
            if (!tool || !tool.name) continue;
            toolsUl.append(
              el("li", {
                class: "mcp-discovered-tool",
                text: tool.name,
                attrs: tool.description ? { title: tool.description } : {},
              }),
            );
          }
          resultBox.append(toolsUl);
        } else {
          resultBox.append(el("span", { class: "muted", text: "Server responded with no tools." }));
        }
        card.append(resultBox);
      }

      ul.append(card);
    }
    sectionPanel.body.append(ul);
  }

  const kind = mcpForm.kind === "http" ? "http" : "stdio";
  const addForm = el(
    "form",
    {
      id: "mcp-add-form",
      class: "mcp-add-form",
      on: {
        submit: (ev) => {
          ev.preventDefault();
          onMcpAddSubmit();
        },
      },
    },
    el("h3", { class: "group-label", text: "Add a server" }),
    el(
      "div",
      { class: "mcp-transport-picker", attrs: { role: "group", "aria-label": "Server transport" } },
      el("button", {
        class: "btn sm" + (kind === "stdio" ? " primary" : ""),
        type: "button",
        text: "Local command",
        attrs: { "data-mcp-kind": "stdio", "aria-pressed": String(kind === "stdio") },
        on: { click: () => onMcpKindChange("stdio") },
      }),
      el("button", {
        class: "btn sm" + (kind === "http" ? " primary" : ""),
        type: "button",
        text: "HTTP/SSE",
        attrs: { "data-mcp-kind": "http", "aria-pressed": String(kind === "http") },
        on: { click: () => onMcpKindChange("http") },
      }),
    ),
    el(
      "div",
      { class: "mcp-form-grid" },
      el(
        "div",
        { class: "mcp-field" },
        el("label", { attrs: { for: "mcp-server-id" }, text: "ID" }),
        el("input", {
          type: "text",
          id: "mcp-server-id",
          name: "id",
          value: mcpForm.id || "",
          placeholder: "demo-tools",
          required: true,
          on: { input: (ev) => onMcpFormChange("id", ev.target.value) },
        }),
      ),
      el(
        "div",
        { class: "mcp-field" },
        el("label", { attrs: { for: "mcp-server-name" }, text: "Name" }),
        el("input", {
          type: "text",
          id: "mcp-server-name",
          name: "name",
          value: mcpForm.name || "",
          placeholder: "Demo tools",
          required: true,
          on: { input: (ev) => onMcpFormChange("name", ev.target.value) },
        }),
      ),
      kind === "stdio"
        ? el(
            "div",
            { class: "mcp-field" },
            el("label", { attrs: { for: "mcp-server-command" }, text: "Command (stdio)" }),
            el("input", {
              type: "text",
              id: "mcp-server-command",
              name: "command",
              value: mcpForm.command || "",
              placeholder: "/usr/local/bin/mcp-demo",
              required: true,
              on: { input: (ev) => onMcpFormChange("command", ev.target.value) },
            }),
          )
        : null,
      kind === "stdio"
        ? el(
            "div",
            { class: "mcp-field" },
            el("label", { attrs: { for: "mcp-server-args" }, text: "Arguments (space-separated)" }),
            el("input", {
              type: "text",
              id: "mcp-server-args",
              name: "args",
              value: mcpForm.args || "",
              placeholder: "--root /home/user/demo-repo",
              on: { input: (ev) => onMcpFormChange("args", ev.target.value) },
            }),
          )
        : null,
      kind === "http"
        ? el(
            "div",
            { class: "mcp-field full" },
            el("label", { attrs: { for: "mcp-server-url" }, text: "HTTP/SSE URL" }),
            el("input", {
              type: "url",
              id: "mcp-server-url",
              name: "url",
              value: mcpForm.url || "",
              placeholder: "Enter server endpoint URL",
              required: true,
              on: { input: (ev) => onMcpFormChange("url", ev.target.value) },
            }),
          )
        : null,
    ),
    mcpFormError ? notice("danger", mcpFormError) : null,
    el(
      "div",
      { class: "mcp-form-actions" },
      el("button", {
        class: "btn sm primary",
        type: "submit",
        disabled: Boolean(mcpAdding),
        text: mcpAdding ? "Adding…" : "Add server",
      }),
      el("span", { class: "muted", text: "New servers start disabled." }),
    ),
  );

  sectionPanel.body.append(addForm);
  return sectionPanel.el;
}

// Apps of the catalogue whose hosted server takes a sign-in show that first. A card is kept while
// the page redraws, because it may wait for the browser or say what the new account may do.
const signIns = new Map(), byKey = new Set();
function signInCard(plugin, asked) {
  const { id } = plugin;
  if (!plugin.sign_in || plugin.preview) return null;
  // The new account can be removed in another place while the card is still open.
  const old = signIns.get(id);
  if (plugin.accounts?.some(a => a.id === old?.account)) old.listed = true;
  else if (old?.listed) signIns.delete(id);
  if (!signIns.get(id)?.connected && (!asked || byKey.has(id))) return null;
  if (!signIns.has(id)) {
    const kept = { connected: false };
    kept.node = connectBox({ text: id, bare: true,
      useKey: () => {
        byKey.add(id);
        hub.add(hub.plugins.find(p => p.id === id));
        focusAccountControl(id, "form");
      },
      changed: (over, account) => {
        Object.assign(kept, { connected: !over, account });
        if (over) { signIns.delete(id); hub.close("add:" + id); }
        hub.changed();
      } });
    signIns.set(id, kept);
  }
  return signIns.get(id).node;
}

// The box and the rows keep what a person typed or opened while the page redraws. `hub` holds
// what the newest redraw gave them.
const hub = {};
function connectHub(previous, plugins, agents, canConnect) {
  const box = canConnect && (previous?.querySelector(".connect-box") || connectBox({
    openOwnForm: id => hub.open(hub.plugins.find(p => p.id === id)), changed: () => hub.changed(),
  }));
  const shown = JSON.stringify([plugins.map(p => [p.label, p.accounts, p.setup]), agents]);
  const old = previous?.querySelector(".your-plugins");
  if (old && hub.shown === shown) return [box, old];
  hub.shown = shown;
  return [box, yourPlugins(plugins, { agents, openForm: (plugin, account) => hub.open(plugin, account), changed: () => hub.changed() })];
}

// What belongs to some apps only stands on the page of the app: the form for its key, and the browser and the
// adapter when they need something or were opened from the menu.
let opened = "";
function appParts(plugin, account, props) {
  const { pluginEditAccountId, pluginFormDrafts, pluginFormSavingKey: saving, pluginFormErrors: errors, pluginAccountNotice, onRetry } = props;
  const parts = [pluginAccountNotice && notice("ok", pluginAccountNotice)];
  if (plugin.id === MY_CHROME) {
    return [...parts, myChromeBody({
      plugin, account, testResult: props.pluginTestResults[account.id], savingKey: saving, formErrors: errors,
      actionError: props.pluginAccountActionErrors[account.id],
      toggling: props.pluginTogglingHarnessId === account.id, deleting: props.pluginDeletingAccountId === account.id,
      confirmDelete: props.pluginConfirmDeleteId === account.id,
      onRetry, onInstall: props.onInstallAdapter, onTest: props.onTestPluginAccount, onToggle: props.onToggleAccountHarness,
      onRequestDelete: props.onRequestDeleteAccount, onCancelDelete: props.onCancelDeleteAccount, onConfirmDelete: props.onConfirmDeleteAccount,
    })];
  }
  if (missingLauncher(plugin, account)) parts.push(launcherNotice(plugin.setup, onRetry));
  if (pluginEditAccountId === account.id) parts.push(buildPluginAccountForm({
    plugin, existingAccount: account, draft: pluginFormDrafts["edit:" + account.id] || null, saving: saving === "edit:" + account.id,
    error: errors["edit:" + account.id] || "", onChangeDraft: props.onChangeAccountDraft, onSubmit: props.onSubmitAccountForm, onCancel: props.onCloseAccountForm,
  }));
  const show = (key, node) => {
    if (!node) return;
    if (opened === key && node.matches("details")) node.open = true;
    parts.push(node);
  };
  const browser = browserState(plugin, account);
  if (browser?.issue || opened === "browser" || saving === "browser:" + account.id || errors["browser:" + account.id]) {
    show("browser", browserControls(plugin, account, { currentKey: saving, onChoose: props.onChooseBrowser, onReady: onRetry, error: errors["browser:" + account.id] }));
  }
  if (!account.signed_in && (offerAdapter(plugin) || opened === "adapter" || saving === "adapter:" + plugin.id || errors["adapter:" + plugin.id])) {
    show("adapter", adapterActions(plugin, props.onInstallAdapter, saving, errors["adapter:" + plugin.id]));
  }
  if (account.eva_allowed_by_config === false && account.enabled_harnesses?.includes("eva")) parts.push(configNotice(account));
  return parts;
}

function appMenu(plugin, account, redraw) {
  const item = (key, label, mark) => ({ label, mark, run: () => { opened = key; redraw(); } });
  return [
    browserState(plugin, account) && item("browser", "Browser", "computer"),
    !account.signed_in && plugin.setup?.installable && plugin.setup.installed && item("adapter", "Repair the installation", "reset"),
  ];
}

/** The page of one app, at the address that its name links to. */
function renderApp(root, id, props) {
  const { pluginsData, loading, error, onRetry, onRedraw, onOpenAddAccount, onOpenEditAccount, onProjectsChanged } = props;
  const plugins = pluginsData?.plugins || [];
  const plugin = plugins.find(p => p.accounts?.some(a => a.id === id));
  const changed = () => { appsChanged(); return onProjectsChanged(); };
  const focused = document.activeElement;
  const node = plugin ? appPage(plugin, plugin.accounts.find(a => a.id === id), {
    agents: pluginsData.agents || [], changed,
    openForm: (plugin, account) => onOpenEditAccount(plugin, account),
    another: plugin.preview || plugin.category === "own" ? null : plugin => { window.location.hash = "#/plugins"; props.onTogglePlugin(plugin.id, true); onOpenAddAccount(plugin); window.requestAnimationFrame(() => showPlugin(plugin.id)); },
    projects: props.projectSharing ? (account, plugin) => reviewProjects(account, plugin.setup?.host_os, changed) : null,
    part: (plugin, account) => appParts(plugin, account, props),
    more: (plugin, account) => appMenu(plugin, account, onRedraw),
  }) : error ? notice("danger", error, { title: "Could not load plugins", actions: [el("button", { class: "btn sm primary", type: "button", text: "Try again", on: { click: onRetry } })] })
    : loading || !pluginsData ? skeleton(3, "app") : noSuchApp();
  if (!plugin) leaveAppPage();
  // What a person types or presses here keeps the focus when the same page is drawn again.
  if (root.firstElementChild?.firstElementChild !== node) {
    clear(root);
    root.append(el("div", { class: "view" }, node));
  }
  if (focused?.isConnected && document.activeElement !== focused) focused.focus({ preventScroll: true });
}

export function renderPlugins(root, props) {
  if (props.app) return renderApp(root, props.app, props);
  leaveAppPage();
  opened = "";
  const {
    loading,
    kitsLoading = false,
    error,
    pluginsData,
    kitsData,
    activeTab = "plugins",
    desktopReview = false,
    transferredPlugins = null,
    searchQuery = "",
    expandedPluginIds = null,
    expandedKitIds = null,
    pluginFormOpenIds = null,
    pluginFormDrafts = {},
    pluginFormSavingKey = "",
    pluginFormErrors = {},
    pluginAccountNotice = "",
    onProjectsChanged, firstSetup = false, canConnect = false,
    onTogglePlugin,
    onOpenAddAccount,
    onCloseAccountForm,
    onOpenEditAccount,
    onChangeAccountDraft,
    onSubmitAccountForm,
    onInstallAdapter,
    onToggleKit,
    onTabChange,
    onSearchChange,
    mcpLoading = false,
    mcpUnavailable = false,
    mcpError = "",
    mcpServers = [],
    mcpForm = {},
    mcpAdding = false,
    mcpFormError = "",
    mcpNotice = "",
    mcpTogglingId = "",
    mcpDeletingId = "",
    mcpConfirmValidateId = "",
    mcpValidatingId = "",
    mcpValidationById = {},
    mcpValidationErrorById = {},
    mcpActionErrorById = {},
    onMcpFormChange,
    onMcpKindChange,
    onMcpAddSubmit,
    onMcpToggleEnabled,
    onMcpRequestValidate,
    onMcpCancelValidate,
    onMcpConfirmValidate,
    onMcpDelete,
    fromSetup = false,
    openServers = false,
    onRetry,
  } = props;
  const previous = root.querySelector(".plugins-hub");
  const priorPage = previous?.dataset.pluginPanel;
  let category = previous?.querySelector("#plugins-filter")?.value ?? previous?.dataset.category ??
    (transferredPlugins ? "transfer" : "");
  // A new connection leaves the Available filter. Reveal the saved account
  // only after it succeeds so failed installations keep their context.
  if (category === "new" && pluginFormSavingKey?.startsWith("add:") && pluginAccountNotice) category = "";
  const focused = document.activeElement;
  const focusedPlugin = focused?.matches("summary.disclosure-summary") && focused.parentElement.dataset.pluginId;
  const focusedTab = focused?.dataset?.pluginPage;
  const prevSearch = document.getElementById("plugins-search-input");
  const hadFocus = prevSearch && document.activeElement === prevSearch;
  const selStart = hadFocus ? prevSearch.selectionStart : null;
  const selEnd = hadFocus ? prevSearch.selectionEnd : null;

  const inHub = focused?.closest(".connect-box, .your-plugins") && focused;
  const plugins = Array.isArray(pluginsData && pluginsData.plugins) ? pluginsData.plugins : [];
  const kits = Array.isArray(kitsData && kitsData.kits) ? kitsData.kits : [];
  const changed = () => { appsChanged(); return onProjectsChanged(); };
  Object.assign(hub, { plugins, changed, add: onOpenAddAccount, close: onCloseAccountForm, open(plugin, account) {
    if (!plugin) return;
    if (account) return onOpenEditAccount(plugin, account);
    onTogglePlugin(plugin.id, true);
    onOpenAddAccount(plugin);
    showPlugin(plugin.id);
  } });
  const hubNodes = pluginsData ? connectHub(previous, plugins, pluginsData.agents || [], canConnect) : [];

  clear(root);

  const start = firstSetup && !pluginFormSavingKey && !error && !searchQuery && (!category || category === "new")
    ? pluginSetupButton(plugins, changed) : null;
  const page = el("div", { class: "view plugins-hub" },
    el("div", { class: "page-head" },
      el("div", { class: "page-head-main" },
        el("h1", { class: "title", text: "Plugins", tabindex: -1 }),
        el("p", { class: "sub muted", text: "Apps your agents can use. Open one to choose who may use it and what it may do." })),
      el("div", { class: "page-head-actions" },
        fromSetup ? el("a", { class: "btn sm", href: "#/first-steps", text: "Back to setup" }) : null,
        start)));

  if (loading && !pluginsData && !kitsData) {
    const loadPanel = panel("Loading plugins");
    loadPanel.body.append(skeleton(5, "plugins"));
    page.append(loadPanel.el);
    root.append(page);
    return;
  }

  if (error) {
    const retryBtn = el("button", {
      class: "btn sm primary",
      type: "button",
      text: "Try again",
      on: { click: onRetry },
    });
    page.append(notice("danger", error, { title: "Could not load plugins", actions: [retryBtn] }));
    root.append(page);
    return;
  }

  // Keep the host's two data sources (plugins and kits). The other views
  // only change what is visible, without reloading accounts or drafts.
  const tabs = [["catalog", "Catalog"], ["servers", "Custom servers", "Servers"], ["kits", "Starter kits"]];
  const selected = activeTab === "kits" ? "kits"
    : priorPage === "servers" || (!priorPage && openServers) ? "servers"
    : "catalog";
  const nav = el("div", { class: "tab-bar plugin-pages", attrs: { role: "tablist", "aria-label": "Plugins" } });
  function showPage(id) {
    page.dataset.pluginPanel = id;
    for (const tab of nav.children) {
      const current = tab.dataset.pluginPage === id;
      tab.setAttribute("aria-selected", String(current));
      tab.tabIndex = current ? 0 : -1;
    }
    if (start) start.hidden = id !== "catalog";
    if (activeTab === "kits") return;
    page.querySelector(".mcp-section").hidden = id !== "servers";
    page.querySelector(".plugin-directory").hidden = id === "servers";
  }
  for (const [id, label, short] of tabs) {
    const button = el("button", {
      class: "tab-btn", type: "button", attrs: { role: "tab", "data-plugin-page": id, "aria-label": label },
      on: { click: () => {
        if (page.dataset.pluginPanel === id) return;
        showPage(id);
        if ((id === "kits") !== (activeTab === "kits")) onTabChange(id === "kits" ? "kits" : "plugins");
      } },
    }, el("span", { class: short ? "plugin-wide" : "", text: label }),
      short ? el("span", { class: "plugin-narrow", text: short }) : null);
    nav.append(button);
  }
  nav.addEventListener("keydown", event => {
    const i = Array.from(nav.children).indexOf(event.target);
    const n = nav.children.length;
    const target = { ArrowRight: (i + 1) % n, ArrowLeft: (i + n - 1) % n, Home: 0, End: n - 1 }[event.key];
    if (i < 0 || !Number.isInteger(target)) return;
    event.preventDefault();
    nav.children[target].focus();
    nav.children[target].click();
  });
  if (pluginsData && props.canUseAccounts && !trialPage && activeTab === "plugins") {
    page.append(accountHub(plugins, hub));
  }
  for (const node of hubNodes) if (node) page.append(node);
  page.append(videoAbility());
  page.append(el("div", { class: "plugin-nav" }, nav,
    !trialPage ? el("a", { class: "plugin-terminal", id: "plugins-open-terminal",
      href: "#/terminal?preset=eva-plugins-list", text: "Open in Terminal" }) : null));
  if (activeTab === "kits") page.dataset.category = category;
  if (activeTab === "kits") {
    if (kitsLoading && !kitsData) {
      const loadKitsPanel = panel("Loading starter kits");
      loadKitsPanel.body.append(skeleton(3, "starter kits"));
      page.append(loadKitsPanel.el);
    } else {
      page.append(buildKitsSection({ kits, expandedKitIds, onToggleKit }));
    }
  } else {
    page.append(
      buildPluginsSection({
        onRetry, category, showCatalog: () => showPage("catalog"),
        plugins: desktopReview ? [...plugins, desktopEntry] : plugins, desktopJob: pluginsData?.desktop,
        transferredPlugins,
        searchQuery,
        expandedPluginIds,
        pluginFormOpenIds,
        pluginFormDrafts,
        pluginFormSavingKey,
        pluginFormErrors,
        pluginAccountNotice,
        onTogglePlugin,
        onSearchChange,
        onOpenAddAccount,
        onCloseAccountForm,
        onChangeAccountDraft,
        onSubmitAccountForm,
        onInstallAdapter,
      }),
    );
    page.append(
      el(
        "div",
        { class: "mcp-section" },
        buildCustomMcpSection({
          mcpLoading,
          mcpUnavailable,
          mcpError,
          mcpServers,
          mcpForm,
          mcpAdding,
          mcpFormError,
          mcpNotice,
          mcpTogglingId,
          mcpDeletingId,
          mcpConfirmValidateId,
          mcpValidatingId,
          mcpValidationById,
          mcpValidationErrorById,
          mcpActionErrorById,
          onMcpFormChange,
          onMcpKindChange,
          onMcpAddSubmit,
          onMcpToggleEnabled,
          onMcpRequestValidate,
          onMcpCancelValidate,
          onMcpConfirmValidate,
          onMcpDelete,
        }),
      ),
    );
  }

  showPage(selected);
  root.append(page);
  inHub?.focus({ preventScroll: true });

  if (transferredPlugins && category === "transfer" && !previous?.querySelector("#plugins-filter")) {
    const row = [...page.querySelectorAll("[data-plugin-id]")].find(node => node.dataset.pluginId === transferredPlugins.selected);
    row?.querySelector("summary")?.focus({ preventScroll: true });
    row?.scrollIntoView({ block: "start" });
  } else if (focusedTab) nav.querySelector('[aria-selected="true"]')?.focus({ preventScroll: true });
  else if (focused?.dataset.mcpKind) page.querySelector('[data-mcp-kind][aria-pressed="true"]')?.focus({ preventScroll: true });
  else if (focusedPlugin) {
    const row = [...page.querySelectorAll("[data-plugin-id]")].find(node => node.dataset.pluginId === focusedPlugin);
    row?.querySelector("summary")?.focus({ preventScroll: true });
  } else if (focused?.id === "plugins-filter") page.querySelector("#plugins-filter")?.focus({ preventScroll: true });
  else if (hadFocus && activeTab === "plugins") {
    const nextSearch = document.getElementById("plugins-search-input");
    if (nextSearch) {
      nextSearch.focus({ preventScroll: true });
      if (selStart !== null && selEnd !== null) {
        try {
          nextSearch.setSelectionRange(selStart, selEnd);
        } catch (_err) {
          // Ignore selection errors.
        }
      }
    }
  }
}

// Bring one plugin of the list below into view, whatever filter or tab was open.
function showPlugin(id) {
  const page = document.querySelector(".plugins-hub");
  page?.querySelector('[data-plugin-page="catalog"]')?.click();
  const filter = document.getElementById("plugins-filter");
  if (filter?.value) { filter.value = ""; filter.dispatchEvent(new Event("change")); }
  const row = [...document.querySelectorAll("[data-plugin-id]")].find(node => node.dataset.pluginId === id);
  row?.querySelector("summary")?.focus({ preventScroll: true });
  row?.scrollIntoView({ block: "start", behavior: "smooth" });
}

export function renderCustomMcpSection(container, props) {
  if (!container) return;
  clear(container);
  container.append(buildCustomMcpSection(props));
}
