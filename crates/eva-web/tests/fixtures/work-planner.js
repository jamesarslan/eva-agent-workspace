// Start on the real Work page. Only the local inventory and job responses
// are simulated. No accounts, processes or folders are created.
(async()=>{
  const wait=async(probe,label)=>{
    const end=performance.now()+7000;
    while(!probe()){
      if(performance.now()>end)throw Error("Timed out waiting for "+label);
      await new Promise(resolve=>setTimeout(resolve,16));
    }
    return probe();
  };
  const q=(s,root=document)=>root.querySelector(s);
  const check=(ok,why)=>{if(!ok)throw Error(why);};
  const button=(name,root=document)=>[...root.querySelectorAll("button")].find(b=>b.textContent.trim()===name);
  location.hash="#/work";
  const open=await wait(()=>button("Plan work"),"Work");
  const original=window.fetch, launched=[];
  let changed=false;
  window.fetch=async (url,opts={})=>{
    const u=new URL(url,location.href);
    if(u.origin!==location.origin)throw Error("unexpected external request");
    if(u.pathname==="/api/agents")return Response.json({
      agent_settings:{clerk:{revision:7,custom:true,options:{}},reader:{revision:3,custom:true,options:{}}},
      dots:[{id:"clerk",name:"Clerk",capability:"orchestrator",instructions:"Verify every sum."},
        {id:"reader",name:"Reader",capability:"read_only",instructions:"Summarize findings."}],
      machines:[],level:"balanced"
    });
    const projects=[{id:"p_one",name:"One",folder:"/home/user/one"},{id:"p_two",name:"Two",folder:"/home/user/two"}];
    if(u.pathname==="/api/agents/readiness"){
      const body=JSON.parse(opts.body);
      if(body.op==="status")return Response.json({projects,platform:"linux",version:"test",data:true});
      if(body.op==="read" && body.project==="p_two")return Response.json({read:true,write:null});
      throw Error("Unexpected folder check");
    }
    if(u.pathname==="/api/local/projects")return Response.json({
      projects
    });
    if(u.pathname==="/api/local/presets")return Response.json({
      device_readiness:true,work_assignments:true,omp_assignments:true,omp:{installed:true},
      trust_modes:[{id:"experienced_engineer",allowed:true,label:"Smart"},{id:"turbo",allowed:true,label:"Turbo"}],
      presets:[{harness:"omp",ready:true,name:"trial",model:changed?"other":"original"},
        {harness:"eva",ready:true,name:"lane:sample",label:"Local model",model:"local-1"}]
    });
    if(u.pathname==="/api/local/work-sessions" && opts.method==="POST"){
      const body=JSON.parse(opts.body);
      launched.push({body,active:new Headers(opts.headers).get("X-Eva-Agent")});
      if(launched.length===1)throw Error("lost response");
      return Response.json({session:{id:"session_"+launched.length,title:body.title,assignment:body.assignment},
        already_started:launched.length===3});
    }
    return original(url,opts);
  };
  try{
    open.click();
    const sheet=await wait(()=>q("dialog.work-plan .work-plan-job") && q("dialog.work-plan"),"plan");
    const find=name=>button(name,sheet);
    find("Import plan").click();
    const imp=q('dialog[aria-label="Import a Work plan"]');
    const data={format:"eva-work-1",title:"Pair",jobs:[
      {purpose:"Inspect",task:"Report totals",agent:"Eva Native",project:"One"},
      {purpose:"Verify",task:"Review the result",agent:"OMP",preset:"trial",project:"Missing"}
    ]};
    const load=data=>{q("textarea",imp).value="/team "+JSON.stringify(data);button("Load for review",imp).click();};
    for(const bad of [{trust:"full"},{agent_id:"demo"},{plugins:[]},{runner:"cmd"},{runner:"omp",agent:""},{preset:"account:demo"},{project:"../outside"},{task:"\u202e"}]){
      const plan=structuredClone(data);
      Object.assign(plan.jobs[0],bad);
      load(plan);
      check(imp.open && q('[role="alert"]',imp),"an unsafe hint was accepted");
    }
    load(data);
    check(!imp.open,"valid plan was rejected");
    // The model list is a searchable picker. Its select holds the value.
    const field=(i,name)=>{
      const found=q('[aria-label="'+name+'"]',sheet.querySelectorAll(".work-plan-job")[i]);
      return found.matches(".custom-select-trigger") ? q("select",found.parentElement) : found;
    };
    const set=(el,value)=>{el.value=value;el.dispatchEvent(new Event("change",{bubbles:true}));};
    check(!field(0,"Model or preset").value,"implicitly selected a local account");
    check(field(0,"Project").value==="p_one"&&!field(1,"Project").value,"silently substituted a folder");
    check(field(1,"Model or preset").value==="trial","lost OMP preset");
    check(field(1,"Access").options.length===1 && field(1,"Access").selectedOptions[0].text==="Smart","offered extra access");
    check(![...field(1,"Agent").options].some(o=>o.value==="omp-role:reader"),"OMP offered a read-only role");
    set(field(1,"Agent"),"omp-role:clerk");
    check(!field(1,"Model or preset").value,"reused a previous preset");
    set(field(1,"Model or preset"),"trial");
    set(field(0,"Model or preset"),"lane:sample");
    set(field(1,"Project"),"p_two");
    q(".check-folder",sheet.querySelectorAll(".work-plan-job")[1]).click();
    const checks=await wait(()=>q('dialog[aria-label="Folders and agent screens"] details[open]')?.closest("dialog"),"folder checks");
    check(q("select",checks).value==="p_two","opened the wrong job's folder");
    button("Check read access",checks).click();
    await wait(()=>checks.innerText.includes("Read access works"),"project test result");
    button("Done",checks).click();
    check(!launched.length && field(1,"Task").value==="Review the result","draft lost during permission checks");
    find("Export plan").click();
    const save=q('dialog[aria-label="Export a Work plan"]');
    const text=q("pre",save).textContent;
    check(!/lane:|p_one|\/home|ticket|trust|account|plugins/.test(text),"leaked internal settings in the plan");
    check(JSON.parse(text).jobs[1].project==="Two","incorrect project on export");
    check(JSON.parse(text).jobs[1].agent==="Clerk" && JSON.parse(text).jobs[1].runner==="omp" &&
      !text.includes("Verify every sum"),"lost role or leaked instructions");
    button("Close",save).click();
    const review=()=>find("Review 2 jobs").click();
    review();
    check(sheet.innerText.includes("Verify every sum."),"missing OMP role preview");
    check(launched.length===0,"launched without consent");
    changed=true;
    find("Start 2 jobs").click();
    await wait(()=>q('[role="alert"]',sheet),"model mismatch");
    check(!launched.length,"launched despite model change");
    changed=false;
    review();find("Start 2 jobs").click();
    await wait(()=>find("Review 1 job"),"lost reply");
    find("Review 1 job").click();find("Start job").click();
    await wait(()=>find("Done"),"completed launches");
    check(launched.length===3&&launched.every(({body:b,active})=>active==="active" && b.trust_mode==="experienced_engineer" &&
      b.session_only && !b.model_connection && !b.omp_plugins),"wrong authority");
    const [a,b,c]=launched.map(l=>l.body);
    check(a.native_tools && a.project_id==="p_one" && !b.native_tools && b.project_id==="p_two" && b.preset==="trial","job mismatch");
    check(b.assignment.agent_id==="clerk" && b.assignment.revision===7 && b.harness==="omp" && b.omp_role===true,"incorrect role");
    check(a.assignment.ticket===c.assignment.ticket && a.assignment.ticket!==b.assignment.ticket,"retry was not deduplicated");
    return "ok";
  }finally{window.fetch=original;}
})()
