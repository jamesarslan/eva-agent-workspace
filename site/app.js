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

    // Each destination remains an ordinary full-size image link without JavaScript.
    const film = document.querySelector(".player video");
    const start = document.querySelector(".play-demo");
    if (film && start) {
      // Keep native controls as the fallback, including when a browser blocks playback.
      film.controls = false;
      start.hidden = false;
      function revealPlayer() {
        start.hidden = true;
        film.controls = true;
      }
      film.addEventListener("play", revealPlayer, { once: true });
      start.addEventListener("click", () => {
        revealPlayer();
        film.focus();
        film.play().catch(() => {
          document.querySelector(".film-error").hidden = false;
        });
      });
    }

    const showcase = byId("inside-eva");
    if (showcase) {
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

    const tabs = Array.from(document.querySelectorAll(".tabs a"));
    if (tabs.length) {
      const panels = tabs.map(tab => byId(tab.hash.slice(1)));
      const select = (index, focus) => {
        tabs.forEach((tab, i) => {
          tab.tabIndex = i === index ? 0 : -1;
          tab.setAttribute("aria-selected", i === index);
          panels[i].hidden = i !== index;
        });
        if (focus) {
          tabs[index].focus({preventScroll: true});
          history.replaceState(null, "", tabs[index].hash);
        }
      };
      const list = document.querySelector(".tabs");
      list.setAttribute("role", "tablist");
      tabs.forEach((tab, i) => {
        tab.id = "tab-" + panels[i].id;
        tab.setAttribute("role", "tab");
        tab.setAttribute("aria-controls", panels[i].id);
        panels[i].setAttribute("role", "tabpanel");
        panels[i].setAttribute("aria-labelledby", tab.id);
      });
      list.addEventListener("keydown", event => {
        const i = tabs.indexOf(event.target);
        const keys = {
          ArrowRight: (i + 1) % tabs.length, ArrowLeft: (i + tabs.length - 1) % tabs.length,
          Home: 0, End: tabs.length - 1, " ": i
        };
        if (Object.hasOwn(keys, event.key)) {
          event.preventDefault();
          select(keys[event.key], true);
        }
      });
      document.querySelector(".tour").addEventListener("click", event => {
        const link = event.target.closest("a");
        if (!link || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        const i = tabs.findIndex(tab => tab.href === link.href);
        if (i < 0) return;
        event.preventDefault();
        select(i, true);
        if (!list.contains(link)) list.scrollIntoView({block: "nearest"});
      });
      function showLinkedStep() {
        const index = tabs.findIndex(tab => tab.hash === location.hash);
        if (index >= 0) {
          select(index, false);
          panels[index].scrollIntoView();
        }
      }
      select(0, false);
      showLinkedStep();
      window.addEventListener("hashchange", showLinkedStep);

      // Simulated choices are local to the page and never call a service.
      function sampleChoice(id, outcomes) {
        const actions = byId(id);
        const result = byId(id + "-result");
        const initial = result.textContent;
        actions.hidden = false;
        actions.addEventListener("click", event => {
          const choice = event.target.dataset.choice;
          if (!choice) return;
          const reset = choice === "reset";
          for (const button of actions.children) {
            button.hidden = button.dataset.choice === "reset" ? reset : !reset;
          }
          actions.querySelector("button:not([hidden])").focus();
          result.textContent = reset ? initial : outcomes[choice];
        });
      }
      sampleChoice("handoff", {
        cancel: "Your draft stays in Chat. Use New chat to start without sharing the earlier messages.",
        share: "In Eva, Codex would receive this conversation and your follow-up. This example sent nothing."
      });
      sampleChoice("decision", {
        allow: "The test ran once and failed. It expected Friday but got Thursday. The agent can now investigate the date conversion.",
        deny: "The command didn’t run. Ask the agent to explain the test or suggest a smaller check."
      });
      const trigger = byId("trigger");
      trigger.hidden = false;
      trigger.addEventListener("change", event => {
        byId("routine-command").textContent = 'eva routines add "' + event.target.value + '"';
        const copy = byId("routines").querySelector(".copy");
        if (copy) copy.textContent = "Copy";
      });
    }

    // This review only changes the sample. It has no connection to Eva or its preferences.
    const preference = byId("preference");
    if (preference) {
      const languages = preference.querySelector(".languages");
      const actions = preference.querySelector(".buttons");
      const status = preference.querySelector("[role=status]");
      const labels = Array.from(preference.querySelectorAll("[data-sv]"), node =>
        [node, node.textContent, node.dataset.sv]);
      const messages = {
        reset: [status.textContent, "Bara exemplet ändras. Inget sparas."],
        apply: ["The example now opens Today first.", "I exemplet öppnas nu Idag först."],
        keep: ["The example still opens Chat first.", "I exemplet öppnas fortfarande Chatt först."]
      };
      function review(language, action) {
        const sv = language === "sv";
        preference.lang = language;
        preference.dataset.result = action;
        for (const button of languages.children) button.setAttribute("aria-pressed", button.lang === language);
        for (const [node, english, swedish] of labels) node.textContent = sv ? swedish : english;
        if (action === "apply") {
          const [before, after] = preference.querySelectorAll("dt");
          before.textContent = sv ? "Tidigare" : "Before";
          after.textContent = sv ? "Öppnas först" : "Opens first";
        }
        const choosing = action === "reset";
        for (const button of actions.children) button.hidden = button.dataset.action === "reset" ? choosing : !choosing;
        status.textContent = messages[action][sv ? 1 : 0];
      }
      languages.addEventListener("click", event => {
        if (event.target.matches("button")) review(event.target.lang, preference.dataset.result);
      });
      actions.addEventListener("click", event => {
        if (!event.target.dataset.action) return;
        review(preference.lang, event.target.dataset.action);
        actions.querySelector("button:not([hidden])").focus();
      });
      review("en", "reset");
      languages.hidden = actions.hidden = false;
    }

    const player = byId("watch-factory");
    if (!player) return;
    const steps = Array.from(player.querySelectorAll("li"));
    const play = byId("play");
    const label = play.querySelector("span");
    const timeline = player.querySelector(".ticks");
    const quote = byId("quote");
    const route = byId("route");
    // The accessible transcript is the single source for the replay and its timeline.
    const cues = [
      ["Reproduce", "Expected Friday", "Got Thursday"],
      ["Reproduce", "Refresh in Tokyo", "Got Thursday"],
      ["Investigate", "UTC conversion", "Previous day"],
      ["Edit", "Preserve the date", "1 line changed"],
      ["Check mobile", "Date restored", "Check small screens"],
      ["Check mobile", "Date correct", "Label wraps"],
      ["Test", "Check leap day", "Running tests"],
      ["Test", "Including leap day", "6 cases passed"],
      ["Review", "6 tests passed", "Waiting for you"]
    ];
    let current = -1;
    let timer;
    const ticks = steps.map((step, index) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.setAttribute("aria-label", "Exchange " + (index + 1) + ", " + step.querySelector("b").textContent);
      btn.addEventListener("click", () => seek(index));
      timeline.append(btn);
      return btn;
    });
    function render(index) {
      current = index;
      const item = steps[index];
      byId("step").textContent = String(index + 1).padStart(2, "0") + " / 09";
      byId("kind").textContent = item.dataset.icon;
      route.textContent = item.querySelector("b").textContent;
      quote.textContent = item.querySelector("span").textContent;
      const [from, to] = route.textContent.split(" → ");
      for (const agent of player.querySelectorAll("[data-agent]")) {
        agent.classList.toggle("sender", agent.dataset.agent === from);
        agent.classList.toggle("receiver", agent.dataset.agent === to);
      }
      const [phase, assertion, observed] = cues[index];
      byId("phase").textContent = phase;
      byId("assertion").textContent = assertion;
      byId("observed").textContent = observed;
      player.dataset.phase = index < 3 ? "before" : index < 7 ? "edit" : index === 7 ? "pass" : "review";
      byId("prev").disabled = index === 0;
      byId("next").disabled = index === steps.length - 1;
      ticks.forEach((tick, i) => {
        tick.classList.toggle("seen", i < index);
        if (index === i) tick.setAttribute("aria-current", "step");
        else tick.removeAttribute("aria-current");
      });
      updatePlay();
    }
    function seek(index) {
      if (index < 0 || index >= steps.length) return;
      clearInterval(timer);
      timer = undefined;
      render(index);
    }
    function updatePlay() {
      play.classList.toggle("playing", Boolean(timer));
      label.textContent = timer ? "Pause" : current === steps.length - 1 ? "Replay" : "Play demo";
      play.setAttribute("aria-label", label.textContent);
      player.querySelector(".exchange").setAttribute("aria-live", timer ? "off" : "polite");
    }
    play.addEventListener("click", () => {
      if (timer) return seek(current);
      if (current === steps.length - 1) render(0);
      timer = setInterval(() => {
        if (current + 1 === steps.length - 1) seek(current + 1);
        else render(current + 1);
      }, 4400);
      updatePlay();
    });
    byId("prev").addEventListener("click", () => seek(current - 1));
    byId("next").addEventListener("click", () => seek(current + 1));
    document.addEventListener("visibilitychange", () => { if (document.hidden) seek(current); });
    render(0);
    player.querySelector(".exchange").hidden = false;
    player.querySelector(".controls").hidden = false;
  });
})();
