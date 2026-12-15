(async () => {
  const { renderSettings, clearSettingsSession } = await import("/ui/view-settings.js");
  const $ = sel => document.querySelector(sel);
  const panel = () => $("#settings-messaging-panel");
  const find = label => [...panel().querySelectorAll("button")].find(b => b.textContent === label);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, label) => {
    for (let i = 0; i < 160; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    throw new Error(label);
  };
  const original = window.fetch;
  const reads = [], changes = [];
  window.fetch = (url, opts = {}) => {
    const path = new URL(url, location.href).pathname;
    if ((opts.method || "GET") !== "GET") {
      changes.push(path);
      return Promise.resolve(Response.json({}));
    }
    if (path === "/api/local/channels") reads.push(path);
    return original(url, opts);
  };
  try {
    const search = $("#settings-map-filter");
    search.value = "WhatsApp";
    search.dispatchEvent(new Event("input", { bubbles: true }));
    check(!reads.length && !panel().querySelector("input"), "inactive category fetched messaging");
    search.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", cancelable: true }));
    await wait(() => panel()?.querySelectorAll(".msg-account").length === 2, "missing sample connections");
    const providers = [...panel().querySelectorAll(".msg-provider h3")].map(n => n.innerText);
    check($("#settings-cat-messaging").getAttribute("aria-current") === "page" &&
      providers.join(",") === "Telegram,WhatsApp Business", "search routing or order");
    check(reads.length === 1 && panel().innerText.includes("Preview only") &&
      !panel().querySelector("input,form,a") && !find("Disconnect"), "preview asked for credentials");
    find("Practice commands").click();
    check(panel().innerText.includes("Offline example"), "example missing its boundary");
    const commands = ["/agents", "/agent scout", "/projects", "/project Orbit", "/watch", "/new", "/where",
      "/chats", "/switch 1", "/stop"];
    for (const command of commands) {
      const go = find("Try " + command);
      check(go && !go.disabled, command);
      go.click();
      check($(".msg-line code").textContent === command && !panel().querySelector("input,form,a,textarea"), "example data entry");
      check(panel().scrollWidth <= panel().clientWidth + 1 && document.documentElement.scrollWidth <= innerWidth + 1,
        "messaging overflow");
      if (command === "/watch") check($(".msg-line p").innerText.includes("1 of 3 verified"), "project progress");
      if (command === "/chats") check($(".msg-line p").innerText.startsWith("#3") && $(".msg-line p").innerText.includes("#1"),
        "chat numbers changed order");
    }
    check($(".msg-line p").innerText.includes("Other chats are unaffected"), "stop scope");
    find("Back").click();
    check($(".msg-line code").innerText === "/switch 1", "lost step");
    find("Try /stop").click();
    find("Start over").click();
    check(find("Try /agents") && !$(".msg-line code"), "restart failed");
    find("Exit example").click();
    check(!changes.length && reads.length === 1 && panel().querySelectorAll(".msg-account").length === 2, "practice triggered a request");
    const host = $("#main-content");
    renderSettings(host, { health: { features: [] } });
    check(!panel() && !$("#settings-cat-messaging") && $(".settings-cat-btn[aria-current=page]").id === "settings-cat-general",
      "missing capability left controls behind");
    renderSettings(host, { health: { features: ["chat_channels"] }, signedIn: false });
    $("#settings-cat-messaging").click();
    check(find("Practice commands") && !find("Add bot") && !panel().querySelector("form") && reads.length === 1,
      "unauthenticated browser read live channels");
    return "ok";
  } finally { clearSettingsSession(); window.fetch = original; }
})()
