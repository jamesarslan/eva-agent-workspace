(() => {
  const root = document.documentElement;
  const system = matchMedia("(prefers-color-scheme: dark)");
  const apply = dark => { root.dataset.theme = dark ? "dark" : "light"; };
  let saved = null;
  try { saved = localStorage.getItem("eva-site-theme"); } catch { /* Local storage is optional. */ }
  apply(saved ? saved === "dark" : system.matches);
  system.addEventListener("change", () => { if (!saved) apply(system.matches); });

  document.addEventListener("DOMContentLoaded", () => {
    const byId = id => document.getElementById(id);
    const toggle = byId("theme");
    if (toggle) {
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

    const player = byId("watch-factory");
    if (!player) return;
    const film = player.querySelector("video");
    const steps = Array.from(player.querySelectorAll("li"));
    const play = byId("play");
    const label = play.querySelector("span");
    const timeline = player.querySelector(".ticks");
    const quote = byId("quote");
    const route = byId("route");
    // All nine scenes contain exactly 76 frames at 25 frames per second.
    const seconds = 76 / 25;
    let current = -1;
    const ticks = steps.map((step, index) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.setAttribute("aria-label", "Exchange " + (index + 1) + ", " + step.querySelector("b").textContent);
      btn.addEventListener("click", () => seek(index));
      timeline.append(btn);
      return btn;
    });
    function render(index) {
      if (current === index) return;
      current = index;
      const item = steps[index];
      byId("step").textContent = String(index + 1).padStart(2, "0") + " / 09";
      byId("kind").textContent = item.dataset.icon;
      route.textContent = item.querySelector("b").textContent;
      quote.textContent = item.querySelector("span").textContent;
      byId("prev").disabled = index === 0;
      byId("next").disabled = index === steps.length - 1;
      ticks.forEach((tick, i) => {
        tick.classList.toggle("seen", i < index);
        if (index === i) tick.setAttribute("aria-current", "step");
        else tick.removeAttribute("aria-current");
      });
    }
    function seek(index) {
      film.pause();
      render(index);
      // Pause on the handoff so both participants are easy to see.
      if (film.readyState === 0) { film.preload = "auto"; film.load(); }
      if (!film.error) film.currentTime = index * seconds + 1.44;
    }
    function updatePlay() {
      const active = !film.paused && !film.ended;
      play.classList.toggle("playing", active);
      label.textContent = active ? "Pause" : film.ended ? "Replay" : "Play demo";
      play.setAttribute("aria-label", label.textContent);
      player.querySelector(".exchange").setAttribute("aria-live", active ? "off" : "polite");
    }
    const fallback = () => { play.hidden = true; byId("transcript").open = true; };
    play.addEventListener("click", () => {
      if (!film.paused) { film.pause(); return; }
      if (film.ended) film.currentTime = 0;
      film.play().catch(error => { if (error.name !== "AbortError") fallback(); });
    });
    film.addEventListener("timeupdate", () => {
      if (!film.seeking && !film.paused) render(Math.min(steps.length - 1, Math.floor(film.currentTime / seconds)));
    });
    for (const event of ["play", "pause", "ended"]) film.addEventListener(event, updatePlay);
    film.querySelector("source").addEventListener("error", fallback);
    byId("prev").addEventListener("click", () => seek(current - 1));
    byId("next").addEventListener("click", () => seek(current + 1));
    document.addEventListener("visibilitychange", () => { if (document.hidden) film.pause(); });
    render(0);
    updatePlay();
    player.querySelector(".controls").hidden = false;
  });
})();
