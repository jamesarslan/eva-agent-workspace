// The daemon identifies its own platform. This device might just be a phone.
import { currentSessionRevision, fetchHarnessSettings, trialPage } from "./api.js";
import { announce, el, formatSize } from "./dom.js";

const agents = { omp: "OMP", pi: "Pi" };
const platforms = { macos: "macOS", linux: "Linux", windows: "Windows" };
const architectures = { x86_64: "x64", aarch64: "ARM64" };
const hint = text => el("p", { class: "hint", text });

// Only offer specific release files from these two upstream projects. Never
// send a download through the authenticated daemon API.
function officialDownload(id, file) {
  const project = id === "pi" ? "earendil-works/pi" : "can1357/oh-my-pi";
  if (!file || !/^\d+\.\d+\.\d+$/.test(file.version) || !/^[a-f0-9]{64}$/.test(file.sha256)
      || !/^(?:omp|pi)-(?:darwin|windows|linux(?:-musl)?)-(?:x64|arm64)(?:\.exe|\.tar\.gz|\.zip)?$/.test(file.name)
      || !file.name.startsWith(id + "-") || !(file.bytes > 0)) return null;
  try {
    const url = new URL(file.url);
    if (url.protocol === "https:" && url.host === "github.com" && !url.search && !url.hash &&
        !url.username && !url.password && url.pathname === "/" + project + "/releases/download/v" + file.version + "/" + file.name) {
      return url.href;
    }
  } catch (_) { /* A missing release never offers a speculative download. */ }
  return null;
}

function guide(id, info, found) {
  const agent = agents[id];
  const file = info?.[id];
  const url = officialDownload(id, file);
  const windows = info?.os === "windows";
  const override = info?.[id + "_override"];
  const shared = id === "omp" ? info?.omp_shared : found?.supports_chat;
  const status = !found ? "Unchecked" : !found.available ? "Not found" :
    shared === false ? "Check installation" : "Detected";
  const details = el("details", { class: "agent-setup-guide" },
    el("summary", { text: agent + " · " + status }));
  if (override) {
    details.append(hint("Eva uses WB_" + id.toUpperCase() + "_BIN. Check that full path and restart Eva if you change it."));
  }
  if (found?.available && shared === false && windows) {
    details.append(hint(id === "pi"
      ? "Use the official Pi installer with Node.js or a standalone pi.exe. Other command shortcuts cannot use shared models."
      : "Shared models need a standalone omp.exe. A command shortcut alone is insufficient."));
  }
  if (!url) {
    details.append(hint(info ? "No pinned download for this platform. Use the agent’s official installation guide." :
      "This Eva server has no download guide. Install the agent on the computer running Eva and recheck."));
    return details;
  }
  const folder = id === "omp" ? ".local/bin" : ".pi/agent/bin";
  const bin = id + (windows ? ".exe" : "");
  const destination = ((trialPage ? "home/" : windows ? "%USERPROFILE%/" : "~/") + folder + "/" + bin)
    .replaceAll("/", windows ? "\\" : "/");
  const usage = id === "pi" ? (windows ? "Pi Chat uses a saved API connection. Pi’s Bash commands need Git Bash." :
    "Pi sign-in requires version 1.10.0. You can also choose a saved API connection.") :
    "Use OMP with a shared model or its own sign-in.";
  details.append(hint(usage),
    el("a", { class: "btn sm", href: url, target: "_blank", rel: "noopener noreferrer", referrerPolicy: "no-referrer",
      text: "Download " + agent + " " + file.version + " · " + formatSize(file.bytes) }),
    el("details", { class: "agent-setup-hash" },
      el("summary", { text: "File name and SHA-256" }), el("code", { text: file.name }), el("code", { text: file.sha256 })),
    el("ol", {},
      el("li", { text: id === "pi" ? "Extract all files. Keep them together beside " + bin + "." :
        "Rename the downloaded file to " + bin + "." }),
      el("li", {}, "Create any missing folders. Place " + bin + " here without replacing existing files.",
        el("code", { text: destination })),
      el("li", { text: windows ? "Select Recheck below." : "Check execute permission, then select Recheck." })));
  if (!windows) {
    details.append(el("details", { class: "agent-setup-help" },
      el("summary", { text: "Folders and permissions" }),
      hint(info.os === "macos" ?
        "In Finder, press Shift + Command + period to show hidden folders. If execute permission is missing, type chmod u+x and a space in Terminal, drag in the executable, then press Return." :
        "Show hidden folders in your file manager. In the file’s permissions, allow running it as a program."),
      hint("Only use files you trust. Keep your system’s security checks on.")));
  }
  return details;
}

export function agentSetup({ settings, onRecheck } = {}) {
  const summary = el("summary");
  const body = el("div", { class: "agent-setup-body" });
  const result = el("span", { class: "hint", attrs: { role: "status" } });
  const check = el("button", { class: "btn sm", type: "button", text: "Recheck", on: { click: recheck } });
  const root = el("details", { class: "agent-setup" }, summary, body, el("div", { class: "agent-setup-check" }, check, result));
  let lastCheck;
  function render(data) {
    const list = data?.available_agents || data?.harnesses;
    const info = data?.agent_setup;
    const rows = Object.keys(agents).map(id => Array.isArray(list) ? list.find(a => a?.id === id) : null);
    // The two API routes serialize the same guide with different key order.
    const snapshot = JSON.stringify([info?.os, info?.arch, info?.omp_shared, ...Object.keys(agents).map((id, i) =>
      [info?.[id]?.url, info?.[id + "_override"], rows[i]?.available, rows[i]?.ready, rows[i]?.supports_chat])]);
    const found = rows.filter(a => a?.available).map(a => agents[a.id]);
    if (snapshot === lastCheck) return { found, changed: false };
    lastCheck = snapshot;
    const ready = rows.every(a => a?.available && a.supports_chat) && info?.omp_shared !== false;
    summary.textContent = ready ? "OMP and Pi detected" : "Set up OMP or Pi";
    const system = platforms[info?.os] && architectures[info?.arch] ?
      " (" + platforms[info.os] + " " + architectures[info.arch] + ")" : "";
    body.replaceChildren(hint("Optional agents for the computer running Eva" + system +
      ". Detection checks files. Sign-in is separate."));
    if (trialPage) body.append(hint("Use home beside the trial’s data folder. Each new trial has a fresh home."));
    body.append(...Object.keys(agents).map((id, i) => guide(id, info, rows[i])));
    return { found, changed: true };
  }
  async function recheck() {
    if (check.disabled) return;
    const revision = currentSessionRevision();
    check.disabled = true;
    result.textContent = "Checking…";
    try {
      const data = await fetchHarnessSettings();
      if (!root.isConnected || revision !== currentSessionRevision()) return;
      if (!Array.isArray(data?.available_agents)) throw new Error();
      const { found, changed } = render(data);
      result.textContent = found.length ? "Detected " + found.join(" and ") + "." : "No OMP or Pi executable found.";
      announce(result.textContent);
      if (changed) onRecheck?.(data);
    } catch (_) {
      if (revision === currentSessionRevision()) result.textContent = "Could not check. Try again.";
    } finally { check.disabled = false; }
  }
  render(settings);
  return root;
}

// A FreeHand setup is local to the daemon host, even if the browser is on
// another computer. Never offer it for a selected SSH destination.
export function freeHandTools({ settings, id, busy, result, error, onInstall }) {
  const agent = (settings?.available_agents || settings?.harnesses || []).find(a => a.id === "freehand");
  if (settings?.agent_setup?.os === "windows" || !agent || !(agent.available ?? agent.ready)) return null;
  const root = el("details", { class: "agent-setup freehand-tools", open: Boolean(busy || result || error) });
  const button = el("button", { id, type: "button", class: "btn sm", disabled: Boolean(busy),
    text: busy ? "Installing…" : "Install or update",
    on: { click: () => { if (!button.disabled && button.isConnected && root.open) onInstall(); } } });
  const body = el("div", { class: "agent-setup-body" },
    hint("Adds or updates six skills, five commands, a command check and Eva’s MCP connection in " +
      (trialPage ? "this trial’s FreeHand folder." : "the FreeHand folder on the computer running Eva.")),
    button);
  root.append(el("summary", { text:"FreeHand tools" }), body);
  if (error) body.append(el("p", { class: "hint", attrs: { role:"alert" }, text: error }));
  if (result?.ok) {
    const counts = [result.written_count, result.updated_count, result.unchanged_count];
    const label = counts.every(n => Number.isSafeInteger(n) && n >= 0)
      ? counts[0] + " added · " + counts[1] + " updated · " + counts[2] + " unchanged."
      : "FreeHand tools installed.";
    body.append(el("p", { class:"hint", attrs: { role:"status" },
      text: [label, result.config_updated && "Connection settings updated.",
        result.trusted_paths_added === 0 && "No project access added."].filter(Boolean).join(" ") }));
  }
  return root;
}
