// Test the real browser channel in isolation. No provider, app login or API request.
(async () => {
  const { openRouterApproval, acceptsLocalReturn, validApprovalCode } = await import("/ui/openrouter-browser.js");
  const check = (v, why) => { if (!v) throw new Error(why); };
  const path = location.pathname + location.search + location.hash;
  for (const address of ["https://example.com/app/", "http://localhost.example.com/app/",
    "http://localhost:3080/other", "http://127.0.0.1:3080/app/remote/"]) {
    check(!acceptsLocalReturn(new URL(address)), "remote or non-app origin");
  }
  for (const code of ["", "https://example.com/code", "c d", "x".repeat(2049), false, "ü", "?q=a", "a\0b"]) {
    check(!validApprovalCode(code), "invalid approval code");
  }
  const collected = [];
  const secret = document.createElement("input"), submit = document.createElement("button");
  const docs = "https://openrouter.ai/auth?code_challenge=" + "a".repeat(43) + "&code_challenge_method=S256";
  let approval;
  const args = { url: docs, secret, submit, shared: true, complete: (code) => {
    collected.push(code);
    approval.close();
  } };
  approval = openRouterApproval(args);
  check(!approval.automatic() && approval.element.querySelector("a").href === docs, "preview uses code");
  check(approval.element.textContent.includes("Check the account") &&
    approval.element.textContent.includes("approval code"), "missing remote account guidance");
  approval.close();
  history.replaceState(null, "", "/app/");
  try {
    approval = openRouterApproval(args);
    document.body.append(approval.element);
    const $ = (s) => approval.element.querySelector(s);
    const params = () => new URL($("a").href).searchParams;
    const state = () => params().get("state");
    const contact = async (target, value) => {
      const sender = new BroadcastChannel("eva-openrouter-" + target);
      sender.postMessage(value);
      await new Promise(resolve => setTimeout(resolve, 40));
      sender.close();
    };
    check(approval.automatic() && submit.hidden && !secret.required, "local method");
    check(params().get("callback_url") === location.origin + "/app/openrouter.html" &&
      params().size === 4 && /^[0-9a-f]{32}$/.test(state()), "exact same origin and no billing prefill");
    const initial = state();
    $("#openrouter-trial").click();
    check(params().get("limit") === "5" && params().get("expiration") === "1-day" &&
      initial !== state(), "bounded prefill only by choice");
    const second = state();
    await contact(initial, { state: initial, code: "stale" });
    await contact(second, { state: initial, code: "unrelated" });
    await contact(second, { state: second, code: "invalid code" });
    const [automatic, manual] = approval.element.querySelectorAll(".seg-btn");
    manual.click();
    check(!approval.automatic() && !submit.hidden && secret.required &&
      !params().has("callback_url") && !params().has("state"), "headless fallback");
    await contact(second, { state: second, code: "after-switch" });
    secret.value = "unsent";
    automatic.click();
    check(!secret.value && state() !== second && collected.length === 0, "fresh return, discarded code");
    const current = state();
    await contact(current, { state: current, code: "valid-answer" });
    await contact(current, { state: current, code: "duplicate" });
    check(collected.length === 1 && collected[0] === "valid-answer", "one live return");
    check(!$("a").hasAttribute("href"), "closed approval");

    // The Mac app opens OpenRouter in the browser, so only a pasted code comes back.
    window.webkit = { messageHandlers: { eva: {} } };
    const inApp = openRouterApproval({ url: "https://openrouter.ai/auth", shared: true, secret, submit, complete: () => {} });
    delete window.webkit;
    check(!inApp.automatic() && !inApp.element.querySelector(".seg-btn") && secret.required, "the app takes a code");
    inApp.close();
  } finally {
    approval.close();
    approval.element.remove();
    history.replaceState(null, "", path);
  }
  return "ok";
})()
