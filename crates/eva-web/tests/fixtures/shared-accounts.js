// The API accounts use real preview state. One synthetic agent sign-in
// exercises the replacement review without contacting any provider.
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
    await wait(() => action(row(other), "Make default"), "default selector");
    expect(row(first)?.textContent.includes("Default") && !action(row(first), "Make default"), "first default");
    expect(document.querySelectorAll(".model-account-row").length === 2, "duplicate shared accounts");
    expect(!writes.length && row(other).textContent.includes("max"), "unexpected write or missing effort");
    action(row(other), "Make default").click();
    await wait(() => action(row(first), "Make default") && row(other)?.textContent.includes("Default"), "refresh after switch");
    const defaults = (await connections()).default_harnesses;
    for (const agent of ["eva", "omp", "pi", "freehand"]) {
      expect(defaults[agent]?.connection_id === accountId, "default lost on " + agent);
    }
    action(row(first), "Remove").click();
    await wait(() => action(dialog(), "Cancel"), "review before removal");
    expect(dialog().innerText.includes(first), "wrong account on removal");
    action(dialog(), "Cancel").click();
    await wait(() => !dialog() && action(row(first), "Remove"), "cancelled removal");
    expect(writes.length === 1 && (await connections()).model_connections.length === 2, "cancel removed an account");
    action(row(first), "Remove").click();
    await wait(() => action(dialog(), "Remove"), "remove action");
    action(dialog(), "Remove").click();
    await wait(() => !dialog() && !row(first) && row(other)?.textContent.includes("Default"), "remove & refresh");
    const left = await connections();
    expect(left.model_connections.length === 1 && left.default_harnesses.omp.connection_id === accountId,
      "removed the active provider");
    expect(JSON.stringify(writes) === JSON.stringify([
      ["PUT", "/api/local/model-router/default"], ["DELETE", "/api/local/model-router/provider/studio-router"],
    ]) && !external.length, "extra requests");
    expect(document.documentElement.scrollWidth <= innerWidth + 1, "account row overflows");

    // A vendor default and an API connection live in different sections of
    // the same list. Both sections must reflect an approved replacement.
    location.hash = "#/settings";
    await wait(() => !row(other), "left accounts");
    const agent = {
      id: "vp_" + "1".repeat(32), agent: "codex", label: "Editorial", state: "ready",
      existing: false, installed: true, ready: true, preferred: true, in_use: false,
    };
    const previous = window.fetch;
    window.fetch = async (input, options) => {
      const path = new URL(input, location.href).pathname;
      const response = await previous(input, options);
      if (path === "/api/local/model-router/default" && options?.method === "PUT") {
        expect(JSON.parse(options.body).expected_preferred === agent.id, "unreviewed sign-in");
        if (response.ok) agent.preferred = false;
      }
      if (path === "/api/local/model-router" && agent.preferred) {
        return Response.json({ ...await response.json(), active_default: { ...agent, kind: "vendor_profile" } });
      }
      if (path === "/api/local/model-connections") {
        return Response.json({ ...await response.json(), vendor_profiles: [agent] });
      }
      return response;
    };
    location.hash = "#/models";
    const signIn = () => row("Codex · Editorial");
    await wait(() => action(signIn(), "Clear default") && action(row(other), "Make default"), "preferred sign-in");
    action(row(other), "Make default").click();
    const review = document.querySelector("#shared-default-confirm");
    expect(review && review.innerText.includes(agent.label) && writes.length === 2, "missing default review");
    action(review, "Use " + other).click();
    await wait(() => row(other)?.textContent.includes("Default") && action(signIn(), "Make default"), "sign-in refresh");
    expect(!action(signIn(), "Clear default") && document.querySelectorAll(".model-account-row.is-default").length === 1,
      "stale sign-in default");
    expect(writes.length === 3 && !external.length, "unexpected account change");
    return "ok";
  } finally { window.fetch = original; }
})()
