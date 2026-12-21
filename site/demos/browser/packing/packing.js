(() => {
  const sv = new URLSearchParams(location.search).get("lang") === "sv";
  const label = sv ? "Pausa" : "Hold";
  const held = sv ? "Pausat" : "On hold";
  if (sv) {
    document.documentElement.lang = "sv";
    document.title = "Dagens leverans · Övning i Eva";
    for (const el of document.querySelectorAll("[data-sv]")) el.textContent = el.dataset.sv;
    const link = document.querySelector("footer a");
    link.textContent = "English";
    link.href = "?lang=en";
    link.lang = link.hreflang = "en";
  }
  const status = document.querySelector("[role=status]");
  const empty = status.textContent;
  const rows = [...document.querySelectorAll("tbody tr")];
  const reset = document.getElementById("reset");
  const refresh = () => {
    const ids = [];
    for (const row of rows) {
      const id = row.cells[0].textContent;
      const button = row.querySelector("button");
      const paused = button.getAttribute("aria-pressed") === "true";
      if (paused) ids.push(id);
      button.textContent = paused ? held : label;
      button.setAttribute("aria-label", button.textContent + " " + id);
      button.disabled = false;
    }
    status.textContent = ids.length ? ids.join(", ") + (sv ? " · Pausat" : " · On hold") : empty;
    reset.disabled = ids.length === 0;
  };
  for (const row of rows) {
    const button = row.querySelector("button");
    button.addEventListener("click", () => {
      button.setAttribute("aria-pressed", String(button.getAttribute("aria-pressed") !== "true"));
      refresh();
    });
  }
  reset.addEventListener("click", () => {
    for (const row of rows) row.querySelector("button").setAttribute("aria-pressed", "false");
    refresh();
    rows[0].querySelector("button").focus();
  });
  refresh();
})();
