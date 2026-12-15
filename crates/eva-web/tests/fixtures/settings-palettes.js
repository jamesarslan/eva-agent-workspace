(() => {
  const issues = [];
  const check = (v, why) => { if (!v) issues.push(why); };
  const $ = sel => document.querySelector(sel);
  const root = document.documentElement;
  const mode = id => $("#settings-appearance-choice-" + id);
  const palette = id => $("#settings-palette-" + id);
  const device = root.dataset.theme;
  check(root.dataset.palette === "classic" && root.dataset.themeChoice === "system", "fresh appearance");
  check(!localStorage.getItem("eva.palette"), "saved a preference with no click");
  const colors = getComputedStyle(root);
  const token = name => colors.getPropertyValue("--" + name).trim();
  function luminance(name) {
    const hex = token(name).slice(1);
    const rgb = (hex.length === 3 ? hex.replace(/./g, c => c + c) : hex).match(/../g);
    return rgb.reduce((sum, channel, i) => {
      const v = parseInt(channel, 16) / 255;
      const light = v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
      return sum + light * [0.2126, 0.7152, 0.0722][i];
    }, 0);
  }
  for (const theme of ["light", "dark"]) {
    mode(theme).click();
    const canvases = new Set(), accents = new Set();
    for (const id of ["classic", "paper", "ocean"]) {
      const choice = palette(id);
      choice.focus();
      choice.click();
      const context = theme + " " + id;
      check(root.dataset.theme === theme && root.dataset.palette === id, context + " selection");
      check(document.activeElement === choice && choice.getAttribute("aria-pressed") === "true" &&
        document.querySelectorAll('.settings-palettes [aria-pressed="true"]').length === 1, context + " focus and state");
      check(choice.clientWidth >= choice.scrollWidth && choice.offsetHeight >= (innerWidth <= 719 ? 44 : 40) &&
        choice.getBoundingClientRect().right <= innerWidth, context + " layout");
      canvases.add(token("bg"));
      accents.add(token("accent"));
      const contrast = (text, bg, minimum = 4.5) => {
        const a = luminance(text) + 0.05, b = luminance(bg) + 0.05;
        check(Math.max(a, b) / Math.min(a, b) >= minimum, context + " contrast " + text + " on " + bg);
      };
      for (const surface of ["bg", "rail", "surface", "surface-control", "surface-hover", "surface-sunken", "surface-elevated"]) {
        for (const text of ["text", "text-muted", "text-faint", "link", "accent"]) contrast(text, surface);
        contrast("focus", surface, 3);
      }
      for (const control of ["ink", "accent"]) {
        contrast("on-" + control, control);
        contrast("on-" + control, control + "-hover");
      }
      contrast("accent-soft-text", "accent-soft");
      for (const status of ["ok", "warn", "danger", "info"]) contrast(status + "-text", status + "-soft");
    }
    check(canvases.size === 3 && accents.size === 3, theme + " palettes differ");
  }
  mode("system").click();
  check(root.dataset.theme === device && root.dataset.palette === "ocean" &&
    localStorage.getItem("eva.palette") === "ocean", "device mode reset the palette");
  const original = Storage.prototype.setItem;
  try {
    Storage.prototype.setItem = function (key, value) {
      if (key === "eva.palette") throw new Error("storage denied");
      return original.call(this, key, value);
    };
    palette("paper").click();
    check(root.dataset.palette === "paper" && localStorage.getItem("eva.palette") === "ocean" &&
      $("#settings-appearance-panel [role=status]").textContent.includes("until you reload"), "storage refusal");
  } finally { Storage.prototype.setItem = original; }
  return issues;
})()
