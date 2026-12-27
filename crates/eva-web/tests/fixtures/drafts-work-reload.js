// The page was reloaded with the launcher open.
await wait(() => q("[data-launcher-submit]") && q("[data-launcher-submit]").getAttribute("aria-busy") === "false",
  "the launcher after a reload");
check(q("#work-launch-prompt").value === "After reload [secret not kept]", "wrong prompt after the reload");
check(!q("#work-launch-everything:checked") && q("[data-launcher-submit]").textContent !== "Start with everything allowed", "everything is still allowed after the reload");
press("Cancel");
await wait(() => !stored() && !top(), "a clean end");
return "ok";
