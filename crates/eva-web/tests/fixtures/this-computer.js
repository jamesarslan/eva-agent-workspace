// The permissions of Eva's computer: what stands there, what a press sends, and what stays away.
(async () => {
  const problems = [];
  const check = (ok, what) => { if (!ok) problems.push(what); };
  const pause = (ms) => new Promise((done) => setTimeout(done, ms));
  const until = async (test, what) => {
    for (let i = 0; i < 80; i++) { if (test()) return true; await pause(50); }
    problems.push("never: " + what);
    return false;
  };
  const row = (id, name, state, needed, button) => ({ id, name, why: "Only for " + id + ".", state, needed, button });
  let here = true;
  let known = true;
  const rows = [
    row("notifications", "Notifications", "not_asked", true, "Allow"),
    row("start_at_sign_in", "Start when you sign in", "on", true, null),
    row("accessibility", "Accessibility for DSH Computer Use", "unknown", false, "Open System Settings"),
    row("folders", "Folders", "not_asked", false, null),
  ];
  const asked = [];
  const real = window.fetch;
  window.fetch = async (path, options = {}) => {
    if (!String(path).startsWith("/api/this-computer/permissions")) return real(path, options);
    if (!known) return Response.json({ error: "no" }, { status: 404 });
    if (options.method === "POST") {
      const { id } = JSON.parse(options.body);
      asked.push(id);
      if (id === "accessibility") return Response.json({ error: "Settings did not open." }, { status: 409 });
      rows[0] = row("notifications", "Notifications", "on", true, null);
      return Response.json({ ok: true });
    }
    return Response.json({ here, at_first_use: "The system asks for folders by itself.",
      permissions: here ? rows : rows.map((one) => ({ ...one, button: null })) });
  };
  localStorage.removeItem("eva.permissions.later");
  const { thisComputer } = await import("/ui/this-computer.js");
  const host = document.createElement("div");
  host.className = "first-steps-view";
  host.style.gridColumn = "1 / -1";
  document.body.replaceChildren(host);

  // An Eva that does not know the page shows nothing at all.
  known = false;
  host.append(thisComputer({ setup: true }));
  await pause(300);
  check(host.firstChild.hidden, "nothing stands there without an answer");
  known = true;

  const setup = thisComputer({ setup: true });
  if (!await until(() => !setup.hidden, "the first steps show open permissions")) return problems;
  const text = () => setup.textContent;
  const button = (words) => [...setup.querySelectorAll("button")].find((one) => one.getAttribute("aria-label")?.startsWith(words));
  check(setup.querySelectorAll(".this-computer-row").length === 3, "one line for each");
  check(text().includes("Not asked yet") && text().includes("Not visible to Eva") && text().includes("by itself"), "states and hint");
  check(!setup.querySelector(".btn.primary"), "the button for the first model stands out, not these");
  check(!text().includes("Folders"), "a line without a button has nothing to do here");
  check(!button("Later: Notifications") && button("Later: Accessibility"), "only what one ability needs can wait");
  check(document.documentElement.scrollWidth <= innerWidth, "fits the page");
  const edge = setup.getBoundingClientRect().right;
  check([...setup.querySelectorAll("button")].every((one) => one.getBoundingClientRect().right <= edge), "a button sticks out of the card");

  button("Allow: Notifications").click();
  await until(() => setup.querySelector('[data-state="on"] strong')?.textContent === "Notifications", "a press turns the line on");
  check(!setup.hidden, "the lines stay after the press");
  button("Open System Settings").click();
  await until(() => text().includes("Settings did not open."), "a problem is said");
  button("Later: Accessibility").click();
  check(!text().includes("Accessibility"), "later takes the line away");
  check(asked.join() === "notifications,accessibility", "asked " + asked);

  // Settings keep the line. Another computer sees the state and no button.
  here = false;
  const pane = document.createElement("div");
  document.body.append(pane);
  pane.append(thisComputer());
  await until(() => pane.textContent.includes("Accessibility"), "settings keep what waits");
  check(!pane.querySelector("button") && pane.textContent.includes("open Eva on the computer she runs on"), "no button from elsewhere");
  check(thisComputer() === pane.firstChild, "a page drawn again keeps its lines");
  return problems;
})()
