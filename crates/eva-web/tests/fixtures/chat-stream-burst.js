(async () => {
  const expect = (ok, why) => { if (!ok) throw new Error(why); };
  const q = selector => document.querySelector(selector);
  const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
  async function wait(fn, why) {
    const until = performance.now() + 7000;
    while (!fn()) {
      if (performance.now() > until) throw new Error(why);
      await frame();
    }
  }
  const original = window.fetch;
  let controller;
  const encoder = new TextEncoder();
  const encode = (name, data) => "event: " + name + "\ndata: " + JSON.stringify(data) + "\n\n";
  window.fetch = async (target, options) => {
    const url = new URL(target, location.href);
    expect(url.origin === location.origin, "external fetch");
    if (/\/chat\/(routed\/)?stream$/.test(url.pathname)) {
      return new Response(new ReadableStream({ start(c) { controller = c; } }),
        { headers: { "content-type": "text/event-stream" } });
    }
    return original(target, options);
  };
  try {
    location.hash = "#/";
    await wait(() => q("#chat-model-picker") && !q("#chat-input").disabled && q("#chat-composer-mode:not(.is-loading)"), "missing composer");
    const input = q("#chat-input");
    input.value = "Check the sample notes.";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await wait(() => !q("#chat-send-btn").disabled, "send blocked");
    q("#chat-send-btn").click();
    await wait(() => controller && q("#chat-streaming-body"), "no stream");
    const body = q("#chat-streaming-body");
    const host = q("#view-host");
    let paints = 0;
    const mutations = new MutationObserver(records => paints += records.filter(r => r.addedNodes.length).length);
    mutations.observe(body, { childList: true });
    const text = Array.from({ length: 180 }, (_, i) => "Paragraph **" + i + "**.\n\n");
    controller.enqueue(encoder.encode(text.map(delta => encode("delta", { delta })).join("")));
    await wait(() => body.textContent.includes("179"), "lost pieces");
    await frame();
    mutations.disconnect();
    const remaining = () => host.scrollHeight - host.clientHeight - host.scrollTop;
    expect(remaining() < 15, "reply did not follow the latest text");
    expect(paints === 1 && host.scrollTop > 500, "reply redrawn per piece or too short to scroll");
    expect(body.querySelectorAll("strong").length === text.length, "lost markdown between pieces");
    // A small scroll back also means the person has stopped following.
    const reading = host.scrollTop - 24;
    host.scrollTop = reading;
    await frame();
    controller.enqueue(encoder.encode(encode("delta", { delta: "Last sentence." })));
    await wait(() => body.textContent.includes("Last sentence."), "new piece missing");
    await frame();
    expect(Math.abs(host.scrollTop - reading) < 3, "new piece forced scrolling");
    const jump = () => q("#chat-jump-latest");
    await wait(() => jump()?.getClientRects().length, "no way back to newest text");
    host.scrollTop = 90;
    await frame();
    controller.enqueue(encoder.encode(encode("delta", { delta: " Done." })));
    await wait(() => body.textContent.includes("Done."), "new piece missing after scrolling further up");
    await frame();
    expect(Math.abs(host.scrollTop - 90) < 3, "new piece forced scrolling at the start");
    controller.enqueue(encoder.encode(encode("reply", {
      reply: { id: 213, sender: "assistant", content: text.join("") + "Last sentence. Done.", turn_id: "stream-1" }
    })));
    controller.close();
    await wait(() => !q("#chat-streaming-body"), "stream did not end");
    await frame();
    expect(Math.abs(host.scrollTop - 90) < 3, "final reply forced scrolling");
    await wait(() => jump() && !jump().hidden, "lost latest button");
    jump().focus();
    jump().click();
    await wait(() => remaining() < 15 && jump().hidden, "jump did not reach latest");
    expect(document.activeElement === q("#chat-input"), "hiding Latest dropped keyboard focus");
    return "ok";
  } finally { window.fetch = original; }
})()
