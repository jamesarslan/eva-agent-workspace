// The preview accepts recipes only. No runs or project writes in this test.
(async () => {
  const q = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, label) => {
    for (let i = 0; i < 160; ++i) {
      if (probe()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error("Missing " + label);
  };
  const find = sel => wait(() => q(sel)?.offsetWidth, sel);
  const set = (sel, value, event = "input") => {
    q(sel).value = value;
    q(sel).dispatchEvent(new Event(event, { bubbles: true }));
  };
  const fits = sel => {
    const node = q(sel);
    check(node.scrollWidth <= node.clientWidth + 1, "overflow " + sel);
    for (const input of node.querySelectorAll("input")) {
      check(input.labels?.length, "label " + input.id);
    }
  };
  const level = "#factory-wizard-level";
  const limits = "#factory-wizard-limits";
  const field = "#factory-wizard-minutes-per-run";
  const daily = "#factory-wizard-runs-per-day";
  const prepare = "#factory-wizard-prepare-btn";
  const trust = "#factory-wizard-trust";
  const name = "#factory-wizard-confirm-name";
  const save = "#factory-wizard-confirm-btn";
  const original = window.fetch;
  const reviews = [], saves = [];
  // Use one unchanged preview to exercise hosts without the list capability.
  const lists = innerWidth !== 768;
  const local = "/api/local/factories";
  let listReads = 0;
  let wrongLimit = true;
  window.fetch = async (input, options = {}) => {
    const path = new URL(input, location.href).pathname;
    if ((options.method || "GET") === "GET") {
      if (lists && saves.length && path === local) {
        const data = await (await original.call(window, input, options)).json();
        const gallery = data.factories.find(f => f.name === "gallery");
        if (gallery) {
          delete gallery.batch_preview;
          gallery.batch_supported = true;
        }
        return Response.json(data);
      }
      if (path === local + "/gallery/batch") {
        listReads++;
        const detail = await (await original.call(window, local + "/gallery")).json();
        return Response.json({
          ...detail.recipe, recipe_revision: detail.recipe_revision, batch_revision: "before",
          batch: null, max_tasks: 10, max_task_chars: 4000, can_start: true,
          remaining_today: 2, work_level: "turbo",
        });
      }
      return original.call(window, input, options);
    }
    const body = JSON.parse(options.body);
    if (path === "/api/local/factories/prepare") {
      reviews.push(body);
      const response = await original.call(window, input, options);
      if (!wrongLimit) return response;
      wrongLimit = false;
      const result = await response.json();
      result.recipe.limits.runs_per_day++;
      return Response.json(result);
    }
    check(path === "/api/local/factories/confirm", "unexpected write " + path);
    saves.push(body);
    return original.call(window, input, options);
  };
  try {
    q('button[data-level-choice="build"]').click();
    location.hash = "#/factories";
    await find("#factory-create-open");
    q("#factory-create-open").click();
    await find("#factory-wizard-folder");
    set("#factory-wizard-folder", "/home/user/gallery");
    q("#factory-wizard-next-purpose").click();
    await find("#factory-wizard-next-exec");
    q("#factory-wizard-next-exec").click();
    await wait(() => q(level + " option[value=autonomous]:enabled"), "unlocked Autonomous");
    set("#factory-wizard-name", "gallery");
    set("#factory-wizard-worker", "pi");
    set("#factory-wizard-check", "node --test");
    check(!q(limits), "ordinary setup must stay simple");
    set(level, "autonomous", "change");
    await find(limits);
    fits(limits);
    check(Array.from(q(limits).querySelectorAll("input"), n => n.value).join(",") === "20,1,5", "initial limits");
    for (const value of ["", "0", "1.5", "241"]) {
      set(field, value);
      check(!q(field).checkValidity(), "invalid limit " + value);
      q(prepare).click();
      check(!reviews.length, "invalid limit reached server");
    }
    set(field, "3");
    set(daily, "2");
    set(level, "guarded", "change");
    await wait(() => !q(limits), "no caps when guarded");
    set(level, "autonomous", "change");
    await find(limits);
    check(q(field).value === "3" && q(daily).value === "2", "lost edited limits");
    q(prepare).click();
    await wait(() => document.body.innerText.includes("different run settings"), "unexpected server limits refused");
    check(!q(save), "offered a stale review");
    q(prepare).click();
    await find(name);
    check(q("#factory-review-limits").innerText.includes("3 min per run · 1 at once · 2 per day"), "reviewed caps");
    check(q(name).labels.length && !q(name).value && !q(trust).checked && q(save).disabled, "prefilled consent");
    fits("#factory-review-limits");
    q(trust).click();
    await wait(() => q(trust).checked, "trust");
    for (const value of ["", "Gallery", "gallery "]) {
      set(name, value);
      check(q(save).disabled, "wrong or missing name accepted");
      q(save).form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      check(!saves.length, "invalid name sent");
    }
    set(name, "gallery");
    check(!q(save).disabled, "exact name and trust");
    q(save).form.querySelector('button[type="button"]').click();
    await find(prepare);
    q(prepare).click();
    await find(name);
    check(!q(trust).checked && !q(name).value && q(save).disabled, "review carried old consent");
    set(name, "gallery");
    check(q(save).disabled, "no trust");
    q(trust).click();
    await wait(() => q(save) && !q(save).disabled, "confirm and save");
    q(save).click();
    await wait(() => document.body.innerText.includes("Code factory ready"), "saved recipe");
    check(reviews.length === 3 && reviews.every(r => r.level === "autonomous" && r.worker === "pi" &&
      r.limits.minutes_per_run === 3 && r.limits.runs_at_once === 1 && r.limits.runs_per_day === 2), "wrong review payload");
    check(saves.length === 1 && saves[0].confirm === "gallery" && saves[0].trust === true, "wrong confirmation");
    const draft = "#factory-wizard-prepare-list";
    if (lists) {
      await find(draft);
      check(listReads === 0, "started preparing a list without a click");
      q(draft).click();
      await find("#batch-input");
      // The page puts the caret there once it has checked the factory.
      await wait(() => document.activeElement === q("#batch-input"), "list did not receive focus");
      check(listReads === 1 && !q("#batch-input").value && q("#batch-review").disabled, "expected blank draft");
    } else {
      check(!q(draft) && !listReads, "unsupported host offered a real launch");
    }
    return "ok";
  } catch (error) {
    return String(error);
  } finally { window.fetch = original; }
})();
