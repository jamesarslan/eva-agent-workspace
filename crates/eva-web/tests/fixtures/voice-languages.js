// Languages that the Mac can write down but does not have yet. The app is played here: the check decides
// what comes of a download.
(async () => {
  const v = voiceKit, { must, until } = v;
  const told = [];
  const say = (detail) => dispatchEvent(new CustomEvent("eva-voice", { detail }));
  const hello = { is: "hello", languages: ["sv-SE"], ready: ["en-US"], can_fetch: ["sv-SE", "tr-TR"], microphone: "on" };
  const fetching = (state, percent = 0, language = "sv") => say({ is: "fetch", language, state, percent });
  const asked = (what) => told.filter((one) => one.do === what);
  window.webkit = { messageHandlers: { evaVoice: { postMessage(text) {
    const said = JSON.parse(text);
    told.push(said);
    if (said.do === "hello") setTimeout(() => say({ ...hello }));
    if (said.do === "fetch") setTimeout(() => fetching("running", 0, said.language));
    if (said.do === "stop_fetch") setTimeout(() => fetching("stopped", 40, said.language));
    if (said.do === "start") setTimeout(() => say({ is: "started", take: said.take }));
    if (said.do === "sound") say({ is: "words", take: said.take, committed: "", live: "hej", final: false });
    if (said.do === "end") setTimeout(() => say({ is: "words", take: said.take, committed: "Hej.", live: "", final: true }));
  } } } };
  const progress = () => v.line().querySelector("progress");
  const trigger = document.querySelector(".voice-languages") || v.line().querySelector(".voice-languages");
  const row = (id) => document.querySelector(`#voice-languages-card [data-entry="${id}"]`);
  const has = async (...ready) => {
    Object.assign(hello, { ready, can_fetch: ["sv-SE", "tr-TR"].filter((one) => !ready.includes(one)) });
    dispatchEvent(new Event("focus"));
    await v.wait(50);
  };
  // The app answers before Eva does, so the microphone is there early.
  let answers = 0;
  const real = window.fetch;
  window.fetch = async (...all) => {
    const answer = await real(...all);
    if (new URL(all[0]?.url || all[0], location.href).pathname === "/api/voice") answers++;
    return answer;
  };
  const server = async (...what) => {
    const before = answers;
    await v.server(...what);
    await until(() => answers > before, "the page does not ask Eva");
    await v.wait(50);
    must(v.shown(), "no microphone");
  };
  v.microphone();

  // Nobody writes Swedish down. The first press says what it needs and gets nothing.
  await server("none", ["sv"]);
  await v.press();
  must(v.state() === "Speaking needs Swedish from Apple on this Mac, once." && v.act().textContent === "Get it", "the offer says: " + v.state());
  must(!asked("fetch").length && !v.opened, "something happened before the press");
  v.act().click();
  await until(() => v.state() === "Getting Swedish…", "no download");
  must(asked("fetch").length === 1 && asked("fetch")[0].language === "sv", "the app was asked for: " + JSON.stringify(asked("fetch")));
  fetching("running", 40);
  must(!progress().hidden && progress().value === 40 && progress().max === 100, "no progress");
  v.act().click();
  await until(() => v.state() === "Speaking needs Swedish from Apple on this Mac, once.", "it cannot be stopped");
  must(asked("stop_fetch")[0]?.language === "sv", "the app was not told to stop");

  // It fails, and then it works.
  v.act().click();
  await until(() => v.state() === "Getting Swedish…", "no second download");
  fetching("failed", 40);
  must(v.state() === "Swedish did not come from Apple." && v.act().textContent === "Try again", "a failure says: " + v.state());
  v.act().click();
  await until(() => v.state() === "Getting Swedish…", "Try again does nothing");
  // The app names its languages again before it says that one is ready.
  await has("en-US", "sv-SE");
  fetching("ready", 100);
  must(v.state() === "Ready. Press and speak." && !v.opened, "it does not get ready: " + v.state());
  await v.press();
  await until(() => v.words() === "hej", "no words of the Mac");
  must(asked("start").at(-1).language === "sv" && v.line().textContent.includes("Swedish · this Mac"), "it listens to " + JSON.stringify(asked("start").at(-1)));
  v.key("Escape");

  // Apple does not send it, but Eva can get a speech model.
  await has("en-US");
  await server("offer", ["sv"]);
  await v.press();
  must(v.state().startsWith("Speaking needs Swedish from Apple"), "Apple does not come first: " + v.state());
  fetching("failed");
  await until(() => v.state() === "Swedish did not come from Apple. Speaking needs a speech model on gpu-box: 584 MB, once.", "the other way is not said");
  v.act().click();
  await until(() => v.state() === "Getting the speech model…", "the speech model does not come");
  await until(() => v.state() === "Ready. Press and speak.", "the speech model does not get ready");
  v.key("Escape");
  fetching("stopped");

  // English and Swedish without a speech model: the Mac writes English down, and the list offers Swedish.
  await server("none", ["en", "sv"]);
  await v.press();
  await until(() => v.words() === "hej", "no words");
  must(asked("start").at(-1).language === "en", "it does not listen to English");
  trigger.click();
  await until(() => row("get-sv"), "Swedish is not offered");
  must(!row("missing"), "there is a speech model from nowhere");
  const before = asked("fetch").length;
  row("get-sv").click();
  await until(() => v.state() === "Speaking needs Swedish from Apple on this Mac, once.", "the list does not lead to the offer: " + v.state());
  must(asked("fetch").length === before, "the list began the download");
  v.act().click();
  await until(() => v.state() === "Getting Swedish…", "no download from the list");
  await has("en-US", "sv-SE");
  fetching("ready", 100);
  must(v.state() === "Ready. Press and speak.", "it does not get ready: " + v.state());
  await v.press();
  await until(() => v.words() === "hej", "no words");
  must(asked("start").at(-1).language === "sv", "it does not listen to Swedish");
  // The Mac has both now, and what was said goes to the other language.
  trigger.click();
  await until(() => row("use-en"), "English is not offered");
  must(!row("missing"), "a language that is there counts as missing");
  row("use-en").click();
  await until(() => asked("start").at(-1).language === "en", "it does not change to English");
  await until(() => v.line().textContent.includes("English · this Mac"), "the line does not say English");
  const last = asked("start").at(-1).take;
  await until(() => told.some((one) => one.do === "sound" && one.take === last && one.from === 0), "the sound did not go along");
  v.key("Escape");
  // Only a speech model writes both down in one take.
  await server("offer", ["en", "sv"]);
  await v.press();
  await until(() => v.words() === "hej", "no words");
  trigger.click();
  await until(() => row("missing"), "the speech model is not offered");
  must(row("missing").textContent.includes("Write down all of them at once") && row("missing").textContent.includes("584 MB"), "the list says: " + row("missing").textContent);
  row("missing").click();
  await until(() => v.state() === "Speaking needs a speech model on gpu-box: 584 MB, once.", "the list does not lead to the speech model: " + v.state());
  return "ok";
})()
