(async () => {
  const { stopWatch, renderWatch } = await import("/ui/view-watch.js");
  const { factoryFlow, stagedFlow, replayLength, replayFlow } = await import("/ui/watch-flow.js");
  const host = document.querySelector(".watch-view").parentElement;
  const $ = sel => host.querySelector(sel);
  const all = sel => [...host.querySelectorAll(sel)];
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (test, why) => {
    for (let i = 0; i < 160; i++) {
      if (test()) return;
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    throw new Error(why);
  };
  const selected = () => $('.fa-node[aria-pressed=true]')?.dataset.step;
  const click = label => {
    const button = $('button[aria-label="' + label + '"]');
    check(button && !button.disabled && !button.hidden, label);
    button.click();
  };
  const checkLayout = () => {
    const sheet = $(".fa-sheet");
    const steps = all(".fa-node");
    check(sheet && steps.length && sheet.clientHeight && sheet.scrollWidth <= sheet.clientWidth + 1 &&
      document.documentElement.scrollWidth <= innerWidth + 1, "map overflow");
    check(steps.every(s => s.clientHeight >= 44 && s.clientWidth >= 86 && s.getAttribute("aria-label") &&
      !s.getAttribute("style") && s.scrollHeight <= s.clientHeight + 1), "step size, label or CSP");
    check(steps.every(s => {
      const title = s.querySelector("strong");
      return title.clientHeight >= parseFloat(getComputedStyle(title).fontSize) && title.scrollHeight <= title.clientHeight + 1;
    }), "step title missing or cropped vertically");
    check(all(".fa-node .fa-role").every(s => s.clientHeight > 8 && s.scrollWidth <= s.clientWidth + 1),
      "handoff identity cropped");
    check(all(".fa-parties .fa-worker").every(n => n.clientWidth >= n.scrollWidth),
      "example handoff hides the sender or recipient");
    for (const route of all(".fa-route")) {
      check(steps.some(s => s.dataset.step === route.dataset.from) && steps.some(s => s.dataset.step === route.dataset.to),
        "dangling route");
      const d = route.querySelector("path").getAttribute("d");
      check(!d.includes("NaN") && !d.includes("undefined"), "invalid path");
    }
  };
  const select = value => {
    const select = $("#fa-source");
    select.value = value;
    check(select.value === value, "missing source " + value);
    select.dispatchEvent(new Event("change"));
  };
  const checkArrows = () => {
    const active = selected();
    const nodes = all(".fa-node").map(button => {
      const r = button.getBoundingClientRect();
      return { button, x: r.x + r.width / 2, y: r.y + r.height / 2 };
    });
    // Run cards snake across the second row, so DOM order cannot determine direction.
    for (const from of nodes) {
      for (const [key, axis, other, sign] of [["ArrowRight", "x", "y", 1], ["ArrowLeft", "x", "y", -1],
        ["ArrowDown", "y", "x", 1], ["ArrowUp", "y", "x", -1]]) {
        const aligned = nodes.filter(n => Math.abs(n[other] - from[other]) < 2 && sign * (n[axis] - from[axis]) > 2);
        const next = aligned.sort((a, b) => sign * (a[axis] - b[axis]))[0];
        if (!next) continue;
        from.button.focus();
        from.button.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
        check(document.activeElement === next.button && selected() === active, "wrong visual direction or selection for " + key);
      }
    }
  };
  const transport = window.fetch, media = window.matchMedia;
  const changes = [], reads = [];
  let example = true;
  window.fetch = (input, init) => {
    const path = new URL(input.url || input, location.href).pathname;
    const method = (init?.method || input.method || "GET").toUpperCase();
    if (method !== "GET") { changes.push(path); return Promise.resolve(Response.json({})); }
    if (example && /^\/api\/(runs\b|local\/(work-sessions|watch|factories|sessions|terminal)\b)/.test(path)) {
      reads.push(path);
      return Promise.reject(new Error("live read in example"));
    }
    return transport(input, init);
  };
  try {
    // No narration from future events, and no fabricated status or elapsed
    // time before a task starts. Test every handoff, including the join.
    for (let i = 0; i < replayLength; i++) {
      const flow = replayFlow(i);
      check(flow.events.length === i + 1 && flow.events[0].seek === i, "event order");
      for (const n of flow.nodes) {
        if (n.state === "pending") check(!n.elapsed, "timed an unstarted task");
        else for (const l of flow.links.filter(l => l.to === n.id)) {
          check(flow.nodes.find(other => other.id === l.from).state === "done", "passed a dependency early");
        }
      }
    }
    check($(".fa-caption").textContent.includes("Simulation") && selected() === "review", "unlabelled replay");
    check(all(".fa-node").length === 7 && all(".fa-route").length === 8 &&
      $('.fa-node[data-step=review]').dataset.state === "waiting" &&
      $('.fa-node[data-step=gate]').dataset.state === "running", "missing simultaneous waiting and testing");
    const participants = () => all(".fa-node[data-state=waiting] .fa-worker").map(s => s.textContent).join(" → ");
    check(participants() === "Reviewer → Builder" &&
      $('.fa-node[data-step=review]').getAttribute("aria-label").includes("Reviewer is waiting for Builder"),
      "missing review destination");
    checkLayout();
    const first = $(".fa-node");
    first.focus();
    first.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true }));
    check(document.activeElement === all(".fa-node").at(-1) && selected() === "review", "keyboard inspection changed selection");
    document.activeElement.click();
    check(selected() === "deliver" && all(".fa-jump").length === 2, "missing join details");
    $(".fa-jump").click();
    check(selected() === "review", "upstream drilldown");
    click("Studio");
    check(all(".fa-station").length === 7 && selected() === "review" && location.hash.includes("style=studio"),
      "changed steps on Studio switch");
    check(participants() === "Reviewer → Builder" &&
      $('.fa-node[data-step=gate] .fa-worker')?.textContent === "Tester", "Studio lost the waiting pair or concurrent worker");
    checkLayout();
    click("Next event");
    check(!$(".fa-parties") && $('.fa-node[data-step=review] .fa-worker')?.textContent === "Reviewer" &&
      $('.fa-node[data-step=review]').dataset.state === "running", "stale wait after answer");
    if (!media("(prefers-reduced-motion: reduce)").matches) {
      click("Pause animation");
      check(!$(".fa-board").getAnimations({ subtree: true }).some(a => a.animationName?.startsWith("fa-")), "motion did not stop");
      click("Resume animation");
    }
    click("Return to start");
    check(selected() === "plan" && all(".fa-event").length === 1, "rewind kept future messages");
    click("Play");
    click("Pause");
    click("Next event");
    check(selected() === "approval" && $(".fa-detail").textContent.includes("Waiting") &&
      participants() === "Planner → You" && !$(".fa-heading a"), "lost or actionable example question");
    click("Previous event");
    const bar = $(".fa-player input");
    bar.value = replayLength - 1;
    bar.dispatchEvent(new Event("input"));
    check(all('.fa-node[data-state="done"]').length === 7 && $(".fa-log").textContent.includes("Nothing has shipped"), "final handover");
    all(".fa-event")[1].click();
    check(selected() === "gate" && +bar.value === replayLength - 2, "timeline seek");
    click("Map");
    check(!$(".fa-station") && $(".fa-also a").hash === "#/watch-factory?demo=1", "steering example unreachable");
    stopWatch();
    const reduce = Object.assign(new EventTarget(), { matches: true });
    window.matchMedia = q => q.includes("reduced-motion") ? reduce : media.call(window, q);
    renderWatch(host, { view: "automation", style: "studio", demo: "1" }, {});
    await wait(() => $(".fa-board.fa-still .fa-station"), "reduced motion ignored");
    check(!$(".fa-board").getAnimations({ subtree: true }).some(a => a.animationName?.startsWith("fa-")), "reduced motion active");
    window.matchMedia = media;
    check(!reads.length && !changes.length, "example contacted a live source");

    // Exercise the demo server's actual list, detail and graph endpoints.
    example = false;
    $(".wf-nav a.wf-automation").click();
    await wait(() => $('.fa-board[data-source=run] .fa-lines'), "staged run");
    checkLayout();
    checkArrows();
    check(new URLSearchParams(location.hash.split("?")[1]).get("run") === $("#fa-source").value.slice(4),
      "unselected first run can change on reload");
    check(!all("#fa-source option").some(o => o.value.includes("gpu-box") || o.value.includes("demo-worker") ||
      o.value.includes("153000-r9a0")), "paired data in local list");
    check($(".fa-detail .fa-ref").hash.startsWith("#/runs/") && !$(".fa-player"), "not a live run");
    select("run:run-20261203-150000-c3d4");
    await wait(() => $('.fa-node[data-state=waiting]'), "plan approval");
    const review = $(".fa-heading .fa-ref");
    check($(".fa-detail").textContent.includes("approval") && review?.hash === "#/runs/run-20261203-150000-c3d4" &&
      review.textContent.includes("Review in Runs") && !$(".fa-detail .fa-ref") &&
      review.getBoundingClientRect().bottom <= $(".fa-sheet").getBoundingClientRect().top,
      "wrong run destination");
    click("Studio");
    check($(".fa-heading .fa-ref") === review && all(".fa-worker").some(s => s.textContent === "Claude Code"),
      "Studio lost the request or confirmed stage model");
    click("Map");
    $(".fa-node").click();
    click("Refresh automation");
    await wait(() => !$('.fa-chooser button[aria-label="Refresh automation"]').disabled, "refresh");
    check(selected() === "step-0" && $(".fa-heading .fa-ref") === review, "poll lost pinned step or live request");
    click("Follow current step");
    check($('.fa-node[aria-pressed=true]').dataset.state === "waiting", "did not return to current");
    select("run:run-20261203-140000-b7c8");
    await wait(() => $('.fa-node[data-state=blocked]'), "held back");
    check($(".fa-detail").textContent.includes("Held back") && !$(".fa-heading .fa-ref"), "lost held-back reason or stale request");
    select("factory:demo-app");
    await wait(() => $('.fa-board[data-source=factory] .fa-lines'), "saved factory");
    checkLayout();
    check(!$('.fa-node:not([data-state="planned"])') && !$(".fa-node .fa-duration:not(:empty)") &&
      $(".fa-detail .fa-ref").hash === "#/factories/demo-app", "plan shown as executed or linked to an unrelated run");
    check($(".fa-route[data-from=repair][data-to=build]"), "repair link dropped");
    // At landscape phone widths a long timer must not break up "Working"
    // or squeeze the name out of the card. Details always keep the time.
    const fetchPreview = window.fetch;
    window.fetch = async (input, init) => {
      const response = await fetchPreview(input, init);
      if (!new URL(input.url || input, location.href).pathname.endsWith("/runs/run-20261203-160000-a1b2")) return response;
      const body = await response.json();
      body.run.timeline.find(s => s.state === "running").seconds = 284 * 3600 + 58 * 60;
      return Response.json(body);
    };
    select("run:run-20261203-160000-a1b2");
    await wait(() => $('.fa-node[data-state=running]'), "run after recipe");
    window.fetch = fetchPreview;
    checkLayout();
    const active = $('.fa-node[data-state=running]');
    check(active.getAttribute("aria-label").includes("284h 58m") && $(".fa-detail").textContent.includes("284h 58m"),
      "long duration unavailable");
    const badge = active.querySelector(".fa-state");
    check(badge.clientHeight < 2 * parseFloat(getComputedStyle(badge).fontSize), "broken status label");
    check(!$(".fa-reason") && !$(".fa-notice").textContent, "stale recipe");
    const stages = [{ title: "Build", id: "build", seconds: 61, detail: "stale", state: "running" }];
    for (const data of [{ status: "paused" }, { status: "awaiting_approval", reply_available: false },
      { status: "awaiting_approval", needs: { separate_review: true } }, { status: "blocked" }, {}]) {
      const flow = stagedFlow({ id: "waiting", state: "waiting", timeline: stages, ...data });
      check(!flow.request && flow.action.label === "Open run", "an ordinary or host-only wait offered a reply");
    }
    for (const [status, state] of [["queued", "running"], ["paused", "waiting"]]) {
      const flow = stagedFlow({ id: "q", status, state, timeline: stages, live: { line: "stale", recent: [{ line: "stale" }] } });
      check(flow.nodes[0].state === status && !flow.nodes[0].elapsed && !JSON.stringify(flow).includes("stale"),
        "stale running work for " + status);
    }
    const checks = stagedFlow({ id: "z", state: "done", timeline: [
      { title: "Tests", seconds: 0, state: "not_run" }, { title: "Review", state: "skipped" },
    ] });
    check(checks.nodes[0].elapsed === "0s" && !checks.nodes[1].elapsed && !checks.nodes.some(n => n.state === "done"),
      "missing duration or skipped test became a successful check");
    const planned = factoryFlow({ name: "test", nodes: [{ id: "plan" }, { id: "check" }] },
      { active_runs: [{ status: "running", task_summary: "Task pending" }], latest_result: { status: "finished" } });
    check(!planned.links.length && planned.events.length === 2 && planned.nodes.every(n => n.state === "planned"), "command became proof");
    check(!factoryFlow({ nodes: [{ id: "same" }, { id: "same" }] }) &&
      !factoryFlow({ nodes: [{ id: "only" }], links: [{ from: "only", to: "other" }] }), "invalid recipe accepted");
    check(!changes.length && !reads.length, "automation performed an action");
    return "ok";
  } finally {
    window.fetch = transport;
    window.matchMedia = media;
    stopWatch();
  }
})()
