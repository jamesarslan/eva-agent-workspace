(async () => {
  // The page started with model and project checks that do not answer yet.
  const q = (s) => document.querySelector(s);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const wait = async (fn, label) => {
    const end = Date.now() + 8000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label + "\n" + (q(".chat-view")?.innerText || "").slice(0, 600));
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const rows = () => q("#one-list")?.querySelectorAll(".chat-thread-row").length || 0;
  const groups = () => q("#one-list")?.querySelectorAll(".proj-group").length || 0;
  const projectsFold = () => q('#one-list .hub-line[data-key="fold listProjects"]');
  await wait(() => rows() > 0, "chats without waiting");
  q('#one-list .chat-thread-row[data-chat-title="Morning check-in"] .chat-thread-item').click();
  await wait(() => q(".chat-thread .chat-msg"), "messages without waiting");
  const chats = rows();
  check(!projectsFold() && groups() === 0, "the projects are still being checked");

  // Start another chat before the checks end. Their results still belong in the sidebar.
  q("#nav-new").click();
  await wait(() => !q(".chat-thread .chat-msg"), "new chat");
  const input = q("#chat-input");
  input.focus();
  input.value = "Keep typing";
  input.dispatchEvent(new Event("input", { bubbles: true }));
  window.endSlowChecks();
  await wait(() => projectsFold(), "projects arrive");
  const focusStayed = document.activeElement === q("#chat-input");
  projectsFold().click();
  await wait(() => groups() > 0 && q("#side-add-project"), "project groups open");
  check(rows() >= chats, "every chat is still listed");
  check(q("#chat-input").value === "Keep typing" && focusStayed, "the draft and the cursor stay");
  return "ok";
})()
