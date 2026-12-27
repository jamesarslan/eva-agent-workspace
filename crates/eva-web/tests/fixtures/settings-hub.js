// What answers new chats is chosen on the Models page. Settings never writes it.
// Check the real settings page without writing settings to a running service.
(async () => {
  const issues = [], writes = [];
  const $ = selector => document.querySelector(selector);
  const check = (ok, issue) => { if (!ok) issues.push(issue); };
  const wait = async (probe, label) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Missing " + label);
  };
  const settings = {
    chat_engine: "retired", chat_mode: "chat",
    freehand: {
      provider: "default", model: "fixture-model", effort: "high", enable_thinking: false,
      available: true, has_acp: true, switch_on_limit: false,
      connections: [{ id: "local", name: "Local", active: true, ready: true }],
    },
    available_agents: [
      { id: "pi", label: "Pi", supports_chat: true, available: false },
      { id: "omp", label: "OMP", supports_chat: true, available: true, ready: true },
    ],
  };
  const original = window.fetch;
  window.fetch = (url, opts = {}) => {
    if (new URL(url, location.href).pathname === "/api/settings/harness") {
      if (opts.method === "PUT") {
        writes.push(JSON.parse(opts.body));
        Object.assign(settings, writes[0]);
      }
      return Promise.resolve(Response.json(settings));
    }
    if ((opts.method || "GET") !== "GET") throw new Error("Unexpected settings write");
    return original.call(window, url, opts);
  };
  const search = text => {
    const filter = $("#settings-map-filter");
    filter.value = text;
    filter.dispatchEvent(new Event("input", { bubbles: true }));
    return key => filter.dispatchEvent(new KeyboardEvent("keydown", { key, cancelable: true }));
  };
  const set = (id, value) => {
    const field = $(id);
    field.value = value;
    field.dispatchEvent(new Event("change", { bubbles: true }));
  };
  try {
    location.hash = "#/settings";
    // The page may have read the settings of the sample before this file answered.
    await wait(() => document.querySelectorAll("#settings-connected-agents [data-available-agent]").length === 2, "Chat settings");
    $("#settings-level-choice-chat").click();
    check($("#settings-level-choice-chat").getAttribute("aria-pressed") === "true", "Essentials selection");
    const categories = [...document.querySelectorAll(".settings-cat-btn")];
    check(categories.length === 7 && $("#settings-cat-messaging") && categories.every(b => b.clientWidth > 0 && b.scrollWidth <= b.clientWidth + 1 &&
      b.getBoundingClientRect().right <= innerWidth + 1), "category clipped");
    if (innerWidth <= 390) check(new Set(categories.map(b => b.offsetTop)).size === 2, "phone categories need two rows");
    search("models in the settings");
    check($(".settings-map-status").textContent.includes("All options"), "no help for advanced shortcuts");
    search("dark")("Escape");
    check($("#settings-map").hidden && !$("#settings-map-filter").value, "escape did not clear search");
    search("FreeHand")("Enter");
    check($("#settings-cat-models").getAttribute("aria-current") === "page" &&
      $("#settings-manage-models").offsetWidth && $("#settings-manage-models").hash === "#/models" &&
      $("#settings-chat-mode").offsetWidth, "Chat defaults unavailable at Essentials");
    check($("#settings-run-route-panel").hidden && $("#settings-models-order-panel").hidden, "advanced panels shown early");
    check(!$("#settings-freehand-status").textContent.includes("Not signed in") &&
      $("#settings-freehand-switch-on-limit-note").textContent.includes("immediately"),
      "misleading account status or missing live switch notice");
    check(!$("#settings-chat-engine") && $("#settings-harness-panel").innerText.includes("Models decides what answers new chats"),
      "a second place decides what answers");
    check(!$("#settings-harness-panel").innerText.split("\n").includes("null"), "an empty hint is printed");
    const inventory = $("#settings-connected-agents");
    check(!inventory.open && inventory.querySelectorAll("[data-available-agent]").length === 2, "agent availability");
    inventory.open = true;
    set("#settings-chat-mode", "plan");
    check(!writes.length && $("#settings-connected-agents").open && !$("#settings-harness-save").disabled, "draft lost or saved early");
    $("#settings-harness-save").click();
    await wait(() => $("#settings-harness-panel")?.innerText.includes("Saved engine settings"), "confirmation");
    const chosen = writes[0];
    check(writes.length === 1 && !("chat_engine" in chosen) && chosen.chat_mode === "plan" &&
      chosen.freehand.model === "fixture-model" && !chosen.freehand.enable_thinking, "unexpected preferences written");
    check($(".settings-cat-pane").scrollWidth <= $(".settings-cat-pane").clientWidth + 1, "agent panel overflow");
    $("#settings-cat-general").click();
    $("#settings-level-choice-work").click();
    $("#settings-cat-models").click();
    check($("#settings-run-route-panel").offsetWidth && $("#settings-models-order-panel").offsetWidth, "advanced panels missing");
    return issues;
  } finally { window.fetch = original; }
})()
