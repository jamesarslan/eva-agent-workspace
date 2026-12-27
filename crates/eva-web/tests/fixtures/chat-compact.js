// Use the visible controls, to find layout loss, lists off the screen, or a button that the phone bar covers.
(async () => {
  const q = sel => document.querySelector(sel);
  const check = (v, msg) => { if (!v) throw new Error(msg); };
  const wait = async (test, why) => {
    const until = performance.now() + 4000;
    while (!test()) {
      if (performance.now() > until) throw new Error(why);
      await new Promise(resolve => setTimeout(resolve, 16));
    }
  };
  const seed = await fetch("/api/preview/shared-model", { method:"POST", body:"{}" }).then(r => r.json());
  const account = seed.model_connections[0].id;
  const real = window.fetch;
  const writes = [];
  window.fetch = async (target, options = {}) => {
    // The menu may read the lists of the accounts again when it opens. Nothing else is sent.
    const lists = String(target).includes("/api/local/model-menu");
    if (!lists && (options.method || target.method || "GET") !== "GET") {
      writes.push((options.method || target.method) + " " + (target.url || target));
      return Response.json({}, { status: 409 });
    }
    return real(target, options);
  };
  const frame = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  const box = el => el.getBoundingClientRect();
  const hit = el => {
    const r = box(el);
    return el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
  };
  // The list opens above the message box, takes the keyboard, and stays on the screen.
  const open = async id => {
    const button = q("#chat-" + id);
    check(button && box(button).width >= 34 && hit(button), id + " unreachable");
    await boxKit.open("chat-" + id);
    await frame();
    const menu = boxKit.card("chat-" + id), r = box(menu);
    check(menu.contains(document.activeElement) && hit(menu), id + " menu obscured");
    check(innerWidth <= 640 ? Math.abs(r.bottom - innerHeight) <= 1 : r.bottom <= box(q("#chat-composer-form")).top + 1, id + " covers the text");
    return menu;
  };
  const choose = async (id, value) => {
    await open(id);
    await boxKit.pick("chat-" + id, value);
    await wait(() => boxKit.value("chat-" + id) === value, "choice lost for " + id);
    await frame();
  };
  try {
    location.hash = "#/";
    await wait(() => q("#chat-approvals summary") && q('.chat-new-btn') && q("#chat-composer-mode:not(.is-loading)"), "initial chat");
    const review = q("#chat-approvals");
    check(!review.open, "workspace approval covers conversation");
    const welcome = q(".chat-thread > .chat-empty:only-child");
    review.querySelector("summary").click();
    await frame();
    check(review.open && box(review.querySelector(".approval-card")).height > 0, "approval unavailable");
    if (innerWidth >= 1200 && innerHeight >= 768) {
      check(welcome && !box(welcome).height, "approval competing with empty greeting");
      check(box(q("#chat-send-btn")).bottom <= innerHeight && hit(q("#chat-input")),
        "approval displaced the composer");
    }
    review.querySelector("summary").click();
    if (welcome) check(box(welcome).height > 0, "greeting did not return after review");
    if (document.body.dataset.rail === "away") q("#chat-threads-btn").click();
    q(".chat-new-btn").click();
    await wait(() => q("#chat-composer-project:enabled") && q("#chat-model-picker"), "new chat choices");
    await frame();
    // One menu for the agent, the account and the model. The side menu fixes another agent for it.
    check(hit(q("#chat-model-picker")), "model button unreachable");
    const row = () => menuKit.rows("chat-model-picker").find(r => r.dataset.account === account);
    const program = name => [...document.querySelectorAll('#chat-model-picker-menu [aria-label="Runs in"] button')]
      .find(b => b.querySelector(".model-side-text").textContent === name);
    const side = async () => {
      await menuKit.open("chat-model-picker");
      await wait(row, "shared account");
      row().scrollIntoView({ block: "center" });
      row().querySelector('[data-act="side"]').click();
      await wait(() => q("#chat-model-picker-menu .model-menu-side:not([hidden])"), "side menu");
      await frame();
      const r = box(q("#chat-model-picker-menu .model-menu-side"));
      check(r.left >= -1 && r.right <= innerWidth + 1 && r.top >= -1 && r.bottom <= innerHeight + 1, "side menu outside viewport");
    };
    await side();
    check(program("Eva Native").getAttribute("aria-pressed") === "false" || program("Eva Native").textContent.includes("default"), "no usual program");
    program("Oh-My-Pi (OMP)").click();
    await wait(() => boxKit.agent() === "omp" && boxKit.account() === account, "OMP does not use the account");
    await side();
    check(row().getAttribute("aria-selected") === "true" && program("Oh-My-Pi (OMP)").getAttribute("aria-pressed") === "true", "the fixed program is not marked");
    q("#chat-model-picker").click();
    if (box(q("#chat-composer-project")).width) await choose("composer-project", "p_notes");
    else {
      await open("plus");
      await boxKit.pick("chat-plus", "project", "p_notes");
      await wait(() => boxKit.value("chat-composer-project") === "p_notes", "choice lost for composer-project");
      await frame();
    }
    const input = q("#chat-input");
    input.value = "Check the folder and propose an edit.";
    input.dispatchEvent(new Event("input", { bubbles:true }));
    await menuKit.open("chat-model-picker");
    document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    check(!menuKit.menu("chat-model-picker") && document.activeElement === q("#chat-model-picker"), "the model menu lost focus");
    for (const id of ["composer-mode", "composer-project", "plus"]) {
      const menu = await open(id);
      document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {
        key: "Escape", bubbles:true, cancelable:true,
      }));
      check(!menu.isConnected && document.activeElement === q("#chat-" + id), id + " lost focus");
    }
    check(!writes.length && q("#chat-input").value === input.value, "draft changed or dispatched");
    check(!q("#chat-send-btn").disabled && hit(q("#chat-send-btn")), "send is unreachable");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "horizontal overflow");
    const long = "A longer draft with ten requirements and a full set of checks.\n".repeat(12);
    const now = q("#chat-input");
    now.value = long;
    now.dispatchEvent(new Event("input", { bubbles:true }));
    await frame();
    check(hit(q("#chat-send-btn")) && box(q("#chat-send-btn")).bottom <= innerHeight + 1, "long draft covered Send");
    check(!writes.length && q("#chat-input").value === long, "edited the long draft: " + [q("#chat-input").value.length, long.length, ...writes].join(" "));
  } finally { window.fetch = real; }
  return "ok";
})()
