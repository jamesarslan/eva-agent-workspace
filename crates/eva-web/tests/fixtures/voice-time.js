// What ends speaking by itself, with a clock that this check moves on.
(async () => {
  const v = voiceKit, { must, until, wait } = v;
  const real = Date.now.bind(Date);
  let ahead = 0;
  Date.now = () => real() + ahead;
  // Small steps, because a long gap means that the computer slept.
  const pass = async (seconds) => { for (let n = 0; n < seconds; n += 8) { ahead += Math.min(8, seconds - n) * 1000; await wait(300); } };
  const box = () => v.input()?.value || "";
  const empty = () => { v.input().focus(); v.input().select(); document.execCommand("delete"); };
  const listen = async () => { await v.press(); await v.spoken(1); };
  const ended = async (why) => {
    await until(() => v.line().hidden && !v.listening() && /^one/.test(box()), why);
    empty();
  };
  v.microphone();
  await v.server("ready");
  await until(v.shown, "no microphone");

  await listen();
  v.volume.gain.value = 0;
  await wait(200);
  await pass(48);
  must(v.listening(), "a pause ends it too early");
  await pass(16);
  await ended("a minute without speech does not end it");

  await listen();
  ahead += 3600_000;
  await ended("sleep does not end it");

  await listen();
  Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
  document.dispatchEvent(new Event("visibilitychange"));
  await pass(16);
  must(v.listening(), "a hidden page ends it at once");
  await pass(16);
  await ended("a hidden page listens on");
  delete document.hidden;

  // A microphone that is switched off.
  v.microphone({ silent: true });
  await v.press();
  await wait(400);
  must(v.state() === "Starting…", "it says that it listens without any sound: " + v.state());
  await pass(8);
  must(v.state() === "No sound arrives. Check the microphone.", "the silence is not said: " + v.state());
  await v.press();
  await until(() => v.line().hidden, "a silent take does not end");
  must(!box(), "silence gave words");

  // Escape after a longer speech can be taken back for some seconds.
  v.microphone();
  await listen();
  await pass(6);
  await v.spoken(3);
  v.key("Escape", {}, v.input());
  await until(() => v.act().textContent === "Bring back" && !v.act().hidden, "nothing to bring back");
  must(!box() && !v.listening(), "Escape does not end it");
  v.act().click();
  await ended("the words do not come back");
  await listen();
  await pass(6);
  await v.spoken(3);
  v.key("Escape", {}, v.input());
  await until(() => v.act().textContent === "Bring back", "nothing to bring back");
  await pass(11);
  await until(() => v.line().hidden, "the offer stays");
  await until(async () => (await v.takes()).at(-1).state === "dropped", "the sound is kept");
  must(!box(), "Escape wrote something");
  return "ok";
})()
