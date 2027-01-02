// Tools shows the built-in abilities. Connectors owns the app directory and setup.
import { el } from "./dom.js";
import { currentSessionRevision, fetchLocalPlugins, request } from "./api.js";
import { connectPlanner } from "./work-brief.js";
import { appsChanged } from "./plugin-connect.js";
import { toolGuide, toolsFront } from "./tools-front.js";
import { action, failure, flash, link, note, row, stack, sub } from "./studio.js";

export function renderConnections(host) {
  if (host.querySelector(".connections-page")) return;
  const revision = currentSessionRevision();
  let generation = 0;
  const root = el("section", { class:"studio studio-page connections-page" });
  const guide = action("Setup guide", toolGuide, "", "library");
  guide.setAttribute("aria-haspopup", "dialog");
  const header = el("header", { class:"studio-mast" },
    el("h1", { class:"sr-only", text:"Tools" }),
    row(link("Connectors", "#/connectors", "primary"), link("Models", "#/models", "quiet"),
      action("Link assistant", connectPlanner, "quiet")), guide);
  const native = stack();
  const yours = el("div", { class:"tools-apps", tabIndex:-1 }, native);
  let tools = toolsFront();
  root.addEventListener("eva:refresh-tools", () => {
    if (root.querySelector("#enable-native:disabled") || tools.querySelector(".tool-switch[aria-busy]")) return;
    const updated = toolsFront();
    tools.replaceWith(updated);
    tools = updated;
    load(true);
  });
  root.append(header, tools, yours);
  host.replaceChildren(root);

  function offerNative(report) {
    const eva = report.agents?.find(agent => agent.id === "eva" && agent.enabled);
    const choices = (report.plugins || []).flatMap(plugin => plugin.preview ? [] : plugin.accounts || [])
      .filter(account => account.can_add_native && eva?.policy_accounts?.includes(account.id));
    if (!choices.length) return;
    const accounts = choices.map(account => account.id);
    const status = stack();
    const button = action("Enable for Eva Native", async () => {
      if (revision !== currentSessionRevision() || !button.isConnected || button.disabled) return;
      button.disabled = true;
      status.replaceChildren();
      try {
        const { enabled } = await request("/api/local/plugins/enable-native", { method:"POST", body:{ accounts } });
        if (revision !== currentSessionRevision()) return;
        appsChanged();
        if (!button.isConnected) return;
        flash(enabled === accounts.length ? "Eva Native can use these connections." : "Connections changed. Check the refreshed list.");
        yours.focus({ preventScroll:true });
        load(true);
      } catch (e) {
        button.disabled = false;
        status.replaceChildren(note(failure(e), "error"));
      }
    });
    button.id = "enable-native";
    native.append(sub("Use " + choices.map(a => a.label || a.name).join(", ") +
      " in Eva Native? Existing permissions still apply."), row(button), status);
  }

  async function load(fresh = false) {
    const key = ++generation;
    native.replaceChildren();
    const alive = () => key === generation && revision === currentSessionRevision() && root.isConnected;
    try {
      const report = await fetchLocalPlugins({ fresh });
      if (alive()) offerNative(report);
    } catch (e) {
      if (alive()) native.append(note(failure(e), "warn"));
    }
  }
  load();
}
