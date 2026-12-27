// Before Eva's own code: nobody has a chat, a Work session or a routine to go on with.
{
  const nothing = [[/\/work-sessions$/, { sessions: [] }], [/\/routines\/custom$/, { routines: [] }], [/\/api\/today$/, {}], [/\/threads$/, { threads: [] }]];
  const real = window.fetch;
  window.fetch = (input, init) => {
    const path = new URL(typeof input === "string" ? input : input.url, location.href).pathname;
    const empty = (init?.method || "GET") === "GET" && nothing.find(([about]) => about.test(path));
    return empty ? Promise.resolve(Response.json(empty[1])) : real(input, init);
  };
}
