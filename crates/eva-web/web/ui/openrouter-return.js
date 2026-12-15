// Do not load Eva's main application, credentials, analytics or saved settings.
// A denied request can arrive with no state. Never reflect provider text.
(() => {
  const query = new URLSearchParams(location.search);
  const title = document.getElementById("approval-title");
  const hint = document.getElementById("approval-hint");
  try {
    history.replaceState(null, "", location.pathname);
    if (window !== window.top || !window.isSecureContext ||
        !["localhost", "127.0.0.1"].includes(location.hostname) ||
        location.pathname !== "/app/openrouter.html" || query.has("error")) return;
    const state = query.get("state");
    const code = query.get("code");
    if (query.getAll("state").length !== 1 || !/^[a-f0-9]{32}$/.test(state) ||
        query.getAll("code").length !== 1 || !code || code.length > 2048 ||
        !/^[!-~]+$/.test(code) || /[:?#&]/.test(code)) return;
    const channel = new BroadcastChannel("eva-openrouter-" + state);
    title.textContent = "Returning to Eva…";
    hint.textContent = "Keep the original Eva tab open.";
    const timer = setTimeout(() => {
      channel.close();
      title.textContent = "Eva is no longer waiting";
      hint.textContent = "Return to Eva and start again. Choose Paste a code if your browser blocks automatic sign-in.";
    }, 5000);
    channel.onmessage = ({ data, origin }) => {
      if (origin !== location.origin || data?.received !== true) return;
      clearTimeout(timer);
      channel.close();
      title.textContent = "Return to Eva";
      hint.textContent = "You can close this tab. Check the connection in your original Eva tab.";
      window.close();
    };
    channel.postMessage({ state, code });
  } catch {
    title.textContent = "Return to Eva";
    hint.textContent = "Start sign-in again and choose Paste a code.";
  }
})();
