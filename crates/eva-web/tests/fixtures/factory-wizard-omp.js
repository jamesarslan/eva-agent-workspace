// The only server write exercised here is the preview's prepare endpoint.
(async () => {
  const q = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, label) => {
    // The limit only ends a check that never comes true. A busy computer may take long for one step.
    const end = performance.now() + 30000;
    while (!probe()) {
      if (performance.now() > end) throw new Error("Missing " + label);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
  };
  const find = sel => wait(() => q(sel)?.offsetWidth, sel);
  const set = (sel, value) => {
    q(sel).value = value;
    q(sel).dispatchEvent(new Event("input", { bubbles: true }));
  };
  const read = window.fetch;
  const probes = [], prepared = [], writes = [];
  const worker = "#factory-wizard-worker";
  const picker = "#factory-wizard-omp";
  const trigger = picker + " + .custom-select-trigger";
  const back = "#factory-wizard-back-purpose";
  const next = "#factory-wizard-next-exec";
  const menu = () => Array.from(q(picker).options, o => o.value).filter(Boolean);
  const original = ["default", "Studio.v2_A", "studio.v2_a", "p".repeat(96)];
  const configRow = name => ({ name, id: "omp:" + name, harness: "omp", source: "omp_config",
    ready: true, model: "hidden-model-field", label: "ignored-label" });
  const report = names => ({
    omp: { installed: true, supports_preset: true, config_found: true, presets: names.map(name => ({ name })) },
    presets: names.map(configRow), omp_work_preset: "default",
  });
  const data = report([...original, "p".repeat(97), "-flag", "has space", "bad/name", "ß", "duplicate",
    "duplicate", "not-ready", "builtin", "missing-id", "other", "shared", "shared:example", "twice"]);
  data.presets.push(configRow("twice"), configRow("foreign"));
  data.presets.find(p => p.name === "not-ready").ready = false;
  data.presets.find(p => p.name === "builtin").source = "builtin";
  data.presets.find(p => p.name === "missing-id").id = "omp:elsewhere";
  data.presets.find(p => p.name === "other").harness = "freehand";
  data.presets.find(p => p.name === "shared").source = "shared_provider";
  data.omp.presets.push({ name: "no-worker" });
  window.fetch = async (input, options = {}) => {
    const path = new URL(input, location.href).pathname;
    if ((options.method || "GET") !== "GET") {
      writes.push(path);
      check(path === "/api/local/factories/prepare", "unexpected write " + path);
      prepared.push(JSON.parse(options.body));
      const response = await read.call(window, input, options);
      if (prepared.length > 1) return response;
      const changed = await response.json();
      changed.recipe.worker = "auto";
      return Response.json(changed);
    }
    if (path === "/api/local/presets") return new Promise(resolve => probes.push(resolve));
    return read.call(window, input, options);
  };
  try {
    q("#factory-create-open").click();
    await find("#factory-wizard-folder");
    set("#factory-wizard-folder", "/home/user/gallery");
    q("#factory-wizard-next-purpose").click();
    await find(next);
    check(!probes.length, "discovery ran before the worker step");
    q(next).click();
    await wait(() => probes.length === 1 && q(worker), "first discovery");
    check(q(worker).value === "auto" && !q(picker), "unselected worker");
    set("#factory-wizard-check", "node --test");
    q(worker).focus();
    set(worker, "pi");
    probes[0](Response.json(data));
    await find(trigger);
    check(q(worker).value === "pi", "late discovery changed a manual edit");
    // Other reads of the page land here too, and each of them draws the step again.
    check(document.activeElement === q(worker), "the cursor left the worker field for " + document.activeElement.tagName);
    check(JSON.stringify(menu()) === JSON.stringify(original), "non-host or malformed preset in menu");
    q(trigger).scrollIntoView({ block: "center", behavior: "instant" });
    q(trigger).click();
    const options = q(picker).parentElement.querySelector(".select-popover");
    const box = options.getBoundingClientRect();
    check(box.left >= -1 && box.right <= innerWidth + 1 && options.scrollWidth <= options.clientWidth + 1, "picker overflow");
    check(!options.querySelector('[data-value=""]').offsetHeight, "action label mistaken for a preset");
    check(!options.textContent.includes("hidden-model-field") && !options.textContent.includes("ignored-label"), "unnecessary metadata");
    options.querySelector('[data-value="Studio.v2_A"]').click();
    const profile = "omp-preset:Studio.v2_A";
    check(q(worker).value === profile && q(picker).value === "Studio.v2_A" &&
      !writes.length && q("#factory-worker-hint").innerText.includes("OMP keeps"), "preset opt-in");
    set(worker, "pi");
    check(!q(picker).value, "manual worker retained an OMP selection");
    q(trigger).click();
    options.querySelector('[data-value="Studio.v2_A"]').click();
    check(q(worker).value === profile, "manual worker blocked re-selection");
    q("#factory-wizard-prepare-btn").click();
    await wait(() => document.body.innerText.includes("different run settings"), "substituted worker refused");
    check(!q("#factory-wizard-confirm-btn") && probes.length === 1, "review allowed or repeated discovery");
    q("#factory-wizard-prepare-btn").click();
    await find("#factory-wizard-trust");
    check(prepared.length === 2 && prepared.every(p => p.worker === profile && !p.limits), "wrong preset or implicit limits");
    check(q("#factory-prepare-review").innerText.includes(profile) &&
      q("#factory-wizard-trust").labels[0].innerText.includes("Studio.v2_A") &&
      !q("#factory-wizard-trust").checked && q("#factory-wizard-confirm-btn").disabled, "unreviewed choice");
    q("#factory-wizard-confirm-btn").form.querySelector('button[type="button"]').click();
    await wait(() => probes.length === 2 && q(back), "refresh on return");
    q(back).click();
    await find(next);
    q(next).click();
    await wait(() => probes.length === 3 && q(worker), "new worker visit");
    probes[1](Response.json(report(["late"])));
    probes[2](Response.json(report(["current"])));
    await find(trigger);
    check(menu().join(",") === "current" && q(worker).value === profile, "stale or silently switched worker");
    for (const response of [
      Response.json({ ...data, omp: { ...data.omp, supports_preset: false } }),
      Response.json({ ...data, omp: { ...data.omp, installed: false } }),
      Response.json({ ...data, omp: { ...data.omp, config_found: false } }),
      Response.json({ presets: [configRow("orphan")] }),
      Response.json({ error: "Unavailable" }, { status: 404 }),
    ]) {
      const n = probes.length;
      q(back).click();
      await find(next);
      q(next).click();
      await wait(() => probes.length === n + 1 && q(worker), "discovery check");
      probes[n](response);
      await new Promise(resolve => setTimeout(resolve, 20));
      check(!q(picker) && q(worker).value === profile && !q(worker).disabled, "unavailable CLI exposed a choice or changed worker");
    }
    check(writes.length === 2, "unexpected launch or save");
    return "ok";
  } catch (error) {
    return String(error);
  } finally { window.fetch = read; }
})();
