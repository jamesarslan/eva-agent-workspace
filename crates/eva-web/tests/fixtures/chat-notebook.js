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
  const {openNotebook} = await import("/ui/chat-notebook.js");
  openNotebook({agent:"eva",name:"Eva",thread:"current",local:true,current:()=>true,saved:()=>{}});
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
