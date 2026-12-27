// Sets the theme before first paint; loaded from <head> because inline scripts are forbidden by CSP.
(function () {
  "use strict";
  var root = document.documentElement;
  var choice = "system";
  try {
    var stored = localStorage.getItem("eva.theme");
    if (stored === "light" || stored === "dark" || stored === "system") {
      choice = stored;
    }
  } catch (_err) {
    choice = "system";
  }
  var dark = false;
  try {
    dark = window.matchMedia("(prefers-color-scheme: dark)").matches;
  } catch (_err) {
    dark = false;
  }
  root.dataset.themeChoice = choice;
  root.dataset.theme = choice === "system" ? (dark ? "dark" : "light") : choice;
  // Keep the palette independent of the light/dark switch and device changes.
  var palette = "classic";
  try {
    var storedPalette = localStorage.getItem("eva.palette");
    if (storedPalette === "ocean" || storedPalette === "paper") palette = storedPalette;
  } catch (_err) {
    palette = "classic";
  }
  root.dataset.palette = palette;
  var level = "chat";
  try {
    var storedLevel = localStorage.getItem("eva.level");
    if (storedLevel === "chat" || storedLevel === "work" || storedLevel === "build") {
      level = storedLevel;
      root.dataset.levelExplicit = "1";
    } else if (localStorage.getItem("eva.level.auto") === "work") {
      level = "work";
    }
  } catch (_err) {
    level = "chat";
  }
  root.dataset.level = level;
})();

// The main module cannot show its own error if one of its imports never
// arrives. Only a failed entry script may retry the page, before any app
// handlers, pairing requests, edits or chat sends have been started.
(function () {
  "use strict";
  var marker = "eva.launch.retry";
  var started = false;
  function showRecovery(message) {
    var status = document.getElementById("eva-launch-progress");
    var retry = document.getElementById("eva-launch-retry");
    if (started || !status || !retry) return;
    status.textContent = message;
    if (retry.hidden) {
      retry.hidden = false;
      retry.addEventListener("click", reload, { once: true });
    }
  }
  function reload() {
    if (!started) window.location.reload();
  }
  var slow = setTimeout(function () {
    showRecovery("Still loading the interface. Check your connection to Eva.");
  }, 6000);
  function finish(event) {
    var entry = event.target;
    if (event.type === "error" && entry && entry.tagName === "LINK" &&
        entry.rel === "stylesheet" && !entry.hasAttribute("data-retried") &&
        entry.parentNode === document.head) {
      // Retain stylesheet order and leave any in-progress edits alone.
      var next = entry.cloneNode();
      next.setAttribute("data-retried", "");
      entry.replaceWith(next);
      return;
    }
    if (!entry || entry.id !== "eva-entry" || entry.tagName !== "SCRIPT") return;
    document.removeEventListener("load", finish, true);
    document.removeEventListener("error", finish, true);
    clearTimeout(slow);
    if (event.type === "load") {
      started = true;
      try { sessionStorage.removeItem(marker); } catch (_) {}
      var retry = document.getElementById("eva-launch-retry");
      if (retry && !retry.hidden) {
        retry.removeEventListener("click", reload);
        retry.hidden = true;
        var connecting = document.getElementById("eva-launch-progress");
        if (connecting) connecting.textContent = "Connecting to your workspace…";
      }
      return;
    }
    var now = Date.now();
    try {
      // Only a timestamp, scoped to this tab. A successful load clears it.
      var previous = Number(sessionStorage.getItem(marker));
      if (!previous || now - previous >= 60000) {
        sessionStorage.setItem(marker, String(now));
        var status = document.getElementById("eva-launch-progress");
        if (status) status.textContent = "The interface didn’t finish loading. Trying once more…";
        setTimeout(reload, 350);
        return;
      }
    } catch (_) {
      // Without a durable guard, leave the retry to the user.
    }
    showRecovery("Eva couldn’t load the interface. Check that the service is running, then try again.");
  }
  document.addEventListener("load", finish, true);
  document.addEventListener("error", finish, true);
})();
