// The whole answer of a routine goes to the phone chat only after a tick, and every run says what
// became of it.
(async () => {
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 30000;
    while (!probe()) {
      check(performance.now() < end, why + "\n" + ($(".view") || document.body).innerText);
      await new Promise(resolve => setTimeout(resolve, 20));
    }
  };
  const original = window.fetch;
  const saved = [];
  let chat = false;
  let routine = { id:"cr_p", name:"Mail", prompt:"Read my mail.", agent:"eva", enabled:true, plugins:[], sites:[], send_result:false,
    schedule:{ kind:"daily", time:"09:00" }, updated_at:"2026-12-04T07:00:00Z", next_run_at:"2027-01-04T09:00:00+01:00" };
  const run = (id, phone) => ({ id, routine_id:"cr_p", started_at:"2026-12-04T09:00:00Z", finished_at:"2026-12-04T09:00:09Z", outcome:"done",
    summary:"Two mails.", thread_id:"th", tools_used:[], refused:[], ...(phone ? { phone } : {}) });
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href), body = opts.body ? JSON.parse(opts.body) : null;
    check(target.origin === location.origin, "external contact");
    if (target.pathname === "/api/routines/custom/when") return Response.json({ schedule:body, next:[] });
    if (target.pathname === "/api/routines/custom/cr_p/runs") return Response.json({ runs:[run("r3", "Sent to your phone chat"), run("r2", "Not sent: quiet hours"), run("r1")] });
    if (target.pathname === "/api/routines/custom/cr_p") {
      saved.push(body);
      routine = { ...routine, ...body, updated_at:"2026-12-04T08:00:0" + saved.length + "Z" };
      return Response.json(routine);
    }
    if (target.pathname === "/api/routines/custom") return Response.json({ checked_at:"2026-12-04T07:00:00Z", timezone:"UTC", limit:50,
      routines:[routine], ...(chat === null ? {} : { phone_chat:chat }) });
    return original(url, opts);
  };
  const press = (box, name) => {
    const button = [...box.querySelectorAll("button")].find(b => b.textContent === name);
    check(button && !button.disabled, "missing button: " + name + " in " + box.innerText);
    button.click();
  };
  const row = () => $('.routine-card[data-routine-id="cr_p"]'), form = () => $("#routine-editor-form"), tick = () => $("#routine-field-phone");
  // Every visit reads the list again.
  const edit = async phone => {
    chat = phone;
    location.hash = "#/";
    await wait(() => $("#chat-input"), "Chat");
    location.hash = "#/routines";
    await wait(row, "the routine");
    if (!row().classList.contains("is-open")) row().querySelector(".routine-row-toggle").click();
    await wait(() => row()?.innerText.includes("Two mails."), "the runs");
    press(row(), "Edit");
    await wait(form, "the form");
  };
  try {
    await edit(false);
    await wait(() => tick()?.disabled, "without a chat the tick is off");
    check(!tick().checked && form().innerText.includes("Connect Telegram first, under Messaging in Settings."), form().innerText);
    press(form(), "Cancel");

    await edit(true);
    await wait(() => tick() && !tick().disabled, "the tick");
    check(!tick().checked && form().innerText.includes("The whole answer goes through Telegram, also what it read in your apps."), form().innerText);
    check(form().scrollWidth <= form().clientWidth + 1, "the form overflows");
    tick().click();
    press(form(), "Save");
    await wait(() => saved.length && row(), "it was not saved");
    check(saved[0].send_result === true, "the tick was not sent: " + JSON.stringify(saved[0]));
    await wait(() => row().innerText.includes("Sends its answer to your phone chat"), "the open routine does not say it");
    const runs = [...row().querySelectorAll(".routine-run-item")].map(item => item.innerText);
    check(runs[0].includes("Sent to your phone chat") && runs[1].includes("Not sent: quiet hours") && !/phone|sent/i.test(runs[2]), runs.join("\n--\n"));

    // The switch in the list says nothing about it, so the saved choice stays.
    row().querySelector('input[role="switch"]').click();
    await wait(() => saved.length === 2, "the switch");
    check(!("send_result" in saved[1]), "the switch sent a choice");
    // Turning it off is possible without a chat too.
    await edit(false);
    await wait(() => tick()?.checked && !tick().disabled, "the saved tick");
    tick().click();
    press(form(), "Save");
    await wait(() => saved.length === 3, "it was not saved again");
    check(saved[2].send_result === false, "it stayed on");
    // An older Eva cannot send anything.
    await edit(null);
    await wait(() => form() && !tick(), "an older Eva shows the tick");
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
