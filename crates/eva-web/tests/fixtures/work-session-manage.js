// A session from Stop to Delete, with the preview's own server. Only the project files are made up.
(async () => {
  const $ = (sel, root = document) => root.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("timed out: " + why);
      await new Promise(resolve => setTimeout(resolve, 16));
    }
    return probe();
  };
  const button = (text, root = document) => [...root.querySelectorAll("button")].find(b => b.textContent.trim() === text);
  const sheet = name => $('dialog[open][aria-label="' + name + '"]');
  const head = () => $(".work-session-head");
  const now = () => $("[data-work-now]").innerText;
  const asked = [];
  const corrections = [];
  const original = window.fetch;
  window.fetch = async (input, opts = {}) => {
    const { pathname, origin } = new URL(input, location.href);
    if (origin !== location.origin) throw new Error("external request");
    if (pathname.includes("/queue/") && pathname.endsWith("/send") && !corrections.length) {
      corrections.push(pathname);
      return Response.json({ error: "Still waiting." }, { status: 409 });
    }
    if (pathname !== "/api/agents/project-files") return original(input, opts);
    const body = JSON.parse(opts.body);
    asked.push(body);
    if (body.changes && body.file) return Response.json({ diff: "diff --git a/notes.py b/notes.py\n--- a/notes.py\n+++ b/notes.py\n@@ -1 +1 @@\n-old\n+new\n" });
    if (body.changes) return Response.json({ files: [{ path: ["notes.py"], change: "Changed", folder: false }], hidden: 1, more: false });
    return Response.json({ entries: [{ name: "notes.py", folder: false, bytes: 12 }], more: false });
  };
  try {
    const { currentQueueItem } = await import("/ui/work-session.js");
    const visible = { id:"q1", message:"Follow up", held:true, mode:"queue" };
    const refreshed = { ...visible };
    check(currentQueueItem([refreshed], visible) === refreshed, "a refresh lost the Send now click");
    for (const change of [{id:"q2"}, {held:false}, {sending:true}, {goes_on:true}, {message:"Changed"}]) {
      check(!currentQueueItem([{...refreshed, ...change}], visible), "sent a stale queue item");
    }
    location.hash = "#/work/s/ws_work1";
    await wait(() => $("#work-composer-input") && now().includes("Working"), "running session");

    // Stop keeps what waited. It goes nowhere until the person says so.
    const composer = $("#work-composer-input");
    composer.value = "Then update the notes";
    composer.dispatchEvent(new Event("input", { bubbles: true }));
    composer.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await wait(() => $(".work-queue-chip"), "waiting message");
    const shortcut = await wait(() => $("[data-queue-shortcut]:not([hidden])"), "shortcut by the queued message");
    check(shortcut.innerText === "Enter" && !$("[data-queue-send]"), "the queued message looks held");
    composer.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await wait(() => corrections.length && !composer.disabled, "declined queued correction");
    check(corrections[0].endsWith("/queue/" + shortcut.dataset.queueShortcut + "/send") &&
      $(".work-queue-chip") && now().includes("Working"), "the failed correction stopped the turn or lost the message");
    $("[data-composer-stop]").click();
    const held = await wait(() => $('.work-queue-chip[data-queue-held="true"]'), "held message");
    check(held.textContent.includes("On hold") && $(".work-queue-held").textContent.includes("1 message waits"), "held wording");
    check(now().includes("1 message waits below"), "header line after Stop: " + now());
    check([...document.querySelectorAll(".work-milestone")].filter(n => n.textContent === "You stopped this turn.").length === 1, "one line for one Stop");
    check(!$('.work-tool-dot[data-state="running"]'), "a stopped turn left a running step");
    button("Send now").click();
    await wait(() => $("[data-work-timeline]").innerText.includes("Sent now: “Then update the notes”"), "sent message");
    await wait(() => !$(".work-queue-chip") && now().includes("Ready"), "empty queue");

    // The panels work on the folder of this session.
    button("Details")?.click();
    const folder = await wait(() => $('[data-side-section="folder"]:not([hidden])'), "folder panels");
    button("Changes", folder).click();
    (await wait(() => $(".work-change-row", folder), "changed file")).click();
    await wait(() => $(".work-diff", folder), "changed lines");
    check($('[data-line="added"]', folder).textContent === "+new\n" && !folder.textContent.includes("+++ b/"), "changed lines are marked");
    button("Files", folder).click();
    await wait(() => folder.textContent.includes("notes.py") && !$(".work-diff", folder), "file list");
    check(asked.length === 3 && asked.every(b => b.session === "ws_work1"), "asked for another folder");
    button("Close", $(".work-side"))?.click();

    // Name, end, archive, put back, delete.
    check(!button("Archive", head()) && !button("Delete", head()), "an open session can be put away");
    button("Rename", head()).click();
    const name = $("[data-session-name]", sheet("Rename session"));
    name.value = "Notes cleanup";
    button("Save", sheet("Rename session")).click();
    await wait(() => $(".work-session-title").textContent === "Notes cleanup" && !sheet("Rename session"), "new name");
    $("[data-session-end]").click();
    button("Keep open", sheet("End this session?")).click();
    check(!now().includes("Ended"), "ended without a yes");
    $("[data-session-end]").click();
    button("End session", sheet("End this session?")).click();
    await wait(() => now().includes("Ended") && button("Archive", head()), "ended session");
    button("Archive", head()).click();
    await wait(() => location.hash === "#/work" && button("Archived sessions"), "back in Work");
    await wait(() => $(".work-hub, .work-view")?.innerText.includes("notes") && !$('[data-session-id="ws_work1"]'), "archived session left the list");
    button("Archived sessions").click();
    const row = await wait(() => $('[data-archived-session="ws_work1"]'), "archived list");
    check(row.textContent.includes("Notes cleanup"), "archived name");
    button("Delete", row).click();
    const question = sheet("Delete this session?");
    check(question.textContent.includes("The project folder") && question.scrollWidth <= question.clientWidth + 1, "what stays");
    button("Delete session", question).click();
    await wait(() => !$('[data-archived-session="ws_work1"]') && sheet("Archived sessions").textContent.includes("No archived sessions."), "deleted");
    return "ok";
  } finally { window.fetch = original; }
})()
