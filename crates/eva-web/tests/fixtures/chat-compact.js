// Use the visible controls. Dispatching change on the backing select would
// miss layout loss, off-screen menus, or a button obscured by the phone bar.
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
    if ((options.method || target.method || "GET") !== "GET") {
      writes.push(options.method || target.method);
      return Response.json({}, { status: 409 });
    }
    return real(target, options);
  };
  const frame = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  const root = id => q("#chat-" + id)?.parentElement;
  const trigger = id => root(id)?.querySelector(".custom-select-trigger");
  const box = el => el.getBoundingClientRect();
  const hit = el => {
    const r = box(el);
    return el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
  };
  const open = async id => {
    const button = trigger(id);
    check(button && box(button).width >= 40 && hit(button), id + " unreachable");
    button.click();
    await frame();
    const menu = root(id).querySelector(".select-popover");
    const r = box(menu);
    check(menu.contains(document.activeElement) && hit(menu), id + " menu obscured");
    check(r.left >= -1 && r.right <= innerWidth + 1 &&
      r.top >= box(q("#header")).bottom - 1 &&
      r.bottom <= (box(q("#bottom-bar")).top || innerHeight) + 1, id + " outside viewport");
    check(root(id).classList.contains("chat-composer-select"), id + " lost layout");
    return menu;
  };
  const choose = async (id, value) => {
    const menu = await open(id);
    const option = Array.from(menu.querySelectorAll(".select-option")).find(o => o.dataset.value === value);
    check(option && !option.disabled, id + " unavailable");
    option.click();
    await wait(() => q("#chat-" + id)?.value === value, "choice lost for " + id);
    await frame();
  };
  try {
    location.hash = "#/";
    await wait(() => q("#chat-approvals summary") && q('.chat-new-btn'), "initial chat");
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
    q(".chat-new-btn").click();
    await wait(() => q('#chat-composer-project option[value="p_notes"]') &&
      q('#chat-composer-engine option[value="omp"]'), "new chat choices");
    await frame();
    await choose("composer-engine", "omp");
    await wait(() => Array.from(q("#chat-model-connection")?.options || []).some(o => o.value === account),
      "shared account");
    await choose("model-connection", account);
    await choose("composer-project", "p_notes");
    const input = q("#chat-input");
    input.value = "Check the folder and propose an edit.";
    input.dispatchEvent(new Event("input", { bubbles:true }));
    for (const id of ["composer-engine", "model-connection", "composer-mode", "composer-project"]) {
      const menu = await open(id);
      document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {
        key: "Escape", bubbles:true, cancelable:true,
      }));
      check(menu.hidden && document.activeElement === trigger(id), id + " lost focus");
    }
    check(!writes.length && q("#chat-input").value === input.value, "draft changed or dispatched");
    check(!q("#chat-send-btn").disabled && hit(q("#chat-send-btn")), "send is unreachable");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "horizontal overflow");
    const long = "A longer draft with ten requirements and a full set of checks.\n".repeat(12);
    input.value = long;
    input.dispatchEvent(new Event("input", { bubbles:true }));
    await frame();
    const nav = q("#bottom-bar");
    check(hit(q("#chat-send-btn")) && box(q("#chat-send-btn")).bottom <=
      (nav?.getClientRects().length ? box(nav).top : innerHeight) + 1, "long draft covered Send");
    check(!writes.length && q("#chat-input").value === long, "edited the long draft");
  } finally { window.fetch = real; }
  return "ok";
})()
