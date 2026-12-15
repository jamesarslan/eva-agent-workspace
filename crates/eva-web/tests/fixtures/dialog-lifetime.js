// An old request can finish after the shared project sheet is closed and
// reopened. It may refresh the saved data, but must never replace a new form.
(async () => {
  const { openChatOptionsDialog, openProjectOptionsDialog, closeProjectDialog } =
    await import("/ui/view-projects.js");
  const check = (v, msg) => { if (!v) throw new Error(msg); };
  const q = id => document.getElementById(id);
  const wait = async (test, why) => {
    const until = performance.now() + 3500;
    while (!test()) {
      if (performance.now() > until) throw new Error(why);
      await new Promise(resolve => setTimeout(resolve, 16));
    }
  };
  const edit = (field, text) => {
    field.value = text;
    field.dispatchEvent(new Event("input", { bubbles:true }));
  };
  const tick = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  const real = window.fetch;
  const saves = [];
  let release, calls = 0;
  window.fetch = (url, options = {}) => {
    const path = new URL(url.url || url, location.href).pathname;
    if (path === "/api/local/presets" || options.method === "PATCH") {
      calls++;
      check(!release, "duplicate request");
      return new Promise(resolve => {
        release = (status = 200) => {
          release = null;
          resolve(Response.json({ sandbox:{ available:true }, thread:{id:"t1"}, project:{sandbox_enabled:true} }, { status }));
        };
      });
    }
    return real(url, options);
  };
  const project = { id:"p_test", name:"Project", folder:"/home/user/app", shown:true };
  const options = (data = { available:true }) => openProjectOptionsDialog({
    project, sandboxInfo:data, onChanged: () => saves.push("project"),
  });
  const chat = () => openChatOptionsDialog({
    dotId:"eva", thread:{id:"t1",title:"Chat"}, projects:[project],
    onChanged: saved => { check(saved.id === "t1","saved wrong thread"); saves.push("chat"); },
  });
  const settle = async (next, fieldId, status) => {
    await wait(() => release, "no pending request");
    closeProjectDialog();
    next();
    const newer = q(fieldId);
    edit(newer, "Keep this unsaved name");
    release(status);
    await tick();
    check(q("project-dialog").open && q(fieldId) === newer && newer.value === "Keep this unsaved name" &&
      document.activeElement === newer, "late response replaced, closed or unfocused " + fieldId);
    closeProjectDialog();
  };
  try {
    options(null);
    await settle(chat, "chat-rename");
    for (const status of [200, 409]) {
      chat();
      edit(q("chat-rename"), "Renamed");
      q("chat-rename").form.requestSubmit();
      await settle(options, "proj-rename", status);
      options();
      edit(q("proj-rename"), "New name");
      q("proj-rename").form.requestSubmit();
      await settle(chat, "chat-rename", status);
    }
    options();
    q("proj-sandbox-on").click();
    await settle(chat, "chat-rename");
    check(calls === 6 && saves.join() === "chat,project,project", "saved results lost or repeated " + saves);
    check(project.sandbox_enabled, "saved setting lost");
  } finally {
    window.fetch = real;
    closeProjectDialog();
  }
  return "ok";
})()
