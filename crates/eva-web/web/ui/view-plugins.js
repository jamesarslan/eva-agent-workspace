// Plugins and Starter kits view: grouped plugins with search, and starter kits with folded skills.

import { clear, el } from "./dom.js";
import { chip, commandBox, empty, mark, notice, panel, skeleton } from "./components.js";

function pluginStateInfo(plugin) {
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

function pluginAccountId(plugin) {
  if (!plugin || typeof plugin !== "object") return "";
  if (typeof plugin.account_id === "string" && plugin.account_id.trim()) {
    return plugin.account_id.trim();
  }
  if (typeof plugin.account === "string" && plugin.account.trim()) {
    return plugin.account.trim();
  }
  if (typeof plugin.id === "string" && plugin.id.trim()) {
    return plugin.id.trim();
  }
  return "";
}

function buildPluginToolsSection({
  accountId,
  pluginLabel,
  toolsState,
  draftAllowed,
  saving,
  savedMessage,
  saveError,
  onToggleTool,
  onAllowReadOnly,
  onSaveTools,
}) {
  const wrap = el("div", {
    class: "plugin-tools-box",
    attrs: { "data-plugin-tools-account": accountId },
  });

  wrap.append(el("div", { class: "group-label plugin-tools-heading", text: "Tools" }));

  if (!toolsState || toolsState.loading) {
    wrap.append(skeleton(2, "plugin tools"));
    return wrap;
  }

  if (toolsState.unavailable) {
    wrap.append(
      el("p", {
        class: "plugin-tools-message",
        text:
          toolsState.message ||
          "Tool settings are not available for " + (pluginLabel || accountId) + " yet.",
      }),
    );
    return wrap;
  }

  if (toolsState.error) {
    wrap.append(el("p", { class: "plugin-tools-message", text: toolsState.error }));
    return wrap;
  }

  const report = toolsState.data;
  if (!report || report.reachable === false) {
    const reason =
      report && typeof report.error === "string" && report.error.trim()
        ? report.error.trim()
        : (pluginLabel || accountId) + " is not reachable right now.";
    wrap.append(el("p", { class: "plugin-tools-message", text: reason }));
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
          tool.summary ? el("span", { class: "plugin-tool-summary", text: tool.summary }) : null,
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
            attrs: { role: "switch", "aria-checked": String(isAllowed) },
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

  if (saveError) {
    wrap.append(notice("danger", saveError));
  } else if (savedMessage) {
    wrap.append(notice("ok", savedMessage));
  }

  const hasReadOnly = tools.some((t) => t && t.reads_only);
  wrap.append(
    el(
      "div",
      { class: "plugin-tools-actions" },
      hasReadOnly
        ? el("button", {
            class: "btn sm",
            type: "button",
            disabled: Boolean(saving),
            text: "Allow all that only read",
            on: { click: () => onAllowReadOnly(accountId) },
          })
        : null,
      el("button", {
        class: "btn sm primary",
        type: "button",
        disabled: Boolean(saving),
        text: saving ? "Saving…" : "Save",
        on: { click: () => onSaveTools(accountId) },
      }),
    ),
  );

  return wrap;
}

function buildPluginsSection({
  plugins,
  searchQuery,
  expandedPluginIds,
  pluginToolsByAccount = {},
  pluginToolDrafts = {},
  pluginToolsSaving = {},
  pluginToolsSaved = {},
  pluginToolsSaveErrors = {},
  onTogglePlugin,
  onTogglePluginTool,
  onAllowReadOnlyPluginTools,
  onSavePluginTools,
  onSearchChange,
}) {
  const wrap = el("div", { class: "stack" });

  const searchInput = el("input", {
    type: "search",
    id: "plugins-search-input",
    class: "plugins-search-input",
    placeholder: "Search plugins by name or purpose…",
    value: searchQuery || "",
    attrs: { "aria-label": "Search plugins by name or purpose" },
    on: {
      input: (ev) => onSearchChange(ev.target.value),
    },
  });

  wrap.append(el("div", { class: "plugins-search-bar" }, searchInput));

  const query = String(searchQuery || "").trim().toLowerCase();
  const list = Array.isArray(plugins) ? plugins : [];
  const filtered = query
    ? list.filter((p) => {
        const hay = [p.label, p.id, p.summary, p.category].filter(Boolean).join(" ").toLowerCase();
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
      const addCmd = "eva plugins add " + (plugin.id || "<plugin>") + " <account>";
      const isOpen = Boolean(expandedPluginIds && expandedPluginIds.has(pluginId));

      const body = el(
        "div",
        { class: "disclosure-body" },
        el("p", { class: "disclosure-desc", text: pluginCommandSentence(plugin) }),
        commandBox(addCmd),
      );

      if (plugin.added && accountId && isOpen) {
        body.append(
          buildPluginToolsSection({
            accountId,
            pluginLabel: plugin.label || plugin.id,
            toolsState: pluginToolsByAccount[accountId] || null,
            draftAllowed: pluginToolDrafts[accountId] || null,
            saving: Boolean(pluginToolsSaving[accountId]),
            savedMessage: pluginToolsSaved[accountId] || "",
            saveError: pluginToolsSaveErrors[accountId] || "",
            onToggleTool: onTogglePluginTool,
            onAllowReadOnly: onAllowReadOnlyPluginTools,
            onSaveTools: onSavePluginTools,
          }),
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
          { class: "disclosure-summary" },
          mark(st.markState),
          el(
            "div",
            { class: "row-main" },
            el("span", { class: "row-title", text: plugin.label || plugin.id || "Plugin" }),
            plugin.summary ? el("span", { class: "row-meta", text: plugin.summary }) : null,
          ),
          el("div", { class: "row-end" }, chip(st.label, st.chipKind)),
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
    onTogglePlugin,
    onTogglePluginTool,
    onAllowReadOnlyPluginTools,
    onSavePluginTools,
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
        plugins,
        searchQuery,
        expandedPluginIds,
        pluginToolsByAccount,
        pluginToolDrafts,
        pluginToolsSaving,
        pluginToolsSaved,
        pluginToolsSaveErrors,
        onTogglePlugin,
        onTogglePluginTool,
        onAllowReadOnlyPluginTools,
        onSavePluginTools,
        onSearchChange,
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
