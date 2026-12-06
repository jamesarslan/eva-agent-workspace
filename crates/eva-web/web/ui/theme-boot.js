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
  var level = "chat";
  try {
    var storedLevel = localStorage.getItem("eva.level");
    if (storedLevel === "chat" || storedLevel === "work" || storedLevel === "build") {
      level = storedLevel;
      root.dataset.levelExplicit = "1";
    }
  } catch (_err) {
    level = "chat";
  }
  root.dataset.level = level;
})();
