// The question about a folder that brings programs: the same card in Chat and in Work.
(async () => {
  const issues = [];
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const { buildApprovalCard } = await import("/ui/view-chat.js");
  const { folderQuestion } = await import("/ui/folder-question.js");
  const host = document.createElement("div");
  document.querySelector("#view-host").replaceChildren(host);
  const rows = Array.from({ length: 8 }, (_, n) => ".claude/settings.json: hook " + n + " <b>node</b> " + "scripts/".repeat(30));
  const trust = { folder: "/home/user/" + "demo-repo/".repeat(20), brings: "This folder brings 8 hooks.", rows,
    yes: "Yes, they may run", yes_means: "They run without another question, until one of them changes.", no: "Work without them", no_means: "The agent starts without them, also next time, until one of them changes.",
    later: "Not now", later_means: "Eva works without them this time, and asks again in your next conversation here." };
  const answers = [];
  host.replaceChildren(buildApprovalCard({ id: "f1", kind: "harness_tool", status: "pending", title: "Do you trust this folder?", body: "",
    action_payload_json: JSON.stringify({ tool: "trust_folder", yes: trust.yes, trust }) },
    { inline: true, onConfirmDecide: (id, decision) => answers.push(decision) }));
  const buttons = () => [...host.querySelectorAll("[data-approval-action]")];
  check(buttons().map((b) => b.textContent).join() === "Yes, they may run,Work without them,Not now", "answers: " + buttons().map((b) => b.textContent));
  check(host.querySelector("h3").textContent === "Do you trust this folder?" && host.innerText.includes(trust.folder), "the question and the folder");
  for (const button of buttons()) check(document.getElementById(button.getAttribute("aria-describedby"))?.innerText, "an answer without its meaning");
  check(!host.querySelector("li b") && host.querySelectorAll("li").length === 8 && host.querySelector("summary").textContent === "2 more", "the list of programs");
  check(host.scrollWidth <= host.clientWidth + 1 && document.documentElement.scrollWidth <= innerWidth + 1, "the card is too wide");
  if (innerWidth < 621) check(buttons().every((b) => b.getBoundingClientRect().height >= 44), "a small target");
  for (const button of buttons()) button.click();
  const press = (key) => host.firstChild.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  // Leaving is no answer, and a letter is not one either.
  for (const key of ["a", "d", "Enter", "Escape"]) press(key);
  check(answers.join() === "approve,decline,later,later", "sent: " + answers);

  const heard = [];
  host.replaceChildren(folderQuestion({ ...trust, rows: [] }, { id: "w1", cls: "work-approval-card", busy: true, answer: (pick) => heard.push(pick) }));
  press("Escape");
  check(buttons().every((b) => b.disabled) && !heard.length, "a second answer while one is on its way");

  // Above the message that waits stands what lets it go on, also while OMP did not start yet.
  const { waitingMessages, waitingWord } = await import("/ui/work-session.js");
  check(waitingWord({ held: true, goes_on: true }) === "Queued" && waitingWord({ held: true }) === "On hold", "the word beside a message");
  host.replaceChildren(...waitingMessages([{ id: "q1", mode: "queue", message: "hello", held: true, goes_on: true }], { folder: true, onSend() {}, onRemove() {} }));
  check(host.innerText.includes("Your message goes on after your answer about the folder.") && host.innerText.includes("hello"), "what waits: " + host.innerText);
  check(!host.querySelector("[data-queue-send]") && !host.innerText.includes("On hold"), "it goes on by itself: " + host.innerText);
  host.replaceChildren(...waitingMessages([{ id: "q1", mode: "queue", message: "hello", held: true }], { folder: true, onSend() {}, onRemove() {} }));
  check(!host.innerText.includes("after your answer") && host.querySelector("[data-queue-send]"), "a message from before waits for the person: " + host.innerText);
  return issues;
})()
