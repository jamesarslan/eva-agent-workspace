// "Start a Work session" can make a new folder, and can allow everything after its warning. The
// choice goes to Eva only when it is pressed, and it never comes back with the next session.
(async () => {
  const q = selector => document.querySelector(selector);
  const check = (ok, why) => { if (!ok) throw new Error(why); };
  const wait = async (probe, why) => {
    const until = performance.now() + 8000;
    while (!probe()) {
      check(performance.now() < until, why);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    return probe();
  };
  const prior = window.fetch;
  const creates = [], folders = [];
  let finishFolder, hub = false;
  window.fetch = async (path, opts = {}) => {
    const url = new URL(path, location.href);
    check(url.origin === location.origin, "external request");
    if (url.pathname === "/api/asking-off/offer") {
      return Response.json({ offered:!hub, native_work:hub, preselect:hub, reason:null, warning:"It can delete things.", never:"Eva never wipes a disk.",
        boxes:[{ id:"in_my_name", label:"Ask before paying", ticked:true }, { id:"deletes", label:"Ask before deleting", ticked:true }] });
    }
    if (url.pathname === "/api/local/projects" && opts.method === "POST") {
      const body = JSON.parse(opts.body);
      folders.push(body);
      if (body.create_child.includes("/")) return Response.json({ error:"Enter a new folder name without a path.", code:"invalid" }, { status:400 });
      if (body.create_child === "later") {
        await new Promise(resolve => { finishFolder = resolve; });
        return Response.json({ project:{ id:"p_later", name:"later", folder:"/home/user/later", folder_exists:true } }, { status:201 });
      }
      return Response.json({ project:{ id:"p_lab", name:body.create_child, folder:"/home/user/" + body.create_child, folder_exists:true } }, { status:201 });
    }
    if (url.pathname === "/api/local/work-sessions" && opts.method === "POST") {
      creates.push({ body:JSON.parse(opts.body), here:new Headers(opts.headers).get("X-Eva-Agent") });
      return Response.json({ error:"Review this session again." }, { status:409 });
    }
    return prior(path, opts);
  };
  const submit = () => q("[data-launcher-submit]");
  const open = async () => {
    (await wait(() => q("[data-work-new-session]"), "Work")).click();
    await wait(() => submit() && !submit().disabled, "the dialog");
    if (q('[data-harness="omp"]').getAttribute("aria-pressed") !== "true") q('[data-harness="omp"]').click();
    await wait(() => !submit().disabled && !q(".work-everything").hidden, "the choice that allows everything");
  };
  const choose = value => {
    const field = q("#work-launch-project");
    field.value = value;
    field.dispatchEvent(new Event("change", { bubbles:true }));
  };
  try {
    const { everythingChoice } = await import("/ui/work-launch.js");
    hub = true;
    const owner = everythingChoice(() => {});
    owner.sync(true, true);
    await wait(() => owner.chosen(), "the verified owner's Native setting");
    owner.sync(true, false);
    check(owner.box.hidden && !owner.chosen(), "owner access leaked to another program");
    owner.sync(true, true);
    check(!owner.chosen(), "owner grant returned after switching programs");
    const draft = everythingChoice(() => {}, null, false);
    draft.sync(true, true);
    await wait(() => !draft.box.hidden, "hub choice after restoring a draft");
    check(!draft.chosen(), "restoring a draft preselected full access");
    hub = false;
    location.hash = "#/work";
    await open();
    check(!q("#work-new-folder-name"), "asked for a folder name too early");
    // Both projects offer full access. A different project needs its own confirmation.
    const everything = q("#work-launch-everything");
    choose("p_notes");
    const remember = q("#work-launch-remember");
    check(!q(".work-everything").hidden && !everything.checked && !remember.checked, "the first project");
    remember.click();
    choose("p_api");
    check(!remember.checked, "permission to save followed a project change");
    choose("p_notes");
    remember.click();
    everything.click();
    check(!remember.checked && remember.disabled, "full access could be saved as a project default");
    const preset = q("#work-launch-preset");
    const other = preset.value === "fast" ? "default" : "fast";
    preset.value = other;
    preset.dispatchEvent(new Event("change", { bubbles: true }));
    check(preset.value === other && !everything.checked && !remember.checked, "changing the model replayed a grant");
    everything.click();
    q('.work-launch-footer input[data-box="in_my_name"]').click();
    choose("p_api");
    check(!q(".work-everything").hidden && !everything.checked && !q(".allow-all-terms") && !remember.checked && !remember.disabled, "access followed the project change");
    everything.click();
    check(!q('.work-launch-footer input[data-box="in_my_name"]').checked, "a group followed the project change");
    const before = q("#work-launch-project").value;
    choose("new-folder");
    const name = q("#work-new-folder-name"), form = q(".work-new-folder");
    check(document.activeElement === name && form.scrollWidth <= form.clientWidth + 1, "the folder name");
    check(submit().disabled, "could start in the project that was chosen before");
    form.querySelector(".btn.quiet").click();
    check(q("#work-launch-project").value === before && !q("#work-new-folder-name"), "Cancel keeps the project");
    check(!submit().disabled && everything.checked, "Cancel lost the original choice");
    choose("new-folder");
    name.value = "later";
    form.querySelector(".btn.primary").click();
    await wait(() => finishFolder, "the pending folder");
    form.querySelector(".btn.quiet").click();
    finishFolder();
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    check(q("#work-launch-project").value === before && everything.checked, "a late reply undid Cancel");
    choose("new-folder");
    name.value = "a/b";
    form.querySelector(".btn.primary").click();
    await wait(() => q("#work-new-folder-error")?.textContent.includes("without a path"), "the reason of a refusal");
    name.value = "video-lab";
    form.querySelector(".btn.primary").click();
    await wait(() => q("#work-launch-project").value === "p_lab" && !q("#work-new-folder-name"), "the new project");
    check(folders.at(-1).folder === "~" && folders.at(-1).create_child === "video-lab", "wrong folder");
    if (q('[data-harness="omp"]').getAttribute("aria-pressed") !== "true") q('[data-harness="omp"]').click();
    check(!everything.checked && submit().textContent === "Start session", "allowed before it was chosen");
    everything.click();
    const footer = q(".work-launch-footer").textContent;
    check(submit().textContent === "Start with everything allowed" && footer.includes("It can delete things") && footer.includes("never wipes a disk"), "no warning");
    const deletes = q('.work-launch-footer input[data-box="deletes"]');
    check(!deletes.checked && !q('.work-launch-footer input[data-box="in_my_name"]').checked, "both boxes start off");
    deletes.click();
    q("#work-launch-prompt").value = "Research captions";
    q("#work-launch-prompt").dispatchEvent(new Event("input", { bubbles:true }));
    check(everything.checked && deletes.checked && submit().textContent === "Start with everything allowed", "typing lost the choice");
    submit().click();
    await wait(() => creates.length === 1, "the request");
    check(creates[0].body.session_only === true && creates[0].body.allow_everything.in_my_name === false && creates[0].body.allow_everything.deletes === true && creates[0].body.trust_mode !== "turbo" && creates[0].here === "active", JSON.stringify(creates));
    // Closing and opening it again keeps the task and not this choice.
    await wait(() => !submit().disabled, "the answer");
    q('[aria-label="Close"]', q("dialog")).click();
    (await wait(() => q("#draft-resume"), "the kept draft")).click();
    await wait(() => submit() && !submit().disabled, "the dialog again");
    check(q("#work-launch-prompt").value === "Research captions" && !q("#work-launch-everything").checked, "the choice came back with the draft");
    return "ok";
  } finally {
    window.fetch = prior;
  }
})()
