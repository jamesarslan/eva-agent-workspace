// The preview provides the source list. Keep all changes and searches inside this page.
(async () => {
  const q = s => document.querySelector(s);
  const check = (v, why) => { if (!v) throw Error(why); };
  const wait = async (probe, label) => {
    for (let i = 0; i < 250; i++) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 16));
    }
    throw Error("Missing " + label);
  };
  const PATH = "/api/settings/web-search";
  const settings = await (await fetch(PATH)).json();
  const original = window.fetch, writes = [];
  window.fetch = async (input, init = {}) => {
    if (new URL(input.url || input, location.href).pathname !== PATH) return original(input, init);
    if (init.method === "PUT") {
      const body = JSON.parse(init.body);
      writes.push(body);
      if (body.searxng_url.includes("?")) return Response.json({ error: "Remove the query." }, { status: 422 });
      check(body.expected.sources === settings.sources && body.expected.searxng_url === settings.searxng_url,
        "saving without confirming the source and address on screen");
      settings.resume_sources = body.sources === "off"
        ? (settings.sources === "off" ? settings.resume_sources : settings.sources) : null;
      Object.assign(settings, { sources: body.sources, searxng_url: body.searxng_url });
      settings.known.find(x => x.id === "searxng").ready = Boolean(settings.searxng_url);
      settings.order = settings.sources === "off" ? [] : settings.known
        .filter(x => x.ready && (settings.sources !== "own" || x.own))
        .sort((a, b) => Number(b.id === settings.sources) - Number(a.id === settings.sources))
        .map(x => x.title);
    }
    return Response.json(settings);
  };
  const panel = () => q("#settings-web-search-panel");
  const mode = () => q("#web-search-sources");
  const address = () => q("#web-search-searxng");
  const save = () => q(".web-search-address button");
  const test = () => q("#web-search-try");
  const fits = () => {
    for (const node of [panel(), q(".settings-cat-pane"), q(".web-search-address")]) {
      check(node.clientWidth && node.scrollWidth <= node.clientWidth + 1, "search settings overflow at " + innerWidth);
    }
  };
  const type = value => {
    address().value = value;
    address().dispatchEvent(new Event("input", { bubbles: true }));
  };
  const choose = async value => {
    const before = writes.length;
    panel().querySelector(".custom-select-trigger").click();
    q('.select-popover:not([hidden]) [role=option][data-value="' + value + '"]').click();
    await wait(() => writes.length === before + 1 && !mode().disabled && mode().value === value, "mode " + value);
  };
  const store = async url => {
    const before = writes.length;
    type(url);
    check(test().disabled, "test would use an unsaved address");
    save().click();
    await wait(() => writes.length === before + 1 && !address().disabled, "address save");
  };
  try {
    q("#settings-cat-connections").click();
    await wait(() => panel()?.offsetWidth, "web search panel");
    check(panel().innerText.includes("hosted Kitesurf"), "missing hosted page disclosure");
    check(mode().value === "auto" && panel().innerText.includes("public fallbacks"), "missing automatic fallback");
    q(".web-search-setup summary").click();
    for (const words of ["eva setup --batteries balanced", "eva batteries install searxng firecrawl", "Firecrawl Local", "JSON", "search terms"]) {
      check(panel().innerText.includes(words), "missing " + words);
    }
    fits();
    const url = "http:" + "//127.0.0.1:8080";
    await choose("off");
    check(test().disabled && !q(".web-search-setup"), "setup suggested while search was off");
    await store(url);
    check(mode().value === "off" && test().disabled && !q(".web-search-setup"), "saving reenabled search or suggested setup again");
    await choose("searxng");
    check(q("#web-search-order").innerText.startsWith("SearXNG") && panel().innerText.includes("recommended") &&
      !q(".web-search-setup"), "missing SearXNG priority or unexpected setup");
    type("");
    const count = writes.length;
    q(".web-search-address").requestSubmit();
    check(save().disabled && mode().value === "searxng" && count === writes.length && address().getAttribute("aria-invalid") === "true",
      "removing a required address silently changed search");
    await choose("own");
    check(address().value === "" && writes.at(-1).searxng_url === url, "changing modes applied or discarded a draft");
    await store("");
    check(test().disabled && mode().value === "own" && !q("#web-search-order"), "missing own service led to a public search");
    await store(url + "?query");
    check(address().value.endsWith("?query") && q("#settings-web-search-panel [role=alert]"), "invalid address was lost");
    await store(url);
    check(window.searchTrials === 0 && q("#web-search-order").innerText === "SearXNG" && !test().disabled, "setup sent a query or ignored own-only mode");
    fits();
    test().click();
    await wait(() => panel().innerText.includes("SearXNG answered"), "requested test result");
    // Load Tools for the first time with search already off, just like reopening a tab.
    await choose("off");
    const { toolsFront } = await import("/ui/tools-front.js");
    const tools = toolsFront(() => {});
    document.body.append(tools);
    const toggle = () => tools.querySelector('input[aria-label="Web search"]');
    await wait(() => toggle() && !toggle().disabled, "saved source available");
    check(!toggle().checked, "search unexpectedly enabled");
    toggle().click();
    await wait(() => settings.sources !== "off" && toggle().checked && !toggle().disabled, "search switched on");
    check(settings.sources === "own" && settings.searxng_url === url && writes.at(-1).expected.resume_sources === "own",
      "switching back on allowed public fallbacks or replaced the server");
    toggle().click();
    await wait(() => settings.sources === "off" && !toggle().disabled, "search switched off again");
    tools.remove();
    settings.resume_sources = null;
    const old = toolsFront(() => {});
    await wait(() => old.textContent.includes("Choose source"), "explicit choice for an old file");
    check(!old.querySelector('input[aria-label="Web search"]') && settings.sources === "off",
      "forgotten source silently changed to automatic");
    settings.enabled = false;
    await choose("duckduckgo");
    check(test().disabled && !q("#web-search-order") && window.searchTrials === 1, "web tools disabled by host allowed a test");
    return "ok";
  } finally { window.fetch = original; }
})()
