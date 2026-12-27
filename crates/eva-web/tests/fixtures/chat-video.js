// A video goes with a message and plays in it, an agent that cannot watch refuses it, and one button
// turns watching on again. In Plugins one row has the switch and who watches.
(async () => {
  const q = (s, root = document) => root.querySelector(s);
  const check = (ok, message) => { if (!ok) throw Error(innerWidth + "px: " + message); };
  const wait = async (fn, label) => {
    const end = Date.now() + 9000;
    while (!fn()) {
      if (Date.now() > end) throw Error("timeout: " + label + "\n" + (q("#main")?.innerText || document.body.innerText).slice(0, 700));
      await new Promise((done) => setTimeout(done, 15));
    }
  };
  const bytes = (word) => new Uint8Array([0, 0, 0, 24, ...new TextEncoder().encode("ftyp" + word), 0, 0, 0, 0]);
  const choose = (...files) => {
    const data = new DataTransfer();
    for (const file of files) data.items.add(file);
    const field = q("#chat-file-chooser");
    field.files = data.files;
    field.dispatchEvent(new Event("change"));
  };
  const demo = () => new File([bytes("isom")], "demo.mp4", { type: "video/mp4" });
  // Why a file cannot go along stands at the file.
  const refused = (name) => [...document.querySelectorAll("#chat-files .is-refused")].find((file) => q(".chat-file-name", file).textContent === name);
  const problem = (name = "demo.mp4") => q(".box-file-problem", refused(name) || document.createElement("i"))?.textContent || "";
  const press = (text) => {
    const button = [...document.querySelectorAll("#chat-files button")].find((b) => b.textContent.trim() === text);
    check(button, "no button " + text + ": " + q("#chat-files").innerHTML);
    button.click();
  };
  const setting = async () => (await fetch("/api/video")).json();

  await wait(() => q("#chat-file-chooser"), "chat");
  await boxKit.open("chat-plus");
  check(boxKit.row("chat-plus", "files").textContent.includes("Files"), "files are the first thing behind plus");
  await boxKit.close("chat-plus");
  // The bytes decide. Music in the same wrapping is no video.
  choose(new File([bytes("M4A ")], "song.mp4", { type: "video/mp4" }));
  await wait(() => problem("song.mp4").includes("Chat reads pictures, PDFs, videos and text files."), "music is refused");
  const messages = document.querySelectorAll(".chat-thread .chat-msg").length;
  q("#chat-send-btn").click();
  check(problem("song.mp4") && document.querySelectorAll(".chat-thread .chat-msg").length === messages, "a refused file alone is no message");
  q('[aria-label="Remove song.mp4"]').click();
  choose(demo());
  await wait(() => q("#chat-files .chat-file.is-video")?.textContent.includes("demo.mp4"), "video is waiting");
  (await wait(() => q("#chat-send-btn:enabled"), "Send"), q("#chat-send-btn")).click();
  await wait(() => q(".chat-msg-files .chat-file.is-video") && !q("#chat-files"), "video on the message");
  check(q(".chat-msg-files .is-video").textContent.includes("7:17"), "length of the sent video");
  q(".chat-msg-files button.is-video").click();
  await wait(() => q("#video-lightbox[open]")?.textContent.includes("demo.mp4"), "a sent video opens large");
  await wait(() => q("#video-lightbox").textContent.includes("This browser cannot play the video."), "a damaged video says so");
  q('#video-lightbox [aria-label="Close the video"]').click();
  await wait(() => !q("#video-lightbox"), "the large video closes");

  // Plugins: one row, one switch, one choice.
  location.hash = "#/plugins";
  await wait(() => q("#eva-abilities:not([hidden]) #video-watcher"), "row in Plugins");
  const row = q("#eva-abilities");
  check(row.textContent.includes("Eva asks you once whether Example cloud model may"), "who watches");
  q("#video-watcher").value = "lane-cloud";
  q("#video-watcher").dispatchEvent(new Event("change"));
  await wait(() => row.textContent.includes("Example cloud model does"), "the chosen model is named");
  q("#video-on").click();
  await wait(() => row.textContent.includes("Off. Agents cannot watch a video."), "switched off");
  check(!(await setting()).on && !q("#video-watcher"), "off is saved, and there is nothing to choose");

  // Switched off: the chat says so and has the button that helps.
  location.hash = "#/chat";
  await wait(() => q("#chat-file-chooser") && !q("#chat-stop-btn"), "back in chat, and the video is answered");
  choose(demo());
  await wait(() => problem().includes("Watching videos is switched off"), "the reason at the file");
  press("Turn it on");
  await wait(() => q("#chat-files .chat-file.is-video") && !problem(), "turned on from the chat, and the video goes along");
  location.hash = "#/settings";
  await wait(() => !q("#chat-file-chooser"), "left the chat");
  location.hash = "#/chat";
  await wait(() => q("#chat-file-chooser"), "the chat is drawn again");
  check(q("#chat-files .chat-file.is-video") && !problem(), "the video waits in its draft");
  check((await setting()).on, "on is saved");
  check(document.documentElement.scrollWidth <= innerWidth, "the page scrolls sideways");

  // An agent that runs as a command-line tool cannot watch. The file says so and stays out of the message.
  (q(".chat-sidebar .chat-new-btn") || q(".chat-new-btn")).click();
  await wait(() => !q(".chat-thread .chat-msg") && q("#chat-model-picker:enabled"), "new chat");
  await boxKit.use("claude");
  choose(demo());
  await wait(() => problem().includes("This agent cannot watch videos in Chat. Choose Eva Native, or remove the video."), "why this agent gets no video");
  await boxKit.use("harness");
  press("Try again");
  await wait(() => q("#chat-files .chat-file.is-video") && !problem(), "Eva Native takes it");
  return "ok";
})()
