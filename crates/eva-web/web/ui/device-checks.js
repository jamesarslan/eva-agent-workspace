// The service, a remote screen host and a physical desktop helper can be
// three different machines or OS identities. Keep their checks separate.
import { el } from "./dom.js";
import { currentSessionRevision } from "./api.js";
import { smallBrowserBox, smallBrowserFirst } from "./small-browser.js";
import { action, chip, failure, field, head, link, loading, note, row, select, send, sheet, stack, sub } from "./studio.js";

const endpoint = "/api/agents/readiness";
const osName = platform => platform?.startsWith("macos") ? "macOS" : platform?.startsWith("linux") ? "Linux" :
  platform?.startsWith("windows") ? "Windows" : "This system";

const advice = {
  Windows: {
    storage: "Open Windows Security → Protection history. If Controlled folder access blocked Eva, verify the program and folder first. Use an editable folder or allow that specific program under Ransomware protection. Keep Defender on.",
    folder: "Open the folder’s Properties → Security and check your account. Choose a folder you can edit. A write to Documents can also be blocked by Controlled folder access.",
    screen: "Install Chrome or Edge for the account running Eva. A private browser uses its own profile. Local Chat and agent screens need no inbound firewall rule.",
    control: "Keep the desktop unlocked. Use a normal app window at the same privilege level. Eva cannot approve a UAC prompt or control a secure desktop for you.",
    ssh: "In Windows Settings, search Optional features for OpenSSH Client. Install the client if missing, then reopen Eva. Connecting out does not require OpenSSH Server.",
  },
  macOS: {
    storage: "Use a folder your account owns. Open System Settings → Privacy & Security → Files & Folders to review access for the app that requested it.",
    folder: "Choose the requested folder and allow access only if you recognize the app and project. Check Finder → Get Info → Sharing & Permissions if it stays read-only. Quit and reopen the affected app after a permissions change.",
    screen: "Agents work in a small browser of their own, without a window. Chrome, Chromium or Edge is only needed for the window in which you sign in to a site for an agent. No Keychain, Accessibility or Screen Recording. Cancel unexpected Chrome Keychain prompts.",
    control: "For your physical desktop only, open System Settings → Privacy & Security. Check Accessibility for input and Screen & System Audio Recording for capture. Allow only the helper named in the request, then reopen it. Leave Full Disk Access off.",
    ssh: "For a Mac destination, turn on System Settings → General → Sharing → Remote Login for the intended user. Leave full disk access for remote users off. If asked, allow Local Network only for the app you used to connect.",
  },
  Linux: {
    storage: "Use the same normal account that set up Eva. Check the owner, free space and read-only mounts. Choose a private writable location. Avoid running Eva as root.",
    folder: "Your user needs permission to traverse parent folders, list this folder and create files for edits. Check Properties → Permissions, the mount and any container access rules.",
    screen: "Use a supported Chrome or Chromium installation. Keep the browser sandbox on. A virtual desktop has its own display under the same OS user. It can access that user’s files.",
    control: "Use a private browser or a Linux virtual desktop. Neither needs permission to record your personal Wayland or X11 display.",
    ssh: "Install the OpenSSH client using your distribution’s package manager. On the destination, check that this user can connect using a trusted SSH key.",
  },
};

export function screenAdvice(info) {
  const os = osName(info.platform);
  const items = [sub(advice[os]?.screen || "Check for a browser on the computer that will run this screen.")];
  if (os === "macOS") items.push(sub("If sshd asks to read other apps’ data, deny it. Keep the screen profile in the dedicated Eva folder. Website sign-ins clear when this screen closes."));
  if (os === "Linux") {
    const optional = [!info.files && "Thunar for Files", !info.terminal && "Xfce Terminal for Terminal"].filter(Boolean);
    if (info.missing?.length) {
      items.push(sub("Missing desktop tools · " + info.missing.join(", ")));
      const packages = info.distribution === "fedora" ? "xorg-x11-server-Xvfb, xorg-x11-xauth, dbus-daemon, xfwm4" :
        info.distribution === "debian" ? "xvfb, xauth, dbus-daemon, xfwm4" : "";
      if (packages) items.push(sub("Look for these packages in your software manager · " + packages));
    }
    if (optional.length) items.push(sub("Optional · " + optional.join(" and ")));
  }
  if (info.helper_writable === false || info.profile_writable === false) {
    items.push(note("Check the SSH user’s ownership and write access to " +
      [info.helper_writable === false && "~/.local/lib/eva/screen", info.profile_writable === false && "~/.local/share/eva-screens"].filter(Boolean).join(" and ") + ".", "warn"));
  }
  return stack(...items);
}

export function localControlHint(platform) {
  return advice[osName(platform)]?.control || advice.Linux.control;
}

export async function beforeScreen(machine, desktop) {
  const info = machine
    ? await send("/api/agents/screen-setup", { op:"check", target:machine })
    : await send(endpoint, { op:"screen" });
  if (machine && !info.fits)
    throw Error("The screen helper on " + machine + " is missing or does not fit this Eva. Open Computers and choose Screen setup for it.");
  if (machine && info.platform.startsWith("macos"))
    info.small = await send("/api/agents/screen-setup", { op:"browser", target:machine });
  if (info.small) await smallBrowserFirst(info.small, machine);
  else if (!info.browser) throw Error("The screen computer needs a supported browser.");
  if (desktop && !info.desktop)
    throw Error(info.missing?.length ? "Install the desktop tools first · " + info.missing.join(", ") : "Choose Linux for a virtual desktop.");
}

function block(label, badge, ok, copy, ...nodes) {
  return el("details", { class:"device-section", open:ok === false },
    el("summary", {}, el("strong", { text:label }), chip(badge, ok === null ? "" : ok ? "ok" : "warn")),
    stack(sub(copy),...nodes));
}

// The launcher keeps the project ID on the control. Checking access never
// submits its form, changes its folder or starts a model.
export function folderCheck(report, folder) {
  if (!report?.device_readiness || !folder?.id || !folder.folder || folder.shown === false || folder.sandbox_enabled) return null;
  return el("button", {type:"button", class:"link check-folder", text:"Check permissions",
    attrs:{"aria-label":"Check permissions for " + folder.name},
    on:{click:()=>deviceChecks({project:folder.id, section:"project"})}});
}

export function deviceChecks({ project = "", section = "" } = {}) {
  const revision = currentSessionRevision();
  let selected = project, wait = 0;
  const { dialog, body, foot, close } = sheet("Folders and agent screens");
  const latest = ticket => dialog.open && revision === currentSessionRevision() && ticket === wait;
  const done = action("Done", close, "primary");
  const refresh = action("Check again", load);
  function projects(info, guide) {
    const list = info.projects || [];
    const panel = stack();
    if (!list.length) {
      panel.append(sub("Add a local project in Work to check the folder. Checks skip hidden and sandboxed projects."),row(link("Open Work","#/work")));
      return panel;
    }
    const picker = select("Project folder", [["","Choose a project"], ...list.map(p=>[p.id,p.name])],
      list.some(p=>p.id === selected) ? selected : "", id => { selected=id; render(); });
    const details = stack();
    function render() {
      const current = list.find(p=>p.id === picker.value);
      details.replaceChildren();
      if (!current) return;
      const result = el("div", { class:"device-result", attrs:{"aria-live":"polite"} });
      const read = action("Check read access",()=>check(false));
      const write = action("Test file creation",()=>check(true));
      details.append(el("code", { text:current.folder }),sub("Read checks directory access without opening files. Test file creation briefly creates an empty temporary file in this folder. The OS may ask you to allow access."),row(read,write),result);
      async function check(create) {
        const ticket = ++wait;
        result.replaceChildren(loading("Checking this folder…"));
        read.disabled=write.disabled=picker.disabled=refresh.disabled=true;
        try {
          const v = await send(endpoint,{op:create?"write":"read",project:current.id,...(create?{confirmed:true}:{})});
          if (!latest(ticket)) return;
          result.replaceChildren(v.write === false ? note("Read access works. " + v.problem,"warn") :
            note(v.write ? "Read and temporary file creation both worked." : "Read access works. File creation hasn’t been tested.","ok"));
          if (v.write === false) result.append(sub(guide.storage));
        } catch(e) {
          if (latest(ticket)) result.replaceChildren(note(failure(e),"error"),sub(guide.storage));
        } finally {
          if (latest(ticket)) read.disabled=write.disabled=picker.disabled=refresh.disabled=false;
        }
      }
    }
    panel.append(field("Project folder",picker),details);
    render();
    return panel;
  }

  function display(info) {
    const os = osName(info.platform);
    const guide = advice[os] || advice.Linux;
    const plugin = info.computer_use || {};
    const supported = plugin.platform && plugin.platform !== "unsupported";
    const sections = {
      data: block("Eva storage",info.data?"Writable":"Check folder",info.data,
        info.data?"Eva created and closed an empty temporary file in its own data folder.":"Eva could not create a temporary file in its data folder.",sub(guide.storage)),
      project: block("Project folders","On request",null,guide.folder,projects(info,guide)),
      screen: block("Agent screens",info.browser?"Browser found":"Optional",info.browser?true:null,
        os==="Linux" ? (info.desktop ? "Virtual desktop tools found." : "You can use a private browser without installing desktop tools.") :
          "Use a separate browser on this computer or a virtual desktop on Linux.",
        info.small && !info.small.installed ? smallBrowserBox(info.small, { ended:load }) : null,screenAdvice(info),row(link("Configure agents","#/agents"))),
      control: block("Your physical desktop",!supported?"Use agent screens":plugin.installed?"Helper installed":plugin.damaged?"Repair helper":"Optional",plugin.damaged?false:null,
        guide.control,supported ? sub("Computer Use requests a separate decision for each action. Only the helper itself can verify OS access during a request.") : null,
        supported ? row(link("Find Computer Use in Plugins","#/plugins")) : null),
      remote: block("Remote computers",info.ssh?"SSH client found":"Optional",info.ssh?true:null,guide.ssh,
        sub("Add the other computer once and check there that its key is the right one. Then set up its screen helper before the first session."),row(link("Open Computers","#/machines"))),
    };
    if (sections[section]) sections[section].open=true;
    body.replaceChildren(head(os + " · This computer",chip("Eva " + info.version)),
      sub("Choose what you want to use. Optional tools can stay off. These checks do not change system permissions or Eva’s approval settings."),
      el("div", { class:"device-sections" },Object.values(sections)),
      sub("After changing a permission, check that feature again. Your operating system controls prompts. Only allow requests you started."));
    foot.replaceChildren(refresh,done);
  }

  async function load() {
    const ticket=++wait;
    body.replaceChildren(loading("Checking Eva’s data folder and installed programs…"));
    foot.replaceChildren(done);
    try {
      const info=await send(endpoint,{op:"status"});
      if (latest(ticket)) display(info);
    } catch(e) {
      if (!latest(ticket)) return;
      body.replaceChildren(note(failure(e),"error"));
      foot.replaceChildren(refresh,done);
    }
  }
  load();
}
