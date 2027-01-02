// Work starts with the model that the owner chose for it, and a project keeps its own model and level.
const usual = window.fetch;
const claude = { harness: "claude", preset: "default", model_connection: "", agent_model: "opus:high" };
let kept = null, usual_work = claude;
const menu = { accounts: [
  menuKit.account("host:claude", "Claude plan", ["claude", "Claude Code"], [["opus", "Opus"], ["sonnet", "Sonnet"]].map(([id, name]) =>
    menuKit.row(id, name, { engine: "claude", model: id, work: { harness: "claude", preset: "default", model_connection: "", model: id } }, { efforts: ["low", "high"] }))),
  menuKit.account("local", "This computer", ["harness", "Eva Native"], [
    menuKit.row("demo", "Demo", { engine: "harness", model: "lane:demo", work: { harness: "eva", preset: "lane:demo", model_connection: "", model: "" } }, { efforts: ["low", "high"], default_effort: "high" })]),
] };
report.agent_sign_in = {
  claude: { installed: true, sign_in: "signed_in", checked_at: 1700000000, models: [] },
  kimi: { installed: true, sign_in: "signed_in", models: [{ id: "maker/big", label: "Big", efforts: [] }] },
  goose: { installed: false, sign_in: "missing", models: [] },
};
window.fetch = async (target, options = {}) => {
  const url = new URL(target, location.href), path = url.pathname, method = options.method || "GET";
  const listed = menuKit.answer(menu, url, options);
  if (listed) return listed;
  if (path === workPath && method === "POST") {
    creates.push(JSON.parse(options.body));
    return json({ error: "review only" }, 409);
  }
  const response = await usual(target, options);
  if (method !== "GET" || ![workPath, "/api/local/presets"].includes(path)) return response;
  const data = await response.json();
  if (path === workPath) {
    for (const project of data.projects || []) if (project.id === "p_notes") project.last_profile = kept;
  } else if (data.presets) {
    data.work_default = usual_work;
    data.native_work_tools = true;
    data.agent_model = true;
    data.presets.push({ source: "eva_lane", name: "lane:demo", harness: "eva", label: "Demo", ready: true, thinking_level: "high", thinking_levels: ["low", "high"] });
  }
  return json(data);
};
const pick = "work-launch-pick", dialog = 'dialog[data-work-dialog="launcher"]';
const asked = () => {
  const { harness, preset = "", agent_model = "" } = creates.at(-1);
  return [harness, preset, agent_model].join(" ");
};
const now = async (count) => {
  await menuKit.until(() => creates.length === count, () => "no session was asked for: " + (query(dialog) || query("#main-content")).innerText);
  return asked();
};
const openLauncher = async (shown) => {
  (await ready('[data-work-launcher="p_notes"]')).click();
  await menuKit.until(() => query("#" + pick) && menuKit.shown(pick) === shown && !query("[data-launcher-submit]").disabled,
    () => "the launcher shows " + menuKit.shown(pick) + " and not " + shown);
};
const visit = async () => {
  location.hash = "#/today";
  await menuKit.until(() => !query("[data-work-launcher]"), "Work stayed open");
  location.hash = "#/work";
  await ready('[data-work-start="p_notes"]');
};

await visit();
expect(query('[data-work-start="p_notes"]').title.endsWith("Opus · High"), "Start now names " + query('[data-work-start="p_notes"]').title);
query('[data-work-start="p_notes"]').click();
let got = await now(1);
expect(got === "claude default opus:high", "Start now asked for " + got);
await visit();
await openLauncher("Opus · High");
query("[data-launcher-submit]").click();
got = await now(2);
expect(got === "claude default opus:high", "the launcher asked for " + got);
query(dialog).close();

// The project's own settings go before the default, with their level.
kept = { project_id: "p_notes", harness: "eva", preset: "lane:demo", agent_model: "thinking:low", trust_mode: "strict", native_tools: false, advisor: false, worktree: false, updated_at: "now" };
query("#refresh-btn").click();
await visit();
await menuKit.until(() => query('[data-work-start="p_notes"]')?.title.includes("Low"), () => "Start now names " + query('[data-work-start="p_notes"]').title);
query('[data-work-start="p_notes"]').click();
got = await now(3);
expect(got === "eva lane:demo thinking:low", "Start now of the project asked for " + got);
await visit();
await openLauncher("Demo · Low");
query("[data-launcher-submit]").click();
got = await now(4);
expect(got === "eva lane:demo thinking:low" && creates.at(-1).trust_mode === "strict" &&
  creates.every(body => body.session_only === true), "quick start or the launcher changed project defaults: " + got);
query(dialog).close();

// A project without settings of its own starts with files and commands, and asks first. Never as "Messages only".
kept = null;
usual_work = { harness: "eva", preset: "lane:demo", model_connection: "", agent_model: "" };
query("#refresh-btn").click();
await visit();
await menuKit.until(() => query('[data-work-start="p_notes"]')?.title.includes("Demo"), () => "Start now names " + query('[data-work-start="p_notes"]').title);
const says = query('[data-work-start="p_notes"]').getAttribute("aria-label");
expect(says.includes("Project tools") && !says.includes("Messages only"), "Start now promises " + says);
query('[data-work-start="p_notes"]').click();
got = await now(5);
const { native_tools, trust_mode } = creates.at(-1);
expect(got === "eva lane:demo " && native_tools === true && ["strict", "ask", "experienced_engineer"].includes(trust_mode),
  "Start now cannot change files: " + JSON.stringify(creates.at(-1)));

// The launcher itself offers the installed program before anyone opens its settings.
await visit();
await openLauncher("Demo · High");
const kimi = query('[data-harness="kimi"]');
expect(kimi?.checkVisibility() && !query('[data-harness="goose"]').checkVisibility(), "wrong programs offered");
kimi.click();
expect(query(".work-program").open && query(".work-primary-field").checkVisibility(), "program parameters are hidden");
choose("#work-launch-model", "maker/big");
query("[data-launcher-submit]").click();
got = await now(6);
expect(got === "kimi default maker/big" && !creates.at(-1).native_tools && !creates.at(-1).omp_primary, "wrong agent parameters: " + got);
