// Use the real screens and data loaders. Stub the computers, four local model
// choices and final save so the preview cannot create an account or start a model.
(async () => {
  const q = (s, root = document) => root.querySelector(s);
  const wait = async (probe, label) => {
    const until = performance.now() + 7000;
    while (!probe()) {
      if (performance.now() > until) throw Error("Waiting for " + label);
      await new Promise(resolve => setTimeout(resolve, 16));
    }
    return probe();
  };
  const editor = () => q("dialog[open] .agent-editor") || q("dialog[open].agent-editor");
  const check = (v, msg) => { if (!v) throw Error(msg); };
  const button = (text, root = editor() || q(".agents-page") || document) =>
    [...root.querySelectorAll("button")].find(b => b.textContent.trim() === text);
  const field = (label) => q('[aria-label="' + label + '"]', editor());
  function select(label, value) {
    const el = field(label);
    check(el && !el.disabled, "unavailable field " + label);
    el.value = value;
    check(el.selectedOptions.length && !el.selectedOptions[0].disabled, "unavailable option " + label);
    el.dispatchEvent(new Event("change", { bubbles:true }));
  }
  function model(label, text) {
    const item = [...field(label).options].find(o => o.textContent.includes(text));
    check(item, label + " missing " + text);
    select(label,item.value);
  }
  const real = window.fetch, calls = [], notes = [], presets = [];
  const catalog = ["one", "two", "three", "four"].map(name => ({
    kind:"lane",engine:"harness",provider_label:"Example",model_label:"Model " + name,
    selector:"lane:" + name,can_use_in_chat:true,ready:true,thinking_levels:["medium","high"],
  }));
  const menu = { accounts: [menuKit.account("local", "This computer", ["harness", "Eva Native"], ["one", "two", "three", "four"].map(name =>
    menuKit.row(name, "Model " + name, { engine: "harness", model: "lane:" + name, work: { harness: "eva", preset: "lane:" + name, model_connection: "", model: "" } }, { efforts: ["medium", "high"] })))] };
  window.fetch = async (url, opts = {}) => {
    const u = new URL(url, location.href);
    if (u.origin !== location.origin) throw Error("external request");
    if (u.pathname === "/api/agents" && (!opts.method || opts.method==="GET")) {
      const current = await (await real(url,opts)).json();
      return Response.json({ ...current, linux:false, machines:[
        {label:"Lab",target:"lab.example",os:"posix"}, {label:"Client",target:"client.example",os:"windows"},
      ] });
    }
    const listed = menuKit.answer(menu, u, opts);
    if (listed) return listed;
    if (u.pathname === "/api/local/model-connections") return Response.json({ catalog });
    if (u.pathname === "/api/local/native-presets") {
      presets.push(opts.method || "GET");
      return Response.json({
        active:"daily", lanes:["one","two","three","four"].map(id=>({id,label:"Example"})),
        presets:[
          {name:"daily",primary:"two",worker:"four"},
          {name:"solo",primary:"one"},
          {name:"old",primary:"two",worker:"gone"},
        ],
      });
    }
    if (u.pathname === "/api/agents/eva/memory") {
      check(new Headers(opts.headers).get("X-Eva-Agent") === "active", "missing agent guard");
      if (opts.method === "PUT") {
        notes.push(JSON.parse(opts.body));
        return Response.json({ok:true,id:"eva"});
      }
      return Response.json({revision:0, notes_only:true, memory:{preferences:"Short answers",facts:"Existing fact"}});
    }
    if (u.pathname === "/api/agents" && opts.method === "POST") {
      calls.push({ payload:JSON.parse(opts.body),guard:new Headers(opts.headers).get("X-Eva-Agent") });
      return Response.json({ok:true,id:"agent-workshop"});
    }
    return real(url, opts);
  };
  try {
    location.hash = "#/agents";
    await wait(() => q(".agent-card"), "agent list");
    button("New agent").click();
    await wait(editor,"agent editor");
    select("Start from a template","1");
    const name = field("Name") || q('input[type="text"]',editor());
    name.value = "Workshop";
    name.dispatchEvent(new Event("input",{bubbles:true}));
    button("Workspace").click();
    check(!field("Screen computer"),"an inactive screen has a target");
    select("Agent screen","desktop");
    check(field("Screen computer").selectedOptions[0].disabled,"offered a local Linux desktop on Windows");
    button("Create agent").click();
    check(!calls.length && editor().textContent.includes("Select a Linux computer"),"saved an unsupported target");
    select("Screen computer","lab.example");
    check(field("Agent screen").value==="desktop","changing computer lost the desktop choice");
    select("Agent screen","off");
    check(!field("Screen computer"),"off kept the old target");
    select("Agent screen","browser");
    button("Models").click();
    await wait(() => q("#agent-model-pick", editor()), "model button");
    await menuKit.pick("agent-model-pick", "Model two");
    function budget(text) {
      const fieldEl=field("Working context in tokens");
      fieldEl.value=text;
      fieldEl.dispatchEvent(new Event("input",{bubbles:true}));
    }
    budget("4096");
    await menuKit.pick("agent-model-pick", "Model one");
    check(!field("Working context in tokens").value,"budget carried across models");
    for(const bad of ["-1","0","2047","5000.5","1048577"]) {
      budget(bad);button("Create agent").click();
      check(!calls.length && editor().textContent.includes("whole number"),"saved invalid context");
    }
    budget("32768");
    await menuKit.level("agent-model-pick", "Model one", "High");
    check(menuKit.shown("agent-model-pick") === "Model one · High", "the level is not shown");
    model("Add a backup","Model two");
    model("Add a backup","Model three");
    model("Worker model","Model four");
    button("Move up").click();
    check(field("Backup 1").selectedOptions[0].textContent.includes("Model three"), "wrong backup order");
    button("Skills & apps").click();
    await wait(() => q('[data-key="parallel-review"] input', editor()), "starter skills");
    check(q('[data-key="parallel-review"] input',editor()).checked, "template did not set its starter skills");
    check(!q('[data-key="browser-check"] input',editor())?.checked, "template included unrelated skills");
    button("Choose none").click();
    q('[data-key="parallel-review"] input', editor()).click();
    button("Access").click();
    const internet = () => [...editor().querySelectorAll("label")].find(l => l.textContent.startsWith("May use the internet"))?.querySelector("input");
    check(internet()?.checked, "an editor starts without the internet");
    select("Project access","read");
    check(!internet().checked, "a new agent that may only read starts with the internet");
    select("Project access","write");
    check(internet().checked, "an editor stays without the internet");
    internet().click();
    select("Project access","read");
    select("Project access","write");
    check(!internet().checked, "the project access changed what the person chose");
    const ask = field("Ask before acting");
    check(ask.value === "smart" && [...ask.options].filter(o => o.disabled).length === 2, "wrong access for Balanced");
    check(editor().scrollWidth <= editor().clientWidth + 1, "agent editor overflow");
    button("Create agent").click();
    await wait(() => calls.length,"guarded save");
    const {payload,guard} = calls[0], o = payload.options;
    check(calls.length === 1 && guard === "active" && payload.name === "Workshop", "unguarded save");
    check(!payload.read_only && !o.full && !o.full_projects.length && !o.ask_changes && !o.shared_memory, "unrequested grants");
    check(o.screen === "browser" && !o.machine && o.tools.skills.join() === "parallel-review", "lost the workspace");
    check(o.internet === false, "lost the internet choice");
    check(o.context_window===32768,"lost working context");
    check(o.model.model === "lane:one" && o.model.effort === "high" && o.worker_model.model === "lane:four" &&
      o.fallbacks.map(m => m.model).join() === "lane:three,lane:two", "changed the route on save");
    const open = await wait(() => !editor() && q('[data-agent="eva"] .agent-open'), "existing agent");
    open.click();
    await wait(editor,"hub editor");
    button("Memory").click();
    const prefs = await wait(() => field("Your preferences"), "hub memory");
    check(prefs.value === "Short answers" && !button("Review suggestions"), "wrong hub controls");
    prefs.value = "Use bullet points";
    prefs.dispatchEvent(new Event("input",{bubbles:true}));
    button("Save notes").click();
    await wait(() => notes.length && !editor(), "saved hub notes");
    check(calls.length === 1 && Object.keys(notes[0]).sort().join() === "facts,preferences,revision" &&
      notes[0].revision === 0 && notes[0].preferences === "Use bullet points" &&
      notes[0].facts === "Existing fact", "hub save changed more than the notebook");
    check(!presets.length, "fetched presets before opening the picker");
    button("New agent").click();
    await wait(editor,"second agent");
    select("Start from a template","1");
    button("Models").click();
    await wait(() => button("Copy a Native preset"), "preset picker");
    await menuKit.level("agent-model-pick", "Model one", "High");
    budget("8192");
    model("Add a backup","Model two");
    model("Add a backup","Model three");
    select("Backup 1 reasoning","medium");
    model("Worker model","Model one");
    const preview = async () => {
      button("Copy a Native preset").focus();
      button("Copy a Native preset").click();
      await wait(() => field("Native preset"), "saved presets");
    };
    await preview();
    select("Native preset","old");
    check(button("Copy models").disabled && editor().textContent.includes("gone · Unavailable"), "unavailable worker offered");
    button("Close preview").click();
    check(!field("Native preset") && field("Worker model").selectedOptions[0].textContent.includes("Model one"), "cancel edited the draft");
    await preview();
    select("Native preset","solo");
    check(editor().textContent.includes("Worker · Same as main"), "implicit worker missing");
    button("Copy models").click();
    check(menuKit.shown("agent-model-pick") === "Model one · High" && field("Backup 2") &&
      field("Working context in tokens").value === "8192" && !field("Worker model").value, "lost same-model overrides");
    await preview();
    check(editor().textContent.includes("Main · Model two") && editor().textContent.includes("Worker · Model four") &&
      editor().textContent.includes("Backup 1 becomes the main model") && editor().textContent.includes("resets to Auto"),
      "missing roles or effects of the copy");
    check(editor().scrollWidth <= editor().clientWidth + 1, "preset editor overflow");
    button("Copy models").click();
    check(calls.length === 1 && menuKit.shown("agent-model-pick") === "Model two · Medium" &&
      field("Worker model").selectedOptions[0].textContent.includes("Model four") &&
      field("Backup 1").selectedOptions[0].textContent.includes("Model three") && !field("Backup 2") &&
      !field("Working context in tokens").value, "incorrect copy or early save");
    const offer = Array.from(editor().querySelectorAll("label")).find(l => l.textContent.includes("Let Eva decide"))?.querySelector("input");
    check(offer && !offer.checked, "copying models granted automatic handoffs");
    offer.click();
    select("Worker model reasoning","high");
    button("Create agent").click();
    await wait(() => calls.length === 2, "save copied preset");
    const saved = calls[1].payload.options;
    check(saved.model.engine === "harness" && saved.model.model === "lane:two" && saved.model.effort === "medium" &&
      saved.offer_worker && saved.worker_model.model === "lane:four" && saved.worker_model.effort === "high" &&
      saved.fallbacks.map(m => m.model).join() === "lane:three" && !saved.full &&
      saved.tools.skills.includes("parallel-review"), "wrong saved roles or unrelated changes");
    const {agentModelFields} = await import("/ui/agent-model.js");
    const pinned = agentModelFields({local_model_only:true,model:saved.model}, {catalog});
    check(!button("Copy a Native preset",pinned) && presets.join() === "GET,GET,GET", "offered to change a local pin or edited shared defaults");
    return "ok";
  } finally { window.fetch = real; }
})()
