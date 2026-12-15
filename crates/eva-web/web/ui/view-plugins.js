// Plugins and Starter kits view: grouped plugins with search, and starter kits with folded skills.

import { reviewSharing } from "./plugin-sharing.js";
import { clear, el } from "./dom.js";
import { chip, commandBox, empty, mark, notice, panel, skeleton } from "./components.js";

function pluginStateInfo(plugin) {
  if (plugin.setup?.missing_launcher) {
    return { label: "Needs " + plugin.setup.missing_launcher, chipKind: "warn", markState: "warn" };
  }
  if (plugin.added && plugin.key_state === "unknown") {
    return { label: "Key unverified", chipKind: "warn", markState: "warn" };
  }
  if (plugin.added && plugin.needs_key) {
    return { label: "Needs a key", chipKind: "warn", markState: "warn" };
  }
  if (plugin.added) {
    return { label: "Added", chipKind: "ok", markState: "ok" };
  }
  return { label: "Not added", chipKind: "", markState: "idle" };
}

function pluginCommandSentence(plugin) {
  const name = plugin.label || plugin.id || "this plugin";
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

export const PLUGIN_HARNESS_OPTIONS = [
  { id: "eva", label: "Eva Native" },
  { id: "freehand", label: "FreeHand" },
  { id: "omp", label: "OMP project" },
  { id: "claude", label: "Claude project" },
  { id: "codex", label: "Codex project" },
];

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

export function pluginToolsExpanded(plugin, accountId, overrides) {
  if (plugin.transport === "none") return false;
  return overrides[accountId] ?? (accountId === pluginAccountId(plugin));
}

function defaultAccountForm(plugin, existingAccount = null) {
  const fields = {};
  const secrets = {};
  const catalogFields = Array.isArray(plugin && plugin.fields) ? plugin.fields : [];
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
  const harnesses = existingAccount && Array.isArray(existingAccount.enabled_harnesses)
    ? [...existingAccount.enabled_harnesses]
    : [];
  return {
    label: existingAccount
      ? String(existingAccount.label || existingAccount.name || "")
      : (plugin && plugin.id ? plugin.id + "-main" : "default"),
    fields,
    secrets,
    read_only: existingAccount ? Boolean(existingAccount.read_only) : plugin.read_only_enforced !== false,
    // The server supplies readOnlyHint. It is not a guarantee of tool behavior.
    allow_read_only_tools: false,
    enabled_harnesses: harnesses,
  };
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
  const formKey = isEdit ? "edit:" + existingAccount.id : "add:" + plugin.id;
  const state = draft || defaultAccountForm(plugin, existingAccount);
  const catalogFields = Array.isArray(plugin && plugin.fields) ? plugin.fields : [];
  const steps = Array.isArray(plugin && plugin.setup_steps) ? plugin.setup_steps.filter(Boolean) : [];
  const prefix = "plugin-form-" + (isEdit ? existingAccount.id : plugin.id);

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
      submit: (ev) => {
        ev.preventDefault();
        if (saving || !onSubmit) return;
        const cleanLabel = String(state.label || "").trim();
        if (!isEdit && !cleanLabel) {
          onSubmit(formKey, { _validationError: "Enter an account name first." });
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
        const cleanFields = {};
        for (const [k, v] of Object.entries(state.fields || {})) {
          // Omitting a saved setting keeps it. Only an explicit edit can clear it.
          if (typeof v === "string" && (v.trim() || state.clearedFields?.has(k))) {
            cleanFields[k] = v.trim();
          }
        }
        const cleanSecrets = {};
        for (const [k, v] of Object.entries(state.secrets || {})) {
          if (typeof v === "string" && v.trim()) cleanSecrets[k] = v.trim();
        }
        onSubmit(formKey, {
          service: plugin.id,
          accountId: isEdit ? existingAccount.id : "",
          label: cleanLabel || (existingAccount && existingAccount.label) || plugin.id,
          fields: cleanFields,
          secrets: cleanSecrets,
          read_only: Boolean(state.read_only),
          allow_read_only_tools: Boolean(state.allow_read_only_tools),
          enabled_harnesses: Array.isArray(state.enabled_harnesses) ? state.enabled_harnesses : [],
        });
      },
    },
  });

  form.append(
    el("div", {
      class: "group-label",
      text: isEdit
        ? "Edit " + (existingAccount.label || existingAccount.name || plugin.label || "account")
        : "Connect " + (plugin.label || plugin.id || "plugin"),
    }),
  );

  if (plugin.id === "github") form.append(el("p", {
    class: "hint", text: "For file questions, give your token read access to Contents on the repositories you choose.",
  }));
  if (!isEdit && steps.length && !quickGuide(plugin)) {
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
        el("label", { class: "field-label", attrs: { for: labelId }, text: "Account name" }),
        el("input", {
          type: "text",
          id: labelId,
          value: state.label || "",
          disabled: Boolean(saving),
          placeholder: "work",
          required: true,
          attrs: { autocomplete: "off", spellcheck: "false" },
          on: {
            input: (ev) => {
              state.label = ev.target.value;
              notify();
            },
          },
        }),
      ),
    );
  }

  for (const field of catalogFields) {
    if (!field || !field.key) continue;
    const inputId = prefix + "-f-" + field.key;
    const isSecret = Boolean(field.secret);
    const val = isSecret
      ? (state.secrets && state.secrets[field.key]) || ""
      : (state.fields && state.fields[field.key]) || "";

    const inp = el("input", {
      type: isSecret ? "password" : "text",
      id: inputId,
      value: val,
      disabled: Boolean(saving),
      required: Boolean(field.required && !(isSecret && isEdit)),
      placeholder:
        isSecret && isEdit
          ? "Leave blank to keep stored key"
          : field.placeholder || (typeof field.default === "string" ? field.default : ""),
      attrs: { autocomplete: "off", spellcheck: "false" },
      on: {
        input: (ev) => {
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
        field.help ? el("small", { class: "hint", text: field.help }) : null,
      ),
    );
  }

  form.append(grid);

  // Read-only & auto-allow toggles
  const roId = prefix + "-ro";
  const allowRoId = prefix + "-allow-ro";
  const supportsReadOnly = plugin.read_only_enforced !== false;
  const checksRow = el(
    "div",
    { class: "plugin-setup-checks" },
    supportsReadOnly ? el(
      "label",
      { class: "plugin-check-label", attrs: { for: roId } },
      el("input", {
        type: "checkbox",
        id: roId,
        checked: Boolean(state.read_only),
        disabled: Boolean(saving),
        on: {
          change: (ev) => {
            state.read_only = ev.target.checked;
            notify();
          },
        },
      }),
      el("span", { text: "Start the plugin in read-only mode" }),
    ) : null,
    !isEdit
      ? el(
          "label",
          { class: "plugin-check-label", attrs: { for: allowRoId } },
          el("input", {
            type: "checkbox",
            id: allowRoId,
            checked: Boolean(state.allow_read_only_tools),
            disabled: Boolean(saving),
            on: {
              change: (ev) => {
                state.allow_read_only_tools = ev.target.checked;
                notify();
              },
            },
          }),
          el("span", { text: "Let Eva run tools marked read-only without asking" }),
        )
      : null,
  );
  const hasTools = plugin.transport !== "none";
  let permissions = form;
  if (!isEdit && hasTools && !supportsReadOnly && quickGuide(plugin)) {
    const title = el("summary");
    const updateTitle = () => {
      const selected = (state.enabled_harnesses || []).length;
      title.textContent = "Permissions and sharing · " + (selected ? selected + " selected" : "Off") +
        (state.allow_read_only_tools ? " · Auto-approval on" : "");
    };
    updateTitle();
    permissions = el("div", { class: "plugin-permission-options" });
    const disclosure = el("details", { class: "plugin-setup-more", on: { change: updateTitle } }, title, permissions);
    disclosure.open = Boolean(state.allow_read_only_tools || state.enabled_harnesses?.length);
    form.append(disclosure);
  }
  if (hasTools && (supportsReadOnly || !isEdit)) permissions.append(checksRow);
  if (hasTools) permissions.append(el("small", {
    class: "hint",
    text: plugin.read_only_note || (supportsReadOnly
      ? "Read-only mode limits the actions the plugin offers. Turning it off can expose tools that make changes."
      : "This plugin has no read-only mode. Its tools may make changes."),
  }));
  if (hasTools && !isEdit) {
    permissions.append(el("small", {
      class: "hint",
      text: "The plugin labels its own tools. Leave automatic approval off to review them individually under Tool permissions.",
    }));
  }

  // Enabled engines/harnesses checkboxes
  const enabledSet = new Set(Array.isArray(state.enabled_harnesses) ? state.enabled_harnesses : []);
  const harnessesWrap = el(
    "div",
    { class: "plugin-harnesses-block" },
    el("span", { class: "field-label", text: "Share this account with" }),
    el(
      "div",
      { class: "plugin-harness-pills" },
      PLUGIN_HARNESS_OPTIONS.map((opt) => {
        const cid = prefix + "-h-" + opt.id;
        return el(
          "label",
          { class: "plugin-harness-pill", attrs: { for: cid } },
          el("input", {
            type: "checkbox",
            id: cid,
            checked: enabledSet.has(opt.id),
            disabled: Boolean(saving),
            on: {
              change: (ev) => {
                if (ev.target.checked) enabledSet.add(opt.id);
                else enabledSet.delete(opt.id);
                state.enabled_harnesses = Array.from(enabledSet);
                notify();
              },
            },
          }),
          el("span", { text: opt.label }),
        );
      }),
    ),
  );
  if (hasTools) {
    permissions.append(harnessesWrap, el("small", {
      class: "hint",
      text: "Leave everything off to check the connection first. FreeHand can call the whole server without asking. Project preferences are separate from Chat. For OMP or Pi Chat, save tool permissions and choose what to share under each engine.",
    }));
  }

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
        disabled: Boolean(saving),
        text: saving ? (isEdit ? "Saving…" : "Saving and connecting…") : isEdit ? "Save changes" : "Save & Connect",
        attrs: { "data-plugin-save-account": isEdit ? existingAccount.id : plugin.id },
      }),
      onCancel
        ? el("button", {
            class: "btn sm quiet",
            type: "button",
            disabled: Boolean(saving),
            text: "Cancel",
            on: { click: () => onCancel(formKey) },
          })
        : null,
    ),
  );

  return form;
}

function buildConnectedAccountCard({
  plugin,
  account,
  toolsState,
  draftAllowed,
  toolsExpanded,
  savingTools,
  savedToolsMsg,
  saveToolsErr,
  testResult,
  editing,
  editDraft,
  editSaving,
  editError,
  confirmDelete,
  deleting,
  togglingHarness,
  actionError,
  onTestAccount,
  onOpenEditAccount,
  onCancelEditAccount,
  onChangeAccountDraft,
  onSubmitAccountForm,
  onToggleAccountTools,
  onToggleTool,
  onSelectTools,
  onSaveTools,
  onToggleHarness,
  onShareChatTools, onApplySharing,
  onRequestDeleteAccount,
  onCancelDeleteAccount,
  onConfirmDeleteAccount,
}) {
  const accId = account.id;
  const missing = plugin.setup?.missing_launcher;
  const unverified = account.key_state === "unknown" && !testResult?.ok && !toolsState?.data?.reachable;
  const ready = Boolean((testResult?.ready ?? account.ready) && !account.needs_key && !missing && !unverified);
  const showTools = Boolean(toolsExpanded);
  const testing = Boolean(testResult?.loading);
  const checking = testing || toolsState?.loading;
  const checkedAt = testResult?.checkedAt ?? toolsState?.checkedAt;
  const listed = toolsState?.data?.reachable === true;
  const passed = testResult ? testResult.ok : listed;
  const settingsOnly = plugin.transport === "none" || testResult?.ready === false ||
    (testResult && passed && testResult.tools_count == null);
  const checkLabel = settingsOnly ? "Settings" : "Connection";
  const setup = missing ? "Needs " + missing : unverified ? "Key unverified" :
    ready ? "Configured" : account.needs_key ? "Needs key" : "Needs setup";
  const busy = Boolean(testing || deleting || editSaving || togglingHarness);

  const card = el(
    "div",
    {
      class: "plugin-account-card",
      attrs: { "data-plugin-account-card": accId },
    },
    el(
      "div",
      { class: "plugin-account-head" },
      el(
        "div",
        { class: "plugin-account-title-wrap" },
        mark(!ready || (checkedAt && !passed) ? "warn" : "idle"),
        el("span", {
          class: "plugin-account-title",
          text: account.label || account.name || accId,
        }),
        !account._synthetic
          ? el("code", { class: "plugin-account-id", text: accId })
          : null,
      ),
      el(
        "div",
        { class: "plugin-account-badges" },
        chip(setup, ready ? "" : "warn"),
        account.read_only && plugin.read_only_enforced !== false ? chip("Read only") : null,
      ),
    ),
  );

  if (!account._synthetic) {
    card.append(
      el(
        "div",
        { class: "plugin-account-actions" },
        el("button", {
          class: "btn sm",
          type: "button",
          disabled: busy || Boolean(toolsState?.loading) || Boolean(savingTools),
          text: testing ? "Checking…" : plugin.transport === "none" ? "Check settings" : "Test connection",
          attrs: { "data-plugin-test-account": accId },
          on: { click: () => onTestAccount && onTestAccount(accId) },
        }),
        el("button", {
          class: "btn sm",
          type: "button",
          disabled: busy,
          text: editing ? "Close edit" : "Edit",
          attrs: { "data-plugin-edit-account": accId },
          on: {
            click: () => {
              if (editing && onCancelEditAccount) onCancelEditAccount("edit:" + accId);
              else if (onOpenEditAccount) onOpenEditAccount(plugin, account);
            },
          },
        }),
        plugin.transport !== "none" ? el("button", {
          class: "btn sm",
          type: "button",
          disabled: busy,
          text: showTools ? "Hide tools" : "Tool permissions",
          attrs: { "data-plugin-tools-toggle": accId },
          on: { click: () => onToggleAccountTools && onToggleAccountTools(accId, !showTools) },
        }) : null,
        el("button", {
          class: "btn sm quiet",
          type: "button",
          disabled: busy,
          text: deleting ? "Removing…" : "Remove",
          attrs: { "data-plugin-remove-account": accId },
          on: { click: () => onRequestDeleteAccount && onRequestDeleteAccount(accId) },
        }),
      ),
    );

    // Inline harness/engine toggles
    const enabledSet = new Set(
      Array.isArray(account.enabled_harnesses) ? account.enabled_harnesses : [],
    );
    if (plugin.transport !== "none") card.append(
      el(
        "div",
        { class: "plugin-harness-pills is-compact", attrs: { "aria-label": "Account sharing" } },
        el("span", { class: "plugin-harness-caption", text: "Share with" }),
        PLUGIN_HARNESS_OPTIONS.map((opt) => {
          const id = "acc-h-" + accId + "-" + opt.id;
          return el(
            "label",
            { class: "plugin-harness-pill", attrs: { for: id } },
            el("input", {
              type: "checkbox",
              id,
              checked: enabledSet.has(opt.id),
              disabled: busy || editing,
              on: {
                change: (ev) =>
                  onToggleHarness && onToggleHarness(account, opt.id, ev.target.checked),
              },
            }),
            el("span", { text: opt.label }),
          );
        }),
      ),
    );
    if (plugin.transport !== "none") card.append(el("small", {
      class: "hint",
      text: "FreeHand can call the whole server without asking. Eva omits shared servers in Safe or Plan mode, sandboxed projects and read-only or draft agents. Project switches are separate from Chat. These settings do not connect plugins to Work.",
    }));
    if (enabledSet.has("eva") && account.eva_allowed_by_config === false) {
      card.append(notice("warn",
        'The main assistant cannot use this account. To grant access, add "' + accId +
        '" to the plugins list under [agents.eva] in eva.toml and restart Eva.'));
    }
    if (account.freehand_chat_only && enabledSet.has("freehand")) {
      card.append(el("small", {
        class: "hint",
        text: "This older account is available in FreeHand chat only. Project launches still require separate permission.",
      }));
    }
  }

  if (confirmDelete) {
    card.append(
      el(
        "div",
        { class: "plugin-delete-confirm", attrs: { role: "alert" } },
        el("span", {
          text:
            "Remove \"" +
            (account.label || account.name || accId) +
            "\" and delete its stored credentials?",
        }),
        el(
          "div",
          { class: "actions" },
          el("button", {
            class: "btn sm danger",
            type: "button",
            disabled: Boolean(deleting),
            text: deleting ? "Removing…" : "Yes, remove",
            attrs: { "data-plugin-confirm-delete": accId },
            on: { click: () => onConfirmDeleteAccount && onConfirmDeleteAccount(accId) },
          }),
          el("button", {
            class: "btn sm",
            type: "button",
            disabled: Boolean(deleting),
            text: "Cancel",
            on: { click: () => onCancelDeleteAccount && onCancelDeleteAccount() },
          }),
        ),
      ),
    );
  }

  if (actionError) {
    card.append(notice("danger", actionError));
  }

  if (!account._synthetic) {
    const count = testResult ? testResult.tools_count : toolsState?.data?.tools?.length;
    const summary = checking ? "Checking…" : !checkedAt ? "Not checked in this session" :
      checkLabel + " check " + (passed ? "passed" : "failed") + " · " + new Date(checkedAt).toLocaleString();
    const tools = passed && Number.isInteger(count) ? " · " + count + (count === 1 ? " tool" : " tools") : "";
    card.append(el("p", {
      class: "hint",
      attrs: { role: "status", "data-plugin-check": accId },
      text: summary + (checking ? "" : tools),
    }));
    if (!checking && passed && Number.isInteger(count)) {
      const next = {
        "firecrawl-free": "Firecrawl can still decline anonymous requests. If a public search fails, use the API key or Exa options above.",
        github: toolsState?.data?.tools?.some((t) => t.name === "get_file_contents")
          ? "Share get_file_contents to let Chat read repository files." : "",
        playwright: "This check lists tools without opening Chrome. After sharing, ask the agent to read the title of a test page.",
        "chrome-devtools": "This check lists tools without opening Chrome. After sharing, ask the agent to inspect a test page’s console.",
        blender: "This check lists tools without opening Blender. Scene tools need Blender. Live tools also need its MCP add-on.",
      }[plugin.id];
      if (next) card.append(el("p", { class: "hint", text: next }));
    }
    if (testResult && !testing && !passed) {
      card.append(notice("warn", (testResult.detail || "Could not check this plugin.") +
        (listed && showTools ? " The tool list below is from an earlier check." : "")));
    } else if (testResult && listed && showTools && Number.isInteger(count) && count !== toolsState.data.tools.length) {
      card.append(notice("warn", "The tool count changed. Reload the page before editing permissions."));
    }
  }

  if (editing) {
    card.append(
      buildPluginAccountForm({
        plugin,
        existingAccount: account,
        draft: editDraft,
        saving: editSaving,
        error: editError,
        onChangeDraft: onChangeAccountDraft,
        onSubmit: onSubmitAccountForm,
        onCancel: onCancelEditAccount,
      }),
    );
  }

  const tools = listed && passed && !checking &&
    (testResult?.tools_count == null || testResult.tools_count === toolsState.data.tools.length)
    ? toolsState.data.tools : [];
  const batch = plugin.transport !== "none" && onApplySharing && !account._synthetic && ready &&
    tools.length && [account.allowed_tools, account.omp_chat_tools, account.pi_chat_tools].every(Array.isArray);
  const individual = batch ? el("details", { class: "plugin-individual" },
    el("summary", { text: "Individual permissions" })) : card;
  if (batch) {
    const dirty = draftAllowed instanceof Set && tools.some((t) => draftAllowed.has(t.name) !== !!t.allowed);
    card.append(el("div", { class: "plugin-guide-meta" },
      el("button", { class: "btn primary sm", type: "button", text: "Choose Chat tools",
        attrs: { "data-plugin-sharing": accId },
        disabled: busy || savingTools || editing || dirty || confirmDelete,
        on: { click: () => reviewSharing(account, tools, onApplySharing, pluginToolSummary) } }),
      el("span", { class: "hint", text: dirty ? "Save your tool edits first." :
        "Allowed " + account.allowed_tools.length + " · OMP " + account.omp_chat_tools.length + " · Pi " + account.pi_chat_tools.length })),
      individual);
    individual.open = dirty || Boolean(saveToolsErr || savedToolsMsg);
  }
  if (plugin.transport !== "none" && onShareChatTools) {
    for (const engine of ["omp", "pi"]) {
      if (Array.isArray(account[engine + "_chat_tools"])) {
        individual.append(chatSharing(engine, account, tools, busy || editing || savingTools, onShareChatTools));
      }
    }
  }

  if (showTools && (!testing || listed)) {
    individual.append(
      buildPluginToolsSection({
        accountId: accId,
        savedGrants: account.allowed_tools,
        pluginLabel: account.label || plugin.label || plugin.id,
        // A later test can verify the connection without refreshing the switch list.
        toolsState: testResult && !listed ? null : toolsState,
        draftAllowed,
        saving: savingTools,
        savedMessage: savedToolsMsg,
        saveError: saveToolsErr,
        onToggleTool,
        onSelectTools,
        onSaveTools,
        onRetry: () => onToggleAccountTools && onToggleAccountTools(accId, true),
      }),
    );
  }

  return card;
}

function pluginToolSummary(tool) {
  const text = tool.summary?.trim();
  if (!text) return null;
  if (text.length <= 120 && !text.includes("\n")) return el("span", { class: "plugin-tool-summary", text });
  const firstLine = text.split("\n", 1)[0].trim();
  const preview = firstLine.length <= 84 ? firstLine : firstLine.slice(0, 84).replace(/\s+\S*$/, "") || firstLine.slice(0, 84);
  return el(
    "details",
    { class: "plugin-tool-summary" },
    el("summary", { attrs: { "aria-label": "Full description for " + (tool.title || tool.name) } },
      el("span", { class: "plugin-tool-preview", text: preview + "… " }),
      el("span", { class: "plugin-tool-expand", text: "Full description" }),
    ),
    el("div", { text }),
  );
}

function buildPluginToolsSection({
  accountId,
  savedGrants,
  pluginLabel,
  toolsState,
  draftAllowed,
  saving,
  savedMessage,
  saveError,
  onToggleTool,
  onSelectTools,
  onSaveTools,
  onRetry,
}) {
  const wrap = el("div", {
    class: "plugin-tools-box",
    attrs: { "data-plugin-tools-account": accountId },
  });

  wrap.append(el("div", { class: "group-label plugin-tools-heading", text: "Tools" }));

  if (toolsState && toolsState.loading) {
    wrap.append(el("p", {
      class: "hint",
      attrs: { role: "status" },
      text: "Loading tools… The first start may take a minute.",
    }));
    return wrap;
  }

  const report = toolsState && toolsState.data;
  if (!report || report.reachable === false) {
    if (toolsState) {
      const reason = toolsState.error || toolsState.message || report?.error ||
        (pluginLabel || accountId) + " is not reachable right now.";
      if (savedMessage) wrap.append(notice("ok", savedMessage));
      wrap.append(el("p", { class: "plugin-tools-message", text: reason }));
    }
    wrap.append(el("button", {
      type: "button",
      class: "btn sm",
      attrs: { "data-plugin-retry-tools": accountId },
      text: toolsState ? "Retry loading tools" : "Load tools",
      on: { click: onRetry },
    }));
    return wrap;
  }

  const tools = Array.isArray(report.tools) ? report.tools : [];
  if (!tools.length) {
    wrap.append(
      el("p", {
        class: "plugin-tools-message",
        text: "This plugin does not expose any configurable tools.",
      }),
    );
    return wrap;
  }

  const allowedSet = draftAllowed instanceof Set
    ? draftAllowed
    : new Set(tools.filter((t) => t && t.allowed).map((t) => t.name));

  const hasReadOnly = tools.some((tool) => tool?.reads_only);
  const dirty = tools.some((tool) => tool?.name && Boolean(tool.allowed) !== allowedSet.has(tool.name));
  const visible = new Set(tools.map((tool) => tool?.name));
  const hidden = Array.isArray(savedGrants) ? savedGrants.filter((name) => !visible.has(name)) : [];
  function save(ev) {
    if (!hidden.length) return onSaveTools(accountId);
    // Saving replaces the full account list. Do not silently drop grants
    // hidden by the current mode, or copy unseen names into the request.
    const button = ev.currentTarget;
    wrap.querySelector("[data-review-hidden-tools]")?.remove();
    const cancel = el("button", {
      type: "button", class: "btn sm", text: "Cancel",
      on: { click: () => { review.remove(); button.focus(); } },
    });
    const review = el("div", {
      class: "plugin-delete-confirm",
      attrs: { role: "alert", "data-review-hidden-tools": accountId },
    },
      el("span", { text: "The last account report listed tools missing here. Saving removes any remaining automatic approvals for " + hidden.join(", ") + "." }),
      el("div", { class: "actions" }, cancel, el("button", {
        type: "button", class: "btn sm danger", text: "Save and remove hidden approvals",
        on: { click: () => onSaveTools(accountId) },
      })),
    );
    button.parentElement.after(review);
    cancel.focus();
  }
  const actions = () => {
    const select = (selection, text) => el("button", {
      class: "btn sm",
      type: "button",
      disabled: Boolean(saving),
      attrs: { "data-plugin-tools-select": selection },
      text,
      on: { click: () => onSelectTools(accountId, selection) },
    });
    return el(
      "div",
      { class: "plugin-tools-actions" },
      select("all", "Select all"),
      hasReadOnly ? select("read-only", "Allow tools marked read-only") : null,
      select("none", "Clear all"),
      el("button", {
        class: "btn sm primary",
        type: "button",
        disabled: Boolean(saving),
        text: saving ? "Saving…" : "Save",
        on: { click: save },
      }),
      el("span", {
        class: "hint",
        text: allowedSet.size + " of " + tools.length + " selected" + (dirty ? " · Unsaved changes" : ""),
      }),
    );
  };
  wrap.append(el("p", {
    class: "hint",
    text: "Save replaces this account’s automatic approvals with the selected tools. Select all can include tools that change or delete data. Read-only labels come from the plugin.",
  }), el("p", {
    class: "hint",
    text: "Select all covers only the tools listed here. It grants no engine access and shares no additional tools with OMP or Pi Chat. These checkboxes do not limit FreeHand.",
  }), actions());
  if (saveError) wrap.append(notice("danger", saveError));
  else if (savedMessage) wrap.append(notice("ok", savedMessage));
  const list = el("ul", { class: "plugin-tools-list" });
  for (const tool of tools) {
    if (!tool || !tool.name) continue;
    const switchId = "plugin-tool-" + accountId + "-" + tool.name;
    const isAllowed = allowedSet.has(tool.name);
    list.append(
      el(
        "li",
        { class: "plugin-tool-row" },
        el(
          "div",
          { class: "plugin-tool-main" },
          el(
            "div",
            { class: "plugin-tool-head" },
            el("span", { class: "plugin-tool-title", text: tool.title || tool.name }),
            tool.reads_only ? chip("Read only") : null,
          ),
          pluginToolSummary(tool),
        ),
        el(
          "label",
          { class: "plugin-tool-switch", attrs: { for: switchId } },
          el("input", {
            type: "checkbox",
            id: switchId,
            class: "plugin-tool-switch-input",
            checked: isAllowed,
            disabled: Boolean(saving),
            attrs: {
              role: "switch",
              "aria-checked": String(isAllowed),
              "aria-label": (tool.title || tool.name) + " may run without asking",
            },
            on: {
              change: (ev) => onToggleTool(accountId, tool.name, ev.target.checked),
            },
          }),
          el("span", { class: "plugin-tool-switch-track", attrs: { "aria-hidden": "true" } }),
          el("span", { class: "plugin-tool-switch-label", text: "May run without asking" }),
        ),
      ),
    );
  }

  wrap.append(list);
  if (tools.length > 4) {
    wrap.append(actions());
    if (saveError || savedMessage) {
      wrap.append(el("span", { class: "hint", text: saveError || savedMessage }));
    }
  }

  return wrap;
}

const COMMON_PLUGINS = [
  ["playwright", "Playwright"], ["chrome-devtools", "Chrome DevTools"], ["blender", "Blender"],
  ["free-search", "Web search"], ["firecrawl-free", "Firecrawl"], ["github", "GitHub"],
  ["slack", "Slack"], ["notion", "Notion"],
];

function setupLink(href, text) {
  if (!/^https:\/\//.test(href)) return null;
  return el("a", { href, text, target: "_blank", rel: "noopener noreferrer" });
}

function quickGuide(plugin) {
  return Boolean(plugin.setup) && ["playwright", "chrome-devtools", "blender", "firecrawl-free", "firecrawl-cloud", "free-search"].includes(plugin.id);
}

function pluginSetupGuide(plugin, onRetry, alternatives, review) {
  const s = plugin.setup;
  const guide = el("div", { class: "plugin-guide" });
  const auth = { none: "No key", token: "Key required", "server-login": "Sign in with provider" };
  const platform = { macos: "macOS", linux: "Linux", windows: "Windows" }[s.host_os];
  const host = s.launcher ? (platform || "Eva host") + " · " + s.launcher :
    plugin.transport === "http" ? "Hosted server" : "Trigger only";
  const version = ["hosted", "builtin"].includes(s.version) ? "" : s.version;
  guide.append(el("div", { class: "plugin-guide-meta" },
    chip(host), chip(auth[s.auth] || "Check sign-in"), [s.publisher, version].filter(Boolean).join(" · "),
    setupLink(s.docs_url, "Setup guide ↗"),
    setupLink(s.application_url, plugin.id === "blender" ? "Get Blender ↗" :
      plugin.id === "firecrawl-cloud" ? "Get an API key ↗" : "Get Chrome ↗"),
  ));
  if (s.missing_launcher) {
    const runtime = s.missing_launcher;
    const installer = setupLink(s.launcher_docs_url,
      ["node", "npx"].includes(runtime) ? "Get Node.js ↗" : runtime === "git" ? "Install Git ↗" : "Install uv ↗");
    const hint = runtime === "eva"
      ? "Install the Eva CLI beside eva-d on the computer running Eva."
      : "Eva cannot find " + runtime + ". Install it on the computer running Eva and restart Eva if the PATH has changed.";
    guide.append(notice("warn", hint, { actions: [
      installer, el("button", { class: "btn sm", type: "button", text: "Check again", on: { click: () => onRetry?.() } }),
    ] }));
  }
  if (["npx", "uvx"].includes(s.launcher)) {
    guide.append(el("span", { text: "Connecting can download and run this package on the computer running Eva." }));
  }
  const steps = quickGuide(plugin) && Array.isArray(plugin.setup_steps) ? plugin.setup_steps.filter(Boolean) : [];
  if (steps.length) guide.append(el("span", { text: steps[0] }));
  const more = quickGuide(plugin) ? el("div", { class: "plugin-permission-options" }) : guide;
  if (steps.length > 1) {
    more.append(el("ol", { class: "plugin-setup-steps" }, steps.slice(1).map((text) => el("li", { text }))));
  }
  if (quickGuide(plugin) || ["browser", "search"].includes(String(plugin.category).toLowerCase())) {
    more.append(el("span", { text: "Compatible Chat engines include Eva Native, default FreeHand, OMP and Pi with an API connection. OMP and Pi each require explicit sharing. Agent policy still applies. These settings do not add tools to Work." }));
    if (["playwright", "chrome-devtools"].includes(plugin.id)) {
      if (s.host_os === "linux") more.append(el("span", { text: "Linux runs stable Chrome or a supported system Chromium package without a window." }));
      if (s.host_os === "windows") more.append(el("span", { text: "On Windows, install Node.js with npm so node.exe and npx.cmd share the same folder." }));
      more.append(el("span", { text: "In Pi and OMP Safe mode, browser navigation needs a read-only label. These servers currently omit that label for navigation." }));
    }
  }
  if (s.network) more.append(el("span", {}, el("strong", { text: "Network  " }), s.network));
  if (s.scopes_note) guide.append(el("span", { text: s.scopes_note }));
  if (plugin.id === "firecrawl-free") {
    const choices = [
      ["firecrawl-cloud", "Use Firecrawl with an API key"],
      ["free-search", "Try Exa web search"],
    ].filter(([id]) => alternatives.some((p) => p.id === id));
    if (choices.length) guide.append(el("div", { class: "plugin-guide-meta" },
      choices.map(([id, text]) => el("button", { class: "btn sm", type: "button", text,
        attrs: { "data-plugin-alternative": id }, on: { click: () => review(id) } }))));
  }
  if (s.warning) guide.append(notice("warn", s.warning));
  if (s.login?.length) guide.append(el("span", { text: "Run the provider sign-in command on the computer running Eva." }), commandBox(s.login.join(" ")));
  more.append(el("small", { class: "hint", text: plugin.transport === "none"
    ? "This connection supports triggers. Checking settings does not contact the server."
    : "A successful connection check lists tools. It does not run them or verify access to a particular page, file or app." }));
  if (more !== guide) {
    guide.append(el("details", { class: "plugin-setup-more" },
      el("summary", { text: "Setup steps and compatible Chat engines" }), more));
  }
  return guide;
}

function chatSharing(engine, account, tools, disabled, save) {
  const label = CHAT_ENGINES[engine];
  const shared = new Set(account[engine + "_chat_tools"]);
  const approved = new Set(account.allowed_tools || []);
  const available = new Set(tools.filter((t) => t.allowed && approved.has(t.name)).map((t) => t.name));
  const readOnly = new Set(tools.filter((t) => t.reads_only).map((t) => t.name));
  const names = new Set([...available, ...shared]);
  const details = el("details", { class: "plugin-chat-sharing", attrs: { ["data-" + engine + "-sharing"]: account.id } },
    el("summary", { text: label + " Chat · " + (shared.size ? shared.size + " shared" : "Off") }),
    engine === "pi" ? el("p", { class: "hint", text: "Native Pi Chat requires an API connection. Its sharing choices are independent of OMP." }) : null,
    el("p", { class: "hint", text: "Only share tools you trust to run without asking. Their results go to the selected Chat model, including an API connection. Sharing applies to each agent whose policy permits this account." }),
    el("p", { class: "hint", text: "Safe mode and read-only or draft agents require the server’s read-only label. Plan mode, sandboxed projects and saved CLI profiles receive no Eva tools through this bridge." }),
  );
  if (!available.size) {
    details.append(el("p", { class: "hint", text: "Open Tool permissions, choose tools that may run without asking and save them first." }));
  }
  if (!names.size) return details;
  const form = el("form", { class: "plugin-chat-sharing-options", on: { submit: (ev) => {
    ev.preventDefault();
    if (!disabled) save(account, engine, new FormData(form).getAll("shared"));
  } } });
  const count = el("span", { class: "hint", attrs: { "aria-live": "polite" } });
  const updateCount = () => {
    count.textContent = form.querySelectorAll("input:checked").length + " selected";
  };
  form.addEventListener("change", updateCount);
  if (available.size > 1) {
    const select = (choice, text) => el("button", {
      class: "btn sm", type: "button", text, disabled, attrs: { "data-chat-select": choice },
      on: { click: () => {
        for (const box of form.querySelectorAll("input:enabled")) {
          box.checked = available.has(box.value) &&
            (choice === "all" || (choice === "read" && readOnly.has(box.value)));
        }
        updateCount();
      } },
    });
    form.append(el("div", { class: "plugin-guide-meta" },
      select("all", "Select approved tools"),
      [...available].some((name) => readOnly.has(name)) ? select("read", "Select read-only tools") : null,
      select("clear", "Clear selection"),
    ), el("span", { class: "hint", text: "These buttons replace the selection using only listed, approved tools. Review the choices before saving. New tools stay off." }));
  }
  for (const name of names) {
    const unsupported = engine === "pi" && !/^[a-zA-Z0-9_.-]+$/.test(name);
    form.append(el("label", { class: "plugin-check-label" },
      el("input", { type: "checkbox", name: "shared", value: name, checked: shared.has(name), disabled: disabled || unsupported }),
      el("code", { text: name }), unsupported ? chip("Unsupported in Pi", "warn") : !available.has(name) ? chip("Unverified", "warn") :
        readOnly.has(name) ? null : chip("Excluded in Safe mode", "warn"),
    ));
  }
  updateCount();
  form.append(el("div", { class: "actions" },
    count,
    el("button", { class: "btn sm primary", type: "submit", disabled, text: "Save " + label + " sharing" }),
    shared.size ? el("button", { class: "btn sm", type: "button", disabled, text: "Stop sharing", attrs: { "data-chat-stop": engine }, on: { click: () => save(account, engine, []) } }) : null,
  ));
  details.append(form);
  return details;
}

const CHAT_ENGINES = {
  harness: "Eva Native", freehand: "FreeHand", omp: "OMP", pi: "Pi",
  classic: "Classic", claude: "Claude", codex: "Codex", agy: "Antigravity",
};

function pluginAccess({ plugins, agents, availableAgents, selection, toolsByAccount, tests, onSelect, review }) {
  const rows = plugins.flatMap((plugin) => pluginAccountsList(plugin).map((account) => ({ plugin, account })));
  const quick = COMMON_PLUGINS.filter(([id]) => plugins.some((p) => p.id === id && !p.added));
  if (!rows.length && !quick.length) return null;
  const section = panel(rows.length ? "Chat access" : "Set up a plugin", { id: "plugin-access" });
  if (rows.length) {
    const agent = agents.find((a) => a.id === selection?.agent) || agents.find((a) => a.id === "eva") || agents[0];
    const engine = selection?.engine || agent?.engine || "harness";
    const scoped = ["omp", "pi"].includes(engine);
    const options = Object.keys(CHAT_ENGINES);
    if (!options.includes(engine)) options.push(engine);
    const unavailable = availableAgents.find((a) => a.id === engine)?.available === false;
    const pick = (label, current, choices, change) => el("label", { class: "plugin-access-picker" }, label,
      el("select", { attrs: { "aria-label": label }, on: { change: (ev) => change(ev.target.value) } },
        choices.map(([value, text]) => el("option", { value, text, selected: current === value }))));
    const filters = el("div", { class: "plugin-guide-meta" },
      agent ? pick("Agent", agent.id, agents.map((a) => [a.id, a.name || a.id]),
        (id) => onSelect?.({ agent: id })) : null,
      pick("Chat engine", engine, options.map((id) => [id, (CHAT_ENGINES[id] || id) + (agent?.engine === id ? " · default" : "")]),
        (id) => onSelect?.({ agent: agent?.id, engine: id })),
    );
    section.body.append(filters);
    const description = engine === "freehand"
      ? "Default FreeHand Chat can call every tool on a shared server without asking. Eva omits servers in Safe or Plan mode, sandboxed projects, read-only or draft agents, saved CLI profiles and the text fallback. FreeHand requires macOS, Linux or WSL."
      : scoped
        ? (engine === "pi" ? "Native Pi Chat requires an API connection and its own shared tools. " :
          "Default OMP Chat and API connections receive only shared tools. ") +
          "Safe mode and restricted agents require a read-only label. Work, Plan mode, sandboxed projects and saved CLI profiles are excluded."
        : engine === "harness"
          ? "Eva Native can ask before using a tool. Saved approvals let it run individual tools without asking."
          : "This Chat engine receives no plugin accounts through Eva. Select a different engine here to preview its access.";
    section.body.append(el("p", { class: "hint", text: description }),
      el("p", { class: "hint" },
        unavailable ? (CHAT_ENGINES[engine] || engine) + " is unavailable. " : "This preview shows saved permissions. ",
        el("a", { href: "#/models?tab=agents", text: "Check engines and sign-in in Models" })));
    const accounts = el("div", { class: "plugin-access-rows", attrs: { "aria-live": "polite" } });
    for (const { plugin, account } of rows) {
      const tools = toolsByAccount[account.id];
      const test = tests[account.id];
      const listed = tools?.data?.reachable && Array.isArray(tools.data.tools) ? tools.data.tools : null;
      const checkFailed = test ? !test.loading && !test.ok : Boolean(tools?.error);
      const changed = listed && Number.isInteger(test?.tools_count) && listed.length !== test.tools_count;
      const enabled = account.enabled_harnesses || [];
      const grants = scoped ? account[engine + "_chat_tools"] || [] : account.allowed_tools || [];
      let reason = "";
      if (plugin.transport === "none") reason = "Triggers only";
      else if (agent?.enabled === false) reason = "Agent disabled";
      else if (!scoped && !["harness", "freehand"].includes(engine)) reason = "Unavailable in this engine";
      else if (agent && !agent.policy_accounts?.includes(account.id)) reason = "Agent policy excludes this account";
      else if (!agent && account.eva_allowed_by_config === false) reason = "Main assistant policy excludes this account";
      else if (engine === "freehand" && agent?.freehand_server_access === false) reason = "FreeHand sharing blocked by safety level, agent restrictions or platform";
      else if (engine === "freehand" && !enabled.includes("freehand")) reason = "FreeHand off";
      else if (scoped && !grants.length) reason = CHAT_ENGINES[engine] + " sharing off";
      else if (engine === "harness" && !enabled.includes("eva")) reason = "Eva Native off";
      const missing = plugin.setup?.missing_launcher;
      const status = missing ? "Needs " + missing : account.needs_key ? "Needs key" :
        tools?.loading || test?.loading ? "Checking…" : checkFailed ? "Check failed" :
        changed ? "Tool list changed" : listed ? "Listed " + listed.length + " tools" :
        test?.ok ? "Check passed" : account.key_state === "unknown" ? "Key unverified" :
        account.ready ? "Connection unchecked" : "Needs setup";
      const valid = listed && !missing && !account.needs_key && !checkFailed && !changed && !test?.loading;
      const toolNames = valid ? listed.filter((t) => !scoped ||
        (grants.includes(t.name) && (!agent?.[engine + "_read_only"] || t.reads_only))).map((t) => t.name) : [];
      const sharedNote = grants.length + " shared" + (valid && toolNames.length !== grants.length
        ? " · " + toolNames.length + " eligible on this list" : "");
      const note = reason || (engine === "freehand" ? "Server enabled" :
        scoped ? sharedNote : "Enabled · " + grants.length + " approved");
      const summary = el("div", { class: "plugin-access-main" },
        el("strong", { text: plugin.label + " · " + (account.label || account.name || account.id) }),
        el("span", { class: "hint", text: note + (plugin.transport !== "none" ? " · " + status : "") }));
      if (agent && reason === "Agent policy excludes this account") {
        summary.append(el("span", { class: "hint" }, "Review ",
          el("code", { text: "[agents." + agent.id + "].plugins" }),
          " in eva.toml for account ", el("code", { text: account.id })));
      }
      if (!reason) {
        const names = valid ? toolNames : engine === "freehand" ? [] : grants;
        if (names.length) summary.append(el("details", {},
          el("summary", { text: valid ? "Listed tools (" + names.length + ")" : "Saved permissions (" + names.length + ")" }),
          el("div", { class: "plugin-access-names" }, names.map((name) =>
            el("code", { text: name + (valid && engine === "harness" && grants.includes(name) ? " · approved" : "") })))));
        else if (valid && engine === "omp") summary.append(el("span", { class: "hint", text: "No shared tools match the current list and policy." }));
      }
      accounts.append(el("div", { class: "plugin-access-row", attrs: { "data-plugin-access": account.id } },
        summary, el("button", { class: "btn sm", type: "button", text: "Review", attrs: { "aria-label": "Review " + plugin.label + " " + account.label },
          on: { click: () => review(plugin.id, account.id) } })));
    }
    section.body.append(accounts);
  }
  if (quick.length) {
    section.body.append(el("div", { class: "plugin-guide-meta" },
      el("span", { class: "hint", text: "Quick setup" }),
      quick.map(([id, label]) => el("button", {
        type: "button", class: "btn sm", text: label, attrs: { "data-plugin-setup": id }, on: { click: () => review(id) },
      }))));
  }
  return section.el;
}

function buildPluginsSection({
  agents, availableAgents, selection, onSelectAccess, onShareChatTools, onApplySharing, onRetry,
  plugins,
  searchQuery,
  expandedPluginIds,
  pluginToolsByAccount = {},
  pluginToolDrafts = {},
  pluginToolsSaving = {},
  pluginToolsSaved = {},
  pluginToolsSaveErrors = {},
  pluginToolsOpenByAccount = {},
  pluginFormOpenIds = null,
  pluginEditAccountId = "",
  pluginFormDrafts = {},
  pluginFormSavingKey = "",
  pluginFormErrors = {},
  pluginAccountNotice = "",
  pluginTestResults = {},
  pluginConfirmDeleteId = "",
  pluginDeletingAccountId = "",
  pluginTogglingHarnessId = "",
  pluginAccountActionErrors = {},
  onTogglePlugin,
  onTogglePluginTool,
  onSelectPluginTools,
  onSavePluginTools,
  onSearchChange,
  onOpenAddAccount,
  onCloseAccountForm,
  onOpenEditAccount,
  onChangeAccountDraft,
  onSubmitAccountForm,
  onTestPluginAccount,
  onToggleAccountTools,
  onToggleAccountHarness,
  onRequestDeleteAccount,
  onCancelDeleteAccount,
  onConfirmDeleteAccount,
}) {
  const wrap = el("div", { class: "stack" });

  const searchInput = el("input", {
    type: "search",
    id: "plugins-search-input",
    class: "plugins-search-input",
    placeholder: "Search plugins, accounts and tools…",
    value: searchQuery || "",
    attrs: { "aria-label": "Search plugins by name or purpose" },
    on: {
      input: (ev) => onSearchChange(ev.target.value),
    },
  });

  wrap.append(
    el(
      "div",
      { class: "plugins-search-bar" },
      searchInput,
      el("a", {
        class: "btn sm quiet",
        id: "plugins-open-terminal",
        href: "#/terminal?preset=eva-plugins-list",
        text: "Open in Terminal",
      }),
    ),
  );

  if (pluginAccountNotice) {
    wrap.append(notice("ok", pluginAccountNotice));
  }

  const query = String(searchQuery || "").trim().toLowerCase();
  const list = Array.isArray(plugins) ? plugins : [];
  const filtered = query
    ? list.filter((p) => {
        const words = pluginAccountsList(p).flatMap((a) => [
          a.label, a.name, a.id, ...(a.allowed_tools || []),
          ...(pluginToolsByAccount[a.id]?.data?.tools || []).map((tool) => tool.name),
        ]);
        const hay = [p.label, p.id, p.summary, p.category, ...words].filter(Boolean).join(" ").toLowerCase();
        return hay.includes(query);
      })
    : list;

  if (!list.length) {
    const emptyPanel = panel("Plugins", { count: 0 });
    emptyPanel.body.append(empty("No plugins available"));
    wrap.append(emptyPanel.el);
    return wrap;
  }

  if (!filtered.length) {
    const noMatch = panel("Plugins", { count: 0 });
    noMatch.body.append(
      empty("No plugins match \"" + searchQuery.trim() + "\"", [
        el("button", {
          class: "btn sm",
          type: "button",
          text: "Clear search",
          on: { click: () => onSearchChange("") },
        }),
      ]),
    );
    wrap.append(noMatch.el);
    return wrap;
  }

  const review = (id, accountId) => {
    if (!filtered.some((plugin) => plugin.id === id)) onSearchChange?.("");
    onTogglePlugin?.(id, true);
    if (accountId && list.find((plugin) => plugin.id === id)?.transport !== "none") {
      onToggleAccountTools?.(accountId, true);
    }
    window.requestAnimationFrame(() => {
      const row = Array.from(document.querySelectorAll("[data-plugin-id]")).find((node) => node.dataset.pluginId === id);
      const card = Array.from(row?.querySelectorAll("[data-plugin-account-card]") || []).find((node) => node.dataset.pluginAccountCard === accountId);
      (card || row)?.scrollIntoView({ block: "start" });
      (card?.querySelector("button:not(:disabled)") || row?.querySelector("summary"))?.focus({ preventScroll: true });
    });
  };
  const access = pluginAccess({
    plugins: filtered, agents, availableAgents, selection, toolsByAccount: pluginToolsByAccount,
    tests: pluginTestResults, onSelect: onSelectAccess, review,
  });
  if (access) wrap.append(access);

  const byCategory = new Map();
  for (const plugin of filtered) {
    const cat = (plugin.category && plugin.category.trim()) || "Other";
    if (!byCategory.has(cat)) byCategory.set(cat, []);
    byCategory.get(cat).push(plugin);
  }

  for (const [category, items] of byCategory.entries()) {
    const p = panel(category, { count: items.length });
    const rows = el("div", { class: "rows" });
    for (const plugin of items) {
      const st = pluginStateInfo(plugin);
      const pluginId = plugin.id || plugin.label || "plugin";
      const accountId = pluginAccountId(plugin);
      const accounts = pluginAccountsList(plugin);
      const addCmd = "eva plugins add " + (plugin.id || "<plugin>") + " <account>";
      const isOpen = Boolean(expandedPluginIds && expandedPluginIds.has(pluginId));
      const addFormKey = "add:" + pluginId;
      const addFormOpen = Boolean(
        (pluginFormOpenIds && pluginFormOpenIds.has(pluginId)) || (!plugin.added && isOpen),
      );

      const body = el("div", { class: "disclosure-body" });

      if (isOpen) {
        if (plugin.setup) body.append(pluginSetupGuide(plugin, onRetry, list, review));
        // Connected accounts list
        if (accounts.length) {
          const accList = el("div", { class: "plugin-accounts-list" });
          for (const acc of accounts) {
            const toolsExpanded = pluginToolsExpanded(plugin, acc.id, pluginToolsOpenByAccount);
            accList.append(
              buildConnectedAccountCard({
                plugin,
                account: acc,
                toolsState: pluginToolsByAccount[acc.id] || null,
                draftAllowed: pluginToolDrafts[acc.id] || null,
                toolsExpanded,
                savingTools: Boolean(pluginToolsSaving[acc.id]),
                savedToolsMsg: pluginToolsSaved[acc.id] || "",
                saveToolsErr: pluginToolsSaveErrors[acc.id] || "",
                testResult: pluginTestResults[acc.id] || null,
                editing: pluginEditAccountId === acc.id,
                editDraft: pluginFormDrafts["edit:" + acc.id] || null,
                editSaving: pluginFormSavingKey === "edit:" + acc.id,
                editError: pluginFormErrors["edit:" + acc.id] || "",
                confirmDelete: pluginConfirmDeleteId === acc.id,
                deleting: pluginDeletingAccountId === acc.id,
                togglingHarness: pluginTogglingHarnessId === acc.id,
                actionError: pluginAccountActionErrors[acc.id] || "",
                onTestAccount: onTestPluginAccount,
                onOpenEditAccount,
                onCancelEditAccount: onCloseAccountForm,
                onChangeAccountDraft,
                onSubmitAccountForm,
                onToggleAccountTools,
                onToggleTool: onTogglePluginTool,
                onSelectTools: onSelectPluginTools,
                onSaveTools: onSavePluginTools,
                onToggleHarness: onToggleAccountHarness,
                onShareChatTools, onApplySharing,
                onRequestDeleteAccount,
                onCancelDeleteAccount,
                onConfirmDeleteAccount,
              }),
            );
          }
          body.append(accList);
        }

        // Add / Configure button & inline setup form
        if (addFormOpen) {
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
        } else {
          body.append(
            el(
              "div",
              { class: "plugin-add-bar" },
              el("button", {
                class: "btn sm primary",
                type: "button",
                text: plugin.added ? "Add another account" : "Configure",
                attrs: { "data-plugin-add-open": pluginId },
                on: { click: () => onOpenAddAccount && onOpenAddAccount(plugin) },
              }),
            ),
          );
        }
      }

      // Secondary collapsible CLI helper + Terminal jump (kept in disclosure body
      // so native <details> hides it while closed and tests/assistive tools can read it).
      body.append(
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

      const details = el(
        "details",
        {
          class: "disclosure-row",
          attrs: {
            "data-plugin-id": pluginId,
            ...(isOpen ? { open: "" } : {}),
          },
        },
        el(
          "summary",
          { class: "disclosure-summary" },
          mark(st.markState),
          el(
            "div",
            { class: "row-main" },
            el("span", { class: "row-title", text: plugin.label || plugin.id || "Plugin" }),
            plugin.summary ? el("span", { class: "row-meta", text: plugin.summary }) : null,
          ),
          el(
            "div",
            { class: "row-end" },
            accounts.length > 1
              ? chip(accounts.length + " accounts")
              : null,
            chip(st.label, st.chipKind),
          ),
        ),
        body,
      );
      if (onTogglePlugin) {
        details.addEventListener("toggle", () =>
          onTogglePlugin(pluginId, details.open, plugin.added ? accountId : ""),
        );
      }
      rows.append(details);
    }
    p.body.append(rows);
    wrap.append(p.el);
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

  const p = panel("Starter kits", { count: list.length });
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
        text: "Run this in your terminal to preview adding the " + kitName + " starter kit to a project folder.",
      }),
      commandBox(planCmd),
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
  const sectionPanel = panel("Custom MCP Servers", {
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

  sectionPanel.body.append(el("p", { class: "hint", text: "Enabled custom servers follow agent policy in Eva Native and default FreeHand Chat. FreeHand can call the whole server without asking. Eva excludes these servers from FreeHand in Safe or Plan mode, sandboxed projects and read-only or draft agents. OMP and Pi Chat accept only shared catalog tools from Eva." }));

  if (mcpError) {
    sectionPanel.body.append(notice("danger", mcpError));
  }

  if (mcpNotice) {
    sectionPanel.body.append(notice("ok", mcpNotice));
  }

  if (!list.length) {
    sectionPanel.body.append(
      empty("No custom MCP servers added yet.", {
        detail: "Add a local command or HTTP/SSE server below. New servers start disabled until you test and enable them.",
      }),
    );
  } else {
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
    el("h3", { class: "group-label", text: "Add custom MCP server" }),
    el(
      "div",
      { class: "mcp-transport-picker", attrs: { role: "radiogroup", "aria-label": "Server transport" } },
      el("button", {
        class: "btn sm" + (kind === "stdio" ? " primary" : ""),
        type: "button",
        text: "Local command (stdio)",
        attrs: { "data-mcp-kind": "stdio", "aria-pressed": String(kind === "stdio") },
        on: { click: () => onMcpKindChange("stdio") },
      }),
      el("button", {
        class: "btn sm" + (kind === "http" ? " primary" : ""),
        type: "button",
        text: "HTTP/SSE URL",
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
            el("label", { attrs: { for: "mcp-server-command" }, text: "Command" }),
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

export function renderPlugins(
  root,
  {
    loading,
    kitsLoading = false,
    error,
    pluginsData,
    kitsData,
    activeTab = "plugins",
    searchQuery = "",
    expandedPluginIds = null,
    expandedKitIds = null,
    pluginToolsByAccount = {},
    pluginToolDrafts = {},
    pluginToolsSaving = {},
    pluginToolsSaved = {},
    pluginToolsSaveErrors = {},
    pluginToolsOpenByAccount = {},
    pluginFormOpenIds = null,
    pluginEditAccountId = "",
    pluginFormDrafts = {},
    pluginFormSavingKey = "",
    pluginFormErrors = {},
    pluginAccountNotice = "",
    pluginTestResults = {},
    pluginConfirmDeleteId = "",
    pluginDeletingAccountId = "",
    pluginTogglingHarnessId = "",
    pluginAccountActionErrors = {},
    pluginAccessSelection, availableAgents = [], onSelectAccess, onShareChatTools, onApplySharing,
    onTogglePlugin,
    onTogglePluginTool,
    onSelectPluginTools,
    onSavePluginTools,
    onOpenAddAccount,
    onCloseAccountForm,
    onOpenEditAccount,
    onChangeAccountDraft,
    onSubmitAccountForm,
    onTestPluginAccount,
    onToggleAccountTools,
    onToggleAccountHarness,
    onRequestDeleteAccount,
    onCancelDeleteAccount,
    onConfirmDeleteAccount,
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
    onRetry,
  },
) {
  const prevSearch = document.getElementById("plugins-search-input");
  const hadFocus = prevSearch && document.activeElement === prevSearch;
  const selStart = hadFocus ? prevSearch.selectionStart : null;
  const selEnd = hadFocus ? prevSearch.selectionEnd : null;

  clear(root);

  const plugins = Array.isArray(pluginsData && pluginsData.plugins) ? pluginsData.plugins : [];
  const kits = Array.isArray(kitsData && kitsData.kits) ? kitsData.kits : [];

  const page = el(
    "div",
    { class: "view" },
    el(
      "div",
      { class: "page-head" },
      el(
        "div",
        { class: "page-head-main" },
        el("h1", { class: "title", text: "Plugins", tabindex: -1 }),
        el("p", {
          class: "lede",
          text: "Connected services Eva can work with, and bundled starter kits of skills.",
        }),
      ),
    ),
  );

  page.append(el("a", { class: "watch-entry", href: "#/watch-factory", text: "Built in  ·  /watch-factory  ·  Watch agents by project  →" }));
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

  const tabs = [
    { id: "plugins", label: "Plugins", count: pluginsData ? plugins.length : null },
    { id: "kits", label: "Starter kits", count: kitsData ? kits.length : null },
  ];
  const seg = el("div", {
    class: "segmented",
    attrs: { role: "tablist", "aria-label": "Plugins and starter kits" },
  });
  for (const tab of tabs) {
    const isActive = activeTab === tab.id;
    seg.append(
      el(
        "button",
        {
          class: "seg-btn",
          type: "button",
          attrs: {
            role: "tab",
            "aria-selected": String(isActive),
          },
          on: { click: () => onTabChange(tab.id) },
        },
        el("span", { text: tab.label }),
        tab.count !== null ? el("span", { class: "seg-count", text: String(tab.count) }) : null,
      ),
    );
  }
  page.append(el("div", { class: "filter-bar" }, seg));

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
        agents: pluginsData?.agents || [], availableAgents, selection: pluginAccessSelection, onSelectAccess, onShareChatTools, onApplySharing, onRetry,
        plugins,
        searchQuery,
        expandedPluginIds,
        pluginToolsByAccount,
        pluginToolDrafts,
        pluginToolsSaving,
        pluginToolsSaved,
        pluginToolsSaveErrors,
        pluginToolsOpenByAccount,
        pluginFormOpenIds,
        pluginEditAccountId,
        pluginFormDrafts,
        pluginFormSavingKey,
        pluginFormErrors,
        pluginAccountNotice,
        pluginTestResults,
        pluginConfirmDeleteId,
        pluginDeletingAccountId,
        pluginTogglingHarnessId,
        pluginAccountActionErrors,
        onTogglePlugin,
        onTogglePluginTool,
        onSelectPluginTools,
        onSavePluginTools,
        onSearchChange,
        onOpenAddAccount,
        onCloseAccountForm,
        onOpenEditAccount,
        onChangeAccountDraft,
        onSubmitAccountForm,
        onTestPluginAccount,
        onToggleAccountTools,
        onToggleAccountHarness,
        onRequestDeleteAccount,
        onCancelDeleteAccount,
        onConfirmDeleteAccount,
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

  root.append(page);

  if (hadFocus && activeTab === "plugins") {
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

export function renderCustomMcpSection(container, props) {
  if (!container) return;
  clear(container);
  container.append(buildCustomMcpSection(props));
}
