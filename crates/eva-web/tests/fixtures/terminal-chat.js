// A conversation of `eva` in a folder, as eva-d reports it: open in a terminal, then closed.
(async () => {
  const issues = [];
  const until = async (check, what) => {
    for (let i = 0; i < 160; i += 1) {
      if (check()) return true;
      await new Promise((done) => setTimeout(done, 100));
    }
    issues.push("never happened: " + what);
    return false;
  };
  const text = (query) => document.querySelector(query)?.textContent || "";
  const page = () => text('[data-work-screen="session"]');
  let now = { kept_by: "terminal", open_in_terminal: true, resumable: false, native_tools: false };
  let said = false;
  const real = window.fetch;
  window.fetch = async (target, init) => {
    const answer = await real(target, init);
    const url = String(target?.url || target);
    if (!/work-sessions\/ws_int1(\?|$)/.test(url) || (init?.method || "GET") !== "GET") return answer;
    const body = await answer.json();
    Object.assign(body.session || body, now, { harness: "eva", preset: "lane:demo" });
    if (said && Array.isArray(body.events)) {
      const seq = (Number(body.events_last_seq) || Math.max(...body.events.map((e) => e.seq))) + 1;
      body.events.push({ seq, kind: "assistant_text", payload: { text: "Said in the terminal just now." }, created_at: "2026-01-02T03:04:05Z" });
      body.events_last_seq = seq;
    }
    return new Response(JSON.stringify(body), { status: answer.status, headers: { "content-type": "application/json" } });
  };
  window.location.hash = "#/work/s/ws_int1";
  await until(() => text(".work-status-pill").includes("In a terminal"), "the chat is shown as open in a terminal");
  await until(() => page().includes("This chat is open in a terminal. To write here, close it there first."), "the page says who has it");
  const box = document.getElementById("work-composer-input");
  if (!box?.disabled) issues.push("nobody writes here while a terminal has it");
  // The history of this example has an approval that a restart ended, and that stays.
  const around = document.querySelector('[data-work-screen="session"]').cloneNode(true);
  around.querySelectorAll('[data-work-timeline="true"], [hidden]').forEach((part) => part.remove());
  const broken = around.textContent.match(/Interrupted|See issue|Eva restarted|Messages only|handover to/);
  if (broken) issues.push("it is told as something broken: " + broken[0]);
  if (document.querySelector("[data-session-resume]")) issues.push("there is nothing to resume");
  said = true;
  await until(() => text('[data-work-timeline="true"]').includes("Said in the terminal just now."), "what is said there appears by itself");
  now = { ...now, status: "done", open_in_terminal: false };
  await until(() => text(".work-status-pill").includes("Done") && page().includes("This folder is not a project yet."), "the terminal was closed");
  if (!document.getElementById("work-composer-input").disabled) issues.push("without a project only the terminal goes on");
  now = { ...now, resumable: true, native_tools: true };
  await until(() => !document.getElementById("work-composer-input").disabled, "in a project the page can go on");
  if (page().includes("not a project yet")) issues.push("the note stays");
  now = { ...now, status: "interrupted", open_in_terminal: false };
  await until(() => text(".work-status-pill").includes("Interrupted"), "a cut-off terminal run stays interrupted");
  window.fetch = real;
  if (document.documentElement.scrollWidth > window.innerWidth) issues.push("the page is wider than the window");
  return issues;
})()
