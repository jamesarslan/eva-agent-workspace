const launch = await browserFetch(workPath, {
  method: "POST", headers: { "Content-Type": "application/json" },
  body: JSON.stringify({ project_id: "p_notes", harness: "omp", preset: "fast", trust_mode: "strict", model_connection: "" }),
});
const id = (await launch.json()).session.id;
const target = "openrouter/demo/new:free";
const levels = { efforts:["low", "medium", "high"], default_effort:"medium" };
const kept = (model, name) => menuKit.row(model, name, { engine:"omp", model, work:{ harness:"omp", preset:model, model_connection:"", model:"" } }, levels);
const omp = (id, name, models) => menuKit.account("omp:" + id, name + " in OMP", ["omp", "OMP"], models);
const native = menuKit.row("desk", "Desk Demo", { engine:"harness", model:"lane:desk", work:{ harness:"eva", preset:"lane:desk", model_connection:"", model:"" } });
const menu = { accounts: [menuKit.account("local", "This computer", ["harness", "Eva Native"], [native]),
  omp("openai", "OpenAI", [kept("openai/gpt-5", "GPT-5")]), omp("google", "Google", [kept("google/gemini-2.5-flash", "Gemini 2.5 Flash")]),
  omp("openrouter", "OpenRouter", [kept(target, "Demo New")])] };
const mocked = window.fetch;
window.fetch = async (input, options) => menuKit.answer(menu, new URL(input, location.href), options) || mocked(input, options);
location.hash = "#/work/s/" + id;
const button = "work-session-model";
await ready("#" + button);
const draft = query("#work-composer-input");
draft.value = "Keep this unsent draft";
draft.dispatchEvent(new Event("input", { bubbles: true }));
const confirm = 'dialog[data-work-dialog="switch"][open]';
const session = async () => (await (await browserFetch(workPath + "/" + id)).json()).session;
await menuKit.open(button);
expect(!menuKit.find(button, "Desk Demo"), "another agent was offered inside a session of OMP");
const ticked = () => menuKit.rows(button).filter(row => row.getAttribute("aria-selected") === "true");
await menuKit.until(() => ticked().length === 1, "the model that OMP uses has no tick");
const [now] = ticked();
await menuKit.level(button, menuKit.name(now), "High", now.dataset.account);
(await ready(confirm + " .primary")).click();
await waitForState(() => menuKit.shown(button).endsWith("High"), "level switch");
const updated = await session();
expect(updated.preset === "fast" && updated.model_effort === "high", "lost preset or level");
expect(draft.value === "Keep this unsent draft" && !creates.length && !chatSends, "level change sent or cleared the draft");
await menuKit.open(button);
const search = query("#" + button + "-search");
const type = text => { search.value = text; search.dispatchEvent(new Event("input", { bubbles: true })); };
type("deep");
expect(menuKit.rows(button)[0]?.dataset.model === "openai/gpt-5", "preset name should find its primary model");
type("openrouter demo");
expect(menuKit.rows(button).map(row => row.dataset.model).join() === target, "the search lost the OpenRouter path");
const key = key => search.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
search.focus();
key("ArrowDown");
expect(document.activeElement === search, "arrow navigation stole search focus");
key("Enter");
await ready(confirm);
expect(query(confirm).textContent.includes(target), "review missing model ID");
query(confirm + " .quiet").click();
expect(draft.value === "Keep this unsent draft" && !creates.length && !chatSends, "cancel sent or cleared the draft");
await menuKit.pick(button, "Demo New");
(await ready(confirm + " .primary")).click();
await waitForState(() => query(".work-session-agent").title === target, "model switch");
const switched = await session();
expect(switched.preset === "fast" && switched.model_override === target && switched.trust_mode === "strict", "lost preset or trust");
expect(draft.value === "Keep this unsent draft" && !creates.length && !chatSends, "switch sent or cleared the draft");
await menuKit.pick(button, "New session…");
await ready("#work-launch-prompt");
expect(query("#work-launch-prompt").value === draft.value && query("#work-launch-project").value === "p_notes",
  "new session review lost project or draft");
expect(!creates.length && !chatSends, "review unexpectedly started a session");
