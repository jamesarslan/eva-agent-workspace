// Eva's original pixel companions. Local SVG shapes only. The dock has
// no access to messages, accounts, browser tabs or background jobs.
import { el } from "./dom.js";
import { action, check, field, readPref, row, select, sheet, stack, sub, svgNode as svg, writePref } from "./studio.js";

const sprites = {
  cat: [
    "...#.......#.....",
    "..#+#.....#+#....",
    "..#r+#####+r#....",
    "..#+++++++++#....",
    "..#+++++++++#....",
    ".#++o+++++o++#...",
    ".#++o+www+o++#...",
    ".#rrww#wwwwrr#...",
    "..#++wwwww++#....",
    "...#+++++++#..##.",
    "..#+++www+++#.#+#",
    "..#++wwwww++##++#",
    "..#++wwwww++#++#.",
    "..#ww+#+#ww+###..",
    "...###...###.....",
  ],
  fox: [
    ".##.........##...",
    ".#+##.....##+#...",
    ".#+ww#####ww+#...",
    ".#+++#+++#+++#...",
    ".#+++++++++++#...",
    "#+++o+++++o+++#..",
    "#ww+o+www+o+ww#..",
    ".#wwwww#wwwww#...",
    "..##wwwwwww##..#.",
    "....#+++++#...#w#",
    "...#++www++#.#ww#",
    "...#++www++##+++#",
    "...#+++ww++#+++#.",
    "...#ww#+#ww####..",
    "....###.###......",
  ],
  owl: [
    ".......##........",
    "..##.##++##.##...",
    "..#+#++++++#+#...",
    "..#++++++++++#...",
    ".#+www++++www+#..",
    ".#wwoowwwwooww#..",
    ".#wwoowrrwooww#..",
    ".#+wwwwrrwwww+#..",
    ".#++ww++++ww++#..",
    "#++#+wwwwww+#++#.",
    "#++#ww+ww+ww#++#.",
    ".##+www++www+##..",
    "...##++++++##....",
    "....#rr##rr#.....",
    ".....##..##......",
  ],
  bot: [
    ".......##........",
    "......#rr#.......",
    ".......##........",
    "..############...",
    ".#++++++++++++#..",
    ".#+##########+#..",
    "#w+##oo##oo##+w#.",
    "#w+##oo##oo##+w#.",
    ".#+##########+#..",
    ".#++++++++++++#..",
    "..############...",
    "..#w+wwwwww+w#...",
    "..##+wwrrww+##...",
    "...###++++###....",
    "....##....##.....",
  ],
};
const pets = [["cat","Pip","#b499fb"],["fox","Ember","#f49956"],["owl","Pebble","#8faaff"],["bot","Bit","#62cfb9"]];
const colorOr = (s,fallback) => /^#[0-9a-f]{6}$/i.test(s) ? s : fallback;
function sprite(kind, color) {
  const shape = sprites[kind] || sprites.cat;
  const pixels = { "#":"#172030", "+":color, "w":"#fff1d2", "o":kind==="bot"?"#aaf4ff":"#152032", "r":"#fa927c" };
  const art = svg("svg",{viewBox:"0 0 17 15",class:"pet-sprite", "aria-hidden":"true","shape-rendering":"crispEdges"});
  const paths = new Map();
  shape.forEach((line,y)=>{
    for(let x=0;x<line.length;x++){
      const code=line[x];
      if(code===".")continue;
      paths.set(code,(paths.get(code)||"")+"M"+x+" "+y+"h1v1h-1Z");
    }
  });
  for (const [k,d] of paths) art.append(svg("path",{d,fill:pixels[k],class:k==="o"?"pet-eyes":"pet-layer"}));
  return art;
}

export const styles = [["default","Default"],["concise","Concise"],["technical","Technical"],["teacher","Teacher"],["creative","Creative"],["friendly","Friendly"]];
// Each name produces a small local portrait. Use paths instead
// of one DOM element per pixel, including in long conversation lists.
function pixelPortrait(vector,seed,ink,color) {
  const shape=(d,fill)=>vector.append(svg("path",{d,fill}));
  const ears=[
    "M18 30V15h8v4h5v11h18V19h5v-4h8v15Z",
    "M24 28v-8h-5v-8h9v8h4v8h16v-8h4v-8h9v8h-5v8Z",
    "M17 33V21h-5v-6h10v5h5v4h6v9h14v-9h6v-4h5v-5h10v6h-5v12Z",
    "M24 27v-8h9v5h4v-7h-3v-6h12v6h-3v7h4v-5h9v8Z"
  ];
  shape(ears[seed%ears.length],ink);
  const handed = (seed>>2)&1;
  shape("M23 23h34v4h7v7h4v21h-5v6h-8v7h-8v-6H33v6h-8v-7h-8v-6h-5V34h4v-7h7Z",ink);
  if(seed&8) shape("M21 37v-5h5v-4h28v4h5v5h4v14h-5v5H22v-5h-5V37Z",color);
  const x = 25 + ((seed>>>4)%4), x2=80-x-9;
  for (const anchor of [x,x2]) {
    const upper=35-((seed>>>6)%3);
    const tall=11+((seed>>>8)%5);
    shape("M"+anchor+" "+upper+"h9v"+tall+"h-9Z","#fff8e9");
    shape("M"+(anchor+(handed?4:0))+" "+(upper+4)+"h5v7h-5Z",ink);
  }
  shape(seed&1024?"M36 49h8v4h-8Z":"M35 48h4v3h2v-3h4v4h-3v3h-4v-3h-3Z",seed&8?ink:color);
  if(seed&2048) shape("M19 48h6v4h-6ZM55 48h6v4h-6Z","#fc9a84");
}
export const avatars = [["orbit","Orbit"],["wave","Wave"],["pixel","Pixel pal"],["leaf","Bloom"],["initials","Initials"],...pets.map(([k,n])=>[k,n])];
export const colors = ["#9a8bff","#778df5","#eba2b7","#fc9959","#dcc85e","#69c59d","#54cedd","#d09bfb"];
export function avatar(agent, pref = {}, className = "") {
  const o=pref?.options||pref||{};
  const box=el("span",{class:"agent-portrait "+className,attrs:{"aria-hidden":true}});
  if (/^data:image\/jpeg;base64,[\w+/=]+$/.test(o.portrait||"")) {
    box.append(el("img",{src:o.portrait,alt:""})); return box;
  }
  const who = agent?.name || "Eva";
  const seed = Array.from(who.trim()).reduce((a,c)=>((a*33)^c.codePointAt(0))>>>0,2161);
  const c=colorOr(o.color,colors[seed%colors.length]);
  const kind=o.avatar||({eva:"orbit",forge:"pixel",dispatch:"wave",scout:"fox",sentinel:"owl"}[agent?.id])||"initials";
  const vector=svg("svg",{viewBox:"0 0 80 80",class:"portrait-art"});
  vector.append(svg("rect",{x:0,y:0,width:80,height:80,fill:c}));
  const ink="#12172a";
  if(Object.hasOwn(sprites,kind)){
    const pet=sprite(kind,c);
    pet.setAttribute("x","7");pet.setAttribute("y","11");pet.setAttribute("width","66");pet.setAttribute("height","58");
    vector.append(svg("circle",{cx:40,cy:40,r:37,fill:"#f4f4ed"}),pet);
  } else if (kind==="initials") {
    const s=who.trim().split(/\s+/).slice(0,2).map(p=>Array.from(p)[0]||"").join("").toUpperCase();
    vector.append(svg("text",{x:40,y:52,fill:ink,"font-size":33,"text-anchor":"middle","font-weight":680},s));
  } else if(kind==="pixel"){
    pixelPortrait(vector,seed,ink,c);
  } else if(kind==="wave"){
    const slope=-(seed%36), height=19+((seed>>>6)%22);
    const curves=Array.from({length:18},(_,i)=>"M-48 "+(i*6-7)+"q28 "+(-height)+" 48 -3t50 -4t54 -2").join("");
    vector.append(svg("path",{d:curves,transform:"rotate("+slope+" 40 40)",fill:"none",stroke:ink,"stroke-width":3}));
  } else {
    for(let i=0;i<9;i++)vector.append(svg("ellipse",{cx:40,cy:kind==="leaf"?25:40,rx:kind==="leaf"?10:39,ry:kind==="leaf"?22:15,transform:"rotate("+(i*(kind==="leaf"?40:13)+seed%60)+" 40 40)",stroke:ink,fill:"none","stroke-width":2}));
    vector.append(svg("circle",{cx:40,cy:40,r:9,fill:kind==="leaf"?ink:"#fcf1da"}));
  }
  box.append(vector);
  return box;
}

let dock;
let preference = readPref("pet", {});
let busy = false;
function kindOf(p) {
  return pets.find(([k])=>k===p?.kind)||pets[0];
}
function paint(){
  if(!dock)return;
  const [kind,label,hue]=kindOf(preference);
  const c=colorOr(preference?.color,hue);
  document.documentElement.dataset.trim = ["violet","mint","blue","rose","amber"].includes(preference?.accent) ? preference.accent : "";
  dock.dataset.place=preference?.place==="float" ? "float" : "dock";
  dock.dataset.still=String(!!preference?.still);
  dock.dataset.busy=String(busy);
  const name=String(preference?.name||"").trim().slice(0,20)||label;
  dock.title="Customize companion · "+name;
  dock.setAttribute("aria-label",dock.title);
  dock.hidden=preference?.place==="off";
  dock.replaceChildren(sprite(kind,c),el("span",{class:"pet-label",text:name}));
  if (dock.dataset.place==="float"){
    const left=Number.isFinite(preference.x)?preference.x*innerWidth:innerWidth-98;
    const top=Number.isFinite(preference.y)?preference.y*innerHeight:innerHeight-185;
    dock.dataset.left=String(Math.round(Math.max(2,Math.min(innerWidth-70,left))));
    dock.dataset.top=String(Math.round(Math.max(2,Math.min(innerHeight-80,top))));
  } else {
    delete dock.dataset.left;
    delete dock.dataset.top;
  }
}
export function activity(active) {
  busy=Boolean(active);
  if(dock)dock.dataset.busy=String(busy);
}
export function petSettings(){
  const initial=preference;
  let saved=false;
  const panel=sheet("Companion & color",{center:true,onClose:()=>{if(!saved){preference=initial;paint();}}});
  const preview=el("div",{class:"pet-preview"});
  const [kind,label,hue]=kindOf(preference);
  const name=el("input",{class:"studio-input",value:preference?.name||"",placeholder:label,maxLength:20});
  const color=el("input",{type:"color",class:"pet-color",value:colorOr(preference?.color,hue)});
  const choices=row();
  function update(patch){
    preference={...preference,...patch};
    const [current,variant,tint]=kindOf(preference);
    name.placeholder=variant;
    for(const node of choices.children)node.setAttribute("aria-pressed",String(node.dataset.kind===current));
    preview.replaceChildren(sprite(current,colorOr(preference.color,tint)),el("strong",{text:preference.name||variant}));
    paint();
  }
  name.oninput=()=>update({name:name.value});
  color.oninput=()=>update({color:color.value});
  for(const [k,n,c] of pets){
    const option=action(n,()=>{color.value=c;update({kind:k,color:c});},"pet-choice");
    option.dataset.kind=k;option.prepend(sprite(k,c));choices.append(option);
  }
  const place=select("Companion", [["dock","In the sidebar"],["float","Float inside Eva"],["off","Hidden"]],preference?.place||"dock",v=>update({place:v}));
  const accents=select("Accent color",[["","Match my theme"],["violet","Violet"],["mint","Mint"],["blue","Blue"],["rose","Rose"],["amber","Amber"]],preference?.accent||"",v=>update({accent:v}));
  panel.body.append(preview,choices,row(field("Name",name),field("Coat",color)),
    field("Companion",place,"Drag a floating pet or use the arrow keys to move it inside Eva."),
    field("Accent color",accents),check("Keep the pet still",preference?.still===true,v=>update({still:v})),
    sub("These preferences are saved on this device. The pet reacts to Chat activity without reading your messages."));
  panel.foot.append(action("Cancel",panel.close,"quiet"),action("Save",()=>{
    saved=true;writePref("pet",preference);panel.close();paint();
  },"primary"));
  update({kind});
}
export function installCompanion(){
  const rail=document.querySelector("#rail .rail-foot");
  if(!rail||dock)return;
  dock=el("button",{type:"button",class:"pet-home"});
  rail.prepend(dock);
  let move=null,wasDrag=false;
  const save=(x,y)=>{preference={...preference,x:x/innerWidth,y:y/innerHeight};paint();};
  dock.addEventListener("pointerdown",e=>{
    wasDrag=false;
    if(dock.dataset.place!=="float"||e.button!==0)return;
    const rect=dock.getBoundingClientRect();
    move={dx:e.clientX-rect.x,dy:e.clientY-rect.y,startX:e.clientX,startY:e.clientY};
    dock.setPointerCapture(e.pointerId);
  });
  dock.addEventListener("pointermove",e=>{
    if(!move)return;
    if(Math.hypot(e.clientX-move.startX,e.clientY-move.startY)>4)wasDrag=true;
    if(wasDrag)save(e.clientX-move.dx,e.clientY-move.dy);
  });
  dock.addEventListener("lostpointercapture",()=>{if(wasDrag)writePref("pet",preference);move=null;});
  dock.addEventListener("keydown",e=>{
    if(!e.key.startsWith("Arrow")||dock.dataset.place!=="float")return;
    e.preventDefault();
    const rect=dock.getBoundingClientRect(), delta=e.shiftKey?40:10;
    save(rect.x+(e.key==="ArrowLeft"?-delta:e.key==="ArrowRight"?delta:0),rect.y+(e.key==="ArrowUp"?-delta:e.key==="ArrowDown"?delta:0));
    writePref("pet",preference);
  });
  dock.addEventListener("click",e=>{if(!wasDrag||!e.detail)petSettings();});
  addEventListener("resize",()=>{if(dock.dataset.place==="float")paint();});
  paint();
}
