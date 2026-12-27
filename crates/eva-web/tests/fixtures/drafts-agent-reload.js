// The page was reloaded with the editor open. It opens again from sessionStorage.
await wait(() => q("dialog[open].agent-editor"), "the editor after a reload");
check(q(".agent-editor-nav [aria-pressed=true]").textContent === "Models", "lost the tab in the reload");
check(!sessionStorage["eva.draft.v1.template-new:new"], "kept a copy from yesterday");
press("Profile");
check(q('.agent-editor input[maxlength="100"]').value === "After reload", "lost the name in the reload");
check(q("textarea", top()).value === ["Token [secret not kept] then compare dates", "password: [secret not kept]", "Bot [secret not kept] answers", "Bot [secret not kept] waits",
  "[secret not kept]", "[secret not kept] and [secret not kept] open the archive"].join("\n"), "wrong text after the reload: " + q("textarea", top()).value);
press("Cancel");
await wait(() => !stored() && !top(), "a clean end");
return "ok";
