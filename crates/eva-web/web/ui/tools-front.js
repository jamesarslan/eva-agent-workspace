// Chat tools and setup links. Opening this page never installs a battery.
import { el } from "./dom.js";
import { commandBox, icon } from "./components.js";
import { request, voiceRequest } from "./api.js";
import { reviewSuggestions } from "./agent-suggestions.js";
import { updateWebSearch } from "./settings-web-search.js";
import { action, failure, flash, head, link, nav, sheet, stack, sub } from "./studio.js";

const SEARCH = "/api/settings/web-search";

// The terminal offers these tools. This guide never probes for installations
// or infers what is installed on Eva's computer from the visitor's browser.
const BALANCED = new Set(["searxng", "firecrawl", "documents", "code-search", "memory", "skills", "mcp"]);
const SETUPS = {
  manual: ["Manual", "Check what’s available without installing anything. Expand a tool below for setup steps.", "eva batteries"],
  balanced: ["Balanced", "Set up search, page reading and PDF tools where available. Check code search, memory, skills and connections. SearXNG sends searches to online engines.", "eva batteries install balanced"],
  all: ["All", "Set up everything available, including Balanced and tools for browsing, media, 3D, computer control and voice. Downloads can be large.", "eva batteries install all"],
};

// Each entry gives a use, its requirements, and what the tool can share.
// Only entries with an installer have an individual install command.
const BATTERIES = [
  ["Web", [
    ["search", "Web search", "Find sources on a topic.",
      "Choose search services in Settings. They receive your query. Automatic can try public sources, even when your own service comes first."],
    ["searxng", "SearXNG", "Run a search service on Eva’s computer.",
      "Start Docker Engine 28 or later locally. The container starts with Docker and sends searches to online engines. You can also enter an existing service address in Settings.", true],
    ["reading", "Web pages", "Read a public link as text.",
      "Built in. The website receives the request. Turning off web search alone still lets Eva open links."],
    ["firecrawl", "Firecrawl Local", "Extract readable text from public pages.",
      "Builds on macOS and Linux with Rust 1.89 or later, Cargo and a C compiler. The site receives the request. Eva processes the page on the computer running this workspace.", true],
    ["browser", "Browser", "Open pages that need clicks or scripts.",
      "The terminal browser needs Node.js and npm. Eva downloads Playwright and a separate copy of Chrome. Sites receive requests and anything entered on the page.", true],
  ]],
  ["Files and media", [
    ["documents", "Documents", "Summarize a PDF, spreadsheet or slide deck.",
      "Office files and notebooks have a built-in reader. Text from PDFs needs pdftotext from Poppler. Extracted text can reach your model.", true],
    ["pictures", "Pictures", "Ask about a photo or screenshot.",
      "Choose a model that can see images. It receives the picture. Eva can resize large images locally with sips, ImageMagick or FFmpeg.", true],
    ["visuals", "Charts, pictures and PDFs", "Make a chart, schedule, drawing or printable report.",
      "Built in. Your model receives the data and Eva makes the file locally. Other agents can use eva mcp visuals."],
    ["image-generation", "AI images", "Create original photographs and artwork from a description.",
      "Choose an image model under Models. It receives the prompt and can use a subscription limit or incur charges."],
    ["video", "Video", "Inspect frames or cut a clip.",
      "Use FFmpeg or supported Mac tools for local processing. Frames or video can go to your model.", true],
    ["sculta", "3D models (Sculta)", "Build or inspect a 3D model.",
      "Downloads a verified Sculta program for supported computers. It works on local files. Reports can go to your model.", true],
  ]],
  ["Projects and connections", [
    ["code-search", "Code search", "Find where a function is used.",
      "Built in. Choose a project folder. Eva searches files there and can send matching lines to your model."],
    ["memory", "Memory", "Keep useful details across chats and runs.",
      "Needs the full workspace with Eva running in the background. Recalled notes can go to your model in later chats. Use /memory to review them."],
    ["skills", "Skills", "Follow a project’s instructions for a task.",
      "Use a starter kit or add a skill to your project. Your model can read the instructions. Skills don’t grant extra tool access."],
    ["mcp", "Plugins and MCP servers", "Work with a connected app or service.",
      "Choose an app under Your apps. You may need to sign in or provide a key. The server receives tool inputs. Review which agents can use it in Agents."],
  ]],
  ["Your computer", [
    ["computer-use", "Computer use", "Click and type in other programs.",
      "Use Eva’s desktop app on Mac or Windows. Requires Node.js, npm and system permissions. Your model may see screen content. Actions can affect signed-in accounts.", true],
    ["voice", "Voice", "Dictate a message.",
      "Needs a running Eva workspace and microphone access. Audio goes to the computer doing the transcription. Local setup may download Whisper and a speech model.", true],
  ]],
];

function toolDetails([id, name, use, detail, install]) {
  return el("details", { attrs: { "data-battery": id } },
    el("summary", {}, stack(el("strong", { text: name }), sub(use)), icon("chevron")),
    stack(el("p", { text: detail }), install && commandBox("eva batteries install " + id)));
}

export function toolGuide() {
  const { dialog, body } = sheet("Tool setup guide", { size: "tool-guide" });
  dialog.setAttribute("closedby", "any");
  const summary = el("div", { class: "studio-stack", attrs: { "aria-live": "polite" } });
  const sections = stack();
  const options = Object.entries(SETUPS).map(([id, [label]]) => [id, label]);
  const profiles = nav(options, "manual", show, "Preview a setup");
  function show(id) {
    const [, message, command] = SETUPS[id];
    options.forEach(([key], i) => profiles.children[i].setAttribute("aria-pressed", String(key === id)));
    summary.replaceChildren(el("p", { text: message }), commandBox(command));
    sections.replaceChildren(...BATTERIES.flatMap(([group, tools]) => {
      const visible = tools.filter(([key]) => id !== "balanced" || BALANCED.has(key));
      return visible.length ? [el("h3", { text: group }), ...visible.map(toolDetails)] : [];
    }));
  }
  body.append(
    el("p", { text: "Eva calls these tools batteries. Preview a setup here. To use it, run the command in a terminal on the computer running Eva." }),
    profiles, summary,
    sub("Review downloads before accepting. Some need administrator access. Sign-ins and permissions are separate. Your model can receive results even when a tool runs locally."),
    sections);
  show("manual");
}

function line(sign, title, says, end) {
  return el("li", { class: "tool-row" }, icon(sign), stack(el("strong", { text: title }), says), end);
}
const included = (label = "Built in") => el("span", { class: "tool-on", text: label });

/** Web search with its switch. Without an answer from Eva there is a link to Settings instead. */
function webSearch() {
  const says = sub("Checking search settings…"), state = el("span", { attrs: { "aria-live": "polite" } });
  const box = el("input", { type: "checkbox", disabled: true, attrs: { role: "switch", "aria-label": "Web search" } });
  const end = el("label", { class: "tool-switch models-switch" }, state, box,
    el("span", { class: "model-switch", attrs: { "aria-hidden": "true" } }));
  let setting = null;
  function draw() {
    const on = setting.enabled && setting.sources !== "off";
    if (setting.enabled && !on && !setting.resume_sources) {
      says.textContent = "Select a search provider in Settings.";
      end.replaceWith(link("Choose source", "#/settings"));
      return;
    }
    box.checked = on;
    box.disabled = !setting.enabled;
    state.textContent = on ? "On" : "Off";
    says.textContent = on ? "Find sources on the web."
      : setting.enabled ? "You can still open links."
      : "Search and page reading are disabled on this host.";
  }
  box.addEventListener("change", async () => {
    box.disabled = true;
    end.setAttribute("aria-busy", "true");
    state.textContent = "Saving…";
    try {
      setting = await updateWebSearch(setting, { sources: box.checked ? setting.resume_sources : "off" });
    } catch (error) { flash(failure(error)); }
    end.removeAttribute("aria-busy");
    draw();
  });
  request(SEARCH).then((answer) => { setting = answer; draw(); })
    .catch(() => {
      says.textContent = "Couldn’t load search settings.";
      end.replaceWith(link("Settings", "#/settings", "quiet"));
    });
  return line("search", "Web search", says, end);
}

function voice() {
  const says = sub("Checking voice input…");
  const end = el("span", { attrs: { "aria-live": "polite" } });
  function unavailable(message) {
    says.textContent = message;
    end.replaceChildren(link("Open chat", "#/chat", "quiet"));
  }
  voiceRequest().then(answer => {
    if (!answer?.ready) return unavailable("Use the microphone in chat to check setup.");
    says.textContent = "Dictate a message in chat.";
    end.replaceChildren(included("Ready"));
  }).catch(() => unavailable("Couldn’t check voice input."));
  return line("mic", "Voice", says, end);
}

function destination(sign, title, description, target) {
  const label = stack(el("strong", { text: title }), sub(description));
  const options = { class: "tool-row tool-destination", attrs: { "aria-label": title } };
  const props = typeof target === "string" ? { href: target }
    : { type: "button", on: { click: target }, attrs: { ...options.attrs, "aria-haspopup": "dialog" } };
  return el("li", {}, el(props.href ? "a" : "button", { ...options, ...props }, icon(sign), label, icon("chevron")));
}

export function toolsFront() {
  const group = (name, ...items) => el("section", {}, head(name), el("ul", { class: "tool-list" }, items));
  return el("div", { class: "tools-columns" },
    group("In chat",
      webSearch(),
      line("computer", "Browser", sub("Open and interact with pages."), included()),
      line("folder", "Files and commands", sub("Use the selected project folder."), included()),
      line("notice-page", "Charts and PDFs", sub("Rendered locally from your data."), included()),
      voice()),
    group("Manage",
      destination("models", "AI images", "Choose a model and set usage limits.", "#/models?focus=images"),
      destination("shield", "Agent access", "Choose which agents can use each app.", "#/agents"),
      destination("library", "Skills", "Browse and install task instructions.", "#/market"),
      destination("packs", "Packs", "Install optional tools on this computer.", "#/packs"),
      destination("list", "Suggestions", "Review proposed memories and skills.",
        () => reviewSuggestions({ id: "eva", name: "Eva" }))));
}
