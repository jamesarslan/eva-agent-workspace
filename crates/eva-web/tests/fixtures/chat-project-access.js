// A host that decides about changes in a project by the mode, as Eva does today. `oldMode` is the way
// of working that a person saved before that.
{
  const answer = window.fetch;
  window.fetch = async (target, options) => {
    const response = await answer.call(window, target, options);
    const { pathname } = new URL(target.url || target, location.href);
    if (pathname === "/api/settings/harness" && window.oldMode) return Response.json({ ...await response.json(), chat_mode: window.oldMode });
    if (pathname !== "/api/health") return response;
    const health = await response.json();
    return Response.json({ ...health, features: [...health.features, "native_project_tools", "native_project_access"] });
  };
}
