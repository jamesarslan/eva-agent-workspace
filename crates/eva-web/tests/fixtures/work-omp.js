// An OMP session from its launch to a page of the conversation, with the daemon's answers faked.
(async () => {
  const $ = (s, root = document) => root.querySelector(s);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise((resolve) => requestAnimationFrame(resolve));
    }
  };
  const fit = (...nodes) => {
    for (const n of [document.documentElement, ...nodes]) check(n.scrollWidth <= n.clientWidth + 1, "overflow in " + (n.id || n.className));
  };
  const text = (root, label) => [...root.querySelectorAll("button")].find((b) => b.textContent === label);
  const type = (node, value) => { node.value = value; node.dispatchEvent(new Event("input", { bubbles: true })); };
  const key = (node, name) => node.dispatchEvent(new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true }));

  const original = window.fetch;
  const base = "/api/local/work-sessions";
  const launches = [], sent = [], calls = [];
  let feed, seq = 20, status = "idle", refuseNote = true, refuseCommands = true, refuseSkills = false, holdPresets = null, copied = null;
  const plan = { request_id: "plan1", method: "select", title: "Approve plan?", text: "Approve plan?",
    options: ["Approve and execute", "Refine plan"], plan: { text: "# The whole plan\n\n- **First** step", whole: true } };
  let questions = [];
  const event = (kind, payload) => ({ session_id: "ws_omp", seq: ++seq, kind, payload });
  const push = (kind, payload) => feed.enqueue(new TextEncoder().encode("event: " + kind + "\ndata: " + JSON.stringify(event(kind, payload)) + "\n\n"));
  const session = () => ({ id: "ws_omp", title: "Demo session", harness: "omp", trust_mode: "strict", project_id: "p_notes", project_name: "notes",
    status, live: true, model_connection: "", capabilities: { steer: true, queue: true, interrupt: true }, omp_skills: ["library-0123abcd-notes"],
    omp: { images: true, planning: false, usage: { context: { tokens: 90000, window: 100000, percent: 90 }, tokens: { input: 1200, output: 30 }, cost: 0.02 } } });
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    check(u.origin === location.origin, "external request");
    const body = opts.body ? JSON.parse(opts.body) : null;
    if (u.pathname === "/api/local/presets") {
      await holdPresets;
      const report = await (await original.call(window, url, opts)).json();
      const access = { omp_full_tools: true, omp_skills: true, omp_preset_tools: true, omp_primary: true };
      if (report.launch_access) Object.assign(report.launch_access, access);
      return Response.json({ ...report, ...access });
    }
    if (u.pathname === base + "/omp-plugins") return Response.json({ accounts: [{ id: "a", label: "Studio", service: "demo", tools: ["inspect"] }] });
    if (u.pathname === base + "/omp-skills" && refuseSkills) return Response.json({ error: "Could not read the skills." }, { status: 409 });
    if (u.pathname === base + "/omp-skills") return Response.json({ most: 2, skills: ["library-0123abcd-notes", "plain", "third"].map((name) => ({ name, description: "About " + name })) });
    if (u.pathname === base && opts.method === "POST") {
      launches.push(body);
      return Response.json({ error: "Review the choices again." }, { status: 409 });
    }
    if (!u.pathname.startsWith(base + "/ws_omp")) return original.call(window, url, opts);
    const tail = u.pathname.slice((base + "/ws_omp").length);
    if (tail) calls.push((opts.method || "GET") + " " + tail);
    if (tail === "/events") return new Response(new ReadableStream({ start(c) { feed = c; opts.signal?.addEventListener("abort", () => c.close(), { once: true }); } }), { headers: { "Content-Type": "text/event-stream" } });
    if (tail === "/input") {
      if (body.message === "Smaller steps" && refuseNote) return Response.json({ error: "OMP did not take it." }, { status: 409 });
      sent.push(body);
      return Response.json({ session: session(), queue: [] });
    }
    if (tail === "/answer") { sent.push(body); questions = []; return Response.json({ session: session() }); }
    if (tail === "/commands" && refuseCommands) return Response.json({ error: "OMP is still starting." }, { status: 409 });
    if (tail === "/commands") return Response.json({ commands: [
      { name: "plan", source: "builtin", about: "Plan first", hint: "[on|off]" }, { name: "compact", source: "builtin", about: "Shorten" },
      { name: "skill:notes", source: "skill", about: "Notes" }] });
    if (tail === "/helper" && body?.message === "Too late") return Response.json({ error: "This helper is not running any more." }, { status: 409 });
    if (tail === "/helper" && opts.method === "POST") { sent.push(body); return Response.json({ ok: true }); }
    if (tail === "/helper") return Response.json({ next: 64, reset: false, items: Number(u.searchParams.get("from")) ? [] :
      [{ who: "task", text: "Read the notes" }, { tool: "read", text: "notes.md" }] });
    if (tail === "/export") return new Response("<!doctype html>page", { headers: { "Content-Type": "application/octet-stream" } });
    if (tail === "/shorten") return Response.json({ session: session() });
    if (tail === "/left") return Response.json(null, { status: 404 });
    if (tail === "/copy" && copied) return copied;
    if (tail === "/copy") return Response.json({ error: "Send a message first." }, { status: 409 });
    return Response.json({ session: session(), pending_questions: questions, events_first_seq: 1, events_last_seq: seq, events: [
      { seq: 1, kind: "user_message", payload: { message: "Look at this", images: ["/9j/4AAQ", "<svg>"] } },
      { seq: 2, kind: "status", payload: { state: "helper_start", text: "Old task", detail: { id: "Old", agent: "task", status: "started" } } },
      { seq: 3, kind: "session_status", payload: { status: "starting" } },
      { seq: 4, kind: "status", payload: { state: "helper_start", text: "Read the notes", detail: { id: "Reader", agent: "task", status: "started" } } },
      { seq: 5, kind: "status", payload: { state: "helper_progress", text: "grep", detail: { id: "Reader", agent: "task", status: "running", tool_count: 3 } } },
      { seq: 6, kind: "status", payload: { state: "compacting", text: "Making it shorter" } },
      { seq: 7, kind: "status", payload: { state: "compacting", done: true, text: "Shorter now" } }] });
  };
  try {
    // Launch: all of OMP is the first choice, and only it allows the advisor and a worktree.
    location.hash = "#/work";
    await wait(() => $('[data-work-launcher="p_notes"]'), "Work did not load");
    $('[data-work-launcher="p_notes"]').click();
    const submit = () => $("[data-launcher-submit]");
    await wait(() => submit() && !submit().disabled, "launcher");
    const preset = $("#work-launch-preset");
    preset.value = "fast";
    preset.dispatchEvent(new Event("change", { bubbles: true }));
    const plugins = $("#work-launch-plugins"), skills = $("#work-launch-skills");
    check(!plugins.hidden && !skills.hidden, "a picker is missing");
    const reach = (value) => $('[name="omp-reach"][value="' + value + '"]', plugins);
    $("#work-launch-worktree").click();
    $("summary", plugins).click();
    await wait(() => $('[data-account="a"]', plugins), "tools with a worktree");
    check(reach("full").checked, "all of OMP is not the first choice");
    $('[data-account="a"]', plugins).click();
    reach("only").click();
    await wait(() => plugins.innerText.includes("or choose Full OMP"), "no way back from the conflict");
    check(!$('[data-account="a"]', plugins), "tools stayed in a session that cannot use them");
    reach("full").click();
    await wait(() => $('[data-account="a"]', plugins)?.checked, "the choice was lost");
    $("summary", skills).click();
    await wait(() => skills.querySelectorAll("label").length === 3, "skills");
    const boxes = [...skills.querySelectorAll('input[type="checkbox"]')];
    check(skills.innerText.includes("About") && ![...skills.querySelectorAll("strong")].some((n) => n.textContent.includes("0123abcd")), "skill names");
    boxes[0].click();
    boxes[1].click();
    check(boxes[2].disabled && $("summary", skills).textContent.includes("2 skills selected"), "skill limit");
    fit(plugins, skills);
    submit().click();
    await wait(() => launches.length === 1 && !submit().disabled, "launch");
    check(launches[0].omp_tools === "full" && launches[0].worktree === true && launches[0].omp_plugins.length === 1, "tools of the launch");
    check(JSON.stringify(launches[0].omp_skills) === JSON.stringify(["library-0123abcd-notes", "plain"]), "skills of the launch");
    $('[aria-label="Close"]', submit().closest("dialog")).click();

    // The picks come back before Eva knows what this computer allows. Start must not wait for ever.
    location.hash = "#/settings";
    await wait(() => !$("[data-work-launcher]"), "left Work");
    let letGo;
    holdPresets = new Promise((resolve) => { letGo = resolve; });
    location.hash = "#/work";
    await wait(() => $('[data-work-launcher="p_notes"]'), "Work after coming back");
    $('[data-work-launcher="p_notes"]').click();
    await wait(() => $("#work-launch-skills"), "launcher after coming back");
    refuseSkills = true;
    letGo();
    await wait(() => $("#work-launch-skills").open && $("#work-launch-skills").innerText.includes("Could not read the skills."), "why Start is off");
    check(submit().disabled, "skills that were not checked can start");
    refuseSkills = false;
    text($("#work-launch-skills"), "Try again").click();
    await wait(() => $("#work-launch-skills summary").textContent.includes("2 skills selected") && !$("#work-launch-skills").hidden, "the picks are gone");
    await wait(() => !submit().disabled, "Start stays off after the picks came back");
    submit().closest("dialog").close();

    // The session: history, images, helpers.
    location.hash = "#/work/s/ws_omp";
    const input = () => $("#work-composer-input");
    await wait(() => $(".omp-meter")?.textContent === "History 90% full" && feed, "how full the history is");
    check($(".omp-meter").dataset.tone === "warn", "a nearly full history looks calm");
    const log = $("[data-work-timeline]");
    check(log.textContent.includes("Shorter now") && !log.textContent.includes("Making it shorter"), "two lines for one step");
    check(log.querySelectorAll(".omp-images img").length === 1, "a picture is missing or a wrong one is shown");
    const side = $('[data-side-section="omp"]'), helpers = $('[data-side-section="helpers"]');
    if (innerWidth < 1180) {
      $(".omp-meter").click();
      await wait(() => $('.work-session-layout[data-drawer-open="true"]'), "details");
    }
    check(side.innerText.includes("90k of 100k tokens") && side.innerText.includes("$0.02") && side.innerText.includes("notes"), "numbers");
    check(helpers.innerText.includes("1 working") && helpers.innerText.includes("Uses grep · 3 steps"), "helper state");
    check(!text($('[data-helper="Old"]'), "Stop") && $('[data-helper="Old"]').innerText.includes("Stopped"), "a helper from before the restart looks active");
    fit(side, helpers);
    text($('[data-helper="Reader"]'), "Message").click();
    await wait(() => $(".omp-helper-log")?.textContent.includes("notes.md"), "what the helper did");
    type($("#omp-helper-note"), "Be brief");
    $(".omp-helper-form").requestSubmit();
    await wait(() => sent.some((b) => b.op === "message" && b.helper === "Reader" && b.message === "Be brief")
      && !$('.omp-helper-form button[type="submit"]').disabled, "helper message");
    fit($(".omp-helper"));
    // A reason stays until the next message, although the page keeps reading what the helper does.
    type($("#omp-helper-note"), "Too late");
    $(".omp-helper-form").requestSubmit();
    const said = () => $('.omp-helper [role="status"]').textContent;
    await wait(() => said().includes("not running any more"), "a refused helper message says nothing");
    const reads = () => calls.filter((c) => c === "GET /helper").length, before = reads();
    await wait(() => reads() > before, "the helper is not followed");
    await new Promise((resolve) => setTimeout(resolve, 60));
    check(said().includes("not running any more"), "the reason went away by itself");
    $(".omp-helper").close();
    // Someone on the keyboard keeps their place while the helper works.
    const open = () => text($('[data-helper="Reader"]'), "Open");
    open().focus();
    push("status", { state: "helper_progress", text: "edit", detail: { id: "Reader", agent: "task", status: "running", tool_count: 4 } });
    await wait(() => helpers.innerText.includes("4 steps"), "the next step of the helper");
    check(document.activeElement === open(), "the focus was lost with the next step");
    text($('[data-helper="Reader"]'), "Stop").click();
    await wait(() => sent.some((b) => b.op === "stop" && b.helper === "Reader"), "helper stop");
    // Older helpers still at work stay reachable. A late progress event cannot undo a failure.
    for (let i = 1; i <= 13; i++) push("status", { state: "helper_done", text: "completed", detail: { id: "Check" + i, status: "completed" } });
    await wait(() => helpers.innerText.includes("13 done") && helpers.innerText.includes("12 of 15"), "hidden helpers explained");
    const stale = text($('[data-helper="Reader"]'), "Stop");
    const oldStops = sent.filter(b => b.op === "stop").length;
    text($('[data-helper="Reader"]'), "Message").click();
    const oldForm = $(".omp-helper-form");
    type($("#omp-helper-note"), "Expired");
    push("status", { state: "helper_done", text: "failed", detail: { id: "Reader", status: "failed" } });
    push("status", { state: "helper_progress", text: "read", detail: { id: "Reader", status: "running" } });
    await wait(() => oldForm.hidden && helpers.innerText.includes("1 failed"), "message after helper failure");
    check(!helpers.innerText.includes("working"), "a late update revived the helper");
    stale.click();
    oldForm.requestSubmit();
    check(sent.filter(b => b.op === "stop").length === oldStops && !sent.some(b => b.message === "Expired"), "stale helper controls worked");
    fit(helpers);
    $(".omp-helper").close();
    await wait(() => !$('[data-omp="shorten"]').disabled, "history stays locked");
    $('[data-omp="shorten"]').click();
    await wait(() => calls.includes("POST /shorten") && !$('[data-omp="export"]').disabled, "shorten");
    $('[data-omp="export"]').click();
    await wait(() => calls.includes("GET /export") && !$('[data-omp="fork"]').disabled, "export");
    $('[data-omp="fork"]').click();
    await wait(() => $(".omp-problem")?.textContent === "Send a message first.", "a refused copy says nothing");

    // Images: made smaller, sent with the words, and cleared after that.
    const canvas = document.createElement("canvas");
    canvas.width = 3000; canvas.height = 1000;
    canvas.getContext("2d").fillRect(0, 0, 500, 500);
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, "image/png"));
    const drop = (files) => {
      const data = new DataTransfer();
      for (const file of files) data.items.add(file);
      input().dispatchEvent(new DragEvent("drop", { dataTransfer: data, bubbles: true, cancelable: true }));
    };
    drop([new File(["no image"], "bad.png", { type: "image/png" })]);
    await wait(() => $(".omp-problem")?.textContent.includes("could not read"), "a broken image says nothing");
    const file = (name) => new File([blob], name, { type: "image/png" });
    drop([file("a.png"), file("b.png"), file("c.png")]);
    drop([file("d.png"), file("e.png"), file("f.png")]);
    await wait(() => $(".box-file img") && !$(".omp-row").textContent.includes("Reading"), "images");
    check($(".omp-problem").textContent.includes("up to 4 images"), "images were left out without a word");
    check(document.querySelectorAll(".box-file").length === 4, "more images than one message takes: " + document.querySelectorAll(".box-file").length);
    for (const name of ["d.png", "c.png", "b.png"]) $('[aria-label="Remove ' + name + '"]').click();
    // Another page and back keeps an image that was not sent, like the words next to it.
    text($('[data-helper="Check13"]'), "Open").click();
    await wait(() => $(".omp-helper[open]"), "open helper log");
    location.hash = "#/settings";
    await wait(() => !$("#work-composer-input") && !$(".omp-helper"), "left the session and closed its helper log");
    location.hash = "#/work/s/ws_omp";
    await wait(() => $(".box-file img"), "the image is gone after another page");
    check(document.querySelectorAll(".box-file").length === 1, "removed images came back after another page");
    check($("[data-composer-send]").disabled, "an image without words can be sent");
    type(input(), "What is this?");
    fit($(".omp-row"));
    $("[data-composer-send]").click();
    await wait(() => sent.some((b) => b.message === "What is this?"), "message with an image");
    const [image, ...more] = sent.find((b) => b.message === "What is this?").images;
    check(!more.length, "removed images were sent");
    const size = await createImageBitmap(new Blob([Uint8Array.from(atob(image.data), (c) => c.charCodeAt(0))], { type: image.type }));
    check(size.width === 1568 && image.thumb.length > 100, "image size");
    await wait(() => !$(".box-file"), "the image stays after sending");

    // Commands: arrows choose, Enter fills in, a full command sends, and "/" alone keeps Templates.
    input().focus();
    type(input(), "/");
    await wait(() => $(".omp-menu").textContent.includes("still starting"), "why there are no commands");
    refuseCommands = false;
    type(input(), "");
    type(input(), "/");
    await wait(() => $(".omp-menu").querySelectorAll('[role="option"]').length === 4, "commands");
    check($('.omp-menu [aria-selected="true"]').textContent.includes("/template"), "Templates is not first");
    fit($(".omp-menu"));
    type(input(), "/pl");
    key(input(), "Enter");
    check(input().value === "/plan " && $(".omp-menu").hidden, "Enter did not fill in the command");
    type(input(), "/plan");
    key(input(), "Enter");
    await wait(() => sent.some((b) => b.message === "/plan"), "a full command was not sent");

    // A plan: the note is never lost, and Approve sends OMP's own answer.
    push("status", { state: "omp_state", images: true, planning: true });
    await wait(() => $(".omp-row").textContent.includes("Planning"), "planning");
    push("question", plan);
    await wait(() => $(".omp-plan strong")?.textContent === "First", "the plan is not Markdown");
    fit($(".omp-plan"));
    $('[data-plan="refine"]').click();
    type($(".omp-plan textarea"), "Smaller steps");
    text($(".omp-plan"), "Send to OMP").click();
    await wait(() => sent.some((b) => b.answer === "Refine plan") && input().value === "Smaller steps", "the note was lost");
    refuseNote = false;
    push("question", { ...plan, request_id: "plan2" });
    await wait(() => $('[data-question-id="plan2"] [data-plan="approve"]'), "second plan");
    $('[data-plan="approve"]').click();
    await wait(() => sent.some((b) => b.answer === "Approve and execute" && b.request_id === "plan2"), "approve");

    // A copy that is ready after the person went elsewhere does not pull them back.
    let finish;
    copied = new Promise((resolve) => { finish = resolve; });
    await wait(() => $('[data-omp="fork"]') && !$('[data-omp="fork"]').disabled, "Fork");
    $('[data-omp="fork"]').click();
    location.hash = "#/settings";
    await wait(() => !$("#work-composer-input"), "left for Settings");
    finish(Response.json({ session: { ...session(), id: "ws_copy" } }));
    await new Promise((resolve) => setTimeout(resolve, 200));
    check(location.hash === "#/settings", "the copy pulled the person back: " + location.hash);
    return "ok";
  } catch (e) { return e.stack || e.message; }
  finally { window.fetch = original; }
})()
