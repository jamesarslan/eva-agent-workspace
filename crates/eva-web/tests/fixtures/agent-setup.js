// Release links are inspected only. This fixture never navigates away or downloads a file.
(async () => {
  const { agentSetup } = await import("/ui/agent-setup.js");
  const { fetchHealth } = await import("/ui/api.js");
  const check = (v, why) => { if (!v) throw new Error(why); };
  const file = (id, suffix) => {
    const project = id === "pi" ? "earendil-works/pi" : "can1357/oh-my-pi";
    const version = id === "pi" ? "1.10.0" : "19.6.1";
    const name = id + "-" + suffix;
    return { name, version, bytes: 62081072, sha256: "a".repeat(64),
      url: "https://github.com/" + project + "/releases/download/v" + version + "/" + name };
  };
  const info = { os: "windows", arch: "x86_64", omp: file("omp", "windows-x64.exe"),
    pi: file("pi", "windows-x64.zip"), omp_shared: false };
  const rows = ["omp", "pi"].map(id => ({ id, available: true, supports_chat: false }));
  const next = { agent_setup: { ...info, omp_shared: true },
    available_agents: rows.map(a => ({ ...a, supports_chat: true })) };
  const original = window.fetch;
  const calls = [];
  let count = 0, pending, received;
  const fixture = document.createElement("section");
  fixture.className = "panel";
  // Mount in the same page column as the real Models and Setup panels.
  // The first body column is the compact navigation rail.
  document.getElementById("view-host").replaceChildren(fixture);
  const mount = settings => {
    const view = agentSetup({ settings, onRecheck: data => { count++; received = data; } });
    fixture.replaceChildren(view);
    check(!view.open, "setup must start collapsed");
    view.open = true;
    view.querySelectorAll("details").forEach(d => d.open = true);
    return view;
  };
  const settled = async btn => {
    for (let n = 0; btn.disabled && n < 100; n++) await new Promise(resolve => setTimeout(resolve, 10));
    check(!btn.disabled, "unfinished recheck");
  };
  window.fetch = async (target, options = {}) => {
    const u = new URL(target, location.href);
    if (u.origin !== location.origin || (options.method || "GET") !== "GET") {
      calls.push("unexpected request");
      throw new Error("unexpected request");
    }
    if (u.pathname === "/api/health") return Response.json({ trial: true });
    if (u.pathname !== "/api/settings/harness") return original(target, options);
    calls.push(u.pathname);
    return new Promise(resolve => { pending = () => resolve(Response.json(next)); });
  };
  try {
    const legacy = mount({ available_agents: rows });
    check(!legacy.querySelector("a") && legacy.textContent.includes("no download guide"), "older daemon fallback");
    const unsafe = mount({ harnesses: rows, agent_setup: { ...info,
      omp: { ...info.omp, url: info.omp.url + "?other=1" },
      pi: { ...info.pi, url: info.pi.url.replace("github.com", "example.com") } } });
    check(!unsafe.querySelector("a"), "unexpected link accepted");
    const win = mount({ harnesses: rows, agent_setup: info });
    const links = [...win.querySelectorAll("a")];
    check(links.length === 2 && links[0].href === info.omp.url && links[1].href === info.pi.url, "incorrect release");
    check(links.every(a => a.target === "_blank" && a.rel.includes("noreferrer")), "release navigation");
    check(win.textContent.includes("%USERPROFILE%") && win.textContent.includes("standalone pi.exe") &&
      win.textContent.includes("official Pi installer with Node.js") &&
      win.textContent.includes("Windows x64") && win.textContent.includes("Git Bash"), "Windows prerequisites");
    check(win.scrollWidth <= win.clientWidth + 1 && win.getBoundingClientRect().right <= innerWidth + 1, "overflow");
    if (innerWidth <= 390) {
      check([...win.querySelectorAll("summary,a,button")].every(e => e.offsetHeight >= 44), "small controls");
    }
    check(!calls.length, "opening guide made a request");
    const btn = win.querySelector("button");
    btn.click();
    btn.click();
    check(btn.disabled && calls.length === 1, "double recheck");
    pending();
    await settled(btn);
    check(count === 1 && received.agent_setup.omp_shared && win.textContent.includes("OMP and Pi detected"), "stale result");
    const expanded = win.querySelector(".agent-setup-guide");
    expanded.open = true;
    btn.click();
    pending();
    await settled(btn);
    check(count === 1 && expanded.isConnected && expanded.open && win.querySelector('[role="status"]').textContent.includes("Detected"),
      "unchanged results lost guide");
    btn.click();
    const mac = mount({ agent_setup: { os: "macos", arch: "aarch64",
      omp: file("omp", "darwin-arm64"), pi: file("pi", "darwin-arm64.tar.gz") } });
    pending();
    await settled(btn);
    check(count === 1 && mac.textContent.includes("macOS ARM64") && mac.textContent.includes("~/.local/bin/omp") &&
      mac.textContent.includes("~/.pi/agent/bin/pi"), "late response after leaving");
    await fetchHealth();
    const trial = mount({ agent_setup: { os: "linux", arch: "x86_64",
      omp: file("omp", "linux-x64"), pi: file("pi", "linux-x64.tar.gz") } });
    check(trial.textContent.includes("Linux x64") && trial.textContent.includes("home/.local/bin/omp") &&
      trial.textContent.includes("home/.pi/agent/bin/pi") && !trial.textContent.includes("~/"), "trial isolation");
    check(calls.length === 3 && calls.every(c => c === "/api/settings/harness"), "unexpected action");
    return "ok";
  } catch (e) { return e.message; }
  finally { window.fetch = original; }
})();
