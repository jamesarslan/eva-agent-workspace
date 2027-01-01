// Settings → Messaging. Only an authenticated owner can see a setup form.
// Practice uses fixed examples. It has no form, network or storage handle.
import { el } from "./dom.js";
import { mark, panel } from "./components.js";
import { currentSessionRevision, hasToken, rememberedSignInChanged, request } from "./api.js";

const endpoint = "/api/local/channels";
const providers = { telegram: "Telegram", whatsapp: "WhatsApp Business" };
const states = new Map([
  ["ready", ["Connected", "ok"]], ["pairing", ["Pairing", "warn"]],
  ["confirm", ["Review ID", "warn"]], ["checking", ["Checking", "busy"]],
  ["offline", ["Offline", "idle"]], ["expired", ["Expired", "warn"]],
]);
const box = (name, ...children) => el("div", { class: "msg-" + name }, ...children);
const hint = text => el("p", { class: "hint", text });
const button = (text, click, style = "") => el("button", {
  class: "btn sm " + style, type: "button", text, on: { click },
});
const text = value => typeof value === "string" ? value.trim() : "";
const items = value => Array.isArray(value) ? value.filter(v => v && typeof v === "object") : [];

// Only known, static setup messages are safe to display. In particular,
// never echo a provider response or the submitted credentials.
const setupMessages = new Set([
  "The configured Telegram owner or bot changed. Refresh Messaging and check again.",
  "Choose a short display name without credentials.",
  "Choose a different display name for this connection.",
  "A project is unavailable. Refresh and choose its folder again.",
  "That bot or phone number ID already has a connection.",
  "Disconnect an unused channel first. Eva supports eight connections.",
  "Could not verify that bot with Telegram. Check its BotFather token.",
  "This bot already has a webhook. Choose a separate Telegram bot for Eva.",
  "Could not verify the phone number ID with Meta. Check the ID and access token.",
  "The WhatsApp receiver needs its own free loopback port (4312). Close the other receiver first.",
  "Could not open messaging data. Check Eva’s data folder.",
  "Could not open the saved connection. Check the vault on this computer.",
]);

// The same chat numbers are used throughout. No free-text input here.
const steps = [
  ["/agents", "See which assistants you can use.", "Eva and Scout are available. You’re talking to Eva."],
  ["/agent scout", "Start a chat with Scout.", "#1 · Scout · No project"],
  ["/projects", "Check which folders this connection can use.", "Orbit is available."],
  ["/project Orbit", "Start a chat with the Orbit project selected.", "#2 · Scout · Orbit"],
  ["/watch", "See counts for Orbit when sharing is on. No task text or files.", "Work · 1 running · 0 waiting · 1 ready\nFactory · Running · 1 of 3 verified"],
  ["/new", "Start fresh with the same assistant and project.", "#3 · Scout · Orbit"],
  ["/where", "Check the current assistant, project and chat.", "#3 · Scout · Orbit\nPlan · Ready."],
  ["/chats", "List your chats, newest first.", "#3 · Scout · Orbit · Current\n#2 · Scout · Orbit\n#1 · Scout · No project"],
  ["/switch 1", "Return to the first chat.", "#1 · Scout · No project"],
  ["/stop", "Imagine a reply is still coming in. Stop just that reply.", "Stop requested for this reply. Other chats are unaffected."],
];

function walkthrough(done) {
  const title = el("h3", { text: "Practice commands" });
  const result = box("result");
  result.setAttribute("role", "status");
  result.setAttribute("aria-atomic", "true");
  let index = 0;
  const back = button("Back", () => { if (index > 0) { index--; draw(); } });
  const next = button("", () => {
    index = index === steps.length ? 0 : index + 1;
    draw();
  }, "primary");
  const count = el("span", { class: "msg-count" });
  function draw() {
    const prev = steps[index - 1], step = steps[index];
    count.textContent = index + " / " + steps.length;
    back.disabled = !prev;
    next.textContent = step ? "Try " + step[0] : "Start over";
    result.replaceChildren(
      prev ? box("line", el("code", { text: prev[0] }), el("p", { text: prev[2] })) :
        box("line", el("strong", { text: "Private chat with Eva" }), hint("New chat · No project selected")),
      hint(step ? step[1] : "Practice complete. You can also use /help for commands and /project none to leave a project."),
    );
  }
  draw();
  return box("practice", box("bar", title, button("Exit example", done)),
    hint("Offline example. These commands stay on this page."), result, box("bar", next, back, count));
}

// Never turn arbitrary account data into a destination. A one-use start
// parameter stays out of the DOM and opens only after a deliberate click.
function privateLink(account) {
  try {
    const url = new URL(account.pair_url);
    const name = url.pathname.substring(1);
    if (url.protocol === "https:" && url.host === "t.me" && !url.username && !url.password && !url.hash &&
        /^[a-z0-9_]{5,32}$/i.test(name) && (!account.bot_name || name === account.bot_name) &&
        /^\?start=[a-z0-9_-]{1,64}$/i.test(url.search)) return url.href;
  } catch { /* Missing or invalid pairing response. */ }
  return "";
}

function webhookTarget(account) {
  try {
    const url = new URL(account.webhook_url);
    if (url.protocol === "http:" && url.host === "127.0.0.1:4312" && !url.username && !url.password &&
        !url.hash && !url.search && /^[a-f0-9]{32}$/.test(account.id) &&
        url.pathname === "/webhooks/whatsapp/" + account.id) return url.href;
  } catch { /* No local callback target available. */ }
  return "";
}

function allowlist(projects, selected = []) {
  const picks = [];
  const summary = el("summary");
  function describe() {
    const count = picks.filter(input => input.checked).length;
    summary.textContent = "Allowed projects · " + (count ? count + " selected" : "None");
    for (const pick of picks) pick.disabled = !pick.checked && count >= 32;
  }
  const list = box("projects");
  const names = new Set(), duplicate = new Set();
  for (const p of projects) {
    if (names.has(p.name)) duplicate.add(p.name);
    names.add(p.name);
  }
  const ids = new Set();
  for (const project of projects) {
    if (!text(project.id) || ids.has(project.id)) continue;
    ids.add(project.id);
    const pick = el("input", { type: "checkbox", value: project.id, autocomplete: "off", on: { change: describe } });
    pick.checked = selected.includes(project.id);
    picks.push(pick);
    const label = duplicate.has(project.name) ? project.name + " · " + project.id : project.name || project.id;
    list.append(el("label", {}, pick, el("span", { text: label })));
  }
  describe();
  const view = picks.length ? el("details", { class: "msg-access" }, summary,
    hint("Choose up to 32. Only these projects appear in /projects."), list) :
    box("empty", hint("No projects available. This connection will have no folder access."),
      el("a", { class: "link", href: "#/work", text: "Manage projects" }));
  return { view, selected: () => picks.filter(input => input.checked).map(input => input.value) };
}

function editProjects(account, projects, save, cancel) {
  const expected = account.project_ids;
  const access = allowlist(projects, expected);
  access.view.open = true;
  const wasShared = account.show_progress === true;
  const progress = el("input", { type: "checkbox", id: "msg-progress", autocomplete: "off", checked: wasShared });
  const sync = () => {
    progress.disabled = !access.selected().length;
    if (progress.disabled) progress.checked = false;
  };
  sync();
  access.view.addEventListener("change", sync);
  const missing = expected.filter(id => !projects.some(p => p.id === id)).length;
  return box("setup",
    box("bar", el("h3", { text: account.label + " · Projects" }), button("Cancel", cancel)),
    hint("Eva shares the project name, file count and languages. A change stops any reply in progress."),
    missing > 0 && hint("Saving will also remove unavailable projects (" + missing + ")."),
    access.view,
    el("label", { class: "msg-agree" }, progress, el("span", { text:
      "Share Work and Factory counts with " + (account.existing ? "/chat /watch" : "/watch") })),
    hint("Only the selected project. No task names, files or approval actions."),
    box("bar", button("Save projects", () => save({
      action: "projects", id: account.id, expected_project_ids: expected, project_ids: access.selected(),
      expected_show_progress: wasShared, show_progress: progress.checked,
    }), "primary")),
  );
}

function reuseBot(bot, projects, save, cancel) {
  const name = /^[a-z0-9_]{5,32}$/i.test(text(bot.bot_name)) ? "@" + bot.bot_name : "Telegram bot " + bot.bot_id;
  const access = allowlist(projects);
  access.view.open = true;
  const agree = el("input", { type: "checkbox", id: "msg-confirm", autocomplete: "off" });
  const submit = button("Link project chats", () => {
    if (!agree.checked) return;
    save({ action: "existing", expected_bot: bot.bot_id, expected_peer: bot.peer_hint,
      project_ids: access.selected(), confirm: true });
  }, "primary");
  submit.disabled = true;
  agree.addEventListener("change", () => { submit.disabled = !agree.checked; });
  return box("setup",
    box("bar", el("h3", { text: name }), button("Cancel", cancel)),
    hint("Check your Telegram ID (" + bot.peer_hint + "). Only this account can use project chats."),
    hint("Choose with /project and ask with /chat. Regular messages still go to your bot."),
    hint("Eva shares the project name, file count and languages. No tools or approvals."),
    access.view,
    el("label", { class: "msg-agree" }, agree,
      el("span", { text: "This is my account. I understand that questions may use model credits." })),
    box("bar", submit),
  );
}

function setup(kind, projects, save, cancel) {
  const telegram = kind === "telegram";
  const inputs = new Map();
  function field(key, label, type, attrs = {}, description = "") {
    const id = "msg-field-" + key;
    const input = el("input", { id, type, required: true, spellcheck: false, attrs: {
      autocomplete: type === "password" ? "new-password" : "off", autocapitalize: "off",
      "aria-describedby": description ? id + "-hint" : null, ...attrs,
    } });
    inputs.set(key, input);
    return el("div", { class: "field" }, el("label", { htmlFor: id, text: label }), input,
      description && el("span", { id: id + "-hint", class: "hint", text: description }));
  }
  const access = allowlist(projects);
  const agree = el("input", { type: "checkbox", required: true, autocomplete: "off", id: "msg-confirm" });
  const submit = el("button", { class: "btn primary", type: "submit",
    text: telegram ? "Create pairing link" : "Connect WhatsApp" });
  const form = el("form", { class: "msg-setup", autocomplete: "off", method: "post" },
    box("bar", el("h3", { text: providers[kind] }), button("Cancel", cancel)),
    hint(telegram ?
      "In Telegram, send /newbot to @BotFather. Create a dedicated bot that no other service uses. Then pair your private chat here." :
      "Use your WhatsApp Business app in Meta. You’ll need an HTTPS webhook that forwards only the callback path Eva shows after setup."),
    box("fields",
      field("label", "Connection name", "text", { maxlength: 40, pattern: ".*\\S.*", title: "Enter a name." }),
      telegram ? field("token", "Bot token", "password", { pattern: "[1-9][0-9]{0,19}:[A-Za-z0-9_\\-]{20,128}",
        title: "Paste the complete token from BotFather." }) : [
        field("phone_id", "Phone number ID", "text", { inputmode: "numeric", pattern: "[1-9][0-9]{0,23}", title: "Enter the numeric ID from Meta." }),
        field("owner_number", "Your WhatsApp number", "text", { inputmode: "tel", pattern: "\\+?[1-9][0-9]{6,14}", title: "Use 7 to 15 digits, including your country code." },
          "Include your country code without spaces. Only this number can use the connection."),
        field("token", "Access token", "password", { pattern: "[!-~]{16,4096}", title: "Paste your complete Meta access token." }),
        field("app_secret", "App secret", "password", { pattern: "[!-~]{16,256}", title: "Paste the app secret from Meta." }),
        field("verify_token", "Webhook verify token", "password", { pattern: "[A-Za-z0-9_\\-]{24,128}", maxlength: 128,
          title: "Use 24 to 128 letters, digits, underscores or hyphens." },
          "Choose 24–128 letters, digits, underscores or hyphens. Keep it for Meta’s webhook setup."),
      ]),
    access.view,
    el("label", { class: "msg-agree" }, agree, el("span", { text:
      (telegram ? "I control this dedicated bot." : "I control this app and number.") + " I understand that messages can use model credits." })),
    box("bar", submit),
  );
  form.addEventListener("input", () => {
    for (const input of inputs.values()) input.setCustomValidity("");
  });
  form.addEventListener("submit", event => {
    event.preventDefault();
    if (submit.disabled || !agree.checked || !form.reportValidity()) return;
    for (const input of inputs.values()) {
      if (!input.value.trim()) { input.focus(); return; }
    }
    const distinct = new Set([inputs.get("label").value.trim()]);
    for (const input of inputs.values()) {
      if (input.type !== "password") continue;
      if (distinct.has(input.value.trim()) || inputs.get("label").value.includes(input.value.trim())) {
        input.setCustomValidity("Use a different value for each private field and the connection name.");
        input.reportValidity();
        return;
      }
      distinct.add(input.value.trim());
    }
    const body = { kind, project_ids: access.selected(), confirm: true };
    for (const [key, input] of inputs) {
      body[key] = input.value.trim();
      if (input.type === "password") input.value = "";
    }
    agree.checked = false;
    save(body);
  });
  return form;
}

function expired(account) {
  return ["pairing", "confirm"].includes(account.state) &&
    account.expires_at && Date.parse(account.expires_at) <= Date.now();
}

function accountRow(account, status, editable, currentAccount, act, openProjects) {
  const telegram = account.kind === "telegram";
  const paused = telegram && status.legacy_telegram && account.existing !== true;
  const state = expired(account) ? "expired" : account.state;
  const [label, tone] = states.get(state) || ["Unknown", "idle"];
  const entry = box("account", box("bar", el("strong", { text: account.label || providers[account.kind] }),
    box("state", mark(tone), label)));
  const folders = (Array.isArray(account.project_ids) ? account.project_ids : []).map(id =>
    items(status.projects).find(p => p.id === id)?.name || "Unavailable project");
  const identity = account.existing ? "Project chats" : telegram && /^[a-z0-9_]{5,32}$/i.test(text(account.bot_name)) ? "@" + account.bot_name :
    !telegram && /^•••[0-9]{4}$/.test(text(account.peer_hint)) ? account.peer_hint : "";
  entry.append(hint([identity, folders.length ? "Projects · " + folders.join(", ") : "No project access"].filter(Boolean).join(" · ")));
  if (account.show_progress && folders.length) entry.append(hint("Progress counts · " + (account.existing ? "/chat /watch" : "/watch")));
  if (paused) {
    // A configured bot takes over the listener. Only remove the saved connection.
    if (!["offline", "expired"].includes(account.state)) return entry;
    entry.append(hint("This saved bot is paused. Disconnecting it leaves your configured Telegram bot in place."));
  } else if (text(account.detail) && !["expired", "pairing", "confirm"].includes(state)) entry.append(hint(text(account.detail)));
  if (!editable || !text(account.id)) return entry;

  const actions = box("bar");
  if (telegram && state === "pairing") {
    const url = privateLink(account);
    if (url) {
      entry.append(hint("Open the bot in Telegram and tap Start. Keep the link private."));
      actions.append(button("Open Telegram", () => {
        if (!currentAccount() || expired(account)) return;
        window.open(url, "_blank", "noopener,noreferrer");
      }, "primary"));
    } else entry.append(hint("Pairing link unavailable. Refresh to check again."));
  }
  if (telegram && state === "confirm" && /^[0-9]+$/.test(text(account.peer_hint))) {
    entry.append(hint("Check that Telegram user ID " + account.peer_hint + " belongs to you. Disconnect if it doesn’t."));
    actions.append(button("Approve ID " + account.peer_hint, () => {
      if (currentAccount() && !expired(account)) act({ action: "approve", id: account.id, peer_hint: account.peer_hint });
    }, "primary"));
  }
  if (!paused && state === "expired") entry.append(hint("Pairing expired. Disconnect and add the bot again."));
  const end = Date.parse(text(account.expires_at));
  if (Number.isFinite(end) && ["pairing", "confirm"].includes(state)) {
    entry.append(hint("Pair by " + new Date(end).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) + "."));
  }
  const callback = !telegram && webhookTarget(account);
  if (callback) {
    entry.append(el("details", { class: "msg-access", open: state !== "ready" },
      el("summary", { text: "Webhook setup" }),
      hint("Forward only this path through HTTPS. Keep Eva’s other routes private."),
      el("code", { text: callback }),
      hint("In Meta, use your public HTTPS address, enter the same verify token and subscribe to messages. Then choose Refresh here.")));
  }
  if (!paused && Array.isArray(account.project_ids) && ["ready", "checking", "offline"].includes(state) &&
      (account.project_ids.length || items(status.projects).length) && (!telegram || account.peer_hint)) {
    const edit = button("Edit projects", () => { if (currentAccount()) openProjects(account); });
    edit.setAttribute("aria-label", "Edit projects for " + account.label);
    actions.append(edit);
  }
  const disconnect = button(account.existing ? "Unlink chats" : "Disconnect", () => {
    const decline = button("Cancel", () => { entry.replaceChild(actions, confirm); disconnect.focus(); });
    const message = account.existing ? "Unlink project chats? Your original bot will keep working." : "Disconnect " + account.label + "?";
    const confirm = box("bar", el("span", { text: message }), decline,
      button(account.existing ? "Unlink now" : "Disconnect now", () => { if (currentAccount()) act({ action: "disconnect", id: account.id }); }, "danger"));
    entry.replaceChild(confirm, actions);
    decline.focus();
  }, "quiet");
  disconnect.setAttribute("aria-label", (account.existing ? "Unlink chats for " : "Disconnect ") + account.label);
  actions.append(disconnect);
  entry.append(actions);
  return entry;
}

function phoneForm(device, cancel, save) {
  const edit = Boolean(device.id);
  const number = el("input", { type: "tel", required: true, autocomplete: "off", placeholder: "+1 555 012 0000" });
  const field = (title, input) => el("label", { class: "field" }, el("span", { text: title }), input);
  const rows = box("body");
  const add = button("Add person", () => append({}));
  const update = () => {
    add.disabled = rows.childElementCount >= 8;
    for (const btn of rows.querySelectorAll("button")) btn.disabled = rows.childElementCount <= 1;
  };
  function append(c) {
    if (rows.childElementCount >= 8) return;
    const name = el("input", { required: true, autocomplete: "off", value: c.name || "", placeholder: "Family",
      attrs: { maxlength: 24, pattern: "[A-Za-z][A-Za-z0-9_\\-]{0,23}", title: "Use a short name starting with a letter, without spaces." } });
    const phone = el("input", { type: "tel", required: true, autocomplete: "off", value: c.number ? "+" + c.number : "" });
    const send = el("input", {type:"checkbox"});
    send.checked = c.can_send === true;
    const bots = el("input", {type:"checkbox"});
    bots.checked = c.can_choose_bots === true;
    phone.addEventListener("input", () => { send.checked = false; bots.checked = false; });
    const row = box("fields", field("Name in chat", name), field("Allowed number", phone),
      el("label", {class:"msg-agree"}, send, el("span",{text:"Can send ready PDFs to listed people without another approval"})),
      el("label", {class:"msg-agree"}, bots, el("span",{text:"Can list and switch to other bots"})),
      button("Remove person", () => { row.remove(); update(); }, "quiet"));
    rows.append(row);
    update();
  }
  for (const person of edit ? device.contacts : [{name:"Me"}]) append(person);
  const agree = el("input", { type:"checkbox", required:true });
  const error = box("status");
  error.setAttribute("role","alert");
  const form = el("form", { class:"msg-setup", autocomplete:"off", method:"post" },
    box("bar", el("h3", { text: edit ? "Allowed people" : "Link WhatsApp" }), button("Cancel", cancel)),
    edit ? hint("Saving restarts the linked connection. Only listed people can chat or receive approved PDFs.") :
      box("fields", field("Eva’s dedicated WhatsApp number", number)),
    hint("Include country codes. Each person has separate chats. The dashboard owner can see them. Models see names and message text."),
    hint("Each person starts with Eva, personal notes and photo questions. No workspace access. Photos and saved notes go to the model. The dashboard owner can see conversations."),
    hint("In Native Chat, ask Eva to prepare a PDF for WhatsApp. After you review it, trusted senders can use /pdfs and Send travel guide to Family for seven days."),
    rows, box("bar", add), error,
    el("label", { class:"msg-agree" }, agree, el("span", { text:"I control this dedicated number. These people can chat with Eva and use model credits." })),
    box("bar", el("button", { class:"btn primary", type:"submit", text:edit ? "Save people" : "Show QR code" })));
  const digits = s => s.replace(/[ ()-]/g,"").replace(/^\+/,"");
  form.addEventListener("submit", e => {
    e.preventDefault();
    if (!form.reportValidity() || !agree.checked) return;
    const contacts = [...rows.children].map(row => {
      const [name, phone, send, bots] = row.querySelectorAll("input");
      return { name:name.value.trim(), number:digits(phone.value), ...(send.checked ? {can_send:true} : {}), ...(bots.checked ? {can_choose_bots:true} : {}) };
    });
    const own = edit ? device.number : digits(number.value);
    const numbers = [own, ...contacts.map(c => c.number)];
    if (!numbers.every(n => /^[1-9]\d{6,14}$/.test(n)) || new Set(numbers).size !== numbers.length ||
      new Set(contacts.map(c => c.name.toLowerCase())).size !== contacts.length) {
      error.textContent = "Use different names and phone numbers with 7 to 15 digits, including country codes.";
      return;
    }
    save(edit ? {action:"phone_senders",id:device.id,contacts,confirm:true} :
      {action:"link_phone",number:own,contacts,confirm:true});
  });
  return form;
}

function drawCode(canvas, grid) {
  if (!Array.isArray(grid) || grid.length < 21 || grid.length > 177 ||
    !grid.every(row => typeof row === "string" && row.length === grid.length && /^[01]+$/.test(row))) return;
  const scale = 5;
  canvas.width = canvas.height = (grid.length + 8) * scale;
  const ctx = canvas.getContext("2d");
  ctx.fillStyle = "#fff";
  ctx.fillRect(0,0,canvas.width,canvas.height);
  ctx.fillStyle = "#000";
  grid.forEach((row,y) => [...row].forEach((v,x) => {
    if (v === "1") ctx.fillRect((x+4)*scale,(y+4)*scale,scale,scale);
  }));
  canvas.hidden = false;
}

// Retain the actual form through routine Settings redraws. Nothing is copied
// to application state. Leaving Messaging, signing out or changing owner
// clears all fields and cancels outstanding reads.
let current = null;
export function clearMessaging() {
  current?.dispose();
  current = null;
}

export function messagingPanel(root, { preview, signedIn }) {
  const revision = currentSessionRevision();
  if (current && root.contains(current.el) && current.revision === revision &&
      current.preview === preview && current.signedIn === signedIn) return current;
  clearMessaging();
  const view = panel("Messaging", { id: "settings-messaging-panel" });
  const page = view.el;
  const notice = box("status");
  notice.setAttribute("role", "status");
  const area = box("body");
  view.body.append(notice, area);
  let scan = "";
  let active = false, writing = false, mode = "", snapshot = null, timer, pending;
  const connected = () => active && page.isConnected && revision === currentSessionRevision();
  const authenticated = () => signedIn && hasToken();
  const editable = () => connected() && !preview && authenticated() &&
    snapshot?.preview === false && snapshot.can_connect === true;
  const telegramAllowed = () => !snapshot?.legacy_telegram;
  const existingAvailable = () => !telegramAllowed() && editable() &&
    /^[1-9][0-9]{0,19}$/.test(text(snapshot.existing_telegram?.bot_id)) &&
    /^[1-9][0-9]{0,19}$/.test(text(snapshot.existing_telegram?.peer_hint)) &&
    !items(snapshot.accounts).some(a => a.kind === "telegram" && a.existing);
  const wipe = () => {
    for (const field of area.querySelectorAll("input")) field.value = "";
    area.replaceChildren();
  };
  function reset() {
    clearTimeout(timer);
    pending?.abort();
    pending = null;
  }
  function stop() {
    scan = "";
    active = writing = false;
    reset();
    wipe();
    notice.textContent = "";
    snapshot = null;
    mode = "";
    document.removeEventListener("visibilitychange", visible);
    window.removeEventListener("pagehide", stop);
    window.removeEventListener("storage", signInChanged);
  }
  function signInChanged(event) {
    if (preview || !rememberedSignInChanged(event)) return;
    stop();
    notice.textContent = "The sign-in changed in another tab. Reopen Messaging to check the connection.";
  }
  const observer = new MutationObserver(() => {
    if (!root.contains(page)) dispose();
  });
  function dispose() {
    observer.disconnect();
    stop();
    if (current?.el === page) current = null;
  }
  function show(visibleNow) {
    if (active === visibleNow) return;
    if (!visibleNow) { stop(); return; }
    active = true;
    observer.observe(root, { childList: true });
    document.addEventListener("visibilitychange", visible);
    window.addEventListener("pagehide", stop);
    window.addEventListener("storage", signInChanged);
    list();
    load();
  }
  function visible() {
    if (document.hidden) {
      clearTimeout(timer);
      area.querySelector(".msg-qr")?.remove();
    }
    else if (connected() && !mode && !writing && (watchPhone() || pairing(true) ||
      items(snapshot?.accounts).some(a => a.state === "checking"))) load();
  }
  function pairing(includeExpired = false) {
    return editable() && telegramAllowed() && items(snapshot.accounts).some(a =>
      a.kind === "telegram" && ["pairing", "confirm"].includes(a.state) && (includeExpired || !expired(a)));
  }
  function watchPhone() {
    return ["pairing","starting"].includes(snapshot?.device?.state) ||
      (snapshot?.device?.state === "paired" && !text(snapshot.linked_whatsapp).startsWith("Connected."));
  }
  function schedule() {
    clearTimeout(timer);
    if (!mode && !document.hidden && (watchPhone() || pairing())) timer = setTimeout(load, 3000);
    else if (!mode && !document.hidden && editable() &&
        items(snapshot?.accounts).some(a => a.kind === "whatsapp" && a.state === "checking")) {
      timer = setTimeout(load, 10000);
    }
  }
  function switchTo(next, account) {
    if (!connected() || writing) return;
    reset();
    mode = next;
    notice.textContent = "";
    wipe();
    const exit = () => switchTo("");
    if (next === "practice") area.append(walkthrough(exit));
    else if (next === "phone" && editable() && snapshot.device) {
      area.append(phoneForm(snapshot.device, exit, body => {
        if (body.action === "link_phone") {
          scan = crypto.randomUUID().replaceAll("-","");
          body.scan = scan;
        }
        change(body);
      }));
    }
    else if (next === "projects" && editable() && snapshot.accounts.includes(account)) {
      area.append(editProjects(account, items(snapshot.projects), change, exit));
    } else if (next === "existing" && existingAvailable()) {
      area.append(reuseBot(snapshot.existing_telegram, items(snapshot.projects), change, exit));
    } else if (Object.hasOwn(providers, next) && editable() && (next !== "telegram" || telegramAllowed())) {
      area.append(setup(next, items(snapshot.projects), change, exit));
    } else {
      mode = "";
      list();
      schedule();
    }
    const focus = area.querySelector("input, .msg-practice .primary, .msg-example");
    focus?.focus({ preventScroll: true });
    if (next) page.scrollIntoView({ block: "start" });
  }
  function list() {
    if (!connected() || mode) return;
    const sample = preview || snapshot?.preview === true;
    const practice = button("Practice commands", () => switchTo("practice"), "msg-example");
    const reload = button("Refresh", () => load(), "quiet msg-refresh");
    const canRead = preview || authenticated();
    const intro = box("intro", hint(sample ?
      "Preview only. These accounts are examples. No messages are sent." :
      "Each person has separate chats. Replies can use model credits. No plugin access or approvals carry over."),
      box("bar", practice, canRead && (!sample || !snapshot) && reload));
    area.replaceChildren(intro);
    if (!canRead) area.append(hint("Sign in as the owner to manage connections."));
    else if (snapshot && !editable() && !sample) {
      area.append(hint("Changes are unavailable. Check Eva’s sign-in and local storage on this computer."));
    } else if (editable() && Array.isArray(snapshot.agents) && !snapshot.agents.length) {
      area.append(hint("No supported assistants are available on this computer."),
        el("a", { class: "link", href: "#/models", text: "Check model accounts" }));
    }
    if (!snapshot) return;
    const device = snapshot.device;
    if (editable() && device) {
      const title = el("h3", { text:"WhatsApp · Linked device" });
      const actions = box("bar", title);
      const section = box("provider", actions);
      if (device.state === "missing") {
        section.append(hint("To pair by QR code, the host needs Node and the Hermes WhatsApp bridge. See “Use a linked WhatsApp device” in the messaging guide."));
      } else if (device.state === "available") {
        actions.append(button("Link WhatsApp", () => switchTo("phone"), "primary"));
        section.append(hint("Use a dedicated number. Choose who can chat, then scan a QR code with that phone."));
      } else {
        const pairing = device.state === "pairing";
        const status = text(snapshot.linked_whatsapp);
        const people = items(device.contacts).map(c => text(c.name) + " · …" + text(c.number).slice(-4) + (c.can_send ? " · Can send PDFs" : "") + (c.can_choose_bots ? " · Other bots" : " · Eva only"));
        section.append(el("strong", {text:"Eva · …" + text(device.number).slice(-4)}),
          hint("Allowed people · " + people.join(", ")));
        if (pairing) {
          section.append(hint(scan ? "On Eva’s phone open WhatsApp → Linked devices → Link a device. Scan the code here. Keep this page private." :
            "Pairing is in progress. Use the tab that started pairing or cancel and try again."));
          if (scan) {
            const canvas = el("canvas",{class:"msg-qr",hidden:true,attrs:{"aria-label":"Private WhatsApp pairing code"}});
            const progress = hint("Waiting for a new code…");
            section.append(canvas, progress);
            request(endpoint,{headers:{"X-Eva-Agent":"active"},method:"POST",body:{action:"phone_code",scan},redirect:"error"}).then(data => {
              if (connected() && canvas.isConnected && !document.hidden && snapshot?.device?.id === device.id) {
                drawCode(canvas,data.grid);
                progress.hidden = !canvas.hidden;
              }
            }).catch(() => { progress.textContent = "Checking the connection again…"; });
          }
        } else {
          scan = "";
          section.append(hint(status || "Checking the linked phone…"));
          if (device.state === "paired") {
            actions.append(button("Edit people", () => switchTo("phone")));
            section.append(hint("Ask a question or send a photo to Eva. Use /remember with a short note, /memory to review and /forget 1 to remove a note. Trusted PDF senders can use /pdfs."));
          }
        }
        const controls = box("bar");
        controls.append(button(pairing ? "Cancel pairing" : "Disconnect phone", () => {
          controls.replaceChildren(hint("Stop replies and remove access in Eva? Also unlink this device on the phone."),
            button("Keep", list),button("Stop and remove", () => change({action:"unlink_phone",id:device.id,confirm:true}),"danger"));
          clearTimeout(timer);
        }, "quiet"));
        section.append(controls);
      }
      area.append(section);
    } else if (canRead && !sample && snapshot.linked_whatsapp) {
      area.append(box("provider", el("h3", { text: "WhatsApp · Linked device" }),
        hint(text(snapshot.linked_whatsapp)), hint("Managed on this computer. Each sender has a separate chat. Refresh to check the connection.")));
    }
    const accounts = items(snapshot.accounts);
    const origin = snapshot;
    for (const [kind, name] of Object.entries(providers)) {
      const legacy = kind === "telegram" && !telegramAllowed();
      const matches = accounts.filter(account => account.kind === kind);
      const reuse = legacy && existingAvailable();
      const add = reuse ? button("Use existing bot", () => switchTo("existing")) :
        editable() && !legacy ? button(kind === "telegram" ? "Add bot" : "Add number", () => switchTo(kind)) : null;
      const section = box("provider", box("bar", el("h3", { text: name }), add));
      if (reuse) section.append(hint("Enable /chat on your current bot without entering another token."));
      else if (legacy && !matches.some(a => a.existing)) {
        section.append(hint("Telegram is already configured outside Settings. Check that the owner’s private ID is allowed and the bot is on."));
      } else if (!matches.length) section.append(hint(kind === "telegram" ?
        "Use a dedicated bot and a private link. You’ll confirm your Telegram ID here. No public webhook needed." :
        "Use the official Cloud API. You’ll need a Meta app, a business number and an HTTPS webhook."));
      for (const account of matches) {
        section.append(accountRow(account, snapshot, editable(),
          () => snapshot === origin && !mode && !writing && editable(), change, (row) => switchTo("projects", row)));
      }
      area.append(section);
    }
  }

  async function load() {
    if (!connected() || mode || writing || (!preview && !authenticated())) return;
    reset();
    const read = pending = new AbortController();
    const refresh = area.querySelector(".msg-refresh");
    if (refresh) refresh.disabled = true;
    if (!snapshot) notice.textContent = "Checking connections…";
    try {
      const data = await request(endpoint, { headers:{"X-Eva-Agent":"active"}, signal: read.signal, redirect: "error" });
      if (!connected() || read.signal.aborted) return;
      if (!Array.isArray(data?.accounts) || (preview && data.preview !== true)) throw new Error();
      notice.textContent = "";
      if (data.device?.state === "pairing" || JSON.stringify(data) !== JSON.stringify(snapshot) || items(data.accounts).some(expired)) {
        snapshot = data;
        list();
      }
      schedule();
    } catch {
      if (!connected() || read.signal.aborted) return;
      snapshot = null;
      list();
      notice.textContent = "Could not check connections. Refresh to try again.";
    } finally {
      if (pending === read) pending = null;
      if (refresh) refresh.disabled = false;
    }
  }

  async function change(body) {
    if (!editable() || writing || mode === "practice" || (body.kind === "telegram" && !telegramAllowed())) return;
    if (body.action === "existing" && (mode !== "existing" || !existingAvailable())) return;
    const unlinked = body.action === "disconnect" && items(snapshot.accounts).some(a => a.id === body.id && a.existing);
    reset();
    const write = pending = new AbortController();
    writing = true;
    const enabled = [...area.querySelectorAll("button:enabled, input:enabled")];
    for (const control of enabled) control.disabled = true;
    notice.textContent = "Saving…";
    try {
      const data = await request(endpoint, { headers:{"X-Eva-Agent":"active"}, method: "POST", body, signal: write.signal, redirect: "error" });
      if (!connected() || write.signal.aborted) return;
      if (data?.preview !== false || !Array.isArray(data.accounts)) throw new Error();
      snapshot = data;
      mode = "";
      notice.textContent = unlinked ? "Project chats unlinked. Your original bot is still connected." :
        body.action === "existing" ? "Linked. Send /chat for help." :
        body.action === "disconnect" ? "Disconnected." :
        body.action === "projects" ? "Projects updated. Send /projects to check the list." : "";
      wipe();
      list();
      schedule();
    } catch (error) {
      if (!connected() || write.signal.aborted) return;
      if ([401, 403].includes(error.status)) {
        mode = "";
        snapshot = null;
        wipe();
        list();
        notice.textContent = "Owner access is required. Sign in again.";
      } else {
        const failedSetup = body.kind && error.status >= 400 && error.status < 500;
        const explanation = setupMessages.has(error.message) ? error.message : "Check the connection details.";
        notice.textContent = failedSetup ? explanation + " Re-enter the private fields to try again." :
          "Eva couldn’t confirm the change. Refresh the connection list before retrying.";
        if (!failedSetup) { mode = ""; snapshot = null; wipe(); list(); }
      }
      notice.scrollIntoView({ block: "nearest" });
    } finally {
      if (pending === write) {
        pending = null;
        writing = false;
        for (const control of enabled) control.disabled = false;
      }
    }
  }

  current = { el: page, show, dispose, preview, signedIn, revision };
  return current;
}
