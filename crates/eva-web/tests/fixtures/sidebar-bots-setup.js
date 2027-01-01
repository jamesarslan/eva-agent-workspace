// Use the preview's real conversations. Give one agent a saved pin, hide two others,
// and have the phone connect as a hosted tab.
(() => {
  const real = window.fetch;
  window.botWrites = [];
  window.noteReads = [];
  window.noteSaves = [];
  const notes = new Map();
  window.fetch = async (input, init = {}) => {
    const path = new URL(input.url || input, location.href).pathname;
    const bot = path.match(/^\/api\/agents\/(scout|eva)\/memory$/)?.[1];
    if (bot && init.method === "POST") {
      window.noteReads.push(bot);
      return Response.json({ revision: 3, memory: notes.get(bot) || { preferences: "", facts: bot === "scout" ? "Check the build before lunch." : "Use short summaries." } });
    }
    if (bot && init.method === "PUT") {
      const change = JSON.parse(init.body);
      window.noteSaves.push({ bot, ...change });
      notes.set(bot, change);
      return Response.json({ok:true});
    }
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
