// Shared by the checks that use the message box of Chat and Work: what a person does with its lists.
const boxKit = {
  button: (id) => document.getElementById(id),
  card: (id) => document.getElementById(id + "-card"),
  row: (id, entry) => boxKit.card(id)?.querySelector(`[data-entry="${CSS.escape(entry)}"]`),
  entries: (id) => [...(boxKit.card(id)?.querySelectorAll(".box-list-rows [data-entry]") || [])].map((row) => row.dataset.entry),
  on: (id, entry) => boxKit.row(id, entry)?.getAttribute("aria-checked") === "true",
  off: (id, entry) => boxKit.row(id, entry)?.getAttribute("aria-disabled") === "true",
  // The value a button stands for: the project, the mode.
  value: (id) => boxKit.button(id)?.dataset.value,
  text: (id) => boxKit.button(id)?.textContent.trim(),
  async until(probe, why) {
    // The limit only ends a check that never comes true. A busy computer may take long for one step.
    const end = performance.now() + 30000;
    while (!probe()) {
      if (performance.now() > end) throw new Error(why);
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
  },
  async open(id) {
    await boxKit.until(() => boxKit.button(id) && !boxKit.button(id).disabled, "no button " + id);
    if (!boxKit.card(id)) boxKit.button(id).click();
    await boxKit.until(() => boxKit.entries(id).length, "the list of " + id + " is empty");
    const card = boxKit.card(id).getBoundingClientRect();
    if (card.top < -1 || card.left < -1 || card.right > innerWidth + 1 || card.bottom > innerHeight + 1) throw new Error("the list of " + id + " is outside the screen");
  },
  // Choose one entry. The next name is one of the list that this entry opens.
  async pick(id, ...path) {
    await boxKit.open(id);
    for (const entry of path) {
      // Modes that ask more often stand one list further.
      if (!boxKit.row(id, entry) && ["strict", "ask"].includes(entry)) boxKit.row(id, "more-modes")?.click();
      await boxKit.until(() => boxKit.row(id, entry), "no entry " + entry + " in " + id + ": " + boxKit.entries(id));
      if (boxKit.off(id, entry)) throw new Error(entry + " is off: " + boxKit.row(id, entry).textContent);
      boxKit.row(id, entry).click();
    }
  },
  async close(id) {
    boxKit.card(id)?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await boxKit.until(() => !boxKit.card(id), "the list of " + id + " stays open");
  },
  // The agent and the account that the next message goes to.
  agent: () => boxKit.button("chat-model-picker")?.dataset.agent || "",
  account: () => boxKit.button("chat-model-picker")?.dataset.account || "",
  // The menu of models. In front of it stands the level, with the model's name as the way in.
  async models() {
    const picker = "chat-model-picker";
    await boxKit.until(() => boxKit.button(picker) && !boxKit.button(picker).disabled, "no model button");
    if (!document.getElementById(picker + "-menu")) boxKit.button(picker).click();
    document.querySelector("#" + picker + "-card .box-level-model")?.click();
    await boxKit.until(() => document.getElementById(picker + "-menu"), "no menu of models");
    return [...document.querySelectorAll("#" + picker + "-menu .model-row")];
  },
  // The row of an account that only Work can use. Without one the menu closes again.
  async workOnly(name) {
    const row = (await boxKit.models()).find((node) => node.querySelector(".model-row-name").textContent === name && node.textContent.includes("Only for Work"));
    if (!row) boxKit.button("chat-model-picker").click();
    return row || null;
  },
  // Choose an agent, an account or a model in the menu of models. The row is made up: it stands for
  // what the server would list for them.
  async use(agent, account = "", model = "") {
    const { loadMenu } = await import("/ui/model-store.js");
    const name = "Row for " + [agent, account, model].filter(Boolean).join(" ");
    const real = window.fetch;
    window.fetch = (input, init) => (new URL(input?.url || input, location.href).pathname === "/api/local/model-menu" && (init?.method || "GET") === "GET"
      ? Promise.resolve(Response.json({ current: {}, chosen: {}, accounts: [{ id: "made-up", name: "Made up", kind: "api", engine: agent, engine_label: agent, state: "ready",
        models: [{ id: model, model, name, on: true, efforts: [], engines: [agent], route: { engine: agent, profile: account, model, work: {} } }] }] }))
      : real(input, init));
    await loadMenu({ force: true });
    await boxKit.models();
    const row = () => [...document.querySelectorAll("#chat-model-picker-menu .model-row")].find((node) => node.querySelector(".model-row-name").textContent === name);
    await boxKit.until(row, "the menu does not offer " + name);
    row().click();
    window.fetch = real;
    await loadMenu({ force: true });
    await boxKit.until(() => boxKit.agent() === agent && boxKit.account() === account, "the menu did not choose " + name + " but " + boxKit.agent() + " " + boxKit.account());
  },
  // What stands at the end of an entry, such as the apps that this chat uses now.
  async note(id, entry) {
    await boxKit.open(id);
    await boxKit.until(() => boxKit.row(id, entry), "no entry " + entry + " in " + id + ": " + boxKit.entries(id));
    const read = () => boxKit.row(id, entry).querySelector(".box-list-side")?.textContent || "";
    // The list of apps is read when "+" opens.
    await new Promise((resolve) => setTimeout(resolve, 120));
    const text = read();
    await boxKit.close(id);
    return text;
  },
  async list(id) {
    await boxKit.open(id);
    const entries = boxKit.entries(id);
    await boxKit.close(id);
    return entries;
  },
};
