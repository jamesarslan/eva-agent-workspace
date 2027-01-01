// Synthetic local accounts. Opening Tools must never opt in, start or test any server.
(async () => {
  const issues = [], posted = [];
  const original = window.fetch.bind(window);
  const control = () => document.querySelector("#enable-native");
  let enabled = false, refreshed = false;
  window.fetch = (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if (path === "/api/local/plugins") {
      refreshed = enabled;
      return Response.json({
        agents: [{ id: "eva", enabled: true, policy_accounts: ["one", "paused"] }],
        plugins: [{ id: "context7", label: "Docs", category: "docs", added: true, summary: "Reference",
          accounts: [
            { id: "one", label: "Shared", can_add_native: !enabled },
            { id: "paused", label: "Paused", can_add_native: false },
            { id: "private", label: "Private", can_add_native: true },
          ] }],
      });
    }
    if (path === "/api/local/mcp-servers") return Response.json({servers: []});
    if (path === "/api/local/plugins/enable-native" && opts.method === "POST") {
      posted.push(JSON.parse(opts.body));
      enabled = true;
      return Response.json({ enabled: 1 });
    }
    return original(url, opts);
  };
  try {
    location.hash = "#/connections";
    await boxKit.until(control, "missing Native choice");
    const area = document.querySelector(".tools-apps");
    if (posted.length || !area.innerText.includes("Shared") || /Paused|Private/.test(area.innerText)) issues.push("wrong accounts");
    if (area.scrollWidth > area.clientWidth + 1) issues.push("Native choice overflows");
    control().focus();
    control().click();
    control().click();
    await boxKit.until(() => !control() && refreshed, "Native choice did not refresh");
    if (JSON.stringify(posted) !== JSON.stringify([{accounts:["one"]}])) issues.push("wrong selection or duplicate POST");
  } finally { window.fetch = original; }
  return issues;
})()
