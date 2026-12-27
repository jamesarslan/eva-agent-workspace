// Open the Eva of another computer from its menu in the side bar and from its card. The tab is a
// stand-in, so nothing opens and nothing connects anywhere.
(async () => {
  const $ = (sel, root = document) => root.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 5000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("waiting for " + why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const button = text => [...document.querySelectorAll("dialog[open] button")].find(b => b.textContent.trim() === text);
  const tabs = [], sent = [], original = window.fetch, openTab = window.open;
  window.open = url => {
    const tab = { url, opener: window, closed: false, at: "", document: document.implementation.createHTMLDocument(""),
      location: { replace: to => { tab.at = to; } }, close: () => { tab.closed = true; } };
    tabs.push(tab);
    return tab;
  };
  window.fetch = (input, opts = {}) => {
    const { pathname } = new URL(input, location.href);
    if (opts.method === "POST" && pathname.startsWith("/api/local/open-eva")) sent.push([pathname, JSON.parse(opts.body)]);
    return original(input, opts);
  };
  try {
    // The menu of a computer in the side bar opens its Eva. The preview shows it after a look.
    const { ask } = await import("/ui/other-evas.js");
    location.hash = "#/";
    await wait(() => $(".hub"), "the side bar");
    await ask("gpu-box");
    const list = () => [...document.querySelectorAll(".hub")].find(one => one.checkVisibility());
    if (innerWidth < 720) [...document.querySelectorAll("button")].find(b => b.checkVisibility() && b.textContent.trim().startsWith("Chats")).click();
    const more = await wait(() => list() && $('[aria-label="Options for gpu-box"]', list()), "its group");
    check(!sent.length, "a list asks no computer to open");
    more.click();
    [...document.querySelectorAll(".menu-item")].find(b => b.textContent.trim() === "Open its Eva").click();
    check(tabs.length === 1 && tabs[0].url === "about:blank" && tabs[0].opener === null, "the tab opens with the press and does not know this page");
    check(tabs[0].document.body.textContent === "Opening Eva on gpu-box…", "the empty tab says what comes");
    await wait(() => tabs[0].at, "the address");
    check(/#pair=[0-9a-f]{32}&at=gpu-box&home=/.test(tabs[0].at), "the tab gets the link");
    check(!document.documentElement.outerHTML.includes("#pair="), "the link is nowhere on this page");
    // On a phone the list is a sheet, which stays until it is closed.
    for (const sheet of document.querySelectorAll("dialog[open]")) sheet.close();

    // A computer whose Eva is stopped: say so, start it, then open it with a press.
    location.hash = "#/machines";
    const card = await wait(() => [...document.querySelectorAll(".machine-card")].find(c => $("h2", c).textContent === "gpu-box"), "the card");
    await wait(() => $('[data-key="open gpu-box"]', card), "a button on the card");
    location.hash = "#/machines?open=build-node";
    await wait(() => button("Open"), "the question");
    check($("dialog[open] h2").textContent === "Open Eva on build-node?" && location.hash === "#/machines", "a link only brings the question");
    const before = sent.length;
    check(before === 1, "nothing opens without a press");
    button("Open").click();
    await wait(() => button("Start it"), "the reason");
    check(/installed on build-node but is not running/.test($("dialog[open]").innerText), "the reason is said");
    button("Start it").click();
    await wait(() => $("dialog[open] h2").textContent === "Eva runs on build-node", "the start");
    check(sent.slice(before).map(s => s[0] + " " + s[1].name).join("|") === "/api/local/open-eva build-node|/api/local/open-eva/start build-node", JSON.stringify(sent));
    check(button("Open"), "it opens with one more press");
    button("Open").click();
    await wait(() => button("Close"), "the preview's Eva there is still stopped");
    button("Close").click();

    // A failure closes the empty tab and says why.
    window.open = () => null;
    $('[data-key="open gpu-box"]').click();
    await wait(() => button("Try again"), "a browser that allows no tab");
    check(/did not allow a new tab/.test($("dialog[open]").innerText), "it says what to allow");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "wider than the screen");
    return "ok";
  } finally {
    window.fetch = original;
    window.open = openTab;
  }
})()
