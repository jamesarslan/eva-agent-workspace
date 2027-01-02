// Tools reflects current readiness and links straight to image controls.
(async () => {
  const issues = [], original = window.fetch;
  const page = () => document.querySelector(".connections-page");
  let voice = true, search = true, read = 0;
  window.fetch = (url, opts = {}) => {
    const path = new URL(url.url || url, location.href).pathname;
    if (path === "/api/voice") return Response.json({ready:voice});
    if (path === "/api/settings/web-search" && !search) return Response.json({}, {status:503});
    if (path === "/api/local/image-models") {
      if ((opts.method || "GET") !== "GET") issues.push("opened image controls with a write");
      read++;
    }
    return original(url, opts);
  };
  try {
    location.hash = "#/connections";
    await boxKit.until(() => page()?.innerText.includes("Ready"), "voice readiness");
    if (/one more step|just ask/i.test(page().innerText)) issues.push("unrelated setup prompt");
    if (page().scrollWidth > page().clientWidth + 1) issues.push("sideways scroll on Tools");
    if (!page().querySelector('[aria-label="Suggestions"][aria-haspopup="dialog"]')) issues.push("no review dialog");
    if (read) issues.push("loaded model accounts from Tools");
    voice = false;
    search = false;
    page().dispatchEvent(new Event("eva:refresh-tools"));
    await boxKit.until(() => page()?.innerText.includes("Open chat") && page().innerText.includes("Couldn’t load search"), "refresh after unavailable services");
    if (page().innerText.includes("Ready") || page().querySelector('[aria-label="Web search"]')) issues.push("stale capability");
    const link = page().querySelector('a[aria-label="AI images"]');
    link.focus();
    link.click();
    await boxKit.until(() => document.querySelector("#models-images[open]") && read, "image controls");
    const panel = document.querySelector("#models-images");
    if (panel.getBoundingClientRect().top >= innerHeight || panel.parentElement.firstElementChild !== panel) issues.push("requested settings off screen");
  } finally { window.fetch = original; }
  return issues;
})()
