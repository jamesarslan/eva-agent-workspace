(async () => {
  // The chat of a routine that has not run yet is the newest one, and it is empty.
  await boxKit.until(() => window.readChats.some((id) => id === "th-main"), "the last conversation is not open: " + window.readChats);
  if (window.readChats.includes("th-routine")) throw Error("Chat opens in the empty chat of the routine");
  await boxKit.until(() => document.querySelector('#one-list .chat-thread-row[data-chat-title="Morning brief"]'), "the chat of the routine is not in the list");
  return "ok";
})()
