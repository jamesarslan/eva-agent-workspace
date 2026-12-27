// Before the first project, Work shows only what is of use then. The rest comes with the project.
const buttons = () => [...document.querySelectorAll(".work-hub button, .work-hub .btn, .work-hub [role=tab]")]
  .filter((node) => node.checkVisibility()).map((node) => node.textContent.trim());
const real = window.fetch;
let nothing = true;
window.fetch = async (input, init = {}) => {
  const answer = await real(input, init);
  if (!nothing || new URL(input?.url || input, location.href).pathname !== "/api/local/work-sessions") return answer;
  return Response.json({ ...await answer.json(), projects: [], sessions: [], needs_you: [] });
};
location.hash = "#/work";
await wait(() => q(".work-hub")?.innerText.includes("Start with a folder"), "the empty page");
if (buttons().join() !== "Remote sessions,Add project") throw Error("too much on an empty page: " + buttons());
if (q(".work-hub").scrollWidth > innerWidth) throw Error("wider than the screen");

nothing = false;
location.hash = "#/settings";
await wait(() => !q(".work-hub"), "another page");
location.hash = "#/work";
await wait(() => buttons().includes("Plan work") && buttons().includes("Watch") && buttons().includes("Archived sessions"), "everything with a project");
if (buttons().filter((name) => name === "Add project").length !== 1) throw Error("Add project twice");
window.fetch = real;
return "ok";
