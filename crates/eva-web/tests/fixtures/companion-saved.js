// Runs after a page load with a choice saved by an older version, which stored a free position.
(async () => {
  const q = s => document.querySelector(s);
  const check = (ok, what) => { if (!ok) throw Error(what); };
  const saved = () => JSON.parse(localStorage.getItem("eva.studio.pet"));
  const art = q(".pet .pet-sprite"), root = q(".pet"), home = q(".pet-home");
  check(art.dataset.kind === "fox" && home.title.includes("Copper"), "lost the saved character or name");
  check(art.innerHTML.includes("#aa5500"), "lost the saved coat");
  check(document.documentElement.dataset.trim === "violet" && root.dataset.still === "true", "lost accent or stillness");
  check(saved().x === .1, "a page load must not rewrite the choice");
  check(!root.getAnimations({ subtree: true }).some(a => a.playState === "running"), "a still companion moves");
  home.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
  check(saved().corner === "br" && saved().x === undefined && saved().name === "Copper", "did not keep the new corner");
  return "ok";
})()
