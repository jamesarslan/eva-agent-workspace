// Configuration and tool discovery are distinct from a successful page load.
// Browser files are shared on the host. Selection belongs to one account.
import { el } from "./dom.js";
import { notice } from "./components.js";
import { smallBrowserBox } from "./small-browser.js";

export function browserState(plugin, account) {
  const b = plugin.setup?.browser;
  if (!b || !["playwright", "chrome-devtools"].includes(plugin.id)) return null;
  // On a Mac there is no choice: it never starts the browser of the person.
  if (plugin.setup.host_os === "macos") return { ...b, own: true, managed: true, system: "",
    label: b.installed ? "Works in Eva’s small browser" : "Eva’s small browser is missing", issue: !b.installed };
  const system = b.system === "chrome" ? "Chrome" : b.system === "chromium" ? "Chromium" : "";
  const managed = account.managed_browser === true;
  const label = managed
    ? b.installed ? "Headless browser selected" : b.damaged ? "Browser needs repair" : "Browser missing"
    : system ? system + " detected" : "No system browser detected";
  const issue = managed ? !b.installed : !system;
  return { ...b, managed, system, label, issue };
}

export function browserControls(plugin, account, { currentKey, onChoose, onReady, error, disabled }) {
  const b = browserState(plugin, account);
  if (!b || !onChoose || account._synthetic) return null;
  if (b.own) return el("details", { class: "plugin-setup-more plugin-browser", open: b.issue, attrs: { "data-browser-choice": account.id } },
    el("summary", { text: b.label }), el("div", { class: "plugin-permission-options" },
      el("span", { text: "It runs in a separate profile without a window, and your own Chrome is never used. Your agents’ screens use the same copy. Only use trusted test pages." }),
      b.issue ? smallBrowserBox(b, { ended: onReady }) : null));
  const key = "browser:" + account.id;
  const pending = currentKey === key;
  const controls = el("div", { class: "plugin-permission-options" });
  const external = b.system || "system browser";
  const change = (action, label, primary = false, missing = false) => el("button", {
    type: "button", class: "btn sm" + (primary ? " primary" : ""),
    text: label, disabled: !!(currentKey || disabled || missing),
    attrs: { "data-browser-action": action },
    on: { click: () => onChoose(account.id, plugin.id, action, b.managed) },
  });
  const details = el("details", { class: "plugin-setup-more plugin-browser",
    open: b.issue || pending || !!error, attrs: { "data-browser-choice": account.id } },
    el("summary", { text: b.label }), controls);
  if (pending) {
    controls.append(el("span", { attrs: { role: "status" }, text: "Setting up the browser on the Eva host…" }));
    return details;
  }
  if (error) controls.append(notice("warn", error));
  const actions = el("div", { class: "plugin-guide-meta" });
  if (!b.managed && b.system) {
    controls.append(el("span", { text: "Using " + b.system + " on the Eva host. Listing tools does not launch it." }));
  } else if (b.managed && b.installed) {
    controls.append(el("span", { text: "Chrome Headless Shell " + b.version + " runs in a separate profile without a window. Only use trusted test pages." }));
  } else if (b.managed) {
    controls.append(el("span", { text: "Eva won’t switch to a different browser automatically." }));
  } else {
    controls.append(el("span", { text: "Eva looks for an installed browser on the computer running Eva." }));
  }
  if (b.managed) {
    if (!b.system) controls.append(el("span", { text: "Install Chrome on that computer before switching back to the system browser." }));
    actions.append(change("system", "Use " + external, false));
  }
  if (!b.supported) {
    controls.append(el("span", { text: "This computer requires a system browser." }));
  } else if (!plugin.setup.installed) {
    controls.append(el("span", { text: "Install the adapter above to use Eva’s headless browser." }));
  } else if (b.installed && !b.managed) {
    controls.append(el("span", { text: "A private headless browser is already installed. Use it for this account without another download." }));
    actions.append(change("use", "Use headless browser", true, plugin.setup.missing_launcher));
  } else {
    const repair = b.installed || b.damaged;
    const build = el("div", { class: "plugin-permission-options" },
      el("span", { text: "Chrome Headless Shell " + b.version +
        " runs in a separate profile without a window. Eva gets it from Google, " + b.megabytes + " MB, and checks it." }),
      el("span", { class: "hint", text: (repair ? "Replaces the shared browser files. " : "") +
        "Selects this browser for this account only. Permissions stay the same. No automatic updates. Use trusted test pages." }),
      el("div", { class: "plugin-guide-meta" }, change(repair ? "repair" : "install",
        repair ? "Reinstall headless browser" : "Install headless browser", true)));
    controls.append(b.installed ? el("details", { class: "plugin-setup-more" },
      el("summary", { text: "Repair headless browser" }), build) : build);
  }
  if (actions.childElementCount) controls.append(actions);
  return details;
}
