// Provider sign-in belongs to this tab. The verifier and refresh token stay on the host.
import { el } from "./dom.js";
import { request, currentSessionRevision } from "./api.js";
import { action, failure, field, head, link, note, row, sheet, stack, sub } from "./studio.js";

const providers = [
  ["gmail-read", "Gmail", "Google", "google-workspace"],
  ["icloud-read", "iCloud Mail", "Apple", "imap"],
  ["outlook-read", "Outlook", "Microsoft", "microsoft-365"],
  ["slack", "Slack", "Slack", "slack"],
];
const call = body => request("/api/accounts", {method:"POST", headers:{"X-Eva-Agent":"active"}, body, redirect:"error"});
function external(text, href) {
  if (!href || new URL(href, location.origin).protocol !== "https:") return sub("See the account setup guide.");
  return el("a", {class:"studio-action", text, href, target:"_blank", rel:"noopener noreferrer"});
}
const manage = id => link("Manage access", "#/plugins?app=" + encodeURIComponent(id));
const input = (placeholder, type = "text") => el("input", {class:"studio-input", type, placeholder, autocomplete:"off", spellcheck:false, maxLength:type === "password" ? 64 : 60});

function result(reply, hub) {
  const ui = sheet("Connect an account", {center:true});
  if (!reply.browser || !reply.code) {
    ui.body.append(note("Sign-in was cancelled or this tab lost its connection. Start again from Accounts."));
    return;
  }
  ui.body.append(note("Checking access with the provider…"));
  const revision = currentSessionRevision();
  call({action:"finish", ...reply}).then(data => {
    if (revision !== currentSessionRevision()) return;
    ui.body.replaceChildren(note(data.message), manage(data.account));
    void hub.changed();
  }, e => ui.body.replaceChildren(note(failure(e), "error")));
}

async function connect([provider, name, vendor, alternative], hub) {
  const revision = currentSessionRevision();
  const ui = sheet("Add " + name, {center:true});
  const label = input("Work or personal");
  const user = input("Mail user name");
  const pass = input("xxxx-xxxx-xxxx-xxxx", "password");
  const apple = provider === "icloud-read", googlePass = provider === "gmail-imap-read";
  const alternate = provider === "gmail-read" && action("Use a Google app password", () => {
    ui.close();
    connect(["gmail-imap-read", "Gmail", "Google", ""],hub);
  }, "quiet");
  let site;
  const ready = note("Checking sign-in options…");
  const fallback = hub.plugins.find(p => p.id === alternative);
  const other = fallback && action("Use " + fallback.label + " setup", () => {ui.close();hub.open(fallback);}, "quiet");
  ui.body.append(ready);
  try {
    const {configured, setup} = await call({action:"list"});
    site = setup?.[provider];
    if (revision !== currentSessionRevision() || !ui.body.isConnected) return;
    if (!apple && !googlePass && !configured.includes(provider)) {
      ui.body.replaceChildren(note("The owner of this Eva host needs to register an app with " + vendor + " for browser sign-in."),
        sub("Register this return address and add the client to account-clients.json on the host."),
        el("code", {text:location.origin + "/app/"}), row(external("Open " + vendor + " setup", site), other, alternate || null));
      return;
    }
  } catch(e) {ready.replaceWith(note(failure(e),"error"));return;}
  const status = stack();
  ui.body.replaceChildren(field("Account label", label),
    sub(provider === "slack" ? "Read channels and threads the bot can access. No posting." :
      "Read up to ten recent inbox previews. No sending, deleting or marking mail as read."));
  if (alternate) ui.body.append(alternate);
  if (googlePass) ui.body.append(field("Gmail address", user), field("Google app password", pass,
    "Use a 16-character app password. Keep your regular password private. Some Google accounts require browser sign-in."),
    external("Create a Google app password", site));
  if (apple) ui.body.append(field("iCloud Mail user name", user, "Usually the part before @."),
    field("App-specific password", pass, "Create a separate password for Eva. Keep your Apple Account password private."),
    external("Create an app-specific password", site));
  ui.body.append(sub("After verification, choose which agents may use this account."), status);
  const start = action(apple || googlePass ? "Verify and connect" : "Continue with " + vendor, async () => {
    if (start.disabled || revision !== currentSessionRevision()) return;
    if (!label.value.trim()) { label.focus();return; }
    start.disabled = true;
    status.replaceChildren(note("Connecting…"));
    try {
      const payload = apple || googlePass ? {action:apple ? "icloud" : "gmail_password",username:user.value,password:pass.value} : {action:"begin",provider};
      pass.value = "";
      const data = await call({...payload,label:label.value});
      if (revision !== currentSessionRevision()) return;
      if (apple || googlePass) {
        ui.body.replaceChildren(note(data.message), manage(data.account));
        ui.foot.replaceChildren();
        void hub.changed();
      } else if (ui.body.isConnected) {
        sessionStorage.setItem("eva.pending." + data.state, data.browser);
        location.assign(data.open);
      }
    } catch(e) {status.replaceChildren(note(failure(e), "error"));start.disabled = false;}
  }, "primary");
  ui.foot.append(action("Cancel",ui.close,"quiet"), start);
  label.focus();
}

// Both Gmail sign-in methods belong to one result in the apps directory.
export function mailConnectors(hub) {
  return providers.filter(([id]) => id.endsWith("-read")).map(item => {
    const [id, name, vendor] = item;
    const accounts = hub.plugins.filter(p => p.id === id || (id === "gmail-read" && p.id === "gmail-imap-read"))
      .flatMap(p => p.accounts || []);
    return { name, vendor, accounts, add: () => connect(item, hub) };
  });
}

export function accountHub(plugins, hub) {
  const reply = window.evaAccountReply;
  delete window.evaAccountReply;
  if (reply) queueMicrotask(() => result(reply, hub));
  const box = el("section", {class:"studio account-hub connect-card",attrs:{"aria-label":"Accounts"}},
    head("Accounts"), sub("Choose a service to see its sign-in options. You decide which agents can use each account."),
    row(...providers.map(item => action("Add " + item[1], () => connect(item,hub)))));
  const saved = el("div", {class:"studio-stack saved-accounts"});
  for (const [id, name] of [...providers, ["gmail-imap-read","Gmail"], ["imap","IMAP"]]) {
    const app = plugins.find(p => p.id === id);
    for (const account of app?.accounts || []) {
      const status = stack();
      const check = action("Check access", async () => {
        check.disabled = true;
        status.replaceChildren(sub("Checking…"));
        try {
          const data = await call({action:"check", account:account.id});
          status.replaceChildren(note(data.message));
        } catch(e) {status.replaceChildren(note(failure(e),"error"));}
        finally {check.disabled = false;}
      });
      const gmail = id === "imap" && account.fields?.host === "imap.gmail.com";
      const reader = id.endsWith("-read");
      const active = account.enabled_harnesses?.includes("eva");
      const exists = gmail && plugins.find(p => p.id === "gmail-imap-read")?.accounts?.some(a => a.fields?.username === account.fields?.username);
      const offer = (reader || (gmail && !exists)) && !account.paused;
      const button = offer ? action(gmail ? "Connect to chat" : active ? "Turn off for Eva" : "Use in Eva", () => {
        const revision = currentSessionRevision();
        const ui = sheet(gmail ? "Connect Gmail to chat" : active ? "Turn off inbox access" : "Allow Eva to read this inbox", {center:true});
        const label = input("Account label");
        label.value = ("Gmail · " + account.label).slice(0,60);
        const error = stack();
        ui.body.append(el("strong",{text:account.label}));
        if (gmail) ui.body.append(field("Chat account",label),
          sub("Verify the saved Google app password and save a separate read-only connection in this vault. Your mail trigger stays unchanged. Remove the two connections separately."));
        ui.body.append(sub(active && !gmail ? "Eva will lose access through this connection." :
          "Eva can check the sign-in and read up to ten recent previews with your selected model. No sending, deletion or schedule."),error);
        const apply = action(active && !gmail ? "Turn off" : "Allow read access", async () => {
          if (apply.disabled || revision !== currentSessionRevision()) return;
          apply.disabled = true;
          try {
            const target = gmail ? (await call({action:"gmail_from_imap",account:account.id,label:label.value})).account : account.id;
            if (revision !== currentSessionRevision() || !ui.body.isConnected) return;
            const data = await call({action:"use_in_eva",account:target,enabled:gmail || !active});
            if (revision !== currentSessionRevision()) return;
            ui.body.replaceChildren(note(data.message), manage(target));
            ui.foot.replaceChildren(action("Close",ui.close));
            void hub.changed();
          } catch(e) {
            error.replaceChildren(note(failure(e),"error"));
            if (gmail) void hub.changed();
            else apply.disabled = false;
          }
        }, "primary");
        ui.foot.append(action("Cancel",ui.close,"quiet"),apply);
      }) : null;
      const kind = gmail ? "Gmail · mail trigger" : id === "imap" ? "Mail trigger" : name;
      const state = account.paused ? "paused" : account.needs_key || account.ready === false ? "check setup" :
        reader ? active ? "enabled for Eva Native" : "off for Eva" : "";
      saved.append(stack(row(stack(el("strong",{text:account.label}), sub([kind,state].filter(Boolean).join(" · "))),
        row(check, button, manage(account.id))), status));
    }
  }
  if (saved.childElementCount) box.append(el("h3",{text:"Saved accounts"}),
    sub("Check access without opening messages."), saved);
  else box.append(sub("No mail or Slack accounts saved yet."));
  return box;
}
