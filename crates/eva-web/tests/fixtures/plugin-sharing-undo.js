// Use the seeded account and real loopback permission endpoint.
(async () => {
  const $ = sel => document.querySelector(sel);
  const wait = async (probe) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Timed out reviewing Chat tools");
  };
  const issues = [];
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const box = (col, tool) => $('[data-sharing-col="' + col + '"][value="' + tool + '"]');
  const bulk = (col, value) => {
    const picker = $('[data-sharing-bulk="' + col + '"]');
    picker.value = value;
    picker.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const tab = group => {
    const button = $('[data-agents="' + group + '"]');
    if (button.offsetWidth) button.click();
  };
  location.hash = "#/plugins";
  await wait(() => $('[data-plugin-id="github"]'));
  const row = $('[data-plugin-id="github"]');
  if (!row.open) row.querySelector("summary").click();
  const share = () => $('[data-plugin-id="github"] [data-plugin-sharing]');
  await wait(share);
  share().click();
  await wait(() => $("#plugin-sharing[open]"));
  const save = $("[data-sharing-apply]");
  const edit = "create_issue", read = "list_issues", original = "read_pr";
  check(save.disabled && box(0, original).checked && !box(0, edit).checked, "initial approvals");

  tab("vendor");
  box(4, edit).click();
  box(4, edit).click();
  check(!box(0, edit).checked && save.disabled, "undo left a new automatic edit approval");
  box(3, read).click();
  tab("main");
  bulk(1, "read");
  bulk(1, "none");
  check(box(0, read).checked && box(3, read).checked, "lost another agent's approval");
  check(box(0, original).checked, "lost an existing approval");
  tab("vendor");
  box(3, read).click();
  check(!box(0, read).checked && save.disabled, "last agent did not restore original choices");

  tab("main");
  box(0, read).click();
  bulk(2, "all");
  bulk(2, "none");
  check(box(0, read).checked && !box(0, edit).checked && !save.disabled, "bulk undo changed manual choices");
  box(1, read).click();
  tab("vendor");
  box(4, read).click();
  box(4, read).click();
  save.click();
  await wait(() => !$("#plugin-sharing"));
  const report = await (await fetch("/api/local/plugins")).json();
  const account = report.plugins.find(p => p.id === "github").accounts[0];
  check(account.allowed_tools.sort().join() === [read, original].join(), "unexpected saved approvals");
  check(account.omp_chat_tools.join() === read && !account.pi_chat_tools.length &&
    !account.codex_chat_tools.length && !account.claude_chat_tools.length, "wrong saved agents");
  return issues;
})();
