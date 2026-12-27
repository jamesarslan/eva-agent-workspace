// Watching videos: its row in Plugins with one switch and the choice of who watches, and the one
// button that helps when a video cannot be watched.
import { announce, el } from "./dom.js";
import { request } from "./api.js";
import { action, failure, head, link, note, row, select, stack, sub } from "./studio.js";

const PATH = "/api/video";
const HERE = "here";
export const VIDEO_OFF = "Watching videos is switched off, so the video was not attached.";
const OTHER_AGENT = "This agent cannot watch videos in Chat. Choose Eva Native, or remove the video.";

const change = body => request(PATH, { method: "PUT", body, headers: { "X-Eva-Agent": "active" } });

/** Why these files cannot be sent with this agent, or nothing. Asked before anything is uploaded. */
export async function videoProblem(files, agent) {
  if (!files.some(file => file.kind === "video")) return "";
  if (agent !== "harness") return OTHER_AGENT;
  const setting = await request(PATH).catch(() => null);
  if (!setting || setting.on) return "";
  nowOn = false;
  return VIDEO_OFF;
}

// The chat can be drawn again at any time, also between a click and its answer. So what a click did
// is remembered, and shown in place of every such button on the page.
let nowOn = false;
const result = (text) => el("span", { text: " " + text, attrs: { role: "status" } });
const isOn = (next) => result("It is on now. " + next);

function turnOn(next, then) {
  if (nowOn && !then) return isOn(next);
  const button = el("button", { class: "btn link sm chat-notice-link", type: "button", text: "Turn it on",
    attrs: { "data-video-on": next }, on: { click: async () => {
      button.disabled = true;
      try {
        nowOn = (await change({ on: true })).on;
        if (nowOn && then) then();
        for (const old of document.querySelectorAll("[data-video-on]")) old.replaceWith(isOn(old.dataset.videoOn));
      } catch (e) {
        button.replaceWith(result(failure(e)));
      }
    } } });
  return button;
}

/** The button after a note or a problem about a video. `then` adds the video once it can be watched. */
export function videoFix(about, then) {
  if (about === VIDEO_OFF) return turnOn(then ? "" : "Attach the video again.", then);
  if (about === "video_off") return turnOn("Ask again.");
  if (about === "video_help") return el("a", { class: "btn link sm chat-notice-link", href: "#/models", text: "Connect a model" });
  return null;
}

function whoWatches({ on, watcher, watcher_name: name, models, tools }) {
  if (!on) return "Off. Agents cannot watch a video.";
  if (watcher === HERE) return "The model of a chat watches. If it takes no video, Eva makes pictures on this computer for it.";
  if (name) return "The model of a chat watches. If it takes no video, " + name + " does.";
  if (models.length) return "The model of a chat watches. If it takes no video, Eva asks you once whether " + models[0].name + " may.";
  return tools ? "No connected model takes video. Eva makes pictures on this computer for the model of the chat."
    : "Nothing here can watch a video yet. Connect a model that takes video, such as Gemini, or install ffmpeg.";
}

function whoWritesWords({ words, watcher, models }) {
  if (words) return "Spoken words are written down on this computer (" + words + ").";
  if (watcher === HERE || !models.length) return "Pictures come without the spoken words until whisper.cpp is on this computer. With Homebrew, Eva offers to install it when you ask for a transcript.";
  return "Spoken words are written down by the model that watches.";
}

function build() {
  const below = stack();
  const line = sub("");
  const extras = stack();
  const power = el("input", { type: "checkbox", id: "video-on", attrs: { role: "switch", "aria-label": "Watch videos" } });
  const section = el("section", { class: "studio your-plugins", id: "eva-abilities", hidden: true, attrs: { "aria-label": "Built into Eva" } },
    head("Built into Eva"),
    el("section", { class: "your-plugin", attrs: { "data-ability": "video" } },
      el("div", { class: "your-plugin-line" },
        el("label", { class: "your-plugin-switch" }, power),
        el("div", { class: "your-plugin-name" }, el("strong", { text: "Watch videos" }), line)),
      extras, below));
  let shown = "";

  function draw(setting) {
    const now = JSON.stringify(setting);
    section.hidden = false;
    nowOn &&= setting.on;
    if (now === shown) return;
    shown = now;
    power.checked = setting.on;
    line.textContent = whoWatches(setting);
    const pick = select("Who watches when the model of a chat takes no video", [
      ...(setting.models.length ? [["", "Ask me"]] : []),
      ...setting.models.map(model => [model.id, model.name]),
      [HERE, "This computer (pictures and words)"],
    ], setting.watcher || (setting.models.length ? "" : HERE), watcher => save({ watcher }));
    pick.id = "video-watcher";
    extras.replaceChildren(...(!setting.on ? [] : [
      row(el("label", { class: "video-watcher" }, sub("If the model of a chat takes no video"), pick),
        !setting.models.length && link("Connect a model", "#/models")),
      sub(whoWritesWords(setting)),
    ]), ...(setting.notes ? [row(sub("Eva keeps its notes about " + (setting.notes === 1 ? "1 video" : setting.notes + " videos") + ", so the same question is not paid for twice."),
      action("Forget them", forget, "quiet"))] : []));
  }

  async function run(work, said) {
    below.replaceChildren();
    try {
      draw(await work());
      if (said) announce(said);
    } catch (e) {
      below.replaceChildren(note(failure(e), "error"));
      shown = "";
      load();
    }
  }
  const save = body => run(() => change(body), "Saved.");
  const forget = () => run(() => request(PATH + "/notes", { method: "DELETE" }), "The notes about videos are gone.");
  power.addEventListener("change", () => save({ on: power.checked }));
  // An older Eva does not know this setting. Then there is nothing to show.
  const load = () => request(PATH).then(draw, () => { section.hidden = !shown; });
  return { section, load };
}

// Plugins is drawn again after every change on the page. The row stays the same.
let kept = null;
export function videoAbility() {
  kept ||= build();
  kept.load();
  return kept.section;
}
