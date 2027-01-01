// Use the preview's real conversations. Give one agent a saved pin, hide two others,
// and have the phone connect as a hosted tab.
(() => {
  const real = window.fetch;
  window.botWrites = [];
  window.fetch = async (input, init = {}) => {
    const path = new URL(input.url || input, location.href).pathname;
    if ((init.method || "GET") !== "GET") {
      if (path.startsWith("/api/agents/") || path.startsWith("/api/dots/") || path === "/api/agents") window.botWrites.push(path);
    } else if (path.startsWith("/api/asking-off") && innerWidth < 600) {
      return Response.json({ chat_mode_here:false, chat_schedule_here:true, asking_off:false, offered:false });
    } else if (path === "/api/agents" || path === "/api/overview") {
      const data = await (await real(input, init)).json();
      const editor = data.dots.find(dot => dot.id === "builder");
      data.agent_settings = {
        builder: { revision:1, custom:true, options:{ pinned:true, screen:"off" } },
        forge: { archived:true, options:{ screen:"off" } },
      };
      data.dots.push({ ...editor, id:"review", name:"Review " + "x".repeat(80) },
        { ...editor, id:"paused", enabled:false });
      return Response.json(data);
    }
    return real(input, init);
  };
})();
