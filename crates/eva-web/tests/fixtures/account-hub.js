(async () => {
  const {accountProviders,accountControls} = await import("/ui/account-hub.js");
  const errors = [], calls = [], original = window.fetch;
  let supportsAccess = false;
  const wait = async fn => {
    for(let i=0;i<80;i++){if(fn())return;await new Promise(r=>setTimeout(r,20));}
    throw new Error("Missing account control");
  };
  window.fetch = (url,opts) => {
    if (!String(url).endsWith("/api/accounts")) return original(url, opts);
    const data = JSON.parse(opts.body);
    calls.push(data);
    return Promise.resolve(new Response(JSON.stringify(data.action === "list" ? {configured:[],supports_eva_access:supportsAccess,setup:{"gmail-read":"https://example.com/setup"}} : {account:"reader",message:"Verified read"}), {headers:{"Content-Type":"application/json"}}));
  };
  try {
    const hub={plugins:[],changed:()=>{}};
    const box=document.createElement("section");
    const providers=accountProviders(hub);
    const add=document.createElement("button");
    add.textContent="Add Gmail";
    add.onclick=providers.find(p=>p.id==="gmail-read").add;
    box.append(add,accountControls("slack",{id:"demo",label:"Team"},hub),
      accountControls("imap",{id:"mail",label:"Saved",fields:{host:"imap.gmail.com",username:"demo@example.com"}},hub));
    box.style.cssText="position: fixed; inset: 0 auto auto 0; width: 100%; max-width: 100%";
    document.body.prepend(box);
    const click=name=>[...box.querySelectorAll("button")].find(b=>b.textContent===name).click();
    if(calls.length)errors.push("contacted a provider on load");
    click("Check access");
    await wait(()=>box.textContent.includes("Verified read"));
    if(calls[0].account!=="demo")errors.push("wrong account");
    const button = name => [...document.querySelectorAll("button")].find(b => b.textContent === name);
    click("Connect to chat");
    await wait(()=>button("Allow read access"));
    if(calls.length!==1)errors.push("used saved sign-in without consent");
    button("Allow read access").click();
    await wait(()=>calls.length>=3 && button("Close"));
    if(calls[1].action!=="gmail_from_imap" || calls[1].account!=="mail" ||
       calls[2].action!=="use_in_eva" || calls[2].account!=="reader" || calls[2].enabled!==true)
      errors.push("wrong mail grant");
    button("Close").click();
    click("Add Gmail");
    await wait(()=>document.body.textContent.includes("account-clients.json"));
    if(!document.querySelector('a[href="https://example.com/setup"]'))errors.push("missing provider setup");
    if(calls.length!==4 || calls[3].action!=="list")errors.push("unexpected sign-in");
    if(box.scrollWidth>box.clientWidth+2)errors.push("accounts overflow "+box.scrollWidth+"/"+box.clientWidth+" "+[...box.querySelectorAll("*")].filter(e=>e.getBoundingClientRect().right>box.clientWidth+2).map(e=>e.className).join(","));
    document.querySelector("dialog[open]").close();
    // An older host must never receive the optional grant field.
    for (const choice of [undefined, true, false]) {
      supportsAccess = choice !== undefined;
      providers.find(p=>p.id==="icloud-read").add();
      const input = () => document.querySelector('dialog[open] input[type="text"]');
      await wait(input);
      const toggle=document.querySelector('dialog[open] input[type=checkbox]');
      if (toggle?.checked !== (supportsAccess ? true : undefined)) errors.push("access default");
      if (choice === false) toggle.click();
      input().value="Demo";
      document.querySelector('dialog[open] footer .primary').click();
      await wait(()=>document.querySelector("dialog[open]")?.textContent.includes("Verified read"));
      if (calls.at(-1).action !== "icloud" || calls.at(-1).enabled_for_eva !== choice) errors.push("wrong grant");
      document.querySelector("dialog[open]").close();
    }
    box.remove();
    return errors;
  } finally { window.fetch=original; }
})()
