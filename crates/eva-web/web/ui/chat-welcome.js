// What an empty chat shows: a greeting, and examples that fit what this agent can do here.
// An example goes into the message box, where the person finishes it. It is never sent by itself.

import { el } from "./dom.js";
import { icon } from "./components.js";

const GENERAL = [
  ["Explain something", "Explain this in plain words, with one example: "],
  ["Write a message", "Write a short, friendly message about this: "],
  ["Plan something", "Help me plan this. Ask me what you need to know first: "],
  ["Weigh a decision", "Give me the best arguments for and against this, then say what you would do: "],
];

// These need the abilities that Eva's own engine gives the main agent.
const MAIN = [
  ["Summarize notes", "Pull out the decisions, open questions and next steps from these notes:\n\n"],
  ["Draft a reply", "Draft a short reply to this message. Leave it here for me to review:\n\n"],
  ["Watch a page", "Check this page every morning at 8 and tell me only when something changes: "],
];

const PROJECT = [
  ["Explain this project", "Read this project and explain what it does, how it is built and where to start reading."],
  ["Find what to fix first", "Find the most important problem in this project and propose a small fix. Do not change anything yet."],
  ["Plan a change", "Plan this change in small steps before anyone writes code: "],
];

const BY_AGENT = {
  sentinel: [
    ["Explain an error", "Explain this error in plain words and say what to check first:\n\n"],
    ["Find the cause in a log", "Find the first real error in this log and leave out the noise:\n\n"],
    ["Can this wait?", "Does this need a decision from me now, or can it wait? Say why in one sentence:\n\n"],
  ],
};

const BY_ABILITY = {
  worktree_write: [
    ["Fix a failing test", "Find out why this test fails, fix the cause and run the tests again: "],
    ["Add a small feature", "Add this to the project, together with a test: "],
    ["Review a change", "Review this change. List real problems first, each with its file and line: "],
  ],
  draft_only: [
    ["Answer a message", "Write a short, friendly reply to this message:\n\n"],
    ["Say no politely", "Write a polite message that declines this, with one sentence on why: "],
    ["Shorten a text", "Make this text half as long and keep every fact:\n\n"],
    ["Sort my list", "Sort this into today, this week and later, with a reason for each:\n\n"],
  ],
  read_only: [
    ["Compare two choices", "Compare these two in a table, with a source for each fact, and say which you would take: "],
    ["Summarize a page", "Summarize this page in five sentences and link the parts you used: "],
    ["Check a claim", "Is this true? Look for sources on both sides: "],
  ],
};

export const isMain = (agent) => !agent || agent.id === "eva" || agent.capability === "orchestrator";

/**
 * Questions to start with. `native` says that Eva's own engine answers, `readsProject` that this
 * chat can open the files of its project.
 */
export function exampleQuestions(agent, { native = false, readsProject = false } = {}) {
  if (isMain(agent)) return readsProject ? PROJECT : native ? MAIN : GENERAL;
  return BY_AGENT[agent.id] || BY_ABILITY[agent.capability] || GENERAL;
}

/** The greeting in one line. `setup` is an optional row below it, for a first visit. */
export function emptyChat({ agent, project = "", setup = null }) {
  const title = (isMain(agent) ? "What are we working on" : "What should " + agent.name + " do") + (project ? " in " + project : "") + "?";
  return el("section", { class: "chat-empty", id: setup ? "chat-welcome" : null },
    el("h2", { class: "chat-empty-title", text: title }),
    setup);
}

/** One button per question. They step aside while the message box holds a draft. */
export function examplePicker(questions, input, tools = null) {
  return el("div", { class: "chat-prompts", attrs: { role: "group", "aria-label": "Examples to start with" } },
    questions.map(([label, text]) => el("button", {
      class: "chat-prompt-btn", type: "button", text: label, attrs: { title: text.trim() },
      on: { click: () => {
        if (input.value || input.disabled) return;
        input.value = text;
        input.dispatchEvent(new Event("input", { bubbles: true }));
        input.focus();
        input.setSelectionRange(text.length, text.length);
      } },
    })),
    tools?.skills && el("button", {
      class: "chat-start-tools", type: "button", attrs: { "aria-haspopup": "dialog", title: "Choose apps, MCP servers and skills for this chat" },
      on: { click: tools.all },
    }, icon("plugins"), "Apps & skills"));
}
