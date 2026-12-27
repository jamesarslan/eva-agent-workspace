// The person's own signed-in Chrome has one switch: Eva Native, for chats and for the
// routines it was chosen for. Eva cannot make sure that other agents ask before
// every change, so their choices never appear.
import { el } from "./dom.js";
import { chip, commandBox, notice } from "./components.js";
import { adapterActions, configNotice, launcherNotice, offerAdapter } from "./plugin-setup.js";

export const MY_CHROME = "my-chrome";
export const CHROME_ADDRESS = "chrome://inspect/#remote-debugging";
const FORM = "add:" + MY_CHROME;

/** Add it without sharing. The connector from Google is installed when it is missing. */
export const newMyChrome = plugin => ({
  service: MY_CHROME, label: "My Chrome", fields: {}, secrets: {}, enabled_harnesses: [],
  ...(offerAdapter(plugin) ? { install_adapter: true } : {}),
});

const button = (text, click, { id, primary, quiet, disabled } = {}) => el("button", {
  class: "btn sm" + (primary ? " primary" : "") + (quiet ? " quiet" : ""),
  type: "button", text, disabled: Boolean(disabled), attrs: { "data-my-chrome": id }, on: { click },
});

function setupSteps(plugin) {
  return el("div", { class: "my-chrome-steps" },
    el("ol", { class: "plugin-setup-steps" }, (plugin.setup_steps || []).map((text) => el("li", { text }))),
    el("p", { class: "hint", text: "Copy this address and paste it into Chrome’s address bar. Chrome does not open it from a link." }),
    commandBox(CHROME_ADDRESS));
}

function checkResult(result) {
  if (!result || result.loading) return null;
  const detail = result.detail || "Could not check Chrome.";
  return el("div", { attrs: { role: "status", "data-my-chrome": "result" } }, notice(result.ok ? "ok" : "warn", detail));
}

function removeConfirm(id, deleting, onCancel, onConfirm) {
  return el("div", { class: "plugin-delete-confirm", attrs: { role: "alert" } },
    el("span", { text: "Remove My Chrome from Eva? Chrome and its sign-ins stay as they are." }),
    el("div", { class: "actions" },
      button(deleting ? "Removing…" : "Yes, remove", () => onConfirm?.(id), { id: "confirm-remove", disabled: deleting }),
      button("Cancel", () => onCancel?.(), { id: "cancel-remove", disabled: deleting })));
}

/** Everything inside the opened My Chrome row, before and after it is added. */
export function myChromeBody({
  plugin, account, testResult, savingKey, formErrors, actionError, toggling, deleting, confirmDelete,
  onRetry, onAdd, onInstall, onTest, onToggle, onRequestDelete, onCancelDelete, onConfirmDelete,
}) {
  const setup = plugin.setup || {};
  const body = el("div", { class: "my-chrome", attrs: { "data-my-chrome": "body" } });
  if (setup.warning) body.append(notice("warn", setup.warning));
  if (setup.missing_launcher) body.append(launcherNotice(setup, onRetry));

  if (!account) {
    const saving = savingKey === FORM;
    const install = offerAdapter(plugin);
    body.append(setupSteps(plugin), el("div", { class: "actions" },
      button(saving ? "Adding…" : install ? "Install & add" : "Add My Chrome", () => onAdd?.(FORM, newMyChrome(plugin)), { id: "add", primary: true, disabled: savingKey || setup.missing_launcher })),
    el("p", { class: "hint", text: "Sharing stays off until you turn it on." }));
    if (formErrors?.[FORM]) body.append(notice("danger", formErrors[FORM]));
  } else {
    const shared = account.enabled_harnesses?.includes("eva") === true;
    const checking = testResult?.loading === true;
    const busy = toggling || deleting || checking || Boolean(savingKey);
    body.append(
      el("div", { class: "my-chrome-state" }, chip(shared ? "Shared with Eva Native" : "Not shared", shared ? "warn" : ""),
        el("span", { class: "hint", text: shared
          ? "A chat with Eva Native can ask to use your Chrome. A routine you chose it for can read its websites there. Stop sharing ends both."
          : "No agent can use your Chrome." })),
      el("div", { class: "actions" },
        // Stopping never waits for a check or an install.
        shared ? button(toggling ? "Stopping…" : "Stop sharing", () => onToggle?.(account, "eva", false),
          { id: "stop", primary: true, disabled: toggling || deleting })
          : button(toggling ? "Sharing…" : "Share with Eva", () => onToggle?.(account, "eva", true),
            { id: "share", primary: true, disabled: busy || setup.missing_launcher }),
        button(checking ? "Checking…" : "Check Chrome", () => onTest?.(account.id), { id: "check", disabled: busy }),
        button("Remove", () => onRequestDelete?.(account.id), { id: "remove", quiet: true, disabled: busy })));
    const result = checkResult(testResult);
    if (result) body.append(result);
    if (shared && account.eva_allowed_by_config === false) body.append(configNotice(account));
    if (confirmDelete) body.append(removeConfirm(account.id, deleting, onCancelDelete, onConfirmDelete));
    if (actionError) body.append(notice("danger", actionError));
    body.append(el("details", { class: "plugin-setup-more", attrs: shared ? {} : { open: "" } },
      el("summary", { text: "Setup steps" }), setupSteps(plugin)));
    const adapter = adapterActions(plugin, onInstall, savingKey, formErrors?.["adapter:" + plugin.id]);
    if (adapter) body.append(adapter);
  }
  body.append(el("p", { class: "hint", text: setup.scopes_note || "" }),
    el("p", { class: "hint" }, el("strong", { text: "Network  " }), setup.network || ""));
  return body;
}
