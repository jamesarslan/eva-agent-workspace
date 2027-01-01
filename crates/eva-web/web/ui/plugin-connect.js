// One box that connects any app or tool server: paste a link, a command or JSON, or type a name.
// Eva reads the text on the server, shows what it understood and starts nothing before Connect.
import { el, announce } from "./dom.js";
import { currentSessionRevision, request } from "./api.js";
import { action, chip, failure, field, link, loading, note, row, sheet, stack, sub } from "./studio.js";
import { appRules, count, inShort, letItLook, toolCount } from "./app-rules.js";
import { chooseWho, saveWho } from "./app-who.js";
import { elsewhere } from "./visit.js";

const api = (path, body) => request("/api/local/plugins/" + path, body ? { method: "POST", body } : {});
const names = list => list.length < 2 ? list.join("") : list.slice(0, -1).join(", ") + " and " + list.at(-1);

// Other parts of the page show the connected apps too, such as the details of a Work session.
export const appsChanged = () => window.dispatchEvent(new CustomEvent("eva:apps-changed"));

const pageOf = account => "#/plugins?app=" + encodeURIComponent(account);

function whatItDoes(server) {
  if (server.transport === "http") {
    let host = server.runs;
    try { host = new URL(server.runs).host; } catch { /* An address with a field in it stays as it is. */ }
    return "Connects to " + host;
  }
  return "Starts this program on the computer running Eva";
}

const here = () => !elsewhere && ["127.0.0.1", "localhost", "[::1]"].includes(location.hostname);

// Eva registers a fresh loopback address and state for each app sign-in. Never visit a pasted
// address. Send only the fields that the waiting listener checks, to its original address.
function appReturn(open) {
  if (!window.isSecureContext) return null;
  const page = new URL(open);
  const one = (params, name) => params.getAll(name).length === 1 ? params.get(name) : "";
  const back = one(page.searchParams, "redirect_uri");
  const state = one(page.searchParams, "state");
  const port = /^http:\/\/127\.0\.0\.1:([1-9]\d{3,4})\/callback$/.exec(back)?.[1];
  if (page.protocol !== "https:" || !port || +port < 1024 || +port > 65535 || !state) return null;
  return raw => {
    if (raw.length > 4096 || !raw.startsWith(back + "?") || /[^!-~]|[#\\]|%(?![\da-f]{2})/i.test(raw)) return "";
    const reply = new URLSearchParams(raw.slice(back.length));
    const code = one(reply, "code");
    const issuer = one(reply, "iss");
    if (!/^[!-~]+$/.test(code) || one(reply, "state") !== state || reply.has("error") ||
        (reply.has("iss") && !issuer)) return "";
    const query = new URLSearchParams({ code, state });
    if (issuer) query.set("iss", issuer);
    const url = back + "?" + query;
    return url.length <= 4096 ? url : "";
  };
}

function returnField(check, signal, status) {
  const input = el("input", { class: "studio-input", type: "password", autocomplete: "off",
    attrs: { spellcheck: "false", autocapitalize: "none", autocorrect: "off" } });
  const clear = () => { input.value = ""; };
  window.addEventListener("hashchange", clear, { signal });
  window.addEventListener("pagehide", clear, { signal });
  signal.addEventListener("abort", clear);
  const submit = action("Finish sign-in", async () => {
    if (submit.disabled || signal.aborted || !input.isConnected) return;
    const url = check(input.value);
    clear();
    if (!url) {
      status.replaceChildren(note("Copy the full return address from this sign-in and try again.", "error"));
      return input.focus();
    }
    submit.disabled = input.disabled = true;
    status.replaceChildren(loading("Checking the sign-in…"));
    try {
      // Only the normal status check below can confirm that the app accepted the sign-in.
      const result = await request("/api/local/oauth/relay-callback", { method: "POST", redirect: "error", signal, body: { url } });
      if (!result?.ok || result.status !== 303) throw Error();
    } catch {
      if (signal.aborted) return;
      status.replaceChildren(note("Eva could not deliver the link. Try again or start a new sign-in.", "error"));
      submit.disabled = input.disabled = false;
    }
  });
  return el("details", { class: "connect-how", open: !here() },
    el("summary", { text: "Signing in from another computer?" }),
    stack(sub("If the page at 127.0.0.1 won’t open after you approve, copy the full address from that tab and paste it here."),
      field("Return address", input), row(submit)));
}

// A sign-in in the browser. The person presses a normal link, so no browser blocks the page.
// A failure stays here with its reason and a new start. `stopped` hears of a cancel, and of a
// sign-in that could not begin at all.
export function signInBox(what, { done, stopped }) {
  const box = stack();
  const revision = currentSessionRevision();
  let id = "", turn = 0, attempt;
  const drop = made => { if (made) request("/api/local/plugins/sign-in/" + made, { method: "DELETE" }).catch(() => {}); };
  const cancel = () => {
    turn += 1;
    attempt?.abort();
    drop(id);
    stopped("");
  };
  function ended(problem) {
    attempt?.abort();
    const again = action("Start again", run, "primary");
    box.replaceChildren(note(problem, "error"), row(again, action("Cancel", cancel, "quiet")));
    announce(problem);
    again.focus();
  }
  async function run() {
    const mine = ++turn;
    attempt?.abort();
    drop(id);
    id = "";
    box.replaceChildren(loading("Preparing the sign-in…"));
    let made;
    try { made = await api("sign-in", what); }
    catch (e) { return mine === turn && stopped(failure(e)); }
    if (mine !== turn) return drop(made.id);
    id = made.id;
    const check = appReturn(made.open);
    const expires = Date.now() + 600_000;
    attempt = new AbortController();
    const active = () => revision === currentSessionRevision() && Date.now() < expires;
    const status = stack(loading("Waiting for you to sign in…"));
    const link = el("a", { class: "studio-action primary", href: made.open, target: "_blank", rel: "noopener noreferrer", text: "Open the sign-in page" });
    box.replaceChildren(
      sub("You sign in at " + made.site + ". Eva does not see your password. Come back here afterwards."),
      row(link, action("Cancel", cancel, "quiet")));
    if (check) box.append(returnField(raw => active() && check(raw), attempt.signal, status));
    else if (!here()) box.append(sub(window.isSecureContext ? "Open this link on Eva’s computer." :
      "Open Eva over HTTPS to sign in remotely, or use the browser on Eva’s computer."));
    box.append(status, row(sub("This page is good for about ten minutes."), action("Start again", run, "quiet")));
    announce("Open the sign-in page.");
    link.focus();
    for (let missed = 0; mine === turn;) {
      await new Promise(next => setTimeout(next, 1500));
      if (mine !== turn) return;
      if (!active()) return ended("Eva stopped waiting for this sign-in. Start again.");
      let now;
      try {
        now = await request("/api/local/plugins/sign-in/" + id);
        missed = 0;
      } catch (e) {
        // A short break in the connection is not the end. An answer of Eva is.
        if (mine !== turn || (e.status !== 400 && ++missed < 10)) continue;
        return ended(failure(e));
      }
      if (mine !== turn || !now.result) continue;
      turn += 1;
      attempt.abort();
      return now.result.ok ? done(now.result) : ended(now.result.problem);
    }
  }
  run();
  return box;
}

// One understood server, from the first look to a connected app. `source` says where the server
// reads it again: the pasted text, or the settings of another program. `useKey` opens another form
// for a key. `changed(over, account)` says whether nothing is left to do here. `keys` are the placeholders
// of keys from the person's message, by field: this page never has the keys themselves. `reread` draws
// the box again with what is true now, and `finished` hears that the person is done.
function serverCard(server, source, { openOwnForm, useKey, chat, changed, reread, finished = () => {}, open = true, keys = {} }) {
  const card = el("section", { class: "connect-card", attrs: { "data-connect-server": server.service, "aria-label": server.label } });
  const inputs = new Map();
  const held = { ...keys };
  let withKey = !server.known && Boolean(held.access_key), signInAt = "", problem = "", another = false;
  const accounts = server.accounts || [];
  const full = server.new_app_full_access && !server.own_form
    ? el("input", { type: "checkbox", checked: true }) : null;
  const grant = () => full?.checked ? { full_access: true } : {};
  const account = accounts.find(a => a.agents.includes(chat?.agent)) || accounts[0];
  const agent = chat?.name;
  const label = el("input", { class: "studio-input", value: server.label, maxLength: 50, attrs: { "aria-label": "Name" } });

  const title = (...extra) => row(el("strong", { text: server.label }), server.known && chip("In Eva’s catalogue"), ...extra);
  // An app of the catalogue with a hosted server offers the sign-in before it asks for a key.
  const signInFirst = () => !withKey && server.sign_in && !Object.keys(held).length;
  const code = (text = signInFirst() ? server.sign_in.address : server.runs) => el("code", { class: "connect-runs", text });
  const site = () => new URL(server.sign_in.address).host;
  const inBrowser = () => action("Sign in with the browser", signIn, "primary");

  // Change between the sign-in and a key.
  function choose(key) {
    if (key && useKey) return useKey();
    if (!key) for (const slot of Object.keys(held)) delete held[slot];
    withKey = key;
    problem = "";
    form();
    card.querySelector("input, .studio-action")?.focus();
  }

  function signInForm() {
    card.replaceChildren(title(server.connected.length ? chip("Connected as " + names(server.connected), "ok") : null),
      sub(server.summary), code(),
      sub("Eva contacts " + site() + " when you start. You sign in on a page of the app, and Eva needs no key."),
      server.sign_in.warning ? note(server.sign_in.warning, "warn") : "",
      problem ? note(problem, "error") : "",
      row(inBrowser(), action("Use a key instead", () => choose(true), "quiet"), help()), afterwards());
  }

  const afterwards = () => {
    const standard = "After that Eva’s agents can use it. " + (server.known ? "It reads alone and asks before changes." : "It asks before each step.");
    if (!full) return sub(standard);
    const detail = sub("");
    const explain = () => { detail.textContent = full.checked
      ? "Agents with access may send, change or delete data without asking. The app’s own limits still apply."
      : standard; };
    full.onchange = explain;
    explain();
    return stack(el("label", { class: "row" }, full, "Full app access"), detail);
  };

  const help = () => server.docs_url && el("a", { class: "studio-action quiet", href: server.docs_url, target: "_blank", rel: "noreferrer", text: "Help from the maker" });

  // Taken from the message. The person can put another key in its place.
  function heldKey(f) {
    return el("div", { class: "studio-field", attrs: { "data-connect-held": f.slot } }, el("span", { text: f.label }),
      row(el("span", { class: "hidden-key", text: "The key from your message" }), action("Use another key", () => {
        delete held[f.slot];
        withKey = true;
        form();
        card.querySelector("[data-connect-field=" + CSS.escape(f.slot) + "]")?.focus();
      }, "quiet")), sub("Eva hid it from the model and puts it in its key store."));
  }

  function input(f) {
    if (held[f.slot]) return heldKey(f);
    const box = el("input", {
      class: "studio-input", type: f.secret ? "password" : "text", placeholder: f.placeholder || "",
      autocomplete: f.secret ? "new-password" : "off", spellcheck: false, attrs: { "data-connect-field": f.slot },
    });
    inputs.set(f.slot, { box, secret: f.secret, needed: f.required && f.label });
    const hint = [f.help, f.secret && "Saved in Eva’s key store."].filter(Boolean).join(" ");
    return field(f.label + (f.required ? "" : " (optional)"), box, hint);
  }

  function form() {
    inputs.clear();
    if (account && chat && !another && !Object.keys(held).length) return alreadyThere();
    if (signInFirst()) return signInForm();
    const missing = server.fields.filter(f => !f.given && (f.required || f.secret || f.placeholder));
    const taken = server.fields.filter(f => f.given && f.secret);
    // A new key for an app that is connected already goes to that one.
    const again = account && chat && server.known && !another;
    const go = action(again ? "Use this key for " + account.label : "Connect", () => connect(again), "primary");
    const runs = [code(), ...server.settings.map(s => sub(s.name + ": " + s.value))];
    card.replaceChildren(title(server.connected.length ? chip("Connected as " + names(server.connected), "ok") : null),
      sub(server.known ? server.summary : whatItDoes(server) + "."),
      // Nothing starts from this card when the app has a form of its own, so the command waits folded.
      ...(server.own_form ? [el("details", { class: "connect-how" }, el("summary", { text: "How to connect" }), stack(...runs))] : runs),
      ...server.notes.map(text => note(text)),
      server.warning ? note(server.warning, "warn") : "",
      server.missing_program ? note("This needs " + program(server.missing_program) + " on the computer running Eva. Install it first.", "warn") : "",
      problem ? note(problem, "error") : "",
      ...(server.own_form ? [] : [
        ...missing.map(input),
        ...(withKey && !server.known ? [input({ slot: "access_key", label: "Key", secret: true, required: true, help: "Make one on the settings page of this app, then paste it here." })] : []),
        signInAt && !withKey ? sub("This server lets you sign in with the browser, at " + signInAt + ".") : "",
        taken.length ? sub("Taken from your text: " + names(taken.map(f => f.label)) + ". Eva keeps " + (taken.length === 1 ? "it" : "them") + " in its key store.") : "",
        server.known ? "" : field("Name", label),
      ]),
      row(...(signInAt && !withKey ? [inBrowser(), action("Use a key instead", () => choose(true), "quiet")]
        : [server.own_form ? action("Set up", () => openOwnForm(server.service), "primary") : go,
          again && action("Connect another account", () => { another = true; form(); }, "quiet"),
          server.sign_in && action("Sign in with the browser instead", () => choose(false), "quiet")]),
        help()),
      again || server.own_form ? "" : afterwards());
  }

  // Connected before, perhaps from this same card.
  function alreadyThere() {
    const nobody = !account.paused && !account.chat && !account.agents.length;
    const thisChat = account.chat && account.chat.agent === chat.agent && account.chat.thread === chat.thread;
    const who = account.paused ? "It is switched off for everyone." : nobody ? "It is on for nobody." : thisChat ? "Only this chat may use it."
      : account.chat ? "Only one chat may use it." : (account.names.length > 4 ? count(account.names.length, "agent") : names(account.names)) + " may use it.";
    const press = (label, work) => {
      const button = action(label, async () => {
        button.disabled = true;
        problem = "";
        try { await work(); changed(true); await reread(); } catch (e) { problem = failure(e); alreadyThere(); }
      }, "primary");
      return button;
    };
    const path = encodeURIComponent(account.id);
    card.replaceChildren(title(chip(account.paused ? "Off" : "Connected as " + account.label, account.paused || nobody ? "" : "ok")),
      sub(who), problem ? note(problem, "error") : "",
      row(account.paused ? press("Turn on", () => api(path + "/switch", { on: true }))
        : nobody ? press("Turn on for all agents", () => saveWho(account.id, "everyone"))
        : !account.chat && !account.agents.includes(chat.agent) && press("Let " + agent + " use it", () => api(path + "/give", { agent: chat.agent })),
        !account.paused && action("Change who", () => chooseWho(account, () => { changed(true); void reread(); }, chat)),
        link("Open its page", pageOf(account.id)), action("Connect another account", () => { another = true; problem = ""; form(); }, "quiet")));
  }

  async function connect(again) {
    const gap = [...inputs.values()].find(i => i.needed && !i.box.value.trim());
    if (gap) {
      card.querySelector(".connect-gap")?.remove();
      gap.box.after(el("span", { class: "connect-gap", text: gap.needed + " is missing. Paste it here first." }));
      announce(gap.needed + " is missing.");
      return gap.box.focus();
    }
    const fields = {}, secrets = {};
    for (const [slot, { box, secret }] of inputs) if (box.value.trim()) (secret ? secrets : fields)[slot] = box.value.trim();
    problem = "";
    const wait = server.transport === "http" ? "Contacting the server…" : "Starting the server. The first start downloads it and can take two minutes.";
    card.replaceChildren(title(), code(), loading(wait));
    announce(wait);
    try {
      const done = await api("connect", { ...source, label: server.known ? "" : label.value, fields, secrets,
        with_key: withKey && !server.known, keys: held, account: again ? account.id : "", ...(again ? {} : grant()) });
      if (done.ok) return again ? renewed(done) : works(done);
      problem = done.problem;
      if (done.sign_in_at && !withKey) { signInAt = done.sign_in_at; problem = ""; }
      else if (done.asks_sign_in && !server.known) { withKey = true; problem = done.problem + " Paste a key for it."; }
      // A refused key from the text or the message makes room for another one.
      if (done.refused_key) {
        for (const f of server.fields) f.given &&= !f.secret;
        for (const slot of Object.keys(held)) delete held[slot];
      }
    } catch (e) { problem = failure(e); }
    form();
    announce(problem || "This server lets you sign in with the browser.");
    card.querySelector("input[type=password]")?.focus();
  }

  function signIn() {
    problem = "";
    card.replaceChildren(title(), code(), signInBox({ ...source, ...grant(), label: server.known ? "" : label.value }, { done: works, stopped: text => { problem = text; form(); } }));
  }

  function renewed(done) {
    changed(true);
    if (!account.agents.length && !account.chat) return reread();
    card.replaceChildren(row(el("strong", { text: done.label }), chip("On", "ok")),
      sub("The new key is saved. It counts from the next message, and who may use it is as before."));
    announce("The new key is saved.");
  }

  // It works from now on. One line says what it may do, and Done only closes.
  function works({ account: id, label, app, agents }) {
    const status = stack(), can = el("span"), rules = appRules(app, { changed: () => { say(); appsChanged(); } });
    const barred = chat?.agent && !agents.some(a => a.id === chat.agent && a.can_use);
    const able = agents.filter(a => a.can_use);
    const all = able.length === agents.length ? "All of Eva’s agents can use it." : able.length ? names(able.map(a => a.name)) + " can use it." : "No agent can use it yet, because their settings allow no apps.";
    let who = all;
    const say = () => { can.textContent = who + " " + inShort(rules.now()); };
    const look = letItLook(app) && action(letItLook(app), async () => { await rules.letLook(); look.remove(); });
    const more = el("div", { class: "studio-stack", hidden: true }, row(action("Choose who may use it", () => chooseWho({ id, label }, chosen => {
      who = chosen === "everyone" ? all : chosen.agents ? names(chosen.agents.map(id => agents.find(a => a.id === id)?.name || id)) + " can use it." : "Only this chat can use it.";
      say();
      appsChanged();
    }, chat).catch(e => status.replaceChildren(note(failure(e), "error"))))), rules.node);
    const change = action("Change", () => { more.hidden = !more.hidden; change.setAttribute("aria-expanded", String(!more.hidden)); }, "quiet");
    change.setAttribute("aria-expanded", "false");
    say();
    card.replaceChildren(row(el("strong", { text: label + " is ready" }), chip(count(toolCount(app), "tool"), "ok")),
      el("p", { class: "app-line" }, can, change),
      app.looks_only ? sub("It is connected for looking only. Its page has the button that lets it make changes.") : "",
      barred ? note(agent + " cannot use it, because its settings allow no apps.", "warn") : "",
      more, status, row(look, action("Done", () => {
        card.replaceChildren(row(el("strong", { text: label + " is ready" }), link("Open its page", pageOf(id))));
        changed(true);
        finished();
      }, look ? "" : "primary")));
    announce(label + " is ready. " + can.textContent);
    changed(false, id);
  }

  // The row already shows the whole command, so nothing is left to ask.
  const ready = !server.own_form && !server.missing_program && !server.fields.some(f => f.required || f.secret);
  if (open) form();
  else card.replaceChildren(title(server.connected.length ? chip("In Eva", "ok") : null, chip(names(server.programs))), code(server.runs),
    server.connected.length ? "" : row(action("Use in Eva too", () => ready ? connect() : form())));
  return card;
}

const program = name => ({ node: "Node.js", npx: "Node.js", uvx: "uv", uv: "uv", docker: "Docker" })[name] || name;

// The box itself. `text` fills it and reads it at once. `bare` shows only what it understood.
export function connectBox({ text = "", keys = {}, bare = false, ...options }) {
  const input = el("textarea", { class: "studio-input connect-input", rows: 1, value: text, spellcheck: false,
    placeholder: "Paste a link, a command or JSON, or type a name", attrs: { "aria-label": "Connect an app or tool server" } });
  const out = stack();
  const go = action("Continue", read, "primary");
  const grow = () => { input.rows = Math.min(10, input.value.split("\n").length); };
  input.addEventListener("input", grow);
  input.addEventListener("paste", () => setTimeout(() => { grow(); if (input.value.trim()) read(); }));
  input.addEventListener("keydown", e => {
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); read(); }
  });
  let turn = 0;
  async function read() {
    const mine = ++turn, typed = input.value;
    if (!typed.trim()) return input.focus();
    out.replaceChildren(loading("Reading…"));
    try {
      const { servers, held = [], lost = false } = await api("understand", { text: typed, keys });
      if (mine !== turn) return;
      const mineOnly = servers.length === 1 ? Object.fromEntries(held.map(slot => [slot, keys[slot]])) : {};
      const several = servers.length > 1 && sub(servers[0].known ? "Which one do you mean?" : count(servers.length, "server") + " in this text. Connect the ones you want.");
      out.replaceChildren(...(several ? [several] : []),
        lost && !servers[0].accounts.length ? note("Eva restarted and no longer holds the key from your message. Paste it here.", "warn") : "",
        ...servers.map((s, pick) => serverCard(s, { text: typed, pick }, { ...options, reread: read, finished: () => { if (servers.length === 1) { input.value = ""; grow(); } }, keys: mineOnly })));
      announce(servers.length === 1 ? "Eva understood " + servers[0].label + "." : count(servers.length, "server") + " understood.");
    } catch (e) {
      if (mine === turn) out.replaceChildren(note(failure(e), "error"));
    }
  }
  const found = el("details", { class: "studio-details connect-found", on: { toggle: () => found.open && look() } },
    el("summary", { text: "Found on this computer" }), el("div", { class: "studio-stack" }));
  async function look() {
    const host = found.lastElementChild;
    host.replaceChildren(loading("Reading the settings of your other programs…"));
    try {
      const { servers } = await api("found");
      found.firstElementChild.textContent = "Found on this computer" + (servers.length ? " (" + servers.length + ")" : "");
      host.replaceChildren(sub(servers.length ? "Servers you set up in other programs. Eva reads their names, commands and addresses. It asks you for keys again and changes nothing in the other program."
        : "Eva found no servers in Claude Code, Codex, Cursor, VS Code, OMP, Hermes, goose or the other programs it knows."),
      ...servers.map(s => serverCard(s, { found: s.found }, { ...options, reread: look, open: false })));
    } catch (e) { host.replaceChildren(note(failure(e), "error")); }
  }
  const node = el("section", { class: "studio connect-box", attrs: { "aria-label": "Connect an app" } },
    !bare && el("div", { class: "connect-line" }, input, go), out, !bare && found);
  if (text) read();
  return node;
}

export function connectSheet(options) {
  const ui = sheet("Connect an app", { size: "wide" });
  ui.body.append(connectBox({ ...options, openOwnForm: id => { ui.close(); options.openOwnForm(id); } }));
  ui.foot.append(action("Close", ui.close, "quiet"));
  ui.body.querySelector("textarea").focus();
  return ui;
}

// The box under a reply that was asked to connect something, for message-cards.js.
export const connectCard = (notice, chat) => connectBox({ text: notice.connect, keys: notice.data?.keys, bare: true, chat,
  changed: appsChanged, openOwnForm: () => { location.hash = "#/plugins"; } });
