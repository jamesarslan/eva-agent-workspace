// Real loopback preview, no replaced responses. Record only action names.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const dialog = () => $("#agent-profile-dialog[open]");
  const wait = async (probe, why) => {
    const end = performance.now() + 4500;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const check = (v, why) => { if (!v) throw new Error(why); };
  const click = text => {
    const button = [...dialog().querySelectorAll("button")].find(el => el.textContent === text);
    check(button && !button.disabled, "missing " + text);
    button.click();
  };
  const report = async () => (await fetch("/api/local/model-connections")).json();
  const actions = [], unexpected = [];
  window.fetch = (url, opts = {}) => {
    const u = new URL(url, location.href);
    if (u.origin !== location.origin) {
      unexpected.push("remote");
      throw new Error("external request");
    }
    if ((opts.method || "GET") !== "GET") {
      if (u.pathname !== "/api/local/agent-profiles") unexpected.push("write");
      else actions.push(JSON.parse(opts.body).action);
    }
    return original(url, opts);
  };
  try {
    location.hash = "#/models";
    await wait(() => $("#models-add-provider-btn") && $("#agent-profiles:not([hidden])"), "Models");
    const info = await report();
    check(info.sign_in_preview && !info.vendor_profiles.length, "preview claimed a real account");
    const add = async (agent, method, label) => {
      $("#models-add-provider-btn").click();
      $('[data-provider="' + agent + '"]').click();
      await wait(() => $("#agent-profile-label"), "missing " + agent);
      check(dialog().innerText.includes("Preview only"), "sign-in looked live");
      $("#agent-profile-label").value = label;
      if (method === "Link and check") click("Existing sign-in");
      click(method);
      if (method !== "Link and check") {
        await wait(() => dialog()?.innerText.includes("Finish preview"), "preview step");
        check(!dialog().querySelector("a, code, input, .cmd-row") &&
          dialog().scrollWidth <= dialog().clientWidth + 1, "unexpected link, code, command or overflow");
        click("Finish preview");
      }
      await wait(() => !dialog() && !$("#agent-profiles").inert &&
        $("#agent-profiles").textContent.includes(label + " is ready in this preview."), "incomplete sample");
    };
    await add("codex", "Browser", "Studio");
    await add("codex", "Device code", "On the road");
    await add("codex", "Link and check", "Existing");
    $("#models-add-provider-btn").click();
    $('[data-provider="codex"]').click();
    await wait(dialog, "second Codex sign-in");
    check(dialog()?.querySelector('[data-method="device"]:enabled') && !dialog().querySelector('[data-method="check"]'),
      "add sign-in reused a linked account");
    click("Existing sign-in");
    check(dialog().querySelector('[data-method="check"]:disabled') && dialog().innerText.includes("Existing"),
      "already linked account could be added again");
    click("Cancel");
    await add("omp", "Sign in with ChatGPT", "Notes");
    await add("pi", "Device code", "Travel");
    await add("claude", "Sign in with Claude", "Writing");
    await add("freehand", "Sign in with ChatGPT", "Research");
    const {vendor_profiles: profiles} = await report();
    check(profiles.length === 7 && new Set(profiles.map(r => r.id)).size === 7 &&
      profiles.every(r => !r.preferred && r.ready && r.billing === "Preview only"), "wrong profile list");
    check(actions.length === 14 && actions.every(a => ["add", "check", "preview_sign_in"].includes(a)) &&
      unexpected.length === 0, "started a real login or changed other settings");
    return "ok";
  } finally { window.fetch = original; }
})()
