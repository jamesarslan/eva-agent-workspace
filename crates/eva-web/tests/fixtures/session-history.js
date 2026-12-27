(async () => {
  const { renderSessions } = await import("/ui/view-sessions.js");
  const host = document.querySelector(".sessions-view").parentElement;
  const $ = sel => host.querySelector(sel);
  const check = (v, why) => { if (!v) throw Error(why); };
  // Match every saved example with the transcript served by the live preview.
  const saved = await (await fetch("/api/local/sessions")).json();
  const topics = { "claude-code": "retry", "codex-cli": "migration", "agy/agy-default": "README" };
  check(saved.sessions.length === Object.keys(topics).length, "preview examples");
  for (const row of saved.sessions) {
    const url = "/api/local/sessions/" + encodeURIComponent(row.id) + "?folder=" + encodeURIComponent(saved.folder);
    const detail = await (await fetch(url)).json();
    check(row.id === detail.id && row.title === detail.title && row.tool === detail.tool &&
      row.turns === detail.total_turns && row.turns === detail.turns.length && row.turns > 0 &&
      detail.turns[0].text.includes(topics[row.tool]) && detail.turns.at(-1).timestamp === row.updated,
      "wrong saved transcript for " + row.tool);
  }
  const key = (node, value) => node.dispatchEvent(new KeyboardEvent("keydown", {
    key: value, bubbles: true, cancelable: true,
  }));
  const type = (node, value) => {
    node.value = value;
    node.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const folder = "/sample/" + "component".repeat(12);
  const sessions = [
    { id: "first", title: "Check calendar", harness: "omp", turns: 40 },
    { id: "second", title: "Check calendar", harness: "codex-cli", turns: 12 },
    { id: "third", title: "Long task " + "x".repeat(100), harness: "omp", ended: true },
  ];
  const narrow = innerWidth < 760;
  const writes = [], reads = [];
  let refresh = 0, loaded = "";
  const paint = () => renderSessions(host, props);
  // This part is about the list of one folder.
  [...host.querySelectorAll(".session-reach button")].find(b => b.textContent === "This folder").click();
  const props = {
    data: { folder, sessions }, folderQuery: folder,
    onFolderChange: value => { props.folderQuery = value; },
    onFolderSubmit: value => { loaded = value; },
    onRefresh: () => { refresh++; },
    onSelectSession: id => {
      reads.push(id);
      props.selectedId = id;
      props.detailData = { id, folder, title: "Check calendar", total_turns: 12,
        turns: [{ speaker: "user", text: "Check tomorrow." }, { speaker: "worker", text: "No events scheduled." }] };
      paint();
    },
    onEndSession: (...args) => writes.push(["end", ...args]),
    onResumeSession: (...args) => writes.push(["resume", ...args]),
  };
  paint();
  const rows = () => [...host.querySelectorAll(".session-row")];
  const fits = () => {
    for (const n of [document.documentElement, $(".sessions-view"), ...rows(), $(".session-detail")]) {
      if (n?.clientWidth) check(n.scrollWidth <= n.clientWidth + 1, "overflow in " + n.className);
    }
  };
  const visible = $(".sessions-list").cloneNode(true);
  visible.querySelectorAll(".sr-only").forEach(n => n.remove());
  check(!$(".session-detail") && !visible.textContent.includes(folder) &&
    !visible.textContent.includes("Active") && visible.textContent.includes("Ended"),
    "unselected history suggests live processes or repeats paths");
  check(rows()[1].innerText.includes("second"), "duplicate titles not distinguished");
  fits();
  rows()[0].focus();
  key(rows()[0], "End");
  check(document.activeElement === rows()[2], "End navigation");
  key(rows()[2], "ArrowUp");
  check(document.activeElement === rows()[1] && !reads.length && !writes.length, "focus opened a transcript");
  type($("#sessions-search"), "codex");
  check(rows()[0].parentElement.hidden && !rows()[1].parentElement.hidden &&
    $(".sessions-count").textContent === "1 of 3" && !reads.length, "agent search");
  rows()[1].click();
  check(reads.join() === "second" && !writes.length, "wrong transcript or unsolicited action");
  check($(".session-turns-heading").textContent === "Latest 2 of 12 turns" &&
    $(".session-turns-list").textContent.includes("No events scheduled."), "turns shown for another session");
  check(document.activeElement === $(".session-detail-title"), "missing keyboard target");
  if (narrow) check(!$(".sessions-list").getClientRects().length, "mobile still shows the entire list");
  fits();
  $('[data-session-action="resume"]').click();
  check(JSON.stringify(writes) === JSON.stringify([["resume", "second", folder]]), "resume scope");
  props.resumeResultById = { second: { id: "second", folder, command: "codex resume second" } };
  paint();
  check($(".session-resume-box")?.textContent.includes("codex resume second"), "missing resume command");
  props.actionError = "Resume unavailable";
  paint();
  check(!$(".session-resume-box"), "a failed request kept the old command");
  props.actionError = "";
  paint();
  $(".session-identity").open = true;
  fits();
  props.resumeResultById.second.folder = "/another";
  paint();
  check(!$(".session-resume-box") && $(".session-identity").open, "wrong folder command or identity collapsed");
  props.detailData.folder = "/another";
  paint();
  check(!$(".session-turn") && !$("[data-session-action]"), "transcript or actions from a different folder");
  key($(".session-detail-title"), "Escape");
  check(document.activeElement === rows()[1] && $("#sessions-search").value === "codex", "return to filtered history");
  type($("#sessions-search"), "first");
  check(rows()[1].parentElement.hidden && !rows()[0].parentElement.hidden, "search by id");
  $(".sessions-folder-form").requestSubmit();
  check(refresh === 1 && !loaded, "refresh overrode the selected folder");
  type($("#sessions-folder-input"), "/other");
  $(".sessions-folder-form").requestSubmit();
  check(refresh === 1 && loaded === "/other", "load omitted the requested folder");
  check(writes.length === 1 && reads.length === 1, "unexpected access");
  return "ok";
})()
