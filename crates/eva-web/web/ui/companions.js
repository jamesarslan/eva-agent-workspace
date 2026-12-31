// Agent portraits, and the choices they share with the companion in pet.js.
import { el } from "./dom.js";
import { svgNode as svg } from "./studio.js";
import { companions, portrait } from "./pet-art.js";

const colorOr = (s,fallback) => /^#[0-9a-f]{6}$/i.test(s) ? s : fallback;

export const styles = [["default","Default"],["concise","Concise"],["technical","Technical"],["teacher","Teacher"],["creative","Creative"],["friendly","Friendly"]];
export const dreamModels = [
  ["neon","Automatic · Gemini 4 Neon High"],
  ["muse","Automatic · Local Muse"],
  ["review","Review first · Chat model"],
];
export const dreamHint = mode => mode === "review"
  ? "The model that answered can suggest lessons. You decide what to save."
  : "After a correction or difficult chat, " + (mode === "muse" ? "Muse reviews your requests on this computer." :
    "Vertex AI reviews your requests from cloud chats. Extra calls may cost money.") +
    " The agent can adjust how it answers here. You can undo changes. Tools and permissions stay the same.";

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
export const avatars = [["orbit","Orbit"],["wave","Wave"],["pixel","Pixel pal"],["leaf","Bloom"],["initials","Initials"],...companions.map(([kind,name])=>[kind,name])];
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
  if(companions.some(([pet])=>pet===kind)){
    const pet=portrait(kind,c);
    pet.setAttribute("x","8");pet.setAttribute("y","9");pet.setAttribute("width","64");pet.setAttribute("height","62");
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
