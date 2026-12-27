(() => {
  const root = document.documentElement;
  const system = matchMedia("(prefers-color-scheme: dark)");
  const apply = dark => {
    root.dataset.theme = dark ? "dark" : "light";
    document.getElementById("theme")?.setAttribute("aria-label", dark ? "Use light theme" : "Use dark theme");
  };
  let saved = null;
  try { saved = localStorage.getItem("eva-site-theme"); } catch { /* Local storage is optional. */ }
  apply(saved ? saved === "dark" : system.matches);
  system.addEventListener("change", () => { if (!saved) apply(system.matches); });

  document.addEventListener("DOMContentLoaded", () => {
    const byId = id => document.getElementById(id);
    const toggle = byId("theme");
    if (toggle) {
      apply(root.dataset.theme === "dark");
      toggle.hidden = false;
      toggle.addEventListener("click", () => {
        apply(root.dataset.theme !== "dark");
        saved = root.dataset.theme;
        try { localStorage.setItem("eva-site-theme", saved); } catch { /* Current page only. */ }
      });
    }
    function reveal() {
      const section = byId(location.hash.slice(1))?.closest("details");
      if (section) section.open = true;
    }
    window.addEventListener("hashchange", reveal);
    reveal();

    const contents = document.querySelector(".contents");
    if (contents) {
      const links = Array.from(contents.querySelectorAll("a"));
      const sections = links.map(link => byId(link.hash.slice(1)));
      let current;
      const markSection = () => {
        const atEnd = scrollY + innerHeight >= root.scrollHeight - 1;
        let index = sections.findIndex(section => section.getBoundingClientRect().bottom > 64);
        // The last sections can share the same scroll position on a tall screen.
        if (atEnd) {
          const linked = links.findIndex(link => link.hash === location.hash);
          index = linked >= 0 && sections[linked].getBoundingClientRect().top >= 0 ? linked : links.length - 1;
        }
        const active = links[index];
        if (active === current) return;
        current?.removeAttribute("aria-current");
        active?.setAttribute("aria-current", "location");
        current = active;
      };
      for (const event of ["load", "resize", "scroll", "hashchange"]) {
        window.addEventListener(event, markSection, {passive: true});
      }
      markSection();
    }

    // Keep commands as plain text. The guide still works without clipboard access.
    if (navigator.clipboard?.writeText) {
      document.querySelectorAll("pre.copyable").forEach(box => {
        const code = box.querySelector("code");
        const copy = document.createElement("button");
        copy.className = "copy";
        copy.textContent = "Copy";
        copy.setAttribute("aria-live", "polite");
        let reset;
        copy.addEventListener("click", async () => {
          try {
            await navigator.clipboard.writeText(code.textContent);
            copy.textContent = "Copied";
          } catch {
            window.getSelection()?.selectAllChildren(code);
            copy.textContent = "Copy manually";
          }
          clearTimeout(reset);
          reset = setTimeout(() => { copy.textContent = "Copy"; }, 2300);
        });
        box.append(copy);
      });
    }

    for (const demo of document.querySelectorAll(".film")) {
      const film = demo.querySelector(".player video");
      const start = demo.querySelector(".play-demo");
      const error = demo.querySelector(".film-error");
      if (!film || !start || !error) continue;
      // Keep native controls as the fallback, including when a browser blocks playback.
      film.controls = false;
      start.hidden = false;
      function revealPlayer() {
        start.hidden = true;
        film.controls = true;
      }
      film.addEventListener("play", () => {
        revealPlayer();
        error.hidden = true;
        for (const other of document.querySelectorAll(".player video")) {
          if (other !== film && !other.paused) other.pause();
        }
      });
      film.addEventListener("error", () => {
        revealPlayer();
        error.hidden = false;
      });
      start.addEventListener("click", () => {
        revealPlayer();
        film.focus();
        film.play().catch(() => {
          error.hidden = false;
        });
      });
    }

    // Each destination remains an ordinary full-size image link without JavaScript.
    const showcase = byId("inside-eva");
    if (showcase?.querySelector(".screen-tabs")) {
      const links = Array.from(showcase.querySelectorAll(".screen-tabs a"));
      const full = showcase.querySelector(".full-screen");
      const image = full.querySelector("img");
      function show(link) {
        for (const other of links) other.removeAttribute("aria-current");
        link.setAttribute("aria-current", "true");
        full.href = image.src = link.href;
        image.alt = link.dataset.alt;
        showcase.querySelector(".screen-caption p").textContent = link.dataset.note;
      }
      links.forEach((link, index) => {
        link.addEventListener("click", event => {
          if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey || event.button) return;
          event.preventDefault();
          show(link);
        });
        link.addEventListener("keydown", event => {
          const targets = {ArrowLeft: index - 1, ArrowRight: index + 1, Home: 0, End: links.length - 1};
          if (!Object.hasOwn(targets, event.key)) return;
          event.preventDefault();
          const next = links[(targets[event.key] + links.length) % links.length];
          next.focus();
          show(next);
        });
      });
    }

    // One button for this computer. The list below it stays, and works without JavaScript.
    const get = byId("get");
    if (get) {
      const agent = navigator.userAgent;
      const phone = /Android|iPhone|iPad|Mobile/.test(agent) || navigator.maxTouchPoints > 1 && /Mac/.test(agent);
      const name = phone ? "" : /Windows/.test(agent) ? "Windows" : /Mac/.test(agent) ? "Mac" : "";
      const own = name ? document.querySelectorAll('.platforms [data-system="' + name.toLowerCase() + '"]') : [];
      // A page cannot tell the two kinds of Mac apart, so the button leads to both files.
      if (own.length) get.querySelector("span").textContent = "Get Eva for " + name;
      if (own.length === 1) {
        get.href = own[0].href;
        byId("other").hidden = false;
      }
    }
  });
})();
