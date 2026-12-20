(async () => {
  const expect = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const until = performance.now() + 7000;
    while (!probe()) {
      if (performance.now() > until) throw new Error(why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const q = selector => document.querySelector(selector);
  const button = (parent, name) => [...document.querySelectorAll(parent + " button")].find(b => b.textContent.trim() === name);
  const action = name => button("dialog[open]", name);
  const prior = window.fetch;
  const posts = [];
  let delayStatus = false;
  let releaseStatus;
  const delayed = new Promise(resolve => { releaseStatus = resolve; });
  window.fetch = async (path, opts = {}) => {
    if (opts.method === "POST") posts.push({ path, data: JSON.parse(opts.body) });
    // A provider can be saved before the next background status read
    // completes. The controls must already refer to the verified process.
    if (path.endsWith("/model-router/provider") && posts.at(-1)?.data.label === "Second download") delayStatus = true;
    if (delayStatus && path.endsWith("/engine")) {
      delayStatus = false;
      const response = await prior(path, opts);
      await delayed;
      return response;
    }
    return prior(path, opts);
  };
  location.hash = "#/models?tab=local";
  await wait(() => button("#local-servers", "Connect") && button("#local-library", "Download"), "server and library");
  const fits = () => {
    const box = q(".local-layout");
    expect(box.scrollWidth <= box.clientWidth + 1, "local models overflow");
    const modal = q("dialog[open]");
    if (modal) expect(modal.scrollWidth <= modal.clientWidth + 1, "local dialog overflow");
  };
  fits();
  q("#local-add").click();
  q("#local-address").value = "9999";
  action("Check server").click();
  await wait(() => q("dialog[open] .library-feedback")?.textContent.includes("preview"), "server error missing");
  q("#local-address").value = "11434";
  q("#local-address").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
  await wait(() => q("#local-model")?.options.length === 2, "advertised models");
  q("#local-model").selectedIndex = 1;
  q("#local-model").dispatchEvent(new Event("change"));
  q("dialog[open] #local-name").value = "Local chat";
  fits();
  action("Add model").click();
  await wait(() => action("Done"), "save local model");
  const last = posts.at(-1);
  expect(last.path === "/api/local/model-router/provider" && last.data.model === "llama3.2:3b"
    && last.data.base_url === "http://127.0.0.1:11434/v1" && last.data.keyless
    && !last.data.set_default && !last.data.apply_to_all_agents && !("api_key" in last.data), "incorrect connection");
  action("Done").click();
  await wait(() => q("#local-servers")?.textContent.includes("Local chat"), "new connection not listed");
  button("#local-servers", "Connect").click();
  await wait(() => q("#local-model"), "rescan existing connection");
  q("#local-model").selectedIndex = 1;
  q("#local-model").dispatchEvent(new Event("change"));
  expect(q("dialog[open] #local-name").disabled && action("Use in Chat") && !action("Add model"), "duplicate connection");
  action("Close").click();
  const search = q("#local-search");
  search.value = "32B";
  search.dispatchEvent(new Event("input"));
  expect(document.querySelectorAll("#local-library .local-row").length === 1, "duplicate download variants");
  button("#local-library", "Download").click();
  expect(q("dialog[open]").textContent.includes("Apache-2.0"), "license hidden");
  fits();
  action("Download").click();
  await wait(() => button("#local-library", "Remove"), "download did not finish");
  expect(!posts.some(p => p.path.endsWith("/start")), "download started a process without asking");
  button("#local-library", "Remove").click();
  action("Cancel").click();
  expect(button("#local-library", "Remove"), "cancel removed model");
  if (button("#local-runtime", "Install")) {
    button("#local-runtime", "Install").click();
    action("Install").click();
    await wait(() => button("#local-library", "Start"), "engine progress");
  }
  button("#local-library", "Start").click();
  q("#local-context").value = "8192";
  q("dialog[open] #local-name").value = "My download";
  fits();
  action("Start").click();
  await wait(() => button("#local-servers", "Stop") && q("#local-servers").textContent.includes("My download"), "managed model");
  expect(!button("#local-library", "Remove"), "running model can be removed");
  const managed = posts.at(-1).data;
  expect(managed.provider === "eva_local" && !managed.keyless && !("api_key" in managed)
    && managed.model === posts.at(-2).data.model_id, "wrong local launch");
  search.value = "";
  search.dispatchEvent(new Event("input"));
  const before = posts.length;
  button("#local-library", "Switch").click();
  expect(q("dialog[open]").textContent.includes(managed.model), "missing model to stop");
  action("Cancel").click();
  expect(posts.length === before, "cancel triggered a request");
  button("#local-library", "Switch").click();
  q("dialog[open] #local-name").value = "Second download";
  fits();
  action("Switch model").click();
  await wait(() => q("#local-servers").textContent.includes("Second download"), "model did not switch");
  const change = posts.findLast(p => p.path.endsWith("/start")).data;
  expect(change.model_id !== managed.model && change.replace.model_id === managed.model
    && change.replace.pid === 42 && change.replace.started_at === 1, "wrong target for replacement");
  search.value = "32B";
  search.dispatchEvent(new Event("input"));
  button("#local-servers", "Stop").click();
  expect(q("dialog[open]").textContent.includes(change.model_id), "stop review shows old model");
  action("Stop server").click();
  await wait(() => !button("#local-servers", "Stop") && button("#local-library", "Start"), "server did not stop");
  releaseStatus();
  await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  expect(!button("#local-servers", "Stop"), "an older status revived the stopped model");
  const stop = posts.findLast(p => p.path.endsWith("/stop")).data.expected;
  expect(stop.model_id === change.model_id && stop.pid === 42 && stop.started_at === 1, "wrong target for stop");
  button("#local-library", "Remove").click();
  action("Remove download").click();
  await wait(() => button("#local-library", "Download"), "stale installed state");
  fits();
  return "ok";
})()
