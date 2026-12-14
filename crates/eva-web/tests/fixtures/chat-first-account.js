// Empty local host, a slow account report, no external requests or model calls.
(async () => {
  const original = window.fetch;
  const $ = selector => document.querySelector(selector);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const writes = [];
  const profile = (n, agent, label) => ({
    id: "vp_" + String(n).repeat(32), agent, label,
    ready: true, installed: true, state: "ready", chat_allowed: true,
  });
  const primary = profile(1, "codex", "Computer");
  const extra = profile(4, "claude", "Overnight");
  const duplicate = profile(6, "codex", "Ambiguous");
  const profiles = [primary, profile(2, "omp", "Personal"), profile(3, "codex", "Studio"), extra,
    { ...profile(5, "freehand", "Unavailable"), chat_allowed: false }, duplicate, { ...duplicate }];
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    if (u.origin !== location.origin || (opts.method || "GET") !== "GET") {
      writes.push(u.pathname);
      throw new Error("unexpected request");
    }
    if (u.pathname === "/api/local/lanes") return Response.json({ lanes: [] });
    if (u.pathname === "/api/local/model-connections") {
      await new Promise(resolve => setTimeout(resolve, 200));
      return Response.json({ vendor_profiles: profiles, model_connections: [] });
    }
    if (u.pathname === "/api/dots/eva/threads") return Response.json({ threads: [] });
    if (u.pathname === "/api/dots/eva/messages") return Response.json({ messages: [], dot_id: "eva", thread_id: "" });
    return original.call(window, url, opts);
  };
  try {
    location.hash = "#/";
    const stop = performance.now() + 6000;
    while (!$(".chat-start-choice") && performance.now() < stop) {
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    const card = $("#chat-welcome");
    check(card && $(".chat-start-choice"), "expected checked accounts on first visit");
    check(!$(".chat-welcome-steps") && !$("#chat-no-model-bar"), "setup interferes with a valid account");
    check(card.querySelectorAll(".chat-start-choice").length === 4 && !card.innerText.includes("Ambiguous"),
      "unsupported or duplicate sign-in");
    const composer = $("#chat-composer-form");
    const fit = () => {
      check(document.documentElement.scrollWidth <= window.innerWidth, "page wider than screen");
      const bottom = $("#chat-welcome").getBoundingClientRect().bottom;
      const top = $("#chat-composer-form").getBoundingClientRect().top;
      check(bottom <= top + 1, "composer covers an account " + bottom + " / " + top);
    };
    check(composer && $("#chat-model-connection").value === "" && $("#chat-send-btn").disabled, "unsolicited selection");
    fit();
    const text = "Keep this draft";
    const input = $("#chat-input");
    input.value = text;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    $(".chat-start-extra summary").click();
    const button = $("#chat-use-" + extra.id);
    button.focus();
    fit();
    button.click();
    const selected = $("#chat-use-" + extra.id);
    check(selected.getAttribute("aria-pressed") === "true" && selected.getClientRects().length &&
      document.activeElement === selected, "lost the expanded selection or focus");
    check($("#chat-input").value === text && $("#chat-composer-engine").value === "claude" &&
      $("#chat-model-connection").value === extra.id && !$("#chat-send-btn").disabled, "wrong account or draft");
    fit();
    $("#chat-use-" + primary.id).click();
    check($("#chat-model-connection").value === primary.id && $("#chat-input").value === text, "second choice lost draft");
    check(!writes.length, "selecting an account should not post anything");
    return "ok";
  } catch (e) {
    return e.message;
  } finally {
    window.fetch = original;
  }
})();
