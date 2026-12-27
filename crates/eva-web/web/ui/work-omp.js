// What only an OMP session has: skills at launch, how full its history is, helpers, images,
// plans, OMP's own "/" commands, and a copy or a page of the conversation.
import { fetchWorkSessionPage, request, sendWorkSessionInput } from "./api.js";
import { icon, notice } from "./components.js";
import { announce, clear, el, formatSize } from "./dom.js";
import { renderMarkdown } from "./markdown.js";
import { boxFiles } from "./message-box.js";
import { templateQuery } from "./template-picker.js";
import { HELPER_STATES, helperCounts } from "./step-groups.js";

const SESSIONS = "/api/local/work-sessions";
const hint = (text) => el("p", { class: "hint", text });
const button = (text, click, { quiet = true, title = "" } = {}) =>
  el("button", { class: "btn sm" + (quiet ? " quiet" : ""), type: "button", text, title, on: { click } });

// ---------------------------------------------------------------------------
// Launch: the approved skills OMP gets
// ---------------------------------------------------------------------------

// Skills from a library carry its digest in their name. People know them by the last part.
export const skillLabel = (name) => name.replace(/^library-[0-9a-f]+-/, "");

export function workSkillPicker({ onChange = null } = {}) {
  const label = el("span", {});
  const list = el("div", { class: "work-plugins-list" });
  const status = el("p", { class: "hint", attrs: { role: "status" } });
  const search = el("input", { type: "search", placeholder: "Find a skill", attrs: { "aria-label": "Find a skill" },
    on: { input: () => update() } });
  const box = el("details", { class: "work-plugins", id: "work-launch-skills", hidden: true },
    el("summary", {}, label, icon("chevron")),
    el("div", { class: "work-plugins-body" },
      hint("OMP gets these with its own skills. Eva passes a private copy that is removed when OMP stops."),
      status, search, list,
      el("div", { class: "actions" }, el("a", { class: "link", text: "Manage skills", href: "#/market", target: "_blank",
        rel: "noopener noreferrer", attrs: { "aria-label": "Manage skills in a new tab" } }))));
  const picked = new Set();
  let project = "", most = 8, state = "", seq = 0;

  function draw() {
    label.textContent = picked.size ? picked.size + (picked.size === 1 ? " skill selected" : " skills selected") : "Choose skills";
    const filter = search.value.trim().toLowerCase();
    const rows = [...list.children];
    search.hidden = rows.length < 6;
    for (const row of rows) {
      const input = row.querySelector("input");
      row.hidden = !row.textContent.toLowerCase().includes(filter);
      input.checked = picked.has(input.value);
      input.disabled = !input.checked && picked.size >= most;
    }
  }
  function update() {
    draw();
    onChange?.();
  }

  async function load() {
    const ticket = ++seq;
    state = "loading";
    clear(list);
    status.textContent = "Checking skills…";
    update();
    try {
      const report = await request(SESSIONS + "/omp-skills?project_id=" + encodeURIComponent(project));
      if (ticket !== seq) return;
      most = report.most;
      for (const skill of report.skills) {
        list.append(el("label", {}, el("input", { type: "checkbox", value: skill.name, on: { change: (ev) => {
          if (ev.target.checked) picked.add(skill.name);
          else picked.delete(skill.name);
          update();
        } } }), el("span", {}, el("strong", { text: skillLabel(skill.name) }),
          skill.description && el("small", { text: skill.description }))));
      }
      const names = new Set(report.skills.map((skill) => skill.name));
      const lost = [...picked].filter((name) => !names.has(name));
      for (const name of lost) picked.delete(name);
      status.textContent = lost.length ? "Removed, because this project may not use it now: " + lost.map(skillLabel).join(", ") + "."
        : names.size ? "Choose up to " + most + "." : "No approved skill is ready for this project. Add one in Skills and allow it for Eva.";
      state = "ready";
    } catch (error) {
      if (ticket !== seq) return;
      status.replaceChildren((error.message || "Could not load the skills.") + " ", button("Try again", load));
      state = "failed";
      // The session cannot start with skills that were not checked, so show why.
      if (picked.size) box.open = true;
    }
    update();
  }

  box.addEventListener("toggle", () => { if (box.open && !state) load(); });
  draw();
  return {
    box,
    sync({ enabled, projectId }) {
      box.hidden = !enabled || !projectId;
      if (projectId !== project) {
        project = projectId;
        ++seq;
        state = search.value = status.textContent = "";
        box.open = false;
        clear(list);
      }
      // Picks can come back before this list may be shown.
      if (!box.hidden && picked.size && !state) load();
      else draw();
    },
    // A picked skill that is still being checked waits, so it is never left out without a word.
    waiting: () => !box.hidden && picked.size > 0 && state !== "ready",
    names: () => (box.hidden ? [] : [...picked]),
    draft: () => [...picked],
    restore(names) { for (const name of names) picked.add(name); draw(); },
  };
}

// ---------------------------------------------------------------------------
// What the events say
// ---------------------------------------------------------------------------

export function ompFacts(session, events) {
  const facts = { images: false, planning: false, usage: null, ...session?.omp };
  const helpers = new Map();
  for (const event of events) {
    if (event.session_id && event.session_id !== session?.id) continue;
    const p = event.payload || {};
    if (event.kind === "session_status" && p.status === "starting") {
      for (const helper of helpers.values()) {
        if (helper.running) Object.assign(helper, { running: false, status: "stopped" });
        helper.past = true;
      }
    }
    if (event.kind !== "status") continue;
    if (p.state === "omp_usage") facts.usage = p;
    else if (p.state === "omp_state") Object.assign(facts, { images: p.images, planning: p.planning });
    else if (/^helper_(start|progress|done)$/.test(p.state) && p.detail?.id) {
      const old = helpers.get(p.detail.id);
      if (p.state === "helper_progress" && old && !old.running) continue;
      const helper = (p.state !== "helper_start" && old) || {
        id: p.detail.id, first: event.seq, agent: p.detail.agent, task: "", tool: "", steps: 0,
      };
      // "Started" stands in for a helper whose task OMP did not name.
      if (p.state === "helper_start" && p.text !== "Started") helper.task = p.text;
      helper.running = p.state !== "helper_done";
      helper.status = p.detail.status;
      helper.tool = p.state === "helper_progress" ? p.text : "";
      helper.steps = p.detail.tool_count || helper.steps;
      helpers.set(helper.id, helper);
    }
  }
  const live = session?.live !== false && ["starting", "running", "needs_you", "idle"].includes(session?.status);
  if (!live) {
    facts.planning = false;
    for (const helper of helpers.values()) if (helper.running) Object.assign(helper, { running: false, status: "stopped" });
  }
  return { ...facts, live, helpers: [...helpers.values()] };
}

const short = (n) => (n >= 1e6 ? (n / 1e6).toFixed(1) + "M" : n >= 1e4 ? Math.round(n / 1e3) + "k" : n >= 1e3 ? (n / 1e3).toFixed(1) + "k" : String(n));
const money = (n) => "$" + (n > 0 && n < 0.01 ? n.toFixed(4) : n.toFixed(2));

// ---------------------------------------------------------------------------
// Images: made smaller here, because OMP takes one message as one line of 1 MiB
// ---------------------------------------------------------------------------

const MOST_IMAGES = 4;
const IMAGE_ROOM = 215 * 1024;
const TYPES = ["image/png", "image/jpeg", "image/webp", "image/gif"];

function draw(source, side, type, quality) {
  const scale = Math.min(1, side / Math.max(source.width, source.height));
  const canvas = el("canvas", { width: Math.max(1, Math.round(source.width * scale)), height: Math.max(1, Math.round(source.height * scale)) });
  const pen = canvas.getContext("2d");
  if (type === "image/jpeg") {
    pen.fillStyle = "#fff";
    pen.fillRect(0, 0, canvas.width, canvas.height);
  }
  pen.drawImage(source, 0, 0, canvas.width, canvas.height);
  return canvas.toDataURL(type, quality).split(",")[1];
}

// Drawing it again also leaves out what a camera writes into a file, such as the place.
export async function readImage(file) {
  if (!TYPES.includes(file.type)) throw new Error("Use a PNG, JPEG, WebP or GIF image.");
  const source = await createImageBitmap(file).catch(() => null);
  if (!source) throw new Error("Eva could not read this image.");
  try {
    const thumb = draw(source, 240, "image/jpeg", 0.7);
    const tries = [[1568, 0.85], [1568, 0.6], [1024, 0.6], [768, 0.5]].map(([side, quality]) => [side, "image/jpeg", quality]);
    if (file.type === "image/png") tries.unshift([1568, "image/png"]);
    for (const [side, type, quality] of tries) {
      const data = draw(source, side, type, quality);
      if (data.length <= IMAGE_ROOM) return { type, data, thumb };
    }
    throw new Error("This image is too large to send. Crop it first.");
  } finally {
    source.close();
  }
}

// Images that were not sent yet, for each session. They stay until this page of Eva is closed.
const waiting = new Map();

// The small pictures the conversation keeps.
export function keptImages(images) {
  const good = (Array.isArray(images) ? images : []).filter((data) => typeof data === "string" && /^[A-Za-z0-9+/=]+$/.test(data));
  return good.length ? el("div", { class: "omp-images" }, good.map((data, i) =>
    el("img", { src: "data:image/jpeg;base64," + data, alt: "Image " + (i + 1) + " of this message" }))) : null;
}

// ---------------------------------------------------------------------------
// A plan that waits for an answer
// ---------------------------------------------------------------------------

// `answer(option)` sends one of OMP's own two answers and says whether that worked.
// `draft` keeps the note while the page redraws. `unsent(note, why)` takes a note OMP did not get.
export function planCard(question, { sessionId, busy, error, draft, answer, unsent }) {
  const [approve, refine] = question.options;
  const id = "omp-plan-" + question.request_id;
  const note = el("textarea", { class: "work-question-input", rows: 3, disabled: busy, id: id + "-note",
    value: draft.__text || "", placeholder: "What should change?", on: { input: () => { draft.__text = note.value; } } });
  const failed = el("div", { class: "work-question-error", attrs: { role: "alert" } }, error && notice("danger", error));
  const send = async () => {
    const text = note.value.trim();
    if (!text) return note.focus();
    if (!await answer(refine)) return;
    // OMP keeps planning, and the note is the next message it reads.
    try {
      await sendWorkSessionInput(sessionId, { mode: "queue", message: text });
    } catch (err) {
      unsent(text, err.message || "The note was not sent. Send it as a message.");
    }
  };
  const show = (open) => { draft.__refine = open; change.hidden = !open; actions.hidden = open; };
  const change = el("form", { class: "work-question-form", on: { submit: (ev) => { ev.preventDefault(); send(); } } },
    el("label", { class: "field-label", htmlFor: note.id, text: "What should change in the plan?" }), note,
    el("div", { class: "work-question-actions" },
      el("button", { class: "btn sm primary", type: "submit", disabled: busy, text: "Send to OMP" }),
      button("Back", () => show(false))));
  const actions = el("div", { class: "work-question-actions" },
    el("button", { class: "btn sm primary", type: "button", disabled: busy, text: busy ? "Sending…" : "Approve",
      attrs: { "data-plan": "approve" }, on: { click: () => answer(approve) } }),
    el("button", { class: "btn sm", type: "button", disabled: busy, text: "Refine", attrs: { "data-plan": "refine" },
      on: { click: () => { show(true); note.focus(); } } }));
  show(Boolean(draft.__refine));
  return el("section", { class: "work-question-card omp-plan", attrs: { "aria-labelledby": id, "data-question-id": question.request_id } },
    el("p", { class: "work-card-eyebrow", attrs: { "data-tone": "accent" }, text: "Plan" }),
    el("h2", { class: "work-card-title", id, text: question.text || "Approve this plan?" }),
    el("div", { class: "md-body omp-plan-text", tabIndex: 0, attrs: { role: "region", "aria-label": "The plan" } }, renderMarkdown(question.plan.text)),
    question.plan.whole ? null : hint("Eva could not read the whole plan. This is the part that OMP sent."),
    hint("Approve starts the work. Your access choice still decides which steps ask you first."),
    failed, actions, change);
}

// ---------------------------------------------------------------------------
// The session page
// ---------------------------------------------------------------------------

/** The parts of the page for one OMP session. `read()` gives { session, events, busy }. */
export function ompSession({ id, input, read, refresh, openSession, openDetails }) {
  const path = SESSIONS + "/" + encodeURIComponent(id);
  const side = el("div", { class: "work-side-section", hidden: true, attrs: { "data-side-section": "omp" } });
  const helperSide = el("div", { class: "work-side-section", hidden: true, attrs: { "data-side-section": "helpers" } });
  const meter = el("button", { class: "omp-meter", type: "button", hidden: true, on: { click: openDetails } });
  const menu = el("div", { class: "omp-menu", id: "omp-commands", hidden: true, attrs: { role: "listbox", "aria-label": "OMP commands" } });
  const row = el("div", { class: "omp-row", hidden: true });
  const file = el("input", { type: "file", hidden: true, multiple: true, accept: TYPES.join(","),
    attrs: { "aria-label": "Choose images" }, on: { change: () => { add([...file.files]); file.value = ""; } } });
  let facts = ompFacts(null, []), images = waiting.get(id) || [], reading = 0, problem = "", working = "", sideKey = "", rowKey = "", dead = false;
  let commands = null, reason = "", chosen = 0;

  const act = async (name, work) => {
    if (working) return;
    working = name;
    problem = "";
    render();
    try {
      await work();
    } catch (error) {
      problem = error.message || "This did not work. Try again.";
    }
    working = "";
    if (!dead) render();
  };

  // Images -----------------------------------------------------------------

  async function add(files) {
    const fit = files.slice(0, Math.max(0, MOST_IMAGES - images.length - reading));
    problem = files.length > fit.length ? "Add up to " + MOST_IMAGES + " images to one message." : "";
    reading += fit.length;
    render();
    waiting.set(id, images);
    for (const item of fit) {
      try {
        images.push({ ...await readImage(item), name: item.name, size: item.size });
      } catch (error) {
        problem = error.message;
      }
      reading -= 1;
    }
    if (dead) return;
    render();
    refresh();
  }
  function take(files) {
    const pictures = files.filter((item) => item.type.startsWith("image/"));
    if (pictures.length) add(pictures);
    if (pictures.length < files.length) refuse("OMP takes only pictures here. For other files, choose Eva Native.");
  }
  function refuse(why) {
    problem = why;
    render();
  }

  function renderRow() {
    const key = JSON.stringify([facts.images, facts.planning, images.length, reading, problem, working]);
    if (key === rowKey) return;
    rowKey = key;
    row.hidden = !images.length && !reading && !facts.planning && !problem;
    row.replaceChildren(
      ...(images.length ? [boxFiles(images.map((image, index) => ({
        name: image.name || "Image " + (index + 1), kind: "image", facts: image.size ? formatSize(image.size) : "", image,
        picture: el("img", { src: "data:image/jpeg;base64," + image.thumb, alt: "Image " + (index + 1) }),
      })), ({ image }) => { images.splice(images.indexOf(image), 1); render(); refresh(); })] : []),
      ...(reading ? [hint("Reading the image…")] : []),
      ...(facts.planning ? [el("span", { class: "chip", text: "Planning" }),
        button("Turn off", () => act("plan", () => sendWorkSessionInput(id, { message: "/plan off" })),
          { title: "OMP plans first and changes no files until you approve." })] : []),
      ...(problem ? [el("span", { class: "omp-problem", attrs: { role: "alert" }, text: problem })] : []));
  }

  // The "/" menu -------------------------------------------------------------

  const typed = () => (/^\/[^\s]*$/.test(input.value) ? input.value.slice(1).toLowerCase() : null);
  function matches() {
    const word = typed();
    if (word === null || menu.dataset.closed === input.value) return [];
    const rows = (commands || []).filter((c) => c.name.toLowerCase().includes(word))
      .sort((a, b) => b.name.toLowerCase().startsWith(word) - a.name.toLowerCase().startsWith(word)).slice(0, 40);
    return templateQuery("/" + word) === null ? rows : [{ templates: true, name: "template", about: "Insert one of your templates" }, ...rows];
  }
  async function loadCommands() {
    commands = [];
    reason = "";
    try {
      const report = await request(path + "/commands");
      commands = report.commands;
      reason = report.reason || "";
    } catch (error) {
      reason = error.message || "OMP did not send its commands.";
    }
    if (!dead) renderMenu();
  }
  function renderMenu() {
    const word = typed();
    if (word !== null && facts.live && !commands) loadCommands();
    const rows = facts.live ? matches() : [];
    menu.hidden = !rows.length || document.activeElement !== input;
    if (menu.hidden) return input.removeAttribute("aria-activedescendant");
    chosen = Math.min(chosen, rows.length - 1);
    menu.replaceChildren(...rows.map((item, index) => {
      const kind = item.templates ? "Eva" : item.source === "builtin" ? "OMP" : item.source === "skill" ? "Skill" : "Yours";
      return el("div", { class: "omp-command", id: "omp-command-" + index,
        attrs: { role: "option", "aria-selected": String(index === chosen) },
        on: { mousedown: (event) => { event.preventDefault(); pick(item); } } },
      el("strong", { text: "/" + item.name }), item.hint && el("span", { class: "mono", text: item.hint }),
      el("span", { class: "omp-command-about", text: item.about || "" }), el("small", { text: kind }));
    }), ...(reason ? [hint(reason)] : []));
    input.setAttribute("aria-activedescendant", "omp-command-" + chosen);
    menu.children[chosen].scrollIntoView({ block: "nearest" });
  }
  function pick(item) {
    menu.hidden = true;
    input.value = "/" + item.name + (item.templates ? "" : " ");
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.focus();
    if (item.templates) input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
  }
  input.setAttribute("aria-controls", menu.id);
  input.addEventListener("input", () => {
    chosen = 0;
    // A new "/" asks OMP again after it could not answer.
    if (input.value === "/" && reason) commands = null;
    renderMenu();
  });
  input.addEventListener("blur", () => { menu.hidden = true; });
  input.addEventListener("keydown", (event) => {
    if (menu.hidden || event.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const rows = matches();
    const item = rows[chosen];
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      chosen = (chosen + (event.key === "ArrowDown" ? 1 : rows.length - 1)) % rows.length;
      renderMenu();
    } else if (event.key === "Escape") {
      menu.dataset.closed = input.value;
      menu.hidden = true;
    } else if (event.key === "Tab" || event.key === "Enter") {
      // Enter sends a command that is typed in full, and opens Templates as before.
      if (event.key === "Enter" && (item.templates || rows.some((c) => c.name.toLowerCase() === typed()))) {
        menu.hidden = true;
        return;
      }
      pick(item);
    } else return;
    event.preventDefault();
    event.stopImmediatePropagation();
  }, true);

  // The side of the page -------------------------------------------------------

  function renderSide() {
    const { session, busy } = read();
    const idle = facts.live && !busy;
    const own = !session?.model_connection;
    const key = JSON.stringify([facts.usage, facts.helpers, idle, facts.live, working, problem, own, session?.omp_skills]);
    if (key === sideKey) return;
    sideKey = key;
    const { context, cost, tokens } = facts.usage || {};
    const full = context?.window && Number.isFinite(context.percent) ? Math.min(100, Math.round(context.percent)) : null;
    meter.hidden = full === null;
    meter.textContent = "History " + full + "% full";
    meter.title = "How much of the model's context the history uses. Opens the details.";
    meter.dataset.tone = full >= 80 ? "warn" : "";
    side.hidden = !session;
    const busyLabel = (name, text, wait) => (working === name ? wait : text);
    const tool = (name, text, wait, click, title, enabled) => el("button", { class: "btn sm", type: "button", title,
      disabled: Boolean(working) || !enabled, text: busyLabel(name, text, wait), attrs: { "data-omp": name }, on: { click } });
    redraw(side,
      el("div", { class: "work-side-head" }, el("h2", { class: "work-side-title", text: "OMP" }),
        Number.isFinite(cost) && el("span", { class: "work-side-count", text: money(cost), title: "What OMP estimates for the messages it still has" })),
      full === null ? hint(facts.live ? "OMP shows how full its history is after the first answer." : "Resume the session to see how full its history is.")
        : el("div", { class: "omp-context" },
          el("progress", { max: 100, value: full, attrs: { "aria-label": "How full the history is" } }),
          el("span", { text: full + "% full · " + short(context.tokens || 0) + " of " + short(context.window) + " tokens" })),
      ...(tokens?.output ? [hint("Read " + short(tokens.input || 0) + (tokens.cache_read ? " and " + short(tokens.cache_read) + " from its cache" : "") +
        ", wrote " + short(tokens.output || 0) + " tokens." + (Number.isFinite(cost) ? " The cost is OMP's estimate for the messages it still has. A subscription is not billed this way." : ""))] : []),
      ...(session?.omp_skills?.length ? [hint("Skills from Eva: " + session.omp_skills.map(skillLabel).join(", "))] : []),
      el("div", { class: "omp-actions" },
        ...(own ? [
          tool("shorten", "Shorten history", "Starting…", () => act("shorten", async () => { await request(path + "/shorten", { method: "POST" }); refresh(); }),
            "OMP replaces the older part with a summary and keeps the recent part.", idle),
          tool("fork", "Fork", "Copying…", () => act("fork", async () => {
            const made = await request(path + "/copy", { method: "POST" });
            announce("Copied the session");
            if (!dead) openSession(made.session.id);
          }), "Start a second session with the same conversation. This one stays as it is.", !busy),
        ] : []),
        tool("export", "Export", "Saving…", () => act("export", async () => save(await fetchWorkSessionPage(id))),
          "Save the whole conversation as a web page.", facts.live)),
      hint("Export holds the whole conversation, with file contents and command output. Read it before you share it."));
    renderHelpers(busy);
  }
  // The parts are drawn again with every step of OMP. Someone on the keyboard keeps their place.
  function redraw(root, ...nodes) {
    const held = document.activeElement;
    const spot = (node) => JSON.stringify([node.closest("[data-helper]")?.dataset.helper, node.dataset.omp || node.textContent]);
    const place = root.contains(held) && spot(held);
    root.replaceChildren(...nodes);
    if (place) [...root.querySelectorAll("button")].find((node) => spot(node) === place)?.focus({ preventScroll: true });
  }
  function save(blob) {
    const url = URL.createObjectURL(blob);
    el("a", { href: url, download: "omp-session.html" }).click();
    setTimeout(() => URL.revokeObjectURL(url), 2000);
    announce("Saved the conversation as a page");
  }

  // Helpers ----------------------------------------------------------------------

  let helperDialog = null;
  const current = helper => !dead && facts.live &&
    facts.helpers.find(item => !item.past && item.id === helper.id && item.first === helper.first);
  const outcome = helper => helper.running ? "working" : helper.status === "completed" ? "done"
    : helper.status === "failed" ? "failed" : ["aborted", "stopped"].includes(helper.status) ? "stopped" : "unknown";
  function renderHelpers() {
    const rank = helper => helper.running ? 0 : helper.status === "failed" ? 1 : 2;
    const list = [...facts.helpers].reverse().sort((a, b) => rank(a) - rank(b));
    helperSide.hidden = !list.length;
    // Keep every active helper reachable even when many others finished meanwhile.
    const shown = list.slice(0, Math.max(12, list.filter(helper => helper.running).length));
    redraw(helperSide,
      el("div", { class: "work-side-head" }, el("h2", { class: "work-side-title", text: "Helpers" }),
        el("span", { class: "work-side-count", text: helperCounts(list.map(outcome)).join(" · ") })),
      ...(shown.length < list.length ? [hint("Showing " + shown.length + " of " + list.length + " helpers.")] : []),
      el("ul", { class: "omp-helpers" }, shown.map((helper) => el("li", { attrs: { "data-helper": helper.id } },
        el("div", {}, el("strong", { text: helper.id }),
          el("span", { class: "chip" + (helper.running ? " busy" : helper.status === "failed" ? " danger" : ""), text: HELPER_STATES[outcome(helper)] })),
        helper.task && el("p", { text: helper.task }),
        helper.running && helper.tool && hint(["Uses " + helper.tool, helper.steps && helper.steps + (helper.steps === 1 ? " step" : " steps")].filter(Boolean).join(" · ")),
        el("div", { class: "omp-actions" },
          facts.live && !helper.past && button("Open", () => openHelper(helper)),
          facts.live && helper.running && button("Message", () => openHelper(helper, true)),
          facts.live && helper.running && button("Stop", () => current(helper)?.running && act("stop", () => helperAction({ op: "stop", helper: helper.id }))))))));
  }
  const helperAction = (body) => request(path + "/helper", { method: "POST", body });

  function openHelper(helper, write = false) {
    if (!current(helper)) return;
    helperDialog?.close();
    const log = el("div", { class: "omp-helper-log", attrs: { role: "log", "aria-label": "What the helper did" } });
    const status = el("p", { class: "hint", attrs: { role: "status" }, text: "Loading…" });
    const text = el("textarea", { rows: 2, id: "omp-helper-note", placeholder: "Tell this helper what to do differently" });
    const form = el("form", { class: "omp-helper-form", hidden: !helper.running, on: { submit: async (event) => {
      event.preventDefault();
      if (!dialog.open || send.disabled || !current(helper)?.running) return;
      const message = text.value.trim();
      if (!message) return text.focus();
      send.disabled = answered = true;
      try {
        await helperAction({ op: "message", helper: helper.id, message });
        text.value = "";
        status.textContent = "Sent. The helper reads it after its current step.";
      } catch (error) {
        status.textContent = error.message || "The message was not sent.";
      }
      send.disabled = false;
    } } }, el("label", { class: "field-label", htmlFor: text.id, text: "Message" }), text);
    const send = el("button", { class: "btn sm primary", type: "submit", text: "Send" });
    form.append(send);
    const dialog = el("dialog", { class: "dialog work-dialog omp-helper", attrs: { "aria-labelledby": "omp-helper-title" } },
      el("div", { class: "dialog-head" }, el("h2", { class: "dialog-title", id: "omp-helper-title", text: "Helper " + helper.id }),
        el("button", { class: "btn icon quiet", type: "button", attrs: { "aria-label": "Close" }, on: { click: () => dialog.close() } }, icon("close"))),
      el("div", { class: "dialog-body" }, helper.task && el("p", { text: helper.task }), log, status, form));
    let from = 0, timer, answered = false;
    const names = { task: "Task", helper: "Helper" };
    async function more() {
      if (!dialog.open || !current(helper)) return;
      try {
        const part = await request(path + "/helper?helper=" + encodeURIComponent(helper.id) + "&from=" + from);
        if (!dialog.open) return;
        if (part.reset) clear(log);
        from = part.next;
        const end = log.scrollHeight - log.scrollTop - log.clientHeight < 40;
        for (const item of part.items) {
          log.append(item.tool ? el("p", { class: "omp-step" }, el("strong", { text: item.tool }), " ", el("span", { class: "mono", text: item.text }))
            : el("div", { class: "omp-said" }, el("small", { text: names[item.who] }), el("div", { class: "md-body" }, renderMarkdown(item.text))));
        }
        if (end) log.scrollTop = log.scrollHeight;
        if (!answered) status.textContent = log.childElementCount ? "" : "The helper has not said anything yet.";
      } catch (error) {
        if (dialog.open) status.textContent = error.message || "Could not read what the helper did.";
        return;
      }
      const now = current(helper);
      form.hidden = !now?.running;
      if (now?.running) timer = setTimeout(more, 2500);
    }
    dialog.syncHelper = () => {
      const now = current(helper);
      if (!now) return dialog.close();
      form.hidden = !now.running;
    };
    helperDialog = dialog;
    dialog.addEventListener("close", () => {
      if (helperDialog === dialog) helperDialog = null;
      clearTimeout(timer);
      dialog.remove();
    }, { once: true });
    document.body.append(dialog);
    dialog.showModal();
    if (write) text.focus();
    more();
  }

  function render() {
    const { session, events } = read();
    if (session?.harness !== "omp") return;
    const was = facts.live;
    facts = ompFacts(session, events);
    helperDialog?.syncHelper();
    if (was !== facts.live) commands = null;
    renderRow();
    renderSide();
    if (!menu.hidden) renderMenu();
  }

  return {
    side, helperSide, meter, menu, row, render,
    images: () => images,
    /** Pictures that were dropped or pasted on the page, and why there can be none. */
    take, refuse,
    noImages: () => facts.images ? "" : "The model of this session does not take pictures. Choose another model first.",
    addImages: () => facts.images ? () => file.click() : null,
    reading: () => reading > 0,
    sent() { images = []; waiting.delete(id); render(); },
    stop() { dead = true; helperDialog?.close(); },
  };
}
