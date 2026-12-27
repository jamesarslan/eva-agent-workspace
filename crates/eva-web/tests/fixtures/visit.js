// The page of another computer's Eva, behind a port that leads there. It signs itself in, keeps the
// sign-in in its memory alone, and says where it is.
(async () => {
  const $ = (sel, root = document) => root.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 8000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("waiting for " + why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return probe();
  };
  const original = window.fetch;
  try {
    check(!location.hash.includes("pair"), "the code left the address: " + location.hash);
    check(document.title === "Eva on gpu-box · Chat", document.title);
    check($(".brand-name").textContent === "gpu-box", "its name stands where Eva's is");
    check(getComputedStyle(document.body, "::before").height === "3px", "a line across the top");
    const kept = JSON.stringify({ ...sessionStorage });
    check(!/example-sign-in|0123456789abcdef/.test(kept) && kept.includes("gpu-box"), "only the name is kept: " + kept);
    check(localStorage === sessionStorage, "what the page keeps goes with the tab");
    localStorage.setItem("eva.demo", "1");

    let asked = "", away = false;
    window.fetch = (input, opts = {}) => {
      asked = new Headers(opts.headers).get("Authorization") || asked;
      return away ? Promise.reject(new TypeError("Failed to fetch")) : original(input, opts);
    };
    location.hash = "#/machines";
    await wait(() => $(".machine-card"), "the computers of that Eva");
    check(asked === "Bearer example-sign-in", "the page is signed in");
    check(!$('[data-key^="open "][type=button]'), "from there no further Eva opens");

    location.hash = "#/terminal";
    await wait(() => $("#terminal-view .lede")?.textContent.startsWith("A command window on gpu-box."), "whose terminal it is");

    location.hash = "#/agents";
    await wait(() => [...document.querySelectorAll("#main-content h2, #main-content h3")].some(h => h.textContent.startsWith("gpu-box")), "whose agents these are");

    // The way breaks and comes back.
    away = true;
    $("#refresh-btn").click();
    await wait(() => $("#visit-lost")?.textContent === "gpu-box does not answer. Eva keeps trying.", "the page says so");
    away = false;
    await wait(() => !$("#visit-lost"), "and goes on by itself");

    // A link that asks for a tab of its own stays in this one.
    const link = Object.assign(document.createElement("a"), { href: "#/plugins", target: "_blank" });
    link.addEventListener("click", event => event.preventDefault());
    document.body.append(link);
    link.click();
    check(!link.target, "another tab would not be signed in");
    link.remove();

    // Without the sign-in there is a way back, and no field for a token.
    $("#signout-btn").click();
    const again = await wait(() => $("#visit-again"), "the way back");
    check(again.href === "http://127.0.0.1:4310/app/#/machines?open=gpu-box", again.href);
    check($("#signin-title").textContent === "Eva on gpu-box" && !$("#signin-token").getClientRects().length, "no token is asked for");
    check(document.documentElement.scrollWidth <= innerWidth + 1, "wider than the screen");
    return "ok";
  } finally { window.fetch = original; }
})()
