// A check has no download or installation side effects. Keep the host, old
// version and requested release visible until the owner starts the transfer.
import { el } from "./dom.js";
import { screenAdvice } from "./device-checks.js";
import { currentSessionRevision } from "./api.js";
import { action, chip, failure, head, link, loading, note, row, send, sheet, stack, sub } from "./studio.js";

function detail(label, explanation, value, kind = "") {
  return el("div", { class: "studio-line" }, stack(el("strong", { text: label }), sub(explanation)), chip(value, kind));
}

export function screenSetup(machine, afterCheck = null) {
  const target = machine.target || machine.address;
  const revision = currentSessionRevision();
  const view = sheet("Set up agent screens");
  const { body, foot, dialog, close } = view;
  const title = stack(head(machine.label || machine.name || target), sub(target));
  const ready = () => dialog.open && revision === currentSessionRevision();
  const finish = action("Done", close);
  const retry = action("Check again", () => run());
  function draw(info) {
    const mac = info.platform.startsWith("macos");
    const platform = (mac ? "macOS" : "Linux") + " · " + (info.platform.endsWith("aarch64") ? "Arm64" : "x86-64");
    const current = info.state === "installed" && info.installed === info.version;
    const installed = info.state === "installed" ? "v" + info.installed : info.state === "other" ? "Unmanaged" : "Missing";
    const desktop = mac ? "A full virtual desktop needs Linux." :
      "Needs a browser, Xvfb, xauth, dbus-run-session and Xfwm4 or Openbox. Files uses Thunar and Terminal uses Xfce Terminal.";
    body.replaceChildren(title,
      detail("Computer", "Connected over SSH", platform, "ok"),
      detail("Screen helper", "Matches Eva " + info.version + " on this computer when up to date.", installed, current ? "ok" : "warn"),
      detail("Private browser", mac ? "Use Chrome, Chromium or Edge. Sign-ins clear when you end the screen." :
        "Use Chrome or Chromium. Each agent has its own profile.", info.browser ? "Found" : "Missing", info.browser ? "ok" : "warn"),
      detail("Desktop", desktop, mac ? "Linux only" : info.desktop ? "Tools found" : "Missing tools", info.desktop ? "ok" : ""),
      screenAdvice(info));
    foot.replaceChildren(retry);
    if (current) {
      body.append(note(info.browser ? "Ready. Choose this screen computer in the agent’s settings, then open its screen in Chat." :
        "The helper is up to date. Install a supported browser on this computer to open a screen.", info.browser ? "ok" : "warn"));
      if (!afterCheck) foot.append(link("Agents", "#/agents", "quiet"));
    } else if (info.installable) {
      body.append(stack(head("Install on " + target),
        sub("Eva downloads the public v" + info.version + " release from GitHub, verifies its checksum and copies the helper and notices over SSH."),
        el("code", { text: "~/.local/lib/eva/screen/" }),
        sub("The helper runs on demand for screens and remote sessions. It uses your SSH account and its file permissions. No administrator access, background service or change to your CLI.")));
      foot.append(action((info.state === "installed" ? "Update" : "Install") + " helper", () => run(info), "primary"));
    } else {
      body.append(note(info.state === "other" ?
        "This folder contains an unknown or modified installation. Eva will leave it in place." :
        "This computer has a newer helper. Update the Eva app here before connecting.", "warn"));
    }
    foot.append(finish);
    afterCheck?.(info);
  }
  async function run(info = null) {
    if (!ready()) return;
    body.replaceChildren(title, loading(info ? "Verifying the release and installing the helper…" : "Checking the computer over SSH…"));
    foot.replaceChildren(action(info ? "Close" : "Cancel", close, "quiet"));
    if (info) body.append(sub("If you close this panel, check the computer again to confirm the installed version."));
    const data = info ? { op: "install", version: info.version, platform: info.platform,
      previous: info.installed, target, confirmed: true } : { op: "check", target };
    try {
      const result = await send("/api/agents/screen-setup", data);
      if (ready()) draw(result);
    } catch (e) {
      if (!ready()) return;
      body.replaceChildren(title, note(failure(e), "error"),
        sub("Verify the host key on the other computer and check the SSH user in Machines. Eva uses your saved OpenSSH settings without a password prompt."),
        sub("On macOS, check System Settings → General → Sharing → Remote Login for this user. The helper does not need full disk access. On Linux, check the SSH service and that your key is authorized."),
        row(link("Manage computers", "#/machines", "quiet")));
      foot.replaceChildren(retry, finish);
    }
  }
  run();
}
