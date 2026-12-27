(async () => {
  const v = voiceKit, { must, until, wait } = v;
  const real = window.fetch, asked = [];
  window.fetch = (input, init) => {
    const path = new URL(input?.url || input, location.href).pathname;
    if (/\/work-sessions\//.test(path) && (init?.method || "GET") !== "GET") asked.push(path + " " + (init.body || ""));
    return real(input, init);
  };
  const box = () => v.input()?.value || "";
  const part = (name) => document.querySelector(`[data-composer-${name}]`);
  const open = async (id) => {
    location.hash = "#/work/s/" + id;
    await until(() => v.input() && !v.input().disabled && v.shown() && document.querySelector(".work-timeline *"), "no session " + id);
  };

  v.microphone();
  await v.server("ready");
  await open("ws_work1");
  // An agent works: the microphone stays, left of the round button.
  const next = [...v.button().parentElement.children].filter((one) => !one.hidden);
  must(next[next.indexOf(v.button()) + 1] === part("stop"), "the microphone does not stand beside Stop");
  await v.press();
  await v.spoken(1);
  must(!part("send").hidden && !part("steer").hidden, "a spoken message cannot be queued or steer");

  // Escape ends speaking and does not reach the agent.
  v.input().focus();
  v.key("Escape", {}, v.input());
  await until(() => v.line().hidden, "Escape does not end it");
  await wait(150);
  must(!asked.length, "Escape went to the agent: " + asked);
  must(part("send").hidden && !box(), "the box still counts on words");

  // Another session: the words wait in the one where they were spoken.
  v.type("Mind");
  await v.press();
  await v.spoken(1);
  await open("ws_demo2");
  await until(() => !v.listening() && !box(), "speaking goes on in another session");
  await until(async () => (await v.takes()).at(-1).state === "ended", "the take does not end");
  await open("ws_work1");
  await until(() => /^Mind one/.test(box()), "the words are lost: " + box());

  // Send while listening: once, with the words, by the box itself. Here it waits for the agent.
  await v.press();
  await v.spoken(1);
  part("send").click();
  await until(() => asked.length, "the message does not go");
  await until(() => !box() && v.line().hidden, "the box is not empty");
  await wait(200);
  must(asked.length === 1 && /ws_work1\/input .*"mode":"queue".*Mind one( \w+)* one/.test(asked[0]), "sent: " + asked);

  // Steer keeps its meaning.
  await v.press();
  await v.spoken(1);
  part("steer").click();
  await until(() => asked.length === 2, "steering does not go");
  must(/"mode":"steer"/.test(asked[1]), "sent: " + asked[1]);
  return "ok";
})()
