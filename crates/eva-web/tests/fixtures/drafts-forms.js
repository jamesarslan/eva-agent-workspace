// The smaller forms use the same drafts: Computers, chat tools, remote sessions, the folder picker,
// question answers, templates, routines, providers and Google Vertex. Pages remember their filters.
const page = name => wait(() => document.body.dataset.page === name && !top(), name);
const secret = "sk-" + "a1B2c3D4".repeat(5);
const go = async (name, view = name.split("?")[0]) => { location.hash = "#/" + name; await page(view); };

// Computers. A running check redraws the page around the form.
const computer = name => [...document.querySelectorAll(".machine-card")].find(c => q("h2", c).textContent === name);
await go("machines");
await wait(() => button("Add a computer"), "the page Computers");
check(!q("#machine-target"), "the form is open although there are computers");
press("Add a computer");
await wait(() => q("#machine-name"), "the add form");
let release;
answers["POST /api/local/machines/build-node/check"] = (_, original) => new Promise(resolve => {
  release = async () => resolve(Response.json(await original()));
});
press("Check now", computer("build-node"));
type(q("#machine-name"), "Lab");
q("#machine-name").focus();
type(q("#machine-target"), "192.0.2.30");
type(q("#machine-user"), "user");
await wait(() => release, "the check");
release();
await wait(() => !q("#main-content").textContent.includes("Checking…"), "the end of the check");
check(q("#machine-name").value === "Lab" && document.activeElement === q("#machine-name"), "a check cleared the form or moved the caret");
await go("settings");
await back("Add a computer");
await page("machines");
check(q("#machine-name").value === "Lab" && q("#machine-target").value === "192.0.2.30" && q("#machine-user").value === "user" && !bar(), "lost the computer");
press("Connect", q("#main-content"));
press("Yes, it is the same", await wait(() => button("Yes, it is the same") && q("#main-content"), "the key of the computer"));
const once = await wait(() => q('.computer-steps input[type="password"]'), "the password field");
type(once, "correct horse");
window.dispatchEvent(new Event("pagehide"));
check(stored().includes("192.0.2.30") && !stored().includes("horse"), "a draft holds the password");
press("Sign in once", q("#main-content"));
await wait(() => computer("Lab") && !q("#machine-name"), "the connected computer");
check(!document.documentElement.outerHTML.includes("horse") && ![...document.querySelectorAll("input")].some(i => i.value.includes("horse")), "the page kept the password");
check(!stored(), "a saved computer left a draft");

// Remote sessions fill the fields in again and check nothing by themselves.
answers["GET /api/agents"] = async (_, original) => Response.json({ ...await original(), linux: true,
  machines: [{ label: "Lab", target: "user@192.0.2.30", os: "posix" }] });
const remote = () => calls.filter(c => c.path === "/api/agents/remote" || c.path === "/api/agents/remote-watch").length;
q('[aria-label="More for Lab"]', computer("Lab")).click();
q(".menu").querySelectorAll("button").forEach(b => b.textContent.trim() === "Remote sessions" && b.click());
await wait(() => field("Remote folder"), "remote sessions");
type(field("Remote folder"), "work/demo-repo");
const before = remote();
await go("market");
await back("Remote sessions");
await wait(() => field("Remote folder")?.value === "work/demo-repo", "the remote folder");
check(field("SSH computer").value === "user@192.0.2.30" && remote() === before, "a draft contacted the computer");
press("Done");
await wait(() => !top() && !stored(), "closed remote sessions");

// Tools for this chat. Picks return only to the chat they were made for.
const ids = ["a", "b"].map(letter => letter.repeat(16));
answers["GET /api/local/plugins"] = () => Response.json({
  agents: [{ id: "eva", policy_accounts: ids, enabled: true }],
  plugins: [{ label: "Browser", category: "browser", transport: "stdio", accounts: ids.map((id, i) => ({
    id, label: ["Docs", "Research"][i], ready: true, enabled_harnesses: ["eva", "omp", "pi"],
    omp_chat_tools: ["inspect_page"], pi_chat_tools: ["inspect_page"] })) }],
});
answers["GET /api/local/plugins/native-sources"] = () => Response.json({ servers: [], skills: [] });
// A dialog that was just closed stays in the page until the next frame.
const box = n => q('#chat-plugins[open] [data-chat-plugin="' + ids[n] + '"]');
location.hash = "#/";
await wait(() => q('#one-list [data-chat-id="th-main"] .chat-thread-item[aria-current="true"]') && q("#chat-plus:enabled"), "the chat");
await boxKit.pick("chat-plus", "apps", "all-tools");
await wait(() => box(1), "tool choices");
box(1).click();
q("#chat-plugins a").click();
await page("plugins");
await back("Tools for this chat");
await wait(() => box(1), "the tool choices again");
check(box(0).checked && !box(1).checked && !q("#chat-plugins-default").checked, "lost a tool choice");
escape();
await wait(() => bar().startsWith("Draft kept: Tools for this chat"), "Resume for tools");
fit();
q("#draft-discard").click();
check(!stored() && !bar(), "a discarded tool choice");

// A question in a Work session. Passwords stay out of every draft.
const endpoint = "/api/local/work-sessions/ws_demo1";
let questions = [{ request_id: "form", method: "form", title: "Release", text: "Fill this in.", fields: [
  { name: "width", label: "Width", kind: "radio", options: ["Narrow", "Wide"] },
  { name: "notes", label: "Notes", kind: "textarea" },
  { name: "pass", label: "Vault password", kind: "password" }] }];
answers["GET " + endpoint] = async (_, original) => Response.json({ ...await original(), pending_approvals: [], pending_questions: questions });
answers["POST " + endpoint + "/answer"] = () => { questions = []; return Response.json({ ok: true }); };
const card = () => q('.work-question-card[data-question-id="form"]');
location.hash = "#/work/s/ws_demo1";
await wait(card, "a question");
q('input[value="Wide"]', card()).click();
type(q("textarea", card()), "Half an answer");
type(q("input[type=password]", card()), "hunter-two");
await go("models");
check(stored().includes("Half an answer") && !stored().includes("hunter-two"), "wrong answer in sessionStorage");
await back("your answer");
await wait(card, "the question again");
check(q('input[value="Wide"]', card()).checked && q("textarea", card()).value === "Half an answer", "lost the answer");
check(!q("input[type=password]", card()).value, "restored a password");
q("[data-question-submit]", card()).click();
await wait(() => !card(), "the sent answer");
await go("settings");
check(!stored() && !bar(), "a sent answer left a draft");

// The folder picker returns to the computer and folder it showed.
await wait(() => q("#settings-map-filter"), "settings search");
type(q("#settings-map-filter"), "folder memory");
q("#settings-map-link-memory").click();
(await wait(() => q("#memory-browse-folder-btn:not([disabled])"), "Add folder")).click();
await wait(() => q("#folder-picker-dialog[open] #fpick-machine-gpu-box"), "the computers");
q("#fpick-machine-gpu-box").click();
await wait(() => q("#fpick-choose")?.dataset.path === "/home/remote", "the other computer");
type(q("#fpick-address"), "/home/remote/sample-workspace");
location.hash = "#/machines";
await page("machines");
const picker = () => top()?.id === "folder-picker-dialog"; // A closed one stays in the page with its fields.
await back("Add folder memory");
await wait(() => picker() && q("#fpick-choose")?.dataset.path === "/home/remote" &&
  q("#fpick-address").value === "/home/remote/sample-workspace", "the folder picker");
await new Promise(resolve => setTimeout(resolve, 60));
check(picker() && !bar(), "the page change that reopened the folder picker also closed it");
check((await wait(() => q("#fpick-machine-gpu-box"), "the computers")).getAttribute("aria-pressed") === "true", "lost the computer");
escape();
await wait(() => !top() && bar().startsWith("Draft kept: Add folder memory"), "Resume for a folder");
q("#draft-resume").click();
await wait(() => picker() && q("#fpick-address")?.value === "/home/remote/sample-workspace", "the folder after Resume");
q("#fpick-cancel").click();
await wait(() => !top() && !stored(), "a closed folder picker");

// Templates. Escape keeps the text, Cancel still asks.
await go("templates");
(await wait(() => q("#template-new"), "New template")).click();
type(q("#template-name"), "Weekly note");
type(q("#template-prompt"), "Summarize {notes}");
escape();
await wait(() => !top() && bar().startsWith("Draft kept: New template"), "Resume for a template");
await go("connections");
await go("templates");
(await wait(() => q("#draft-resume"), "Resume after another page")).click();
check(q("#template-name").value === "Weekly note" && q("#template-prompt").value === "Summarize {notes}", "lost the template");
const long = "word ".repeat(25000);
type(q("#template-prompt"), long);
await go("connections");
check(!stored() && bar(), "stored a very long draft");
await back("New template");
check((await wait(() => q("#template-prompt"), "the long template")).value === long, "lost the long template");
q("#template-editor-cancel").click();
q("#template-confirm").click();
await wait(() => !top() && !stored() && !bar(), "a discarded template");

// Routines. A drafted routine is worth keeping before anything is changed.
await go("routines");
(await wait(() => q("#routine-draft-input") || q("#routines-new-btn"), "Routines")).click();
type(await wait(() => q("#routine-draft-input"), "the request"), "Check build status in demo-repo");
q("#routine-draft-continue").click();
type(await wait(() => q("#routine-field-name"), "the routine editor"), "Morning check");
await go("connections");
await back("New routine");
check((await wait(() => q("#routine-field-name"), "the routine again")).value === "Morning check", "lost the routine");
q('.routine-card[data-routine-id="rt-morning"] .routine-row-toggle').click();
press("Edit", await wait(() => q('.routine-card[data-routine-id="rt-morning"] .routine-detail'), "a saved routine"));
await wait(() => q("#routine-field-name").value !== "Morning check" && bar().startsWith("Draft kept: New routine"), "both routines");
q("#draft-resume").click();
check(q("#routine-field-name").value === "Morning check", "Resume opened the wrong routine");
press("Cancel", q("#routine-editor-form"));
await wait(() => !q("#routine-editor-form") && !stored(), "a discarded routine");

// A saved routine can change while its edit waits. The editor says so, and never turns it back on.
const morning = () => real("/api/routines/custom").then(r => r.json()).then(d => d.routines.find(r => r.id === "rt-morning"));
const elsewhere = async change => real("/api/routines/custom/rt-morning",
  { method: "PUT", body: JSON.stringify({ ...await morning(), ...change }) });
const editMorning = async () => press("Edit", await wait(() => q('.routine-card[data-routine-id="rt-morning"] .routine-detail'), "a saved routine"));
check((await morning()).enabled, "the example routine is paused");
await editMorning();
type(q("#routine-field-name"), "Weekly tidy up");
await go("connections");
await elsewhere({ prompt: "List open files. Never look in Private." });
q("#draft-return").click();
check((await wait(() => q("#routine-use-saved") && q("#routine-field-name"), "the warning")).value === "Weekly tidy up", "lost the edit");
fit();
q("#routine-use-saved").click();
check(q("#routine-field-prompt").value === "List open files. Never look in Private." && !q("#routine-use-saved") && !stored(),
  "did not take the saved version");
type(q("#routine-field-name"), "Weekly tidy up");
await go("connections");
await elsewhere({ enabled: false });
q("#draft-return").click();
await wait(() => q('.routine-card[data-routine-id="rt-morning"] [role=switch]')?.checked === false, "the paused routine");
check(q("#routine-field-name").value === "Weekly tidy up" && !q("#routine-use-saved"), "warned about a change that saving keeps");
q("#routine-save-btn").click();
await wait(() => !q("#routine-editor-form") && !stored(), "the saved routine");
const after = await morning();
check(after.name === "Weekly tidy up" && after.prompt.includes("Private") && after.enabled === false, "saving turned a paused routine on");

// Skills. Each starting text keeps its own draft, and an installed one leaves nothing behind.
const steps = () => q("textarea", top());
const skillName = () => q('input[maxlength="64"]', top());
const market = page => wait(() => button("New skill", q("#main-content")), page);
location.hash = "#/market";
(await market("Market")).click();
type(skillName(), "compare-notes");
type(q('input[maxlength="360"]', top()), "Compare two notes");
type(steps(), "Read both notes. List what changed.");
escape();
await wait(() => bar().startsWith("Draft kept: Create a skill"), "Resume for a skill");
fit();
q("#draft-resume").click();
check(steps().value === "Read both notes. List what changed." && skillName().value === "compare-notes", "lost the skill");
await go("machines");
await back("Create a skill");
await wait(() => top() && steps()?.value.startsWith("Read both notes"), "the skill after another page");
let installed = 0;
answers["POST /api/market"] = ({ op }) => {
  if (op === "install") { installed++; return Response.json({}); }
  return Response.json({ token: "t", files: { "SKILL.md": "Read both notes." }, summary: { name: "compare-notes", key: "compare-notes",
    digest: "d", version: "", description: "Compare two notes", source: "Local file", link: "", omitted: 0 } });
};
press("Review skill");
(await wait(() => q('dialog[open] .studio-check input[type=checkbox]', top()?.parentNode), "the review")).click();
press("Install locally");
await wait(() => installed === 1 && !top() && !stored() && !bar(), "the installed skill");
(await market("Market")).click();
check(!steps().value && !skillName().value, "a blank skill opened with old text");
press("Cancel");
press("Import file", q("#main-content"));
type(steps(), "---\nname: tidy-notes\n---\nSort by date.");
q('dialog[open] [aria-label="Close"]').click();
await wait(() => bar().startsWith("Draft kept: Import SKILL.md"), "Resume for an import");
q("#draft-resume").click();
check(steps().value.endsWith("Sort by date."), "lost the imported text");
press("Cancel");
await wait(() => !top() && !stored() && !bar(), "a discarded import");

// A preset waits on Models, also when the page loads its models again.
await go("models?tab=library");
(await wait(() => button("New preset", q("#main-content")), "the model library")).click();
const preset = () => top()?.classList.contains("library-dialog") && top().querySelectorAll("input");
type(preset()[0], "Daily coding");
type(preset()[1], "demo/model-1");
choose(q("select", top()), "high");
choose(q('[aria-label="Add a model role"]', top()), "plan");
type(preset()[2], "vendor/large:high");
await go("machines");
await back("New OMP preset");
await wait(() => preset() && preset()[0].value === "Daily coding", "the preset");
check(preset()[1].value === "demo/model-1" && q("select", top()).value === "high", "lost a preset choice");
check(preset()[2].value === "vendor/large:high" && q(".library-role", top()).textContent.includes("(plan)"), "lost the planning model");
press("Close");
await wait(() => !top() && bar().startsWith("Draft kept: New OMP preset"), "Resume for a preset");
q("#draft-discard").click();
check(!stored() && !bar(), "a discarded preset");
await go("connections");

// A provider keeps its name, address and model. The key has to be entered again.
answers["GET /api/local/model-connections"] = () =>
  Response.json({ model_connections: [], vendor_profiles: [], connection_support: {}, vertex_adc_hint: true });
await go("models");
const add = () => wait(() => q("#models-add-provider-btn"), "Add provider");
(await add()).click();
q('[data-provider="openai_compat"]').click();
await wait(() => q("#wizard-provider-url"), "the provider form");
type(q("#wizard-provider-label"), "My server");
type(q("#wizard-provider-url"), "http://localhost:9000/v1");
type(q("#wizard-provider-model"), "local-1");
type(q("#wizard-provider-key"), secret);
press("Back");
q('[data-provider="openai_compat"]').click();
await wait(() => q("#wizard-provider-url")?.value === "http://localhost:9000/v1", "Back kept the address");
type(q("#wizard-provider-key"), secret);
q("#wizard-provider-apply-all").checked = true;
q("#wizard-provider-apply-all").dispatchEvent(new Event("change"));
await go("machines");
check(stored().includes("My server") && !stored().includes(secret.slice(0, 12)), "wrong provider text in sessionStorage");
await back("Add an account");
await wait(() => q("#wizard-provider-label")?.value === "My server", "the provider again");
check(q("#wizard-provider-model").value === "local-1" && !q("#wizard-provider-key").value &&
  top().textContent.includes("Enter the key again"), "wrong provider draft");
check(!calls.some(c => c.path === "/api/local/model-router/provider"), "a draft saved an account");
type(q("#wizard-provider-url"), "http://user:pw@localhost:9000/v1");
escape();
await wait(() => q("#draft-resume"), "Resume for a provider");
check(!stored().includes("user:pw"), "stored an address with a sign-in");
q("#draft-discard").click();
check(!stored(), "a discarded provider");

// What was typed for one account survives Back, a found key and a browser sign-in.
answers["GET /api/local/model-router"] = async (_, original) => {
  const report = await original();
  return Response.json({ ...report, provider_presets: { ...report.provider_presets, sign_in_preview: false }, env_keys: [
    { name: "GROQ_API_KEY", provider: "groq", provider_name: "Groq", in_use: false },
    { name: "OPENAI_API_KEY", provider: "openai_api", provider_name: "OpenAI", in_use: false }] });
};
answers["POST /api/local/model-router/provider"] = body => Response.json({ ok: true, id: "demo", label: body.label, model: body.model });
await go("connections");
await go("models");
const label = () => q("#wizard-provider-label")?.value;
const model = () => q("#wizard-provider-model")?.value;
const pickProvider = async id => (await wait(() => q('[data-provider="' + id + '"]'), "the account list")).click();
const useKey = async name => {
  (await wait(() => q('#models-found [aria-label="Use this key · ' + name + ' API key"]'), "the found key")).click();
  await wait(() => q("#wizard-provider-found-key"), "the form of the found key");
};
await useKey("Groq");
escape();
await wait(() => !top(), "a closed key form");
check(!bar() && !stored(), "an untouched key form left a draft");
await useKey("Groq");
type(q("#wizard-provider-label"), "My Groq");
type(q("#wizard-provider-model"), "demo/groq");
press("Back");
await pickProvider("openai_compat");
await wait(() => label(), "the form after Back");
check(q("#wizard-provider-service").value === "groq" && label() === "My Groq" && model() === "demo/groq" &&
  q("#wizard-provider-found-key").checked, "Back cleared the form of the found key");
press("Cancel");
await wait(() => !top() && !stored(), "a discarded key form");

// Saving a found key leaves the draft of another account alone.
(await add()).click();
await pickProvider("openrouter");
type(await wait(() => q("#wizard-provider-label"), "the OpenRouter form"), "My Router");
type(q("#wizard-provider-model"), "demo/coder");
escape();
await wait(() => bar().startsWith("Draft kept: Add an account"), "the OpenRouter draft");
await useKey("Groq");
type(q("#wizard-provider-model"), "demo/groq");
q("#wizard-provider-save-btn").click();
await wait(() => top().textContent.includes("Saved Groq"), "the saved key");
check(calls.at(-1).body?.provider === "groq" || calls.some(c => c.body?.api_key_env === "GROQ_API_KEY"), "saved the wrong key");
press("Done");
await wait(() => !top() && q("#draft-resume"), "Resume for the other account");
q("#draft-resume").click();
await wait(() => label() === "My Router" && model() === "demo/coder", "the OpenRouter form again");
press("Cancel");
await wait(() => !top() && !stored(), "a discarded OpenRouter form");

// A found key that was switched off stays off, and the service stays chosen.
await useKey("OpenAI");
q("#wizard-provider-found-key").click();
type(await wait(() => q("#wizard-provider-key"), "the key field"), secret);
escape();
await wait(() => bar().startsWith("Draft kept: OpenAI API key"), "the key draft: " + bar());
check(!stored().includes(secret.slice(0, 12)), "stored a key");
q("#draft-resume").click();
await wait(() => q("#wizard-provider-service"), "the OpenAI form again");
check(q("#wizard-provider-service").value === "openai_api" && !q("#wizard-provider-found-key").checked &&
  !q("#wizard-provider-url") && q("#wizard-provider-key").value === "" && top().textContent.includes("Enter the key again"),
  "lost the service or the choice of key");
press("Cancel");
await wait(() => !top() && !stored(), "a discarded OpenAI form");

// Cancelling the browser sign-in returns to a form that still has everything.
(await add()).click();
await pickProvider("deepseek");
type(await wait(() => q("#wizard-provider-label"), "the DeepSeek form"), "My DS");
press("Back");
await pickProvider("openrouter");
await wait(() => q("#wizard-provider-sign-in"), "the OpenRouter form");
type(q("#wizard-provider-label"), "My Router");
type(q("#wizard-provider-model"), "demo/coder");
q("#wizard-provider-sign-in").click();
await wait(() => top() && !q("#wizard-provider-label"), "the browser sign-in");
press("Cancel");
await wait(() => label() === "My Router" && model() === "demo/coder", "the form after a cancelled sign-in");
press("Back");
await pickProvider("deepseek");
await wait(() => label() === "My DS", "the DeepSeek form after a cancelled sign-in");
press("Back");
await pickProvider("openrouter");
await wait(() => label() === "My Router" && model() === "demo/coder", "the OpenRouter form after Back");
escape();
await wait(() => !top() && q("#draft-resume"), "Resume after a cancelled sign-in");
q("#draft-resume").click();
await wait(() => label() === "My Router" && model() === "demo/coder", "the resumed form");
press("Cancel");
await wait(() => !top() && !stored() && !bar(), "a discarded form");
delete answers["GET /api/local/model-router"];

// Google Vertex keeps the mode, project, model and effort, never the API key. Reading the sign-in state is the only request.
let slow = Promise.resolve();
answers["POST /api/agents/vertex"] = async body => {
  if (body.action === "levels") {
    await slow;
    return Response.json({ levels: ["low", "medium", "high", ...(body.model.includes("neon") ? ["xhigh"] : [])] });
  }
  check(body.action === "status", "a draft changed Google Vertex");
  return Response.json({ project: "example-project", location: "global", ready: true, key_saved: false, saved: [], configured: [] });
};
await go("models");
const effort = () => field("Reasoning");
const openVertexManage = async () => {
  (await wait(() => q('#models-other-accounts [data-account="google"] button[aria-label^="Manage "]'), "Google Vertex")).click();
  await wait(() => top() && q("#vertex-api-key", top()), "the Vertex API key form");
};
const vertex = async () => (await wait(() => top() && q("#vertex-project", top()), "the Vertex form")).value;

// Draft restore keeps the model and effort in API key mode, without storing or restoring the key or key file path.
await openVertexManage();
check(button("API key").getAttribute("aria-pressed") === "true" && !q("#vertex-project", top()), "API key mode should be default");
type(q("#vertex-api-key"), "demo-google-key-1");
type(q("#vertex-key-file"), "~/keys/draft-secret.key");
type(q("#vertex-model"), "gemini-4-carbon", new Event("change"));
await wait(() => [...effort().options].map(o => o.value).join() === ",low,medium,high", "Vertex key draft levels");
choose(effort(), "high");
await go("machines");
check(stored().includes("gemini-4-carbon") && !stored().includes("demo-google-key-1") &&
  !stored().includes("~/keys/draft-secret.key") &&
  !Object.entries(localStorage).flat().join("\n").includes("demo-google-key-1") &&
  !Object.entries(localStorage).flat().join("\n").includes("~/keys/draft-secret.key"), "Vertex draft stored the API key or path");
await back("Google Vertex AI");
await wait(() => top() && q("#vertex-api-key", top()), "the restored Vertex key form");
await wait(() => [...effort().options].map(o => o.value).join() === ",low,medium,high", "restored Vertex key levels");
check(q("#vertex-api-key").value === "" && q("#vertex-key-file").value === "" &&
  q("#vertex-model").value === "gemini-4-carbon" && effort().value === "high" &&
  button("API key").getAttribute("aria-pressed") === "true" &&
  !document.documentElement.textContent.includes("demo-google-key-1") &&
  !document.documentElement.textContent.includes("~/keys/draft-secret.key"), "Vertex key draft leaked or lost fields");
press("Done");
await wait(() => !top() && !stored() && !bar(), "a closed Vertex key form");

// Typing only an API key or key file path does not create a draft.
await openVertexManage();
type(q("#vertex-api-key"), "demo-google-key-1");
type(q("#vertex-key-file"), "~/keys/draft-secret.key");
await go("machines");
check(!stored() && !bar(), "a lone API key or key file path created a draft");
await go("models");

// Service account mode keeps mode, region and model, never the credentials file path or project override.
await openVertexManage();
press("Service account file");
await wait(() => top() && q("#vertex-credentials-file", top()), "the Vertex service account form");
type(q("#vertex-credentials-file"), "~/keys/draft-sa.json");
type(q("#vertex-sa-project"), "demo-sa-override");
type(q("#vertex-region"), "us-central1");
type(q("#vertex-model"), "gemini-4-carbon", new Event("change"));
await wait(() => [...effort().options].map(o => o.value).join() === ",low,medium,high", "Vertex service account draft levels");
await go("machines");
check(stored().includes("service_account") && stored().includes("us-central1") && stored().includes("gemini-4-carbon") &&
  !stored().includes("~/keys/draft-sa.json") && !stored().includes("demo-sa-override") &&
  !Object.entries(localStorage).flat().join("\n").includes("~/keys/draft-sa.json") &&
  !Object.entries(localStorage).flat().join("\n").includes("demo-sa-override"), "Vertex service account draft stored path or project");
await back("Google Vertex AI");
await wait(() => top() && q("#vertex-credentials-file", top()), "the restored Vertex service account form");
check(q("#vertex-credentials-file").value === "" && q("#vertex-sa-project").value === "" &&
  q("#vertex-region").value === "us-central1" && q("#vertex-model").value === "gemini-4-carbon" &&
  button("Service account file").getAttribute("aria-pressed") === "true" &&
  !document.documentElement.textContent.includes("~/keys/draft-sa.json") &&
  !document.documentElement.textContent.includes("demo-sa-override"), "Vertex service account draft leaked or lost fields");
press("Done");
await wait(() => !top() && !stored() && !bar(), "a closed Vertex service account form");

// Switching to the Google Cloud sign-in keeps the choice, project, region and model.
await openVertexManage();
press("Google sign-in (runs out from time to time)");
await vertex();
type(q("#vertex-project"), "example-lab");
type(q("#vertex-model"), "gemini-demo");
await go("machines");
await back("Google Vertex AI");
check(await vertex() === "example-lab" && q("#vertex-model").value === "gemini-demo" &&
  q("#vertex-region").value === "global" &&
  button("Google sign-in (runs out from time to time)").getAttribute("aria-pressed") === "true", "lost the Vertex settings");
press("Done");
await wait(() => !top() && !stored() && !bar(), "a closed Vertex form");

// The effort comes back too, with the list of the drafted model.
for (const [id, level, list] of [["gemini-4-carbon", "high", ",low,medium,high"], ["gemini-4-neon", "xhigh", ",low,medium,high,xhigh"]]) {
  await go("models");
  const options = () => effort() && [...effort().options].map(o => o.value).join();
  await openVertexManage();
  press("Google sign-in (runs out from time to time)");
  await vertex();
  type(q("#vertex-model"), id, new Event("change"));
  await wait(() => options() === list, "the levels of " + id);
  choose(effort(), level);
  let answer;
  slow = new Promise(resolve => { answer = resolve; });
  await go("machines");
  await back("Google Vertex AI");
  await vertex();
  check(effort().value === level, "lost the effort while the list loads");
  answer();
  await wait(() => options() === list, "the levels again");
  check(q("#vertex-model").value === id && effort().value === level, "wrong effort for " + id + ": " + effort().value);
  press("Done");
  await wait(() => !top() && !stored() && !bar(), "a closed Vertex form");
}

// Filters and searches wait for the person to come back.
await go("agents");
type(await wait(() => q('[aria-label="Search agents"]'), "Agents"), "zz");
await go("models");
await go("agents");
check((await wait(() => q('[aria-label="Search agents"]'), "Agents again")).value === "zz", "Agents forgot its search");
await wait(() => q("#main-content").textContent.includes("No matching agents."), "the filtered agents");
await go("models?tab=library");
type(await wait(() => q("#models-search"), "Models"), "local");
await go("connectors", "plugins");
type(await wait(() => q("#plugins-search-input"), "Connectors"), "Research");
// Model accounts belong to Models. Connector filters should include the saved app only.
check(![...document.querySelectorAll(".plugin-pages button, #plugins-filter option")].some(b => b.textContent.startsWith("Models")),
  "Connectors lists models, too");
const category = q("#plugins-filter");
category.value = "category:Browsers";
category.dispatchEvent(new Event("change"));
q('[data-plugin-page="saved"]').click();
await go("models?tab=library");
check((await wait(() => q("#models-search"), "the library")).value === "local", "Models forgot its search");
await go("connectors", "plugins");
const search = await wait(() => q("#plugins-search-input"), "Connectors again");
check(search.value === "Research" && q("#plugins-filter").value === "category:Browsers" &&
  q('[data-plugin-page="saved"][aria-selected="true"]'), "Connectors forgot its filters");
check(q('[data-your-plugin="' + ids[1] + '"]') && !q('[data-your-plugin="' + ids[0] + '"]'), "the filters lost the chosen account");
check(!bar() && !stored(), "a filter became a draft");
return "ok";
