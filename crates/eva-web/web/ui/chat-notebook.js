import { request } from "./api.js";
import { el } from "./dom.js";

const action = (text, click, style = "") => el("button", {type:"button", text, class:"btn " + style, on:{click}});
const hint = text => el("small", {class:"hint", text});
const field = (text, input) => el("label", {}, el("span", {text}), input);

export function openNotebook({ agent, name, thread, local, current, saved }) {
  if (document.querySelector("#chat-notebook") || !current()) return;
  const path = "/api/agents/" + encodeURIComponent(agent) + "/memory";
  const call = (suffix, body, method = "POST") => request(path + suffix, {
    method, body, redirect:"error", headers:{"X-Eva-Agent":"active"}
  });
  const title = el("h2", {class:"dialog-title", text:name + " · Memory", id:"notebook-title"});
  const body = el("div", {class:"dialog-body schedule-fields"});
  const status = el("div", {class:"schedule-status", attrs:{role:"status"}});
  const cancel = action("Cancel", () => dialog.close(), "quiet");
  const footer = el("div", {class:"schedule-buttons"}, cancel);
  const dialog = el("dialog", {class:"dialog chat-schedule", id:"chat-notebook", attrs:{"aria-labelledby":title.id}},
    el("div", {class:"dialog-head"}, title), body, status, footer);
  dialog.addEventListener("close", () => dialog.remove(), {once:true});
  document.body.append(dialog);
  dialog.showModal();
  const preferences = el("textarea", {attrs:{rows:"3", maxlength:"1375"}});
  const facts = el("textarea", {attrs:{rows:"5", maxlength:"2200"}});
  const summary = el("div", {class:"schedule-guidance"});
  const recap = action("Recap this chat", () => run("Reading recent replies on this computer…", async () => {
    const data = await call("/recap", {thread_id:thread});
    if (!active()) return;
    summary.replaceChildren(hint(data.pairs
      ? "Local recap of " + data.pairs + " recent exchanges. Check against the conversation."
      : "No complete exchanges to recap here."));
    for (const [key,label] of [["current","Current"],["changed","Correction"],["open","Still open"],["caution","Watch for"]]) {
      const text = data.summary?.[key];
      if (text) summary.append(el("div", {class:"schedule-earlier"}, el("strong", {text:label}), hint(text)));
    }
    if (!data.quote) return;
    const add = action("Add my words to the draft", () => {
      if (!active()) return;
      const next = [facts.value.trimEnd(), data.quote].filter(Boolean).join("\n");
      if (next.length > facts.maxLength) {
        status.textContent = "Shorten your notes or copy just the part you want.";
        return;
      }
      facts.value = next;
      add.disabled = true;
      facts.focus();
    }, "quiet");
    summary.append(el("div", {class:"schedule-earlier"}, el("strong", {text:"Your message"}), hint(data.quote), add));
  }));
  function active() {
    if (!dialog.open) return false;
    if (current()) return true;
    dialog.close();
    return false;
  }
  async function run(message, work) {
    if (!active() || dialog.hasAttribute("aria-busy")) return;
    dialog.setAttribute("aria-busy", "true");
    status.textContent = message;
    for (const control of [preferences, facts, save, recap]) control.disabled = true;
    try {
      await work();
      if (active()) status.textContent = "";
    } catch (error) {
      if (active()) status.textContent = error.message || "Could not open memory. Try again.";
    } finally {
      dialog.removeAttribute("aria-busy");
      for (const control of [preferences, facts, save, recap]) control.disabled = false;
    }
  }
  let revision;
  const save = action("Save memory", () => run("Saving…", async () => {
    await call("", {revision, preferences:preferences.value, facts:facts.value}, "PUT");
    if (active()) {
      dialog.close();
      saved();
    }
  }), "primary");
  run("Opening memory…", async () => {
    const data = await call("", {});
    if (!active()) return;
    revision = data.revision;
    preferences.value = data.memory.preferences;
    facts.value = data.memory.facts;
    if (local && thread) body.append(recap, summary);
    body.append(hint("Saved notes can go to this assistant’s model in future chats. Clear a field and save to forget its contents."),
      field("Preferences", preferences), field("Facts and decisions", facts));
    footer.append(save);
  });
}
