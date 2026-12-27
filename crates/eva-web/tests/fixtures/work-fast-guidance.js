// The second Enter can arrive before Work has put the first message in its queue.
(async () => {
  const { until } = boxKit, original = window.fetch;
  const input = () => document.querySelector("#work-composer-input");
  const check = (v, why) => { if (!v) throw Error(innerWidth + "px: " + why); };
  const enter = (opts = {}) => input().dispatchEvent(new KeyboardEvent("keydown", {
    key: "Enter", cancelable: true, bubbles: true, ...opts,
  }));
  const posts = [], guides = [];
  let release, stops = 0;
  window.fetch = async (target, init = {}) => {
    const url = new URL(target?.url || target, location.href);
    check(url.origin === location.origin, "external contact");
    const match = url.pathname.match(/^\/api\/local\/work-sessions\/(ws_fast_\w+)(.*)$/);
    if (!match) return original(target, init);
    const [, id, path] = match;
    const session = { id, title: "Check notes", harness: "eva", project_name: "demo-repo",
      status: "running", live: true, trust_mode: "strict", native_tools: true,
      capabilities: { queue: true, steer: true, interrupt: true } };
    if (!path) return Response.json({ session, events: [], events_last_seq: 0, queue: [] });
    if (path === "/events") return new Response(new ReadableStream(), { headers: { "content-type": "text/event-stream" } });
    if (path === "/input") {
      const request = JSON.parse(init.body);
      check(request.mode === "queue", "first Enter skipped the queue");
      posts.push(request);
      await new Promise(resolve => { release = resolve; });
      if (id.endsWith("_error")) throw Error("offline");
      return Response.json({ session, queue: [
        { id: "another", message: "Other message", mode: "queue" },
        { ...request, id: "own" },
      ] });
    }
    if (path.startsWith("/queue/")) {
      guides.push([id, path]);
      return Response.json({ session, queue: [{ id: "own", mode: "next", message: "Check both" }] });
    }
    if (path === "/interrupt") { stops++; return Response.json({ session }); }
    return original(target, init);
  };
  const begin = async name => {
    const before = input();
    release = null;
    location.hash = "#/work/s/ws_fast_" + name;
    await until(() => input() && input() !== before && !input().disabled &&
      document.querySelector("[data-work-now]")?.innerText.includes("Working"), "session " + name);
    input().focus();
    input().value = "Check both";
    input().dispatchEvent(new Event("input", { bubbles: true }));
    enter();
    check(!input().value && input().readOnly && document.activeElement === input(), "second Enter would be lost " +
      [name, input().value, input().readOnly, input().disabled, input().placeholder, document.activeElement.id,
        document.querySelector("[data-composer-steer]")?.title, document.querySelector(".work-composer-error")?.innerText]);
  };
  const finish = async () => {
    await until(() => release, "first POST");
    release();
    await until(() => input() && !input().readOnly && !input().disabled, "composer ready again");
  };
  try {
    await begin("once");
    enter(); enter();
    await finish();
    check(guides.length === 1 && guides[0][1] === "/queue/own/guide", "wrong queue row or duplicate");
    await begin("modified");
    enter({ repeat: true }); enter({ isComposing: true }); enter({ altKey: true }); enter({ shiftKey: true });
    await finish();
    await begin("error");
    enter();
    await finish();
    check(input().value === "Check both", "failed request lost the draft");
    await begin("stop");
    enter();
    await until(() => release, "request before Stop");
    input().dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await until(() => stops === 1, "stop");
    await finish();
    await begin("leave");
    enter();
    await until(() => release, "request before leaving");
    location.hash = "#/work";
    await until(() => !input(), "left session");
    release();
    await new Promise(resolve => requestAnimationFrame(resolve));
    check(posts.length === 5 && guides.length === 1 && stops === 1, "stale guidance or restart");
    return "ok";
  } finally { window.fetch = original; }
})()
