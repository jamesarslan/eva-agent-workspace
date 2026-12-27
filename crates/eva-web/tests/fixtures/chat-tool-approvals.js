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
    if (target.pathname.endsWith("/decide")) {
      const sent = JSON.parse(opts.body);
      check(sent.decision === "approve" && sent.allow_session === true && Object.keys(sent).length === 2, "unexpected request for repeat access");
      if (onceOnly) return original(url, { ...opts, body: JSON.stringify({ decision: "approve" }) });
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
    if (report.allows.length) report.allows.push({ allow_key: "plugin:demo:list_items", label: "Demo: List items" });
    return Response.json(report);
  };
  try {
    location.hash = "#/";
    const allow = '[data-action="approve-session"]';
    const request = async () => {
      await wait(() => $("#chat-input") && $("#chat-send-btn:enabled"), "composer");
      $("#chat-input").value = "Open Calculator and wait for approval";
      $("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
      $("#chat-send-btn").click();
      await wait(() => $(allow), "approval card");
    };
    // The composer can start a new chat before the seeded threads load.
    // The move and approval checks below both address th-main.
    await wait(() => $('#one-list [data-chat-title="General"] .chat-thread-item[aria-current="true"]'), "seeded General conversation");
    await request();
    const note = $(".chat-allow-note")?.innerText || "";
    check(note.includes("opening Calculator") && note.includes("in this chat") && note.includes("mode"), "missing truthful scope: " + note);
    check(!$(".approval-card.is-inline")?.innerText.includes("scoped:"), "leaked persisted grant ID in approval card");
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
      const reset = dialog.querySelector('[aria-label="Ask again for Demo: List items"]');
      check(reset && dialog.innerText.includes("opening Calculator") && !dialog.innerText.includes("scoped:"), "missing tools or leaked grant ID");
      reset.click();
      await wait(() => !$("#chat-allow-review") && count() === remaining && !review().disabled, "reset scope");
      check(!!$(".chat-send-issue") === (remaining === "2"), "unconfirmed reset status");
    }
    check(requests.join() === "plugin:demo:list_items,plugin:demo:list_items", "wrong key or reset all");
    const kept = (await saved())[0];
    check(kept?.allow_key?.startsWith("scoped:") && kept?.label === "opening Calculator", "lost scoped approval");
    await boxKit.pick("chat-composer-project", "p_notes");
    await wait(() => !review() && boxKit.value("chat-composer-project") === "p_notes", "move did not clear approval");
    check(!(await saved()).length, "stale approval after move");
    // A host can approve one request without granting repeat access.
    onceOnly = true;
    await request();
    $(allow).click();
    await wait(() => $("#chat-send-btn") && !$(allow), "single approval");
    check(!review() && !$(".approval-card.is-inline"), "an answered card stayed, or an unconfirmed grant is shown");
    return "ok";
  } finally { window.fetch = original; }
})();
