(async () => {
  const expect = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const until = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > until) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const q = sel => document.querySelector(sel);
  const dialog = () => q("#chat-notebook[open]");
  const button = label => [...dialog().querySelectorAll("button")].find(b => b.textContent.trim() === label);
  const real = window.fetch, writes = [];
  window.fetch = async (input, init = {}) => {
    const path = new URL(input?.url || input, location.href).pathname;
    if (!path.includes("/memory") || !path.startsWith("/api/agents/")) return real(input, init);
    expect(new Headers(init.headers).get("X-Eva-Agent") === "active" && init.redirect === "error", "guard");
    if (path.endsWith("/recap")) {
      expect(JSON.parse(init.body).thread_id === "current", "wrong thread");
      return Response.json({pairs:1, summary:{current:"Friday",changed:"<img>Monday"},quote:"Use Friday."});
    }
    if (init.method === "PUT") {
      writes.push(JSON.parse(init.body));
      return Response.json({ok:true});
    }
    return Response.json({revision:8,memory:{preferences:"Short",facts:"Fixed"}});
  };
  location.hash = "#/";
  await wait(() => q("#chat-plus"), "composer");
  q("#chat-plus").click();
  (await wait(() => boxKit.row("chat-plus","notebook"), "menu option")).click();
  await wait(() => dialog()?.querySelector("textarea"), "memory");
  expect(q("#chat-notebook textarea").value === "Short", "saved preference");
  button("Cancel").click();
  await wait(() => !q("#chat-notebook"), "cancel");
  const {openNotebook, quietRecaps, quiet} = await import("/ui/chat-notebook.js");
  let next, count = 0, last = null, resolve;
  const local = quietRecaps((fn, ms) => {
    expect(ms === 60000, "idle interval");
    next = fn;
  }, () => {next = null;});
  local.watch({key:"one", idle:()=>last, read:async () => {
    count++;
    if (count === 2) await new Promise(done => {resolve = done;});
    return {pairs:1,quote:"Friday"};
  }});
  await next();
  expect(!count, "busy chat");
  last = 1;
  await next();
  await next();
  expect(count === 1 && local.cached("one")?.quote === "Friday" && !local.cached("two"), "one summary per reply");
  last = 2;
  expect(!local.cached("one"), "old correction");
  const pending = next();
  local.visit("two");
  resolve();
  await pending;
  expect(!next && !local.cached("one") && !local.enabled("one") && !writes.length, "late recap");

  openNotebook({agent:"eva",name:"Eva",thread:"current",local:true,current:()=>true,saved:()=>{},quietChat:{key:"one",idle:()=>1}});
  const opt = await wait(() => dialog()?.querySelector("input[type=checkbox]"), "quiet option");
  expect(!opt.checked && !quiet.enabled("one"), "idle review opt-in");
  opt.click();
  expect(quiet.enabled("one"), "idle review on");
  opt.click();
  expect(!quiet.enabled("one"), "idle review off");
  (await wait(() => button("Recap this chat"), "local recap")).click();
  (await wait(() => button("Add my words to the draft"), "quote")).click();
  expect(!writes.length && !dialog().querySelector("img") && dialog().textContent.includes("<img>Monday"), "untrusted recap");
  expect(dialog().scrollWidth <= dialog().clientWidth + 1, "overflow");
  button("Save memory").click();
  await wait(() => writes.length === 1 && !q("#chat-notebook"), "explicit save");
  expect(writes[0].revision === 8 && writes[0].facts === "Fixed\nUse Friday." && writes[0].preferences === "Short", "quote only");
  window.fetch = real;
  return "ok";
})();
