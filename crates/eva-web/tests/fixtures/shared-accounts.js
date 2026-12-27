// The API accounts use real preview state. Only the account that holds the default says so.
(async () => {
  const expect = (ok, message) => { if (!ok) throw new Error(message); };
  const wait = async (probe, label) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("Missing " + label);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const request = async (path, body) => {
    const res = await fetch(path, body ? {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
    } : {});
    expect(res.ok, "Request failed for " + path);
    return res.json();
  };
  const connections = () => request("/api/local/model-connections");
  const row = name => document.querySelector('.model-account-row[aria-label="' + name + '"]');
  const dialog = () => document.querySelector(".model-account-dialog[open]");
  const action = (root, label) => Array.from(root?.querySelectorAll("button") || [])
    .find(el => el.textContent === label && !el.disabled);
  await request("/api/preview/shared-model", {});
  const example = await request("/api/local/model-router/provider", {
    label: "Budget", provider: "openai_compat", model: "example/small",
    reasoning_effort: "max", set_default: false,
  });
  expect(example.preview && example.id, "missing example");
  const accountId = "shared:" + example.id;
  const make = "Make default for chats";
  const holds = (name, text) => (row(name)?.querySelector(".account-default")?.textContent || "") === text;
  const offers = name => Boolean(row(name)?.querySelector("[data-make-default]:not([hidden])"));
  const first = "Studio Router", other = "Budget";
  const writes = [], external = [];
  const original = window.fetch;
  window.fetch = (input, options) => {
    const url = new URL(input, location.href);
    if (url.origin !== location.origin) {
      external.push(url.origin);
      return Promise.reject(new Error("Unexpected external request"));
    }
    if ((options?.method || "GET") !== "GET") writes.push([options.method, url.pathname]);
    return original(input, options);
  };
  try {
    location.hash = "#/models";
    await wait(() => offers(other), "default action");
    expect(holds(first, "Default for chats and Work") && holds(other, "") && !offers(first), "first default");
    expect(document.querySelectorAll("#model-accounts .model-account-row").length === 2, "duplicate shared accounts");
    expect(!writes.length, "unexpected write");
    action(row(other), make).click();
    // New chats move to it. Work keeps the model it had, and both rows say so.
    await wait(() => holds(other, "Default for chats") && holds(first, "Default for Work"), "refresh after switch");
    expect(offers(first) && !offers(other), "the default action is on the wrong account");
    const now = (await request("/api/local/model-menu")).current;
    expect(now.chat.account === accountId && now.work.account !== accountId, "wrong default: " + JSON.stringify(now));
    action(row(first), "Remove").click();
    await wait(() => action(dialog(), "Cancel"), "review before removal");
    expect(dialog().innerText.includes(first), "wrong account on removal");
    action(dialog(), "Cancel").click();
    await wait(() => !dialog() && action(row(first), "Remove"), "cancelled removal");
    expect(writes.length === 1 && (await connections()).model_connections.length === 2, "cancel removed an account");
    action(row(first), "Remove").click();
    await wait(() => action(dialog(), "Remove"), "remove action");
    action(dialog(), "Remove").click();
    await wait(() => !dialog() && !row(first) && row(other)?.textContent.includes("Default for chats"), "remove & refresh");
    const left = await connections();
    expect(left.model_connections.length === 1, "removed the active provider");
    expect(JSON.stringify(writes) === JSON.stringify([
      ["POST", "/api/local/model-menu"], ["DELETE", "/api/local/model-router/provider/studio-router"],
    ]) && !external.length, "extra requests");
    expect(document.documentElement.scrollWidth <= innerWidth + 1, "account row overflows");
    return "ok";
  } finally { window.fetch = original; }
})()
