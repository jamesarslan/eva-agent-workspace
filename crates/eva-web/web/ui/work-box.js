// The row of the message box in a Work session. The page passes in the session and what it can do.
import { modeButton } from "./box-mode.js";
import { el } from "./dom.js";
import { icon } from "./components.js";
import { boxRow, listButton, roundButton } from "./message-box.js";
import { appEntries } from "./session-apps.js";
import { templateList } from "./template-picker.js";
import { voiceButton } from "./voice.js";

/**
 * `access` is `sessionAsking`, `omp` the parts of an OMP session. `files()` says how files are added
 * here, or why they are not: { pick, why }. `send(mode)` and `stop()` run what the buttons say.
 * `voice` is what the microphone needs to know of this session, see `voiceButton`.
 */
export function workBox({ input, access, omp, files, send, stop, voice, copyDraft }) {
  let session = null, project = "", apps = null;
  const entries = () => {
    const { pick, why } = files();
    return [
      { id: "files", icon: "attach", text: session?.harness === "omp" ? "Pictures" : "Files, pictures, video", pick: pick || (() => {}), disabled: !pick,
        reason: why, note: pick && matchMedia("(hover: hover)").matches ? "or drop them" : "" },
      apps && { id: "apps", icon: "plugins", text: "Apps", note: apps.note(), more: { title: "Apps", empty: "This agent only reads here.", load: apps.load, entries: apps.entries } },
      { id: "templates", icon: "templates", text: "Templates", more: templateList(input, "Work") },
      copyDraft && { id: "copy", dom: "work-copy-draft", icon: "chat", text: "Copy draft to new chat",
        line: "Only the unsent text goes to the new chat. This conversation stays here.", pick: copyDraft },
    ];
  };
  const plus = listButton({ id: "work-plus", kind: "is-plus", icon: "plus", text: "Add", name: "Add files, apps and more",
    list: { label: "Add to this message", entries, onOpen: (redraw) => apps?.load().then(redraw, () => {}) } });
  const folder = el("a", { class: "box-pick is-project", id: "work-box-project" });
  const mode = listButton({ id: "work-access", kind: "is-mode", icon: "shield", name: "Mode", list: { entries: () => [] } });
  const model = el("div", { class: "work-session-model" });
  const steer = el("button", { class: "box-word", type: "button", attrs: { "data-composer-steer": "true" }, on: { click: () => send("steer") } });
  const stopButton = roundButton({ id: "work-stop", sign: "stop", name: "Stop this turn (Esc)", attrs: { "data-composer-stop": "true" }, on: { click: stop } });
  const sendButton = roundButton({ id: "work-send", name: "Send", attrs: { "data-composer-send": "true" }, on: { click: () => send() } });
  const row = boxRow({ plus, project: folder, mode, model, words: [steer],
    voice: voiceButton({ id: "work-voice", input, ...voice }), send: [sendButton, stopButton] });
  let shown = "";
  return {
    row, model,
    /** Draw the row for this session. `own` names an access that nobody can change here. */
    sync({ session: next, live, own, closed, level }) {
      session = next;
      project = session?.project_name || "";
      apps = access.readOnly(session) ? null : appEntries(session);
      const key = JSON.stringify([session?.project_id, project]);
      if (key !== shown) {
        shown = key;
        folder.hidden = !session?.project_id;
        folder.href = "#/work/p/" + encodeURIComponent(session?.project_id || "");
        folder.title = "Open " + project + " in Work";
        folder.setAttribute("aria-label", "Folder: " + project);
        folder.replaceChildren(icon("folder"), el("span", { class: "box-pick-text", text: project }));
      }
      plus.update({ disabled: closed });
      mode.update(access.mode({ id: "work-access", own, live, level }));
    },
    /** What the buttons at the end say. While the agent works, a text can wait or change its course. */
    buttons({ busy, hasText, sendWord = "", sendTitle, sendDisabled, steerWord, steerTitle, steerOff = "", steerDisabled, canStop, stopping }) {
      row.classList.toggle("has-words", busy && hasText);
      sendButton.hidden = busy && !hasText;
      sendButton.say({ word: sendWord, name: sendWord || "Send", title: sendTitle, disabled: sendDisabled });
      steer.hidden = !busy || !hasText;
      steer.textContent = steerWord;
      steer.title = steerOff || steerTitle;
      steer.disabled = steerDisabled;
      if (steerOff) steer.setAttribute("aria-disabled", "true");
      else steer.removeAttribute("aria-disabled");
      stopButton.hidden = !busy || !canStop;
      stopButton.say({ sign: "stop", name: stopping ? "Stopping…" : "Stop this turn (Esc)", disabled: stopping });
    },
  };
}
