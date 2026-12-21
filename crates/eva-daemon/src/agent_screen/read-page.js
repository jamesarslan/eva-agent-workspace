// Executed in a separate world with a fixed input. Page content is
// untrusted. Do not copy form values or hidden controls into chat.
(() => {
  const clean = s => String(s || "").replace(/\s+/g," ").trim().slice(0,100);
  const controls = [];
  const selector = "a,button,input,textarea,select,summary,[role=button],[role=link],[contenteditable=true]";
  const visible = node => {
    const rect=node.getBoundingClientRect();
    const x=Math.round(rect.x+rect.width/2),y=Math.round(rect.y+rect.height/2);
    return rect.width && rect.height && x>=0 && y>=0 && x<innerWidth && y<innerHeight &&
      node.contains(document.elementFromPoint(x,y)) ? {x,y}:null;
  };
  for (const node of document.querySelectorAll(selector)) {
    if (controls.length >= 60) break;
    const point = visible(node);
    if (!point) continue;
    const name=clean(node.getAttribute("aria-label") || (!node.matches("input,textarea,[contenteditable]") && node.innerText) ||
      node.getAttribute("placeholder") || node.getAttribute("title"));
    controls.push({role:node.matches("input[type=password]")?"password":clean(node.getAttribute("role") || node.tagName.toLowerCase()),name,...point});
  }
  let text="";
  if (document.body) {
    const walker=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);
    const range=document.createRange();
    for(let i=0; walker.nextNode() && text.length<5500 && i<6000;i++){
      const n=walker.currentNode, parent=n.parentElement;
      if(!n.textContent.trim() || !parent || parent.closest("script,style,noscript,input,textarea,[contenteditable],[hidden],[aria-hidden=true]")) continue;
      range.selectNodeContents(n);
      const rect=range.getBoundingClientRect();
      if(!rect.width || !rect.height || rect.bottom<0 || rect.top>=innerHeight || rect.right<0 || rect.left>=innerWidth ||
        !parent.checkVisibility({opacityProperty:true,visibilityProperty:true}))continue;
      text+=n.textContent.trim().slice(0,5500-text.length)+"\n";
    }
  }
  return {text:text.trim(),controls,width:innerWidth,height:innerHeight};
})()
