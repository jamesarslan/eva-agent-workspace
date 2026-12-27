// New agent, Manage computers, back: every choice is still there and the new computer can be picked.
const computers = [];
let trusted = {};
answers["GET /api/agents"] = async (_, original) => Response.json({ ...await original(), level: "turbo", machines: [...computers],
  agent_settings: trusted });
answers["POST /api/agents"] = () => Response.json({ ok: true, id: "agent-workshop" });
const name = () => top() && q('input[maxlength="100"]', top());
const instructions = () => q("textarea", top());
const tab = () => q(".agent-editor-nav [aria-pressed=true]", top())?.textContent;
const secret = "sk-" + "a1B2c3D4".repeat(5);

location.hash = "#/agents";
await wait(() => q(".agent-card"), "agent list");
check(!bar(), "a draft before anything was typed");
press("New agent");
escape();
check(!bar() && !stored(), "an untouched form left a draft");
press("New agent");
type(name(), "Workshop");
type(instructions(), "Check totals twice with " + secret);
press("Memory");
await wait(() => field("Your preferences"), "memory");
type(field("Your preferences"), "Private preference");
press("Workspace");
choose(field("Agent screen"), "browser");
check(!field("Screen computer").querySelector('[value="lab.example"]'), "computer exists too early");
press("Manage computers");
await wait(() => q("#main-content")?.textContent.includes("Computers") && !top(), "Computers");
check(!stored().includes(secret.slice(0, 12)) && !stored().includes("Private preference"), "private text in sessionStorage");
check(stored().includes("Workshop") && stored().includes("Check totals twice"), "the draft was not stored");
check(![location.href, JSON.stringify(localStorage)].some(s => s.includes("Workshop")), "the draft left the tab");

// Several hops keep one way back.
for (const page of ["models", "connections", "market", "settings", "machines"]) {
  location.hash = "#/" + page;
  await wait(() => document.body.dataset.page === page && q("#draft-return"), page);
  check(q("#draft-return").textContent.trim() === "Back to New agent - Workspace", "wrong label on " + page);
  fit();
}
computers.push({ label: "Lab", target: "lab.example", os: "posix" });
await back("New agent - Workspace");
await wait(() => q("dialog[open].agent-editor"), "the editor again");
check(tab() === "Workspace" && field("Agent screen").value === "browser" && !bar(), "lost the tab or a choice");
choose(field("Screen computer"), "lab.example");
press("Profile");
check(name().value === "Workshop" && instructions().value.includes(secret), "lost typed text in this page");
press("Memory");
check((await wait(() => field("Your preferences"), "memory again")).value === "Private preference", "lost memory notes");

// Escape and the close button keep the form. Resume opens it. Nothing opens by itself.
escape();
await wait(() => bar().startsWith("Draft kept: New agent - Memory"), "Resume offer");
fit();
location.hash = "#/settings";
await wait(() => document.body.dataset.page === "settings", "settings");
check(!bar(), "a dismissed form followed the person around");
location.hash = "#/agents";
await wait(() => q("#draft-resume"), "Resume after another visit");
check(!top(), "a dismissed form opened by itself");
q("#draft-resume").click();
check(tab() === "Memory" && !bar(), "Resume opened another tab");
q('dialog[open] [aria-label="Close"]').click();
await wait(() => q("#draft-resume"), "Resume after the close button");

// A form left on another page is offered beside the one that was dismissed here, not instead of it.
location.hash = "#/machines";
await wait(() => button("Add a computer"), "the page Computers");
press("Add a computer");
type(await wait(() => q("#machine-name"), "the add form"), "half");
location.hash = "#/agents";
await wait(() => q("#draft-resume") && q("#draft-return"), "Resume beside the way back to Computers");
check(bar().startsWith("Draft kept: New agent - Memory") && bar().includes("Back to Add a computer"),
  "one draft hides the other: " + bar());
fit();
q("#draft-return-discard").click();
check(q("#draft-resume") && !q("#draft-return"), "discarded the wrong draft");
press("New agent");
press("Profile");
check(name().value === "Workshop", "New agent dropped the kept draft");

// Cancel discards. Undo brings it back.
press("Cancel");
await wait(() => !top() && !bar() && !stored(), "a discarded draft");
press("Undo");
await wait(() => name()?.value === "Workshop", "Undo");

// A save that is still on its way cannot be sent twice.
let finish;
answers["POST /api/agents"] = () => new Promise(resolve => { finish = () => resolve(Response.json({ ok: true, id: "agent-workshop" })); });
const saves = () => calls.filter(c => c.method === "POST" && c.path === "/api/agents");
press("Create agent");
await wait(() => finish, "the save");
location.hash = "#/market";
await wait(() => document.body.dataset.page === "market", "market");
location.hash = "#/agents";
await wait(() => bar().startsWith("Still saving"), "the waiting save");
check(!top(), "reopened a form that is being saved");
finish();
await wait(() => !bar() && !stored(), "the end of the save");
check(saves().length === 1 && saves()[0].body.options.machine === "lab.example" && saves()[0].body.name === "Workshop",
  "the saved agent lost a choice");

// Full access is asked for when an agent is saved. A draft never brings it back, and can still take it away.
const access = () => field("Ask before acting").value;
(await wait(() => q(".agents-page") && button("New agent", q(".agents-page")), "Agents after the save")).click();
type(name(), "Trusted");
press("Access");
choose(field("Ask before acting"), "all");
location.hash = "#/market";
await back("New agent - Access");
await wait(() => top() && field("Ask before acting"), "the editor after full access");
check(access() === "smart" && top().textContent.includes("Full access that was not saved is off again"), "a draft restored full access: " + access());
press("Cancel");
trusted = { eva: { revision: 1, custom: false, options: { ...saves()[0].body.options, full: true, full_projects: [] } } };
location.hash = "#/market";
await wait(() => document.body.dataset.page === "market", "market");
location.hash = "#/agents";
const editEva = async () => (await wait(() => q('.agent-card[data-agent="eva"] .agent-open'), "Eva")).click();
await editEva();
press("Access");
check(access() === "all", "the saved full access is missing");
choose(field("Ask before acting"), "ask");
location.hash = "#/market";
await wait(() => q("#draft-return"), "the way back to Eva");
q("#draft-return").click();
await wait(() => top() && field("Ask before acting"), "Eva again");
check(access() === "ask" && !top().textContent.includes("is off again"), "a draft turned saved full access back on");
press("Cancel");
trusted = {};

// Leave one unfinished for the reload, next to a copy that is too old.
sessionStorage["eva.draft.v1.template-new:new"] = JSON.stringify({ id: "template-new:new", kind: "template-new",
  key: "new", parent: "", label: "Old", returnTo: "#/agents", state: "closed", data: {}, order: 1,
  at: Date.now() - 25 * 60 * 60 * 1000 });
press("New agent", q(".agents-page"));
type(name(), "After reload");
// The start of each made-up secret is kept apart, so that no scanner takes this file for a leak.
const botToken = "123456789:" + "A" + "bC-dE".repeat(6) + "f_12", keyId = "AKIA" + "EXAMPLE1".repeat(2);
type(instructions(), ["Token " + secret + " then compare dates", "password: correct horse battery staple", "Bot " + botToken + " answers", "Bot " + botToken.slice(0, -1) + " waits",
  "https://api.example.com/bot" + botToken + "/getMe", keyId + " and " + "aB3/+".repeat(8) + " open the archive"].join("\n"), byHand());
press("Models");
return "ok";
