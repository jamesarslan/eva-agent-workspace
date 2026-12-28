// A running session of Eva Native. Notes is connected, but nobody may use it.
const apps = [{ id: "acc-notes", label: "Notes", usable: false, why: "Nobody may use it yet", fix: "allow" },
  { id: "acc-mail", label: "Demo Mail", usable: false, why: "Switched off for everyone", fix: "turn_on" }];
let native = true, works = false;
const session = "/api/local/work-sessions/ws_demo1", plugins = "/api/local/plugins/";
const refused = { kind: "key_refused", text: "Demo Search refused the key. Change the key in Plugins, under Demo Search.",
  data: { account: "acc-search", app: "Demo Search", said: "Demo Search refused the key." } };
let details = 0;
answers["GET " + session + "/steps/t1"] = () => {
  details++;
  return { input: "demo lookup", output: "missing_scope <b>read</b>" };
};
answers["GET " + session] = async (_, original) => {
  const detail = await original(), last = Math.max(...detail.events.map(e => e.seq));
  const event = (n, kind, payload) => ({ session_id: "ws_demo1", seq: last + n, kind, payload, created_at: new Date().toISOString() });
  return { ...detail, session: { ...detail.session, harness: native ? "eva" : "omp", native_tools: native, status: "idle" }, events: [...detail.events,
    event(1, "user_message", { message: "Search for tides" }),
    event(2, "tool_start", { tool_call_id: "t1", tool_name: "use_plugin_tool" }),
    event(3, "tool_end", { tool_call_id: "t1", tool_name: "use_plugin_tool", ms: 212, is_error: true, summary: "Demo Search refused the key" }),
    event(4, "assistant_text", { text: "Demo Search refused the key." }), event(5, "card", refused), event(6, "turn_end", { status: "completed" }), ...goal(event, 6)] };
};
// A goal goes on beside two questions. Both are answered late, while another command fails.
const goal = (event, from) => [["user_message", { message: "Reach the goal" }], ...["one", "two"].flatMap(name => [
  ["tool_start", { tool_call_id: name, tool_name: "run_command" }],
  ["approval_request", { request_id: "ask-" + name, tool_name: "run_command", command: "touch ../" + name, summary: "Running touch ../" + name }],
  ["tool_end", { tool_call_id: name, tool_name: "run_command", is_error: true, summary: `Skipped running touch ../${name}: nobody answered (the question stays open)` }]]),
["tool_start", { tool_call_id: "three", tool_name: "run_command" }],
["status", { state: "approval_decided", request_id: "ask-one", tool_name: "run_command", decision: "deny" }],
["status", { state: "approval_decided", request_id: "ask-two", tool_name: "run_command", decision: "allow" }],
["tool_end", { tool_call_id: "three", tool_name: "run_command", is_error: true, summary: "Command failed: make test" }],
["turn_end", { status: "completed" }]].map(([kind, payload], at) => event(from + 1 + at, kind, payload));
answers["GET " + session + "/apps"] = () => ({ apps: { agent: { id: "eva", name: "Eva" }, can_add: true, reads_only: false, apps } });
answers["POST " + plugins + "acc-notes/give"] = () => { apps[0] = { ...apps[0], usable: true, why: "", fix: "" };
  // Two accounts of one app.
  apps.push(...["acc-search", "acc-search-2"].map(id => ({ ...apps[0], id, label: "Demo Search" }))); return { ok: true }; };
answers["GET " + plugins + "acc-search/key"] = () => ({ label: "Demo Search", signed_in: false, docs_url: "",
  fields: [{ slot: "api_key", label: "API key", required: true, help: "" }] });
answers["POST " + plugins + "acc-search/key"] = () => works ? { ok: true, label: "Demo Search" } : { ok: false, label: "Demo Search", problem: "Demo Search refused the key." };

location.hash = "#/work/s/ws_demo1";
const line = () => q("[data-session-apps=ws_demo1]");
await wait(() => line()?.querySelector("[data-apps-now]"), "the apps");
check(q("[data-apps-now]").textContent === "None yet", "no app yet");
check(q("[data-app-off=acc-notes]").textContent.startsWith("Notes: nobody may use it yet."), "the reason");
press("Allow for Eva", line());
await wait(() => q("[data-apps-now]").textContent === "Notes, Demo Search", "allowed, and an app with two accounts named once");
check(calls.some(c => c.path.endsWith("acc-notes/give") && JSON.parse(c.raw).agent === "eva") && !q("[data-app-off=acc-notes]"), "one press");

// Read access alone is not permission to post. Opening and cancelling must not write.
const slack = { id: "acc-slack", label: "Team", usable: true, slack_read_only: true };
apps.push(slack);
window.dispatchEvent(new Event("eva:apps-changed"));
const path = plugins + "accounts/acc-slack";
const writes = () => calls.filter(c => c.path === path);
answers["PUT " + path] = () => { slack.slack_read_only = false; return {}; };
await wait(() => line().textContent.includes("Slack access"), "Slack action");
press("Slack access", line());
const slackBox = () => q('dialog[open][aria-label="Slack access"]');
check(slackBox().textContent.includes("chat:write"), "Slack installation help");
press("Cancel", slackBox());
check(!writes().length, "no changes on cancel");
press("Slack access", line());
press("Enable Slack writes", slackBox());
await wait(() => line().textContent.includes("Write tools enabled"), "Slack setting refreshed");
check(writes().length === 1 && writes()[0].raw === '{"read_only":false}', "only the Slack setting changed");
check(location.hash.includes("ws_demo1"), "the session stays open");

// The connect box opens in a window over the session, and the page stays where it is.
press("Add an app", line());
const sheet = await wait(() => q("dialog[open]"), "the window");
check(q("textarea", sheet) === document.activeElement && location.hash === "#/work/s/ws_demo1", "over the session");
press("Close", sheet);
await wait(() => !q("dialog[open]"), "closed");

// A refused key: the step says it in words, and the card changes the key where the person is.
const card = await wait(() => q("[data-key-card=acc-search]"), "the card");
check(![...document.querySelectorAll(".work-tool-failed")].some(f => f.parentElement.textContent.includes("refused the key")), "the step still says Failed");
press("Change the key", card);
const box = await wait(() => q("[data-new-key=api_key]"), "the field");
check(box.type === "password" && document.activeElement === box, "the field for the key");
type(box, "first-demo-key");
press("Save", card);
await wait(() => q(".studio-note", card)?.textContent.includes("refused the key") && !button("Save", card).disabled, "refused again");
works = true;
press("Save", card);
await wait(() => card.textContent.includes("The new key is saved. Send your request again to use it."), "saved");
check(JSON.parse(calls.filter(c => c.path.endsWith("acc-search/key")).at(-1).raw).secrets.api_key === "first-demo-key", "what is sent");
fit(card);
fit(line());

// A step whose question stays open did not fail, and a late answer stands beside that step.
const steps = ["one", "two", "three"].map(id => q(`[data-tool-call-id=${id}]`)), told = steps.map(step => step.textContent.replace(/\s+/g, " "));
check(told[0].startsWith("Skipped running touch ../one") && told[0].includes("You said no") && !told[0].includes("nobody answered"), "the late no: " + told[0]);
check(told[1].includes("Asked you and went on") && told[1].includes("You allowed this") && !told[1].includes("Failed"), "the late yes: " + told[1]);
check(told[2].includes("Failed") && !told[2].includes("You "), "the command that failed: " + told[2]);

const step = q("[data-tool-call-id=t1]");
check(step && step.textContent.includes("212 ms") && !details, "time without a request");
step.closest("details:not(.work-tool)")?.setAttribute("open", "");
step.open = true;
await wait(() => step.textContent.includes("missing_scope"), "step details");
check(details === 1 && step.textContent.includes("demo lookup") && !step.querySelector(".work-step-evidence b"), "plain text from the saved step");

// Another program has its own tools: no such line.
location.hash = "#/settings";
await wait(() => q("#settings-guide-open"), "Settings");
native = false;
location.hash = "#/work/s/ws_demo1";
await wait(() => q("[data-key-card=acc-search]") && document.body.textContent.includes("About this session"), "the other session");
check(!line(), "another program shows no apps of Eva");
