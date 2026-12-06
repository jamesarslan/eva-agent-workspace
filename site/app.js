// Eva project page. This script only enhances: without it the page follows the system theme,
// every panel and command shows, and the product loop plays as plain HTML video.
// It makes no network requests of its own.
//
// Hero video: the files it expects in the site's video folder are
//   eva-loop-dark.webm, eva-loop-dark.mp4, eva-loop-dark-720.mp4, eva-loop-dark-poster.jpg
// and, when data-light-variant is set on #hero-video, the same four names with "light".
// The names are read from the last <source> of #hero-video.
// Per-feature loops: a figure whose data-loop names a scene's .mp4 file plays that scene
// (its .webm first, then the .mp4) over its picture while it is on screen.
// Every file named in the markup must exist: the repository's site test checks this.

(function () {
  "use strict";

  var root = document.documentElement;
  var KEY = "eva-site-theme";
  var ORDER = ["system", "light", "dark"];
  var NETWORK_NO_SOURCE = 3;

  var mqDark = window.matchMedia("(prefers-color-scheme: dark)");
  var mqReduce = window.matchMedia("(prefers-reduced-motion: reduce)");
  var hasIO = "IntersectionObserver" in window;

  // ---------- Before first paint ----------

  root.classList.add("js");
  if (hasIO && !mqReduce.matches) root.classList.add("motion");

  function detectOS() {
    var ua = navigator.userAgent || "";
    var p = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || "";
    if (/iPhone|iPad|iPod|Android/i.test(ua)) return "";
    if (/Mac/i.test(p) && navigator.maxTouchPoints > 1) return ""; // iPad asking for desktop pages
    if (/Win/i.test(p) || /Windows/i.test(ua)) return "windows";
    if (/Mac/i.test(p) || /Mac OS X/i.test(ua)) return "macos";
    if (/Linux|X11/i.test(p) || /Linux/i.test(ua)) return "linux";
    return "";
  }

  var os = detectOS();
  if (os) root.setAttribute("data-os", os);

  function storedTheme() {
    try {
      var v = window.localStorage.getItem(KEY);
      return v === "light" || v === "dark" ? v : "system";
    } catch (e) {
      return "system";
    }
  }

  function saveTheme(v) {
    try {
      if (v === "system") window.localStorage.removeItem(KEY);
      else window.localStorage.setItem(KEY, v);
    } catch (e) {
      // Storage may be refused (private browsing); the choice then lasts for this page view.
    }
  }

  var theme = storedTheme();

  function effectiveTheme() {
    if (theme === "system") return mqDark.matches ? "dark" : "light";
    return theme;
  }

  function applyTheme() {
    if (theme === "system") root.removeAttribute("data-theme");
    else root.setAttribute("data-theme", theme);
  }

  applyTheme();

  // The hero video must not move for visitors who asked for less motion, even if the
  // browser starts it before the page script below has run.
  function reduceMotion() {
    return mqReduce.matches;
  }

  document.addEventListener(
    "play",
    function (e) {
      var v = e.target;
      if (v && v.id === "hero-video" && reduceMotion() && v.getAttribute("data-user-play") !== "1") {
        v.pause();
      }
    },
    true
  );

  // Media errors do not bubble; listen early, in the capture phase, so none is missed.
  var mediaErrorHandlers = [];
  document.addEventListener(
    "error",
    function (e) {
      var t = e.target;
      if (!t || t.tagName !== "SOURCE") return;
      for (var i = 0; i < mediaErrorHandlers.length; i++) mediaErrorHandlers[i](t);
    },
    true
  );

  // ---------- Small helpers ----------

  function each(list, fn) {
    Array.prototype.forEach.call(list, fn);
  }

  var live;
  function announce(text) {
    if (!live) return;
    live.textContent = "";
    window.setTimeout(function () {
      live.textContent = text;
    }, 60);
  }

  // ---------- Theme toggle ----------

  var themeListeners = [];

  function syncThemeDependents() {
    var mediaFor = theme === "dark" ? "all" : theme === "light" ? "not all" : "(prefers-color-scheme: dark)";
    each(document.querySelectorAll("source.src-dark"), function (s) {
      s.media = mediaFor;
    });

    var metas = document.querySelectorAll('meta[name="theme-color"]');
    each(metas, function (m) {
      if (!m.hasAttribute("data-system")) m.setAttribute("data-system", m.content);
      m.content = theme === "system" ? m.getAttribute("data-system") : theme === "dark" ? "#0B0F14" : "#F4F6F8";
    });

    var button = document.querySelector(".theme-toggle");
    if (button) {
      var next = ORDER[(ORDER.indexOf(theme) + 1) % ORDER.length];
      button.setAttribute("data-choice", theme);
      button.title = "Theme: " + theme + ". Switch to " + next + ".";
      var label = button.querySelector(".theme-toggle-label");
      if (label) label.textContent = "Theme: " + theme + ". Switch to " + next;
    }

    for (var i = 0; i < themeListeners.length; i++) themeListeners[i]();
  }

  function setupThemeToggle() {
    var button = document.querySelector(".theme-toggle");
    if (button) {
      button.addEventListener("click", function () {
        theme = ORDER[(ORDER.indexOf(theme) + 1) % ORDER.length];
        applyTheme();
        saveTheme(theme);
        syncThemeDependents();
        announce("Theme: " + theme);
      });
    }
    var onSystem = function () {
      if (theme === "system") syncThemeDependents();
    };
    if (mqDark.addEventListener) mqDark.addEventListener("change", onSystem);
    else if (mqDark.addListener) mqDark.addListener(onSystem);
    syncThemeDependents();
  }

  // ---------- Copy buttons ----------

  // Small inline icons, built as DOM nodes (no HTML strings).
  var SVG_NS = "http://www.w3.org/2000/svg";

  function svgIcon(className, shapes) {
    var svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("class", className);
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("width", "14");
    svg.setAttribute("height", "14");
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("focusable", "false");
    shapes.forEach(function (shape) {
      var el = document.createElementNS(SVG_NS, shape[0]);
      Object.keys(shape[1]).forEach(function (name) {
        el.setAttribute(name, shape[1][name]);
      });
      svg.appendChild(el);
    });
    return svg;
  }

  var STROKE = { fill: "none", stroke: "currentColor" };

  function withStroke(attrs) {
    var out = {};
    Object.keys(STROKE).forEach(function (k) {
      out[k] = STROKE[k];
    });
    Object.keys(attrs).forEach(function (k) {
      out[k] = attrs[k];
    });
    return out;
  }

  var ICONS = {
    copy: [
      ["rect", withStroke({ x: "5.25", y: "5.25", width: "8", height: "8", rx: "1.75", "stroke-width": "1.4" })],
      ["path", withStroke({ d: "M10.75 3.5V3.25a1.5 1.5 0 0 0-1.5-1.5h-5a1.5 1.5 0 0 0-1.5 1.5v5a1.5 1.5 0 0 0 1.5 1.5h.25", "stroke-width": "1.4" })]
    ],
    done: [["path", withStroke({ d: "M3.25 8.5 6.5 11.75 12.75 4.5", "stroke-width": "1.8", "stroke-linecap": "round", "stroke-linejoin": "round" })]],
    pause: [["path", withStroke({ d: "M5.25 3.5v9M10.75 3.5v9", "stroke-width": "2", "stroke-linecap": "round" })]],
    play: [["path", { d: "M5 3.2v9.6L12.6 8z", fill: "currentColor" }]]
  };

  function textSpan(className, text) {
    var span = document.createElement("span");
    span.className = className;
    span.textContent = text;
    return span;
  }

  function commandText(code) {
    var lines = code.querySelectorAll(".ln");
    if (!lines.length) return code.textContent.replace(/\s+$/, "");
    var out = [];
    each(lines, function (line) {
      var copy = line.cloneNode(true);
      each(copy.querySelectorAll(".c"), function (c) {
        c.parentNode.removeChild(c);
      });
      out.push(copy.textContent.replace(/\s+$/, ""));
    });
    return out.join("\n");
  }

  function copyText(text) {
    if (navigator.clipboard && window.isSecureContext) {
      return navigator.clipboard.writeText(text);
    }
    return new Promise(function (resolve, reject) {
      var area = document.createElement("textarea");
      area.value = text;
      area.setAttribute("readonly", "");
      area.style.position = "fixed";
      area.style.top = "0";
      area.style.opacity = "0";
      document.body.appendChild(area);
      area.select();
      var ok = false;
      try {
        ok = document.execCommand("copy");
      } catch (e) {
        ok = false;
      }
      document.body.removeChild(area);
      if (ok) resolve();
      else reject(new Error("copy refused"));
    });
  }

  function setupCopy() {
    each(document.querySelectorAll(".cmd"), function (block) {
      var head = block.querySelector(".cmd-head");
      var code = block.querySelector("pre code");
      if (!head || !code) return;
      var labelEl = head.querySelector(".cmd-label");
      var what = labelEl ? labelEl.textContent : "commands";

      var button = document.createElement("button");
      button.type = "button";
      button.className = "copy-btn";
      var text = textSpan("copy-label", "Copy");
      button.appendChild(svgIcon("i-copy", ICONS.copy));
      button.appendChild(svgIcon("i-done", ICONS.done));
      button.appendChild(text);
      button.setAttribute("aria-label", "Copy commands: " + what);
      var timer;

      button.addEventListener("click", function () {
        copyText(commandText(code)).then(
          function () {
            button.classList.add("is-done");
            text.textContent = "Copied";
            announce("Copied to the clipboard");
            window.clearTimeout(timer);
            timer = window.setTimeout(function () {
              button.classList.remove("is-done");
              text.textContent = "Copy";
            }, 1800);
          },
          function () {
            text.textContent = "Select to copy";
            announce("Copying was refused; select the text to copy it");
          }
        );
      });
      head.appendChild(button);
    });
  }

  // ---------- Tabs (install commands) ----------

  function setupTabs() {
    each(document.querySelectorAll("[data-tabs]"), function (container) {
      var tabs = Array.prototype.slice.call(container.querySelectorAll('[role="tab"]'));
      if (!tabs.length) return;
      var panels = tabs.map(function (t) {
        return document.getElementById(t.getAttribute("aria-controls"));
      });

      function select(index, focus) {
        tabs.forEach(function (t, i) {
          var on = i === index;
          t.setAttribute("aria-selected", on ? "true" : "false");
          t.tabIndex = on ? 0 : -1;
          if (panels[i]) panels[i].hidden = !on;
        });
        if (focus) tabs[index].focus();
      }

      tabs.forEach(function (t, i) {
        t.addEventListener("click", function () {
          select(i, false);
        });
        t.addEventListener("keydown", function (e) {
          var next = null;
          if (e.key === "ArrowRight") next = (i + 1) % tabs.length;
          else if (e.key === "ArrowLeft") next = (i - 1 + tabs.length) % tabs.length;
          else if (e.key === "Home") next = 0;
          else if (e.key === "End") next = tabs.length - 1;
          if (next !== null) {
            e.preventDefault();
            select(next, true);
          }
        });
      });

      var initial = 0;
      if (container.hasAttribute("data-os-tabs") && os) {
        for (var i = 0; i < tabs.length; i++) {
          var list = (tabs[i].getAttribute("data-os") || "").split(" ");
          if (list.indexOf(os) !== -1) {
            initial = i;
            break;
          }
        }
      }
      select(initial, false);
      container.classList.add("tabs-ready");
    });
  }

  // ---------- Play/pause control shared by the hero and the per-feature loops ----------

  function makeToggle(button, video, onUserChoice) {
    var label = button.querySelector(".media-toggle-label");
    function update() {
      var paused = video.paused;
      button.setAttribute("data-state", paused ? "paused" : "playing");
      var text = paused ? "Play the video" : "Pause the video";
      if (label) label.textContent = text;
      button.title = text;
    }
    button.addEventListener("click", function () {
      if (video.paused) {
        onUserChoice("play");
        video.setAttribute("data-user-play", "1");
        var p = video.play();
        if (p && p.catch) p.catch(function () {});
      } else {
        onUserChoice("pause");
        video.removeAttribute("data-user-play");
        video.pause();
      }
    });
    video.addEventListener("play", update);
    video.addEventListener("pause", update);
    update();
    return update;
  }

  // ---------- Hero video ----------

  function setupHeroVideo() {
    var video = document.getElementById("hero-video");
    var stage = document.getElementById("hero-stage");
    if (!video || !stage) return;
    var button = stage.querySelector(".media-toggle");
    var fallback = stage.querySelector(".stage-fallback");
    var caption = document.querySelector(".stage-caption");
    var userChoice = null;
    var pausedOffscreen = false;

    if (reduceMotion()) {
      video.removeAttribute("autoplay");
      video.autoplay = false;
      video.pause();
    }

    function fallbackSrc() {
      return effectiveTheme() === "dark" ? fallback.getAttribute("data-src-dark") : fallback.getAttribute("data-src-light");
    }

    function showFallback() {
      if (stage.classList.contains("is-fallback") || !fallback) return;
      stage.classList.add("is-fallback");
      video.pause();
      fallback.src = fallbackSrc();
      fallback.hidden = false;
      if (button) button.hidden = true;
      if (caption) {
        var span = caption.querySelector("span");
        var details = caption.querySelector("details");
        if (span && caption.getAttribute("data-fallback")) span.textContent = caption.getAttribute("data-fallback");
        if (details) details.hidden = true;
      }
    }

    // All sources failed: the last <source> errors only after every earlier one did.
    mediaErrorHandlers.push(function (source) {
      if (source.parentNode === video && source === video.lastElementChild) showFallback();
    });
    if (video.networkState === NETWORK_NO_SOURCE) showFallback();

    // Theme-matching variant, only when the light files exist (data-light-variant is set).
    // The dark loop is the default; its base name comes from the last <source>.
    var lastSource = video.querySelector("source:last-of-type");
    var lastSrc = lastSource ? lastSource.getAttribute("src") || "" : "";
    var baseDark = /-dark\.mp4$/.test(lastSrc) ? lastSrc.replace(/\.mp4$/, "") : null;
    var baseLight = baseDark && video.hasAttribute("data-light-variant") ? baseDark.replace(/-dark$/, "-light") : null;
    var currentBase = null;

    function wantedBase() {
      return baseLight && effectiveTheme() === "light" ? baseLight : baseDark;
    }

    function systemBase() {
      return baseLight && !mqDark.matches ? baseLight : baseDark;
    }

    function rebuild(base) {
      var at = video.currentTime || 0;
      var wasPlaying = !video.paused;
      while (video.firstChild) video.removeChild(video.firstChild);
      [
        [base + "-720.mp4", "video/mp4", "(max-width: 760px)"],
        [base + ".webm", "video/webm", ""],
        [base + ".mp4", "video/mp4", ""]
      ].forEach(function (s) {
        var el = document.createElement("source");
        el.src = s[0];
        el.type = s[1];
        if (s[2]) el.media = s[2];
        video.appendChild(el);
      });
      video.poster = base + "-poster.jpg";
      video.load();
      video.addEventListener(
        "loadedmetadata",
        function () {
          try {
            if (video.duration) video.currentTime = at % video.duration;
          } catch (e) {
            // Seeking can be refused before enough data arrives; starting over is fine.
          }
          if (wasPlaying || (video.autoplay && !reduceMotion() && userChoice !== "pause")) {
            var p = video.play();
            if (p && p.catch) p.catch(function () {});
          }
        },
        { once: true }
      );
    }

    if (baseLight) {
      // The markup follows the system preference; a saved choice can differ from it.
      currentBase = systemBase();
      if (wantedBase() !== currentBase) {
        currentBase = wantedBase();
        rebuild(currentBase);
      } else if (currentBase === baseLight) {
        // A poster cannot follow the colour scheme in markup; the dark one is the default.
        video.poster = baseLight + "-poster.jpg";
      }
    }

    themeListeners.push(function () {
      if (stage.classList.contains("is-fallback")) {
        fallback.src = fallbackSrc();
        return;
      }
      if (!baseLight) return;
      var want = wantedBase();
      if (want !== currentBase) {
        currentBase = want;
        rebuild(want);
      }
    });

    if (button) {
      button.hidden = false;
      makeToggle(button, video, function (choice) {
        userChoice = choice;
      });
    }

    // Save power: pause while the stage is off screen, resume when it returns.
    if (hasIO) {
      new IntersectionObserver(
        function (entries) {
          entries.forEach(function (en) {
            if (!en.isIntersecting) {
              if (!video.paused) {
                pausedOffscreen = true;
                video.pause();
              }
            } else if (
              video.paused &&
              userChoice !== "pause" &&
              !stage.classList.contains("is-fallback") &&
              (pausedOffscreen || (video.autoplay && !reduceMotion()))
            ) {
              // Back on screen: resume what this script paused, and start an autoplay
              // that the browser held back while the stage was below the fold.
              pausedOffscreen = false;
              var p = video.play();
              if (p && p.catch) p.catch(function () {});
            }
          });
        },
        { threshold: 0 }
      ).observe(stage);
    }

    var onMotionChange = function () {
      if (reduceMotion() && userChoice !== "play") video.pause();
    };
    if (mqReduce.addEventListener) mqReduce.addEventListener("change", onMotionChange);
  }

  // ---------- Per-feature loops (lazy, play only while visible) ----------

  function setupSceneLoops() {
    var figures = document.querySelectorAll("[data-loop]");
    if (!figures.length || !hasIO) return;

    function ensureVideo(fig) {
      if (fig._loop) return fig._loop;
      var frame = fig.querySelector(".frame");
      var file = fig.getAttribute("data-loop") || "";
      var base = /\.mp4$/.test(file) ? file.replace(/\.mp4$/, "") : null;
      if (!frame || !base) return null;

      var v = document.createElement("video");
      v.className = "scene-video";
      v.muted = true;
      v.loop = true;
      v.playsInline = true;
      v.setAttribute("muted", "");
      v.setAttribute("playsinline", "");
      v.setAttribute("aria-hidden", "true");
      v.preload = reduceMotion() ? "metadata" : "auto";
      v.width = 1280;
      v.height = 720;
      [
        [base + ".webm", "video/webm"],
        [base + ".mp4", "video/mp4"]
      ].forEach(function (s) {
        var el = document.createElement("source");
        el.src = s[0];
        el.type = s[1];
        v.appendChild(el);
      });

      var button = document.createElement("button");
      button.type = "button";
      button.className = "media-toggle";
      button.appendChild(svgIcon("i-pause", ICONS.pause));
      button.appendChild(svgIcon("i-play", ICONS.play));
      button.appendChild(textSpan("visually-hidden media-toggle-label", "Play the video"));

      var state = { video: v, userChoice: null, button: button };
      v.addEventListener("playing", function () {
        fig.classList.add("is-playing");
      });
      mediaErrorHandlers.push(function (source) {
        if (source.parentNode === v && source === v.lastElementChild) {
          fig.classList.remove("is-playing");
          if (v.parentNode) v.parentNode.removeChild(v);
          if (button.parentNode) button.parentNode.removeChild(button);
          fig._loopFailed = true;
        }
      });

      frame.appendChild(v);
      frame.appendChild(button);
      makeToggle(button, v, function (choice) {
        state.userChoice = choice;
        if (choice === "play") fig.classList.add("is-playing");
      });
      fig._loop = state;
      return state;
    }

    var io = new IntersectionObserver(
      function (entries) {
        entries.forEach(function (en) {
          var fig = en.target;
          if (fig._loopFailed) return;
          if (en.isIntersecting && en.intersectionRatio >= 0.35) {
            var s = ensureVideo(fig);
            if (s && !reduceMotion() && s.userChoice !== "pause") {
              var p = s.video.play();
              if (p && p.catch) p.catch(function () {});
            }
          } else if (fig._loop && !fig._loop.video.paused) {
            fig._loop.video.pause();
          }
        });
      },
      { threshold: [0, 0.35, 0.7] }
    );
    each(figures, function (f) {
      io.observe(f);
    });
  }

  // ---------- Gentle reveal on scroll ----------

  function setupReveal() {
    if (!root.classList.contains("motion")) return;
    var io = new IntersectionObserver(
      function (entries) {
        entries.forEach(function (en) {
          if (en.isIntersecting) {
            en.target.classList.add("is-in");
            io.unobserve(en.target);
          }
        });
      },
      { rootMargin: "0px 0px -6% 0px", threshold: 0 }
    );
    each(document.querySelectorAll("[data-reveal]"), function (el) {
      io.observe(el);
    });
  }

  // ---------- Header edge once the page scrolls ----------

  function setupHeader() {
    var header = document.querySelector(".site-header");
    if (!header) return;
    var ticking = false;
    function update() {
      ticking = false;
      header.classList.toggle("is-scrolled", window.scrollY > 4);
    }
    window.addEventListener(
      "scroll",
      function () {
        if (!ticking) {
          ticking = true;
          window.requestAnimationFrame(update);
        }
      },
      { passive: true }
    );
    update();
  }

  document.addEventListener("DOMContentLoaded", function () {
    live = document.createElement("p");
    live.className = "visually-hidden";
    live.setAttribute("aria-live", "polite");
    document.body.appendChild(live);

    setupThemeToggle();
    setupCopy();
    setupTabs();
    setupHeroVideo();
    setupSceneLoops();
    setupReveal();
    setupHeader();
  });
})();
