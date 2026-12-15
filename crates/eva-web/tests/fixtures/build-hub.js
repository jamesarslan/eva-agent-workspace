// Real local preview. Only inspect the setup and exercise draft state.
(async () => {
  const $ = sel => document.querySelector(sel);
  const visible = sel => !!$(sel)?.offsetWidth;
  const expect = (condition, label) => { if (!condition) throw new Error(label); };
  const wait = async (probe, label) => {
    for (let i = 0; i < 100; ++i) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Missing " + label);
  };
  const click = sel => {
    const node = $(sel);
    expect(visible(sel), "Hidden " + sel);
    node.scrollIntoView({ block: "center", behavior: "instant" });
    const r = node.getBoundingClientRect();
    expect(node.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)), "Covered " + sel);
    node.click();
  };
  const type = (sel, value) => {
    expect(visible(sel), "Hidden " + sel);
    $(sel).value = value;
    $(sel).dispatchEvent(new Event("input", { bubbles: true }));
  };
  const fits = label => {
    for (const n of document.querySelectorAll(".factories-view, .factory-card, .maker-form, .factory-wizard-form, #makers-panel")) {
      expect(!n.offsetWidth || n.scrollWidth <= n.clientWidth + 1, label + " overflow at " + n.className);
    }
  };
  const inView = sel => $(sel).getBoundingClientRect().bottom <= $("#view-host").getBoundingClientRect().bottom;
  const fetchPreview = window.fetch;
  let writes = 0;
  window.fetch = (input, options = {}) => {
    if ((options.method || "GET") !== "GET") {
      writes++;
      return Promise.reject(new Error("No writes in this preview"));
    }
    return fetchPreview.call(window, input, options);
  };
  try {
    await wait(() => visible("#factory-create-open"), "factory list");
    const skill = "#maker-skill-open", mcp = "#maker-mcp-open";
    const name = "#maker-skill-name", id = "#maker-mcp-id";
    const remote = '[data-factory-name="demo-worker"]';
    expect(visible(skill) && visible(mcp) && !visible(name) && !visible(id), "unexpected maker form on entry");
    expect(!$(remote), "paired project in local list");
    fits("landing");
    click(skill);
    expect(inView(name), "skill editor opened below the screen");
    type(name, "release-notes");
    type("#maker-skill-instructions", "List changes by feature.");
    click(mcp);
    expect(inView(id), "MCP editor opened below the screen");
    expect(!visible(name) && $(mcp).getAttribute("aria-expanded") === "true", "both makers expanded");
    type(id, "notes-helper");
    type("#maker-mcp-name", "Notes helper");
    type("#maker-mcp-tool-name", "list_notes");
    click("#maker-mcp-submit");
    expect(visible("#maker-mcp-error") && !$("#maker-mcp-approve").checked && !writes, "sandbox approval bypassed");
    fits("MCP");
    click(skill);
    expect($(name).value === "release-notes" && $("#maker-skill-instructions").value === "List changes by feature.", "skill draft lost");
    click('#factories-tabs [data-tab="proofs"]');
    await wait(() => visible("#factory-proof-ledger .proof-filters"), "proof list");
    click('#factories-tabs [data-tab="factories"]');
    expect(visible(name) && $(name).value === "release-notes", "skill draft lost after switching tabs");
    click(mcp);
    expect($(id).value === "notes-helper" && !$("#maker-mcp-approve").checked, "server draft or consent changed");
    click("#factory-create-open");
    const pick = '.factory-project-chip[data-project-folder="/home/user/demo-repo"]';
    await wait(() => visible(pick), "project shortcut");
    click(pick);
    click("#factory-import-open");
    expect(!visible("#factory-wizard-folder"), "visible setup beneath import");
    type("#factory-import-name", "second-example");
    click("#factory-import-open");
    expect($("#factory-wizard-folder").value === "/home/user/demo-repo", "import overwrote setup folder");
    click("#factory-wizard-next-purpose");
    type("#factory-wizard-purpose", "Maintain the sign-up page.");
    click("#factory-import-open");
    expect($("#factory-import-name").value === "second-example", "import draft lost");
    click("#factory-import-open");
    expect($("#factory-wizard-purpose").value === "Maintain the sign-up page.", "setup draft lost");
    click("#factory-wizard-next-exec");
    fits("run settings");
    const approval = $("#factory-wizard-level").parentNode.querySelector(".custom-select-label");
    expect(approval.scrollWidth <= approval.clientWidth + 1, "clipped approval rule");
    click("#factory-wizard-close");
    await Promise.resolve();
    expect(document.activeElement === $("#factory-create-open"), "resume setup focus lost");
    expect(visible(id) && $(id).value === "notes-helper", "tool draft lost on setup close");
    click(".machine-switcher summary");
    click(".factory-machines button:last-child");
    await wait(() => visible(remote), "paired factories");
    expect(!$(remote + " [data-action]") && $(remote).innerText.includes("View only"), "paired row offered local actions");
    fits("all computers");
    const { renderFactories } = await import("/ui/view-factories.js");
    const scratch = document.createElement("div");
    renderFactories(scratch, {
      wizard: { open: true, step: 1 }, projects: [
        { name: "Local", folder: "/same" }, { name: "Other", machine: "gpu-box", folder: "/same" },
      ],
    });
    expect(scratch.querySelectorAll(".factory-project-chip").length === 1 &&
      scratch.querySelector(".factory-project-chip span").textContent === "Local", "paired shortcut offered as a local folder");
    expect(!writes, "opening a panel submitted a draft");
    return "ok";
  } catch (e) { return e.message; }
  finally { window.fetch = fetchPreview; }
})()
