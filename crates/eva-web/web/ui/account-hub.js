// Provider sign-in belongs to this tab. The verifier and refresh token stay on the host.
import { el } from "./dom.js";
import { request, currentSessionRevision } from "./api.js";
import { action, failure, field, head, link, note, row, sheet, stack, sub } from "./studio.js";

const providers = [
  ["gmail-read", "Gmail", "Google", "google-workspace", "https://console.cloud.google.com/auth/clients"],
  ["outlook-read", "Outlook", "Microsoft", "microsoft-365", "https://entra.microsoft.com/"],
  ["slack", "Slack", "Slack", "slack", "https://api.slack.com/apps"],
  ["icloud-read", "iCloud Mail", "Apple", "imap", "https://account.apple.com/"],
];
const call = body => request("/api/accounts", {method:"POST", headers:{"X-Eva-Agent":"active"}, body, redirect:"error"});
const external = (text, href) => el("a", {class:"studio-action", text, href, target:"_blank", rel:"noopener noreferrer"});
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

async function connect([provider, name, vendor, alternative, site], hub) {
  const revision = currentSessionRevision();
  const ui = sheet("Add " + name, {center:true});
  const label = input("Work or personal");
  const user = input("Mail user name");
  const pass = input("xxxx-xxxx-xxxx-xxxx", "password");
  const apple = provider === "icloud-read";
  const ready = note("Checking sign-in options…");
  const fallback = hub.plugins.find(p => p.id === alternative);
  const other = fallback && action("Use " + fallback.label + " setup", () => {ui.close();hub.open(fallback);}, "quiet");
  ui.body.append(ready);
  try {
    const {configured} = await call({action:"list"});
    if (revision !== currentSessionRevision() || !ui.body.isConnected) return;
    if (!apple && !configured.includes(provider)) {
      ui.body.replaceChildren(note("The owner of this Eva host needs to register an app with " + vendor + " for browser sign-in."),
        sub("Register this return address and add the client to account-clients.json on the host."),
        el("code", {text:location.origin + "/app/"}), row(external("Open " + vendor + " setup", site), other));
      return;
    }
  } catch(e) {ready.replaceWith(note(failure(e),"error"));return;}
  const status = stack();
  ui.body.replaceChildren(field("Account label", label),
    sub(provider === "slack" ? "Read channels and threads the bot can access. No posting." :
      "Read up to ten recent inbox previews. No sending, deleting or marking mail as read."));
  if (apple) ui.body.append(field("iCloud Mail user name", user, "Usually the part before @."),
    field("App-specific password", pass, "Create a separate password for Eva. Keep your Apple Account password private."),
    external("Create an app-specific password", site));
  ui.body.append(sub("After verification, choose which agents may use this account."), status);
  const start = action(apple ? "Verify and connect" : "Continue with " + vendor, async () => {
    if (start.disabled || revision !== currentSessionRevision()) return;
    if (!label.value.trim()) { label.focus();return; }
    start.disabled = true;
    status.replaceChildren(note("Connecting…"));
    try {
      const payload = apple ? {action:"icloud",username:user.value,password:pass.value} : {action:"begin",provider};
      pass.value = "";
      const data = await call({...payload,label:label.value});
      if (revision !== currentSessionRevision()) return;
      if (apple) {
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

export function accountHub(plugins, hub) {
  const reply = window.evaAccountReply;
  delete window.evaAccountReply;
  if (reply) queueMicrotask(() => result(reply, hub));
  const box = el("section", {class:"studio account-hub connect-card",attrs:{"aria-label":"Accounts"}},
    head("Accounts"), sub("Add mail or Slack. Check a saved sign-in without opening messages."),
    row(...providers.map(item => action("Add " + item[1], () => connect(item,hub)))));
  for (const [id, name] of [...providers, ["imap","IMAP"]]) {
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
      box.append(stack(row(el("strong",{text:account.label}), sub(name), check, manage(account.id)), status));
    }
  }
  return box;
}
