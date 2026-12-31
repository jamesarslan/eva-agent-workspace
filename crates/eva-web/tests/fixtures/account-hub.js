(async () => {
  const {accountHub} = await import("/ui/account-hub.js");
  const errors = [], calls = [], original = window.fetch;
  const wait = async fn => {
    for(let i=0;i<80;i++){if(fn())return;await new Promise(r=>setTimeout(r,20));}
    throw new Error("Missing account control");
  };
  window.fetch = (url,opts) => {
    if (!String(url).endsWith("/api/accounts")) return original(url, opts);
    const data = JSON.parse(opts.body);
    calls.push(data);
    return Promise.resolve(new Response(JSON.stringify(data.action === "list" ? {configured:[]} : {message:"Verified read"}), {headers:{"Content-Type":"application/json"}}));
  };
  try {
    const box=accountHub([{id:"slack",accounts:[{id:"demo",label:"Team"}]}],{plugins:[]});
    box.style.cssText="position: fixed; inset: 0 auto auto 0; width: 100%; max-width: 100%";
    document.body.prepend(box);
    const click=name=>[...box.querySelectorAll("button")].find(b=>b.textContent===name).click();
    if(calls.length)errors.push("contacted a provider on load");
    click("Check access");
    await wait(()=>box.textContent.includes("Verified read"));
    if(calls[0].account!=="demo")errors.push("wrong account");
    click("Add Gmail");
    await wait(()=>document.body.textContent.includes("account-clients.json"));
    if(calls.length!==2 || calls[1].action!=="list")errors.push("unexpected sign-in");
    if(box.scrollWidth>box.clientWidth+2)errors.push("accounts overflow "+box.scrollWidth+"/"+box.clientWidth+" "+[...box.querySelectorAll("*")].filter(e=>e.getBoundingClientRect().right>box.clientWidth+2).map(e=>e.className).join(","));
    box.remove();
    return errors;
  } finally { window.fetch=original; }
})()
