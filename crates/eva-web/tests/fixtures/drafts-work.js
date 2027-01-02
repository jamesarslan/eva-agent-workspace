// A Work launcher and a work plan keep what was chosen across Computers, Escape and other pages.
const computers = [], dots = [], settings = {}, created = [];
answers["GET /api/agents"] = async (_, original) => {
  const saved = await original();
  return Response.json({ ...saved, machines: [...computers], dots: [...saved.dots, ...dots],
    agent_settings: { ...saved.agent_settings, ...settings } });
};
answers["GET /api/local/presets"] = async (_, original) => {
  const report = await original();
  for (const mode of report.trust_modes) mode.allowed = true;
  return Response.json({ ...report, work_assignments: true });
};
answers["GET /api/local/work-level"] = async (_, original) => Response.json({ ...await original(), level: "turbo" });
answers["GET /api/local/work-sessions/omp-plugins"] = () => Response.json({ accounts: [
  { id: "account-0", label: "Studio 0", service: "demo", tools: ["inspect_0", "inspect_1"] }] });
const launcher = () => q('dialog[open][data-work-dialog="launcher"]');
const trust = () => q('input[name="work-launch-trust"]:checked')?.value;
const start = () => q("[data-launcher-submit]");
const ready = () => wait(() => launcher() && !start().disabled, "a launcher that can start");
const secret = "ghp_" + "a1B2c3D4e5".repeat(4);
const openLauncher = async () => {
  (await wait(() => q('[data-work-launcher="p_notes"]'), "the project")).click();
  await ready();
};
const pick = async () => {
  if (!q("#work-launch-plugins").open) q("#work-launch-plugins summary").click();
  return wait(() => q('#work-launch-plugins input[value="inspect_1"]'), "plugin tools");
};

await real("/api/preview/shared-model", { method: "POST", body: "{}" });
location.hash = "#/work";
await openLauncher();
escape();
await wait(() => !launcher(), "a closed launcher");
check(!bar() && !stored(), "an untouched launcher left a draft");
await openLauncher();
q('[data-harness="omp"]').click();
choose(q("#work-launch-connection"), "shared:studio-router");
type(q("#work-launch-prompt"), "Compare the totals with " + secret, byHand());
q("#work-trust-strict").click();
await ready();
(await pick()).click();
await ready();

// "Use once" and "Allow everything" are confirmations. They never come back with a draft.
q("#work-once-btn").click();
check(trust() === "experienced_engineer", "once did not apply");
location.hash = "#/machines";
await wait(() => document.body.dataset.page === "machines" && !launcher(), "Computers");
check(!stored().includes(secret.slice(0, 12)) && stored().includes("Compare the totals"), "wrong text in sessionStorage");
await back("Start a Work session");
await ready();
check(q("#work-launch-prompt").value.endsWith(secret), "lost the prompt");
check(q('[data-harness="omp"]').getAttribute("aria-pressed") === "true", "lost the agent");
check(trust() === "strict" && q("#work-once-btn").textContent === "Use once", "restored a one-time grant");
check((await pick()).checked && !bar(), "lost the plugin tool");
(await wait(() => q("#work-launch-everything:not(:disabled)"), "the choice that allows everything")).click();
check(start().textContent === "Start with everything allowed", "everything was not allowed");
location.hash = "#/connections";
await back("Start a Work session");
await ready();
check(trust() === "strict" && !q("#work-launch-everything").checked && launcher().textContent.includes("“Allow everything” is off again"), "restored everything");

// Escape, a click outside and the close button keep the task, not consent to save settings.
q("#work-launch-remember").click();
check(q("#work-launch-remember").checked, "could not opt in");
escape();
await wait(() => bar().startsWith("Draft kept: Start a Work session"), "Resume offer");
fit();
q("#draft-resume").click();
await ready();
check(!q("#work-launch-remember").checked, "a restored draft could replace the project defaults");
launcher().dispatchEvent(new MouseEvent("click"));
await wait(() => !launcher() && q("#draft-resume"), "Resume after a click outside");
q("#draft-resume").click();
await ready();
q('[aria-label="Close"]', launcher()).click();
await wait(() => !launcher() && q("#draft-resume"), "Resume after the close button");
(await wait(() => q('[data-work-launcher="p_notes"]'), "the project")).click();
await ready();
check(q("#work-launch-prompt").value.endsWith(secret), "opening the project again dropped the draft");
press("Cancel");
await wait(() => !launcher() && !bar() && !stored(), "a discarded launcher");
press("Undo");
await ready();
check(q("#work-launch-prompt").value.endsWith(secret), "Undo lost the prompt");

// A session that started leaves nothing behind.
answers["POST /api/local/work-sessions"] = body => {
  created.push(body);
  return Response.json({ session: { id: "ws_demo1", title: "Totals", status: "idle", project_id: body.project_id } });
};
type(q("#work-launch-prompt"), "Compare the totals");
start().click();
await wait(() => location.hash.startsWith("#/work/s/ws_demo1") && !launcher(), "the new session");
check(created.length === 1 && created[0].session_only === true && created[0].trust_mode === "strict" && created[0].harness === "omp" &&
  created[0].omp_plugins?.[0]?.tools.join() === "inspect_1", "the session lost a choice");
check(!stored() && !bar(), "a started launcher left a draft");

// Plan work, New agent, Manage computers, back: both forms return, one inside the other.
const plan = () => q("dialog[open].work-plan");
// The page before may still show its button, and the change of the address closes what it opens.
await new Promise(resolve => {
  addEventListener("hashchange", event => { if (event.newURL.endsWith("#/work")) resolve(); });
  location.hash = "#/work";
});
await wait(() => button("Plan work", q("#main-content")), "Work");
press("Plan work", q("#main-content"));
await wait(() => plan() && q(".work-plan-job", plan()), "a plan");
press("Add job", plan());
const task = n => field("Task", plan().querySelectorAll(".work-plan-job")[n]);
type(task(0), "Collect the figures");
type(task(1), "Check the figures");
press("New agent", plan());
await wait(() => q("dialog[open].agent-editor"), "the editor");
type(q('input[maxlength="100"]', top()), "Clerk");
press("Workspace");
press("Manage computers");
await wait(() => document.body.dataset.page === "machines" && !top(), "Computers from a plan");
computers.push({ label: "Lab", target: "lab.example", os: "posix" });
await back("New agent - Workspace");
await wait(() => q("dialog[open].agent-editor"), "the editor in the plan");
check(plan() && task(0).value === "Collect the figures" && task(1).value === "Check the figures", "lost the jobs");
choose(field("Agent screen"), "browser");
choose(field("Screen computer"), "lab.example");
answers["POST /api/agents"] = body => {
  dots.push({ id: "clerk", name: body.name, capability: "orchestrator", instructions: "" });
  settings.clerk = { revision: 1, custom: true, options: body.options };
  return Response.json({ ok: true, id: "clerk" });
};
press("Create agent");
await wait(() => top() === plan() && field("Agent", plan().querySelector(".work-plan-job")).selectedOptions[0]?.text.includes("Clerk"),
  "the new agent in its job");
check(task(1).value === "Check the figures", "the new agent replaced a job");
escape();
await wait(() => bar().startsWith("Draft kept: Plan work"), "Resume for the plan");
fit();
q("#draft-resume").click();
await wait(() => plan() && q(".work-plan-job", plan()), "the plan again");
check(task(0).value === "Collect the figures" &&
  field("Agent", plan().querySelector(".work-plan-job")).selectedOptions[0].text.includes("Clerk"), "Resume lost the plan");
press("Cancel", plan());
await wait(() => !top() && !stored(), "a discarded plan");

// Leave a launcher open for the reload.
await openLauncher();
type(q("#work-launch-prompt"), "After reload " + secret, byHand());
(await wait(() => q("#work-launch-everything:not(:disabled)"), "the choice that allows everything")).click();
return "ok";
