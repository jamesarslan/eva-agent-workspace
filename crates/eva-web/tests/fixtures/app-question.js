// The question before a step of an app: the app, what happens and the values that matter. Work builds the same card.
(async () => {
  const issues = [];
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const { buildApprovalCard } = await import("/ui/view-chat.js");
  const { appQuestion } = await import("/ui/app-question.js");
  const host = document.createElement("div");
  document.querySelector("#view-host").replaceChildren(host);
  const card = (app, more = {}) => ({ id: "q1", kind: "harness_tool", status: "pending", title: "old title", body: "old body",
    action_payload_json: JSON.stringify({ app, why: "It changes something in this app.", tool: "use_plugin_tool", ...more }) });
  const answers = [];
  const show = (one) => host.replaceChildren(buildApprovalCard(one, { inline: true, onConfirmDecide: (id, decision, note, choice, extra) => answers.push([id, decision, extra]) }));
  const buttons = () => [...host.querySelectorAll("[data-app-answer]")].map(b => b.textContent).join();
  const press = key => host.firstChild.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));

  const note = { name: "Demo shop", title: "Create note", tool: "create_note", always: true, more: 1,
    values: [["Text", "Bring milk <b>today</b> " + "and bread ".repeat(60)], ["Color", "blue"]], arguments: '{\n  "text": "Bring milk",\n  "internal_id": 7\n}' };
  show(card(note, { session_allow_key: "plugin:a1:create_note", session_allow_label: "Create note" }));
  check(buttons() === "Allow once,Allow for this session,Always allow this tool,Deny", "answers: " + buttons());
  check(host.querySelector("h3").textContent === "Create note" && host.querySelector(".app-question-head p").textContent === "Needs your OK · Demo shop", "the app and the step");
  check(host.querySelector("dd").textContent.includes("<b>today</b>") && !host.querySelector("dd b"), "a value was read as markup");
  check(!host.innerText.includes("internal_id") && host.querySelector("summary").textContent === "Details, 1 more", "raw JSON before Details");
  host.querySelector("summary").click();
  check(host.querySelector("pre").textContent.includes("internal_id") && host.querySelector("details code").textContent === "create_note", "Details without the exact call");
  check(host.scrollWidth <= host.clientWidth + 1 && document.documentElement.scrollWidth <= innerWidth + 1, "the card is too wide");
  if (innerWidth < 621) check([...host.querySelectorAll("[data-app-answer]")].every(b => b.getBoundingClientRect().height >= 44), "a small target");
  for (const button of host.querySelectorAll("[data-app-answer]")) button.click();
  check(JSON.stringify(answers) === JSON.stringify([["q1", "approve", null], ["q1", "approve", { allowSession: true }], ["q1", "approve", { always: true }], ["q1", "decline", null]]), "sent: " + JSON.stringify(answers));
  answers.length = 0;
  for (const key of ["a", "s", "d", "Escape"]) press(key);
  check(answers.map(a => a[1]).join() === "approve,approve,decline,decline" && answers[1][2].allowSession, "keys: " + JSON.stringify(answers));

  // The method list is server-owned. A session read is separate from changing
  // saved access, including when a hosted owner answers by keyboard.
  answers.length = 0;
  const reads = { ...note, title: "Get Conversation History", tool: "conversations_history", always: "",
    read_scope: "reads from Demo shop (channels, history, thread replies)" };
  show(card(reads, { why: "It only reads, but you have not allowed that yet.", session_allow_key: "scoped", session_allow_label: reads.read_scope }));
  check(buttons() === "Allow once,Allow reads in this chat,Deny", "read answers: " + buttons());
  check(host.innerText.includes(reads.read_scope) && host.innerText.includes("Reset") && !host.innerText.includes("delete"), "missing scope");
  check(host.scrollWidth <= host.clientWidth + 1, "read choice overflow");
  host.querySelector('[data-app-answer="reads"]').click();
  press("s");
  check(answers.length === 2 && answers.every(a => a[1] === "approve" && a[2]?.reads && a[2]?.allowSession && !a[2].always), "read decision");
  const { decideApproval } = await import("/ui/api.js");
  const original = window.fetch;
  try {
    let sent;
    window.fetch = async (url, opts) => { sent = JSON.parse(opts.body); return Response.json({ ok: true }); };
    await decideApproval("q1", "approve", "", null, answers[0][2]);
    check(sent.scope === "reads" && sent.decision === "approve" && Object.keys(sent).length === 2, "wrong read request");
  } finally { window.fetch = original; }
  show(card(reads));
  check(buttons() === "Allow once,Deny", "a label without a grant");
  const work = [];
  host.replaceChildren(appQuestion(reads, { id: "w2", cls: "work-approval-card", kind: "plugin_reads", answer: pick => work.push(pick) }));
  check(buttons() === "Allow once,Allow reads in this session,Deny" && host.innerText.includes(reads.read_scope), "work reads");
  press("s");
  check(work.join() === "reads", "work read choice");

  // Deleting, sending and paying are asked about each time.
  answers.length = 0;
  show(card({ ...note, title: "Delete note", tool: "delete_note", always: false, more: 0 }));
  check(buttons() === "Allow once,Deny", "a yes that lasts for deleting: " + buttons());
  press("s");
  check(!answers.length, "the key for the session worked without its button");

  // A step of Eva's own tools keeps its card.
  show({ id: "q2", kind: "harness_tool", status: "pending", title: "Run a command", body: "ls", action_payload_json: JSON.stringify({ tool: "run_command" }) });
  check(!host.querySelector("[data-app-answer]") && host.querySelector("[data-approval-id=q2]"), "an own step got the card of an app");
  const yes = () => host.querySelector(".approval-card-actions button").textContent;
  check(yes() === "Allow once", "the yes to one step: " + yes());
  // A change that lasts says so on its button.
  show({ id: "q3", kind: "harness_tool", status: "pending", title: "Start new chats with Demo Coder?", body: "",
    action_payload_json: JSON.stringify({ tool: "default_model", yes: "Make it the default" }) });
  check(yes() === "Make it the default", "the yes to a lasting change: " + yes());

  const heard = [];
  host.replaceChildren(appQuestion({ ...note, always: false }, { id: "w1", cls: "work-approval-card", why: "", busy: true, answer: pick => heard.push(pick) }));
  host.firstChild.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true, cancelable: true }));
  check([...host.querySelectorAll("[data-app-answer]")].every(b => b.disabled) && !heard.length, "a second answer while one is on its way");
  return issues;
})()
