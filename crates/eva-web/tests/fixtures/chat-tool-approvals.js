// The preview supplies the live approval and confirms resets. Show one extra
// tool in the list to check that resetting it keeps the real grant intact.
(async () => {
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
  };
  const original = window.fetch;
  const api = "/api/dots/eva/session-allows";
  const saved = async () => (await (await original(api + "?thread_id=th-main")).json()).allows;
  const requests = [];
  let extra = true, onceOnly = false;
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href);
    check(target.origin === location.origin, "external contact");
    if (onceOnly && target.pathname.endsWith("/decide")) {
      check(JSON.parse(opts.body).allow_session, "missing request for repeat access");
      return original(url, { ...opts, body: JSON.stringify({ decision: "approve" }) });
    }
    if (target.pathname !== api || target.searchParams.get("thread_id") !== "th-main") return original(url, opts);
    if (opts.method === "DELETE") {
      requests.push(target.searchParams.get("allow_key"));
      if (requests.length === 1) return Response.json({}, { status: 405 });
      extra = false;
    }
    const response = await original(url, opts);
    if (!extra) return response;
    const report = await response.json();
    if (report.allows.length) report.allows.push({ allow_key: "tool:edit_file", label: "file edits" });
    return Response.json(report);
  };
  try {
    location.hash = "#/";
    const allow = '[data-action="approve-session"]';
    const request = async () => {
      await wait(() => $("#chat-input") && $("#chat-send-btn:enabled"), "composer");
      $("#chat-input").value = "Run check that needs approval and wait";
      $("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
      $("#chat-send-btn").click();
      await wait(() => $(allow), "approval card");
    };
    // The composer can start a new chat before the seeded threads load.
    // The move and approval checks below both address th-main.
    await wait(() => $('.chat-thread-item[aria-current="true"][data-title="General"]'), "seeded General conversation");
    await request();
    check($(".chat-allow-note")?.innerText.includes("cargo commands"), "missing scope");
    const path = "/api/dots/eva/threads/th-main";
    const move = await original(path, { method: "PATCH", body: JSON.stringify({ project_id: "p_notes" }) });
    check(move.status === 409, "pending approval moved to another project");
    $(allow).click();
    const review = () => $("#chat-session-allows-review");
    const count = () => $("#chat-session-allows-reset")?.dataset.sessionAllowCount;
    await wait(() => $("#chat-send-btn") && count() === "2", "saved approvals");
    for (const remaining of ["2", "1"]) {
      review().click();
      const dialog = $("#chat-allow-review[open]");
      check(dialog && dialog.scrollWidth <= dialog.clientWidth + 1, "review overflow");
      const reset = dialog.querySelector('[aria-label="Ask again for file edits"]');
      check(reset && dialog.innerText.includes("cargo commands"), "missing tools");
      reset.click();
      await wait(() => !$("#chat-allow-review") && count() === remaining && !review().disabled, "reset scope");
      check(!!$(".chat-send-issue") === (remaining === "2"), "unconfirmed reset status");
    }
    check(requests.join() === "tool:edit_file,tool:edit_file", "wrong key or reset all");
    check((await saved())[0]?.allow_key === "cmd:cargo", "lost unrelated approval");
    const picker = $("#chat-composer-project");
    picker.value = "p_notes";
    picker.dispatchEvent(new Event("change", { bubbles: true }));
    await wait(() => !review() && $("#chat-composer-project")?.value === "p_notes", "move did not clear approval");
    check(!(await saved()).length, "stale approval after move");
    // A host can approve one request without granting repeat access.
    onceOnly = true;
    await request();
    $(allow).click();
    await wait(() => $("#chat-send-btn") && !$(allow), "single approval");
    const outcomes = document.querySelectorAll(".approval-card.is-inline .approval-card-outcome");
    check(!review() && outcomes[outcomes.length - 1]?.innerText === "You approved this", "unconfirmed grant displayed");
    return "ok";
  } finally { window.fetch = original; }
})();
