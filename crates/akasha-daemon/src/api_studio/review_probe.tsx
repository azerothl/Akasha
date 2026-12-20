
// Attached only for a Studio review. Neither the specification nor the plan
// contains executable expressions. Only the arithmetic interpreter reads formulas.
import React from "react";
import {render, fireEvent, cleanup} from "@testing-library/react";
import {test} from "vitest";
import App from "./App";

type Plan = {
  priorInput?:number[];
  add:string; remove:string; valid:number[][]; invalid:number[][];
  row:string[]; totals:string[]; sort:string; order:string; action:string; effect:string;
};
const plan:Plan = __PLAN__;
const spec:string = __BRIEF__;
const fold = (s:string) => s.normalize("NFD").replace(/\p{M}/gu,"").toLowerCase().replace(/\s+/g," ").trim();
const briefText = fold(spec);
const persistent = /localstorage|persist|recharg|conserv|sauvegard/.test(briefText);
const names = ["Alto","Bravo","Corail"];
const check = (ok:unknown, message:string) => {if(!ok) throw new Error(message)};
function textOf(e:Element, skip:Element[]=[]):string {
  if(skip.includes(e) || e.matches("input,select,script,style,[hidden],template") ||
      (e instanceof HTMLElement && (e.style.display==="none" || e.style.visibility==="hidden"))) return "";
  return Array.from(e.childNodes).map(n=>n instanceof Element?textOf(n,skip):n.textContent).join(" ").replace(/\s+/g," ").trim();
}
// Evaluate the visible UI, not source code, input values or hidden nodes.
// Mathematical teaching tools may be explicitly asked to show their formulas.
function checkLabels(container:Element) {
  if (/(?:affich\w*|montr\w*|present\w*|visible|display|show)\b[^.]{0,55}\b(?:formules?|expressions? (?:mathematiques?|de calcul)|equations?|formulas?)\b/.test(briefText)) return;
  const text = textOf(container);
  const technical = text.match(/\b(?:(?:Math\.)?(?:floor|ceil|abs|round|max|min|sum|sqrt)\s*\(\s*(?:[a-fx]\b|Math\.|(?:floor|ceil|abs|round|max|min|sum|sqrt)\s*\()|Math\.\w+\s*\(|(?:[a-fx]\s*[*+/]\s*){2}[a-fx]\b|[a-fx]\s*[*+/]\s*[a-fx]\b(?=\s*[:=]))/);
  if (technical && !spec.includes(technical[0])) {
    throw Error("Libellé technique visible « "+technical[0]+"… ». Remplace la formule du libellé par le nom du résultat en langage courant selon la demande, dans les lignes et le bilan. Conserve les calculs, unités et valeurs.");
  }
}
function compare(text:string, expected:number[], label:string, expr:string[]) {
  // A diagnostic formula copied into a label can contain the very number
  // we are looking for. Only count the displayed result, never its operands.
  const results = text.replace(/[^\s:;=]+/g,word=>
    /\b[a-fx]\b/i.test(word) && /[*/+]|(?:min|max|floor|ceil|abs|sum)\(/i.test(word) ? " " : word);
  const values = results.replace(/(\d)[\u00a0\u202f](?=\d{3}\b)/g,"$1").replace(/(\d),(\d)/g,"$1.$2").replace(/−/g,"-")
    .match(/[-+]?\d+(?:\.\d+)?/g)?.map(Number) || [];
  for(const [index,n] of expected.entries()) {
    const i=values.findIndex(v=>Math.abs(v-n)<0.005000001);
    check(i>=0,label+" pour "+expr[index]+" attendu "+Number(n.toFixed(2))+" ; affiché « "+text.slice(0,240)+" »");
    values.splice(i,1);
  }
}

// Extract only unambiguous requirements from the specification. A model's
// choice of examples cannot erase a boundary or invent a standalone counter.
function requirements(p:Plan) {
  const size=p.valid[0].length;
  const form=briefText.match(/formulaire (.+?)(?:,? bouton|\.)/)?.[1]||"";
  // The conjunction inside an interval belongs to its field, not the list.
  const fields=form.replace(/\bentre (-?\d+) et (-?\d+)\b/g,"de $1 a $2")
    .split(/,\s*| et /).slice(1);
  // Normalize synthetic inputs only. A fractional example cannot be a
  // witness against an application that explicitly requires whole numbers.
  if(fields.length && /^(nom|titre|libelle)\b/.test(form) && fields.length!==size)
    throw Error("Invalid formula: expected "+fields.length+" numeric fields after the text field; use a,b,... without the name.");
  const integers=/\b(entiers|entieres|integers)\b/.test(form) && !/decima|fraction/.test(form);
  if(integers){
    p.valid=p.valid.map(row=>row.map(n=>Math.ceil(n)));
    for(let i=0;i<size;i++)p.invalid.push(p.valid[0].map((x,j)=>i===j?x+0.5:x));
  }
  // A shared inclusive interval defines both positive and negative
  // examples. Discard invented refusals strictly inside that interval.
  const ranges=Array.from(form.matchAll(/\b(?:de|entre)\s+(-?\d+)\s+(?:a|et)\s+(-?\d+)\b/g));
  if(integers && ranges.length===1 && !/superieur|inferieur|depass|somme|cumule/.test(briefText.split("refuse ")[1]?.split(".")[0]||"")){
    const lo=Number(ranges[0][1]),hi=Number(ranges[0][2]);
    if(Number.isSafeInteger(lo-1) && Number.isSafeInteger(hi+1) && hi>lo){
      p.valid=p.valid.map(row=>row.map(n=>Math.max(lo,Math.min(hi,n))));
      p.invalid=p.invalid.filter(r=>r.some(n=>!Number.isInteger(n) || n<lo || n>hi));
      for(let i=0;i<size;i++)for(const invalid of [lo-1,hi+1])
        p.invalid.push(p.valid[0].map((n,j)=>i===j?invalid:n));
    }
  }
  // With no stated ceiling or relation, an arbitrary positive integral
  // example has no basis as a refusal test.
  const bounded=/\d+\s*(?:a|et|to|-)\s*\d+|superieur|inferieur|depass|maximum|limite|au moins|entre|egal a|at most|less than/.test(briefText);
  p.invalid=p.invalid.filter(r=>r.some((n,i)=>n<=0 || (!Number.isInteger(n) && (integers || !/decima/.test(fields[i]||"")))) || bounded);
  const list=briefText.match(/\bliste\b[^.]+/)?.[0]||"";
  const requiredAction=list.match(/boutons\s+([\w-]+)\s+et\s+([\w-]+)/)?.slice(1).find(n=>n!==fold(p.remove));
  const requireEffect=()=>{
    if(Boolean(p.action)!==Boolean(p.effect))throw Error("Invalid formula: missing action or effect");
    if(requiredAction && fold(p.action)!==requiredAction) throw Error("Invalid formula: required extra action "+requiredAction+" must be exercised. Set action and effect.");
    if(p.action && !briefText.includes(fold(p.action))) throw Error("Invalid formula: extra action label not requested");
    if(p.effect==="once" && !p.totals.some(f=>/\bx\b/.test(f))) throw Error("Invalid formula: totals must use x for the changed state, and 1-x for the original state");
    if(/\b(?:croissant|decroissant)/.test(list) && !p.sort) throw Error("Invalid formula: missing sort");
  };
  if(list && fields.length===size){
    p.row=p.row.filter(f=>{
      if(!/^[a-f]$/.test(f.trim()))return true;
      const field=fields[f.trim().charCodeAt(0)-97];
      return !field || field.split(" ").some(w=>w.length>3 && list.includes(w.replace(/s$/,"")));
    });
  }
  if(!/(?:nombre|compte|combien|effectif|count|quantite) (?:total|de|d'|of|global)/.test(briefText.split(/affiche|bilan|resume/).pop()!)){
    p.totals=p.totals.filter(f=>f.replace(/\s/g,"")!=="sum(1)");
  }
  // A single explicitly named output cannot be replaced by a bag of
  // calculations and intermediate results. Request a narrower plan.
  const values=list.split(" avec ")[1]?.split("bouton")[0].replace(/[ ,]+(et *)?$/,"");
  if(values){
    const labels=values.split(/,| et /).map(v=>v.trim()).filter(Boolean);
    if(p.row.length!==labels.length && !/\b(nom|titre|date|categorie|libelle|statut|etat)\b/.test(values)) throw Error("Invalid formula: need exactly "+labels.length+" row formulas in this order: "+labels.join(", ")+". Exclude all other formulas.");
    // Resolve a named sort key only when the brief explicitly pairs one
    // matching output with one formula. Never execute arbitrary labels.
    const key=fold(p.sort);
    const col=labels.indexOf(key);
    if(col>=0 && col===labels.lastIndexOf(key) && labels.length===p.row.length &&
       /^[a-z][a-z ]+$/.test(key) && list.includes("par "+key+" ") && /\b(?:croissant|decroissant)/.test(list)){
      p.sort=p.row[col];
    }
  }
  if(!p.row.length && !p.totals.length) throw Error("Invalid formula: no requested numeric result tested");
  const clause=briefText.match(/(?:refus\w*|interdi\w*|rejet\w*) ([^.]+)/)?.[1]||"";
  if(fields.length!==size)return requireEffect;
  // A named field that forbids negative values admits zero. Exercise both
  // sides with the other inputs valid. Leave ambiguous collective rules alone.
  if(/negati/.test(clause) && !/non[ -]positi|nul|sans |minimum|inferieur|depass|superieur/.test(clause.replace("sans tenir compte de la casse",""))){
    // No implicit positivity: for a collective prohibition of negatives
    // (even when its noun differs from every label), zero is a legal value.
    p.invalid=p.invalid.filter(r=>r.some(n=>n<0 || (integers&&!Number.isInteger(n))));
  }
  const bounds=new Map<number,number>();
  for(const match of clause.matchAll(/([a-z]+) (non[ -]positi\w*|negati\w*)/g)){
    const label=match[1].replace(/s$/,"");
    const indexes=fields.map((f,i)=>f.split(" ").some(w=>w.replace(/s$/,"")===label)?i:-1).filter(i=>i>=0);
    if(indexes.length!==1)continue;
    const i=indexes[0], lower=match[2].startsWith("negati")?0:1;
    bounds.set(i,lower);
    if(lower===0){

      if(!p.valid.some(r=>r[i]===0))p.valid[0][i]=0;
    }else{
      // Supply legal examples for an explicitly positive quantity. The
      // excluded zero remains a negative test regardless of the planner.
      for(const row of p.valid)if(row[i]<=0)row[i]=1;
    }
  }
  p.invalid=p.invalid.filter(r=>!r.some((v,i)=>v===0&&bounds.get(i)===0) ||
    r.some((v,i)=>v<0 || (v===0&&bounds.get(i)===1) || (integers&&!Number.isInteger(v))));
  for(const [i,lower] of bounds)p.invalid.push(p.valid[0].map((n,j)=>i===j?lower-1:n));
  return requireEffect;
}

function exercise() {
  const p=plan;
  const requireEffect=requirements(p);
  localStorage.clear();
  const mount=()=>render(<React.StrictMode><App/></React.StrictMode>);
  let view=mount();
  const buttons=(label:string, root:Element=view.container)=>Array.from(root.querySelectorAll("button"))
    .filter(b=>fold(textOf(b)+" "+(b.getAttribute("aria-label")||"")).includes(fold(label)));
  const count=()=>buttons(p.remove).length;
  function line(name:string) {
    for(const button of buttons(p.remove)) {
      let node:Element|null=button.parentElement;
      while(node && node!==view.container) {
        if(textOf(node).includes(name) && buttons(p.remove,node).length===1) return node;
        node=node.parentElement;
      }
    }
    throw Error("Ligne avec suppression introuvable pour "+name);
  }
  function add(name:string, fields:(number|string)[], valid:boolean) {
    const before=count(), button=buttons(p.add)[0];
    check(button,"Bouton introuvable "+p.add);
    const inputs=Array.from((button.form||view.container).querySelectorAll<HTMLInputElement>("input")).filter(f=>!f.disabled && !f.readOnly);
    const id=inputs.find(f=>f.type==="text"), numbers=inputs.filter(f=>f.type==="number");
    check(id && numbers.length===fields.length,"Invalid formula: vérifier les champs du formulaire attendus : un texte et "+fields.length+" nombres ; trouvés "+numbers.length+" nombres");
    fireEvent.change(id!,{target:{value:name}});
    numbers.forEach((f,i)=>fireEvent.change(f,{target:{value:String(fields[i])}}));
    fireEvent.click(button);
    check(count()===before+Number(valid),(valid?"Ajout attendu":"Saisie à refuser")+" "+JSON.stringify([name,...fields])+" ; lignes "+before+" → "+count());
    if(valid) line(name);
  }
  const records:{name:string; values:number[]}[]=[];
  const data=()=>records.map(r=>r.values);
  function verify(stage:string) {
    const rows=data();
    const lines=records.map(r=>line(r.name));
    check(count()===rows.length,stage+" : nombre de lignes attendu "+rows.length);
    check(!/\b(NaN|Infinity|undefined)\b/.test(textOf(view.container)),stage+" : valeur invalide visible");
    const keys:number[]=[];
    checkLabels(view.container);
    // On a disputed row failure, test another input first. Keep the actual
    // insertion order, sort keys, totals and every original assertion intact.
    const indices=records.map((_,i)=>i);
    if(stage==="Après ajouts" && p.priorInput){
      const prior=JSON.stringify(p.priorInput);
      const seen=(i:number)=>Number(JSON.stringify(rows[i].slice(0,-1))===prior);
      indices.sort((a,b)=>seen(a)-seen(b));
    }
    for(const i of indices) {
      const r=records[i];
      compare(textOf(lines[i]),p.row.map(expr=>calculate(expr,rows,i)),stage+" ligne "+r.name+" "+JSON.stringify(r.values.slice(0,-1)),p.row);
      if(p.sort) keys[i]=calculate(p.sort,rows,i);
    }
    if(p.sort || p.effect==="up"){
      const order=lines.map(e=>buttons(p.remove).findIndex(b=>e.contains(b)));
      for(let i=0;i<lines.length;i++)for(let j=i+1;j<lines.length;j++){
        const delta=p.sort?(keys[i]-keys[j])*(p.order==="asc"?1:-1):i-j;
        check(!delta || delta*(order[i]-order[j])>0,stage+" : ordre incorrect entre "+records[i].name+" et "+records[j].name);
      }
    }
    const label=stage+" bilan "+JSON.stringify(rows);
    compare(textOf(view.container,[...lines,...Array.from(view.container.querySelectorAll("form,button"))]),p.totals.map(expr=>calculate(expr,rows)),label,p.totals);
  }
  function remount() {
    if(!persistent) return;
    view.unmount();view=mount();verify("Après remontage");
  }
  if(/vide|blank|empty/.test(briefText)) add("   ",p.valid[0],false);
  if(/obligatoir|required/.test(briefText)) p.valid[0].forEach((_,j)=>add("Invalide",p.valid[0].map((v,i)=>i===j?"":v),false));
  // Collect distinct violations before exercising positive inputs. Re-mount
  // a clean application after any accidental insertion.
  const violations:string[]=[];
  const attempted=new Set<string>();
  for(const row of p.invalid){
    const sample=JSON.stringify(row);
    if(attempted.has(sample))continue;
    attempted.add(sample);
    try{add("Refus",row,false)}
    catch(e){
      if(!(e instanceof Error) || !e.message.startsWith("Saisie à refuser"))throw e;
      violations.push(e.message);
      view.unmount();localStorage.clear();view=mount();
      if(violations.length>=3)break;
    }
  }
  // Force a real reordering even when the example happened to be pre-sorted.
  const inputs=p.valid.map(v=>[...v,0]);
  if(p.sort) {
    const keyed=inputs.map((v,i)=>({v,key:calculate(p.sort,inputs,i)}));
    keyed.sort((u,v)=>(u.key-v.key)*(p.order==="asc"?-1:1));
    inputs.splice(0,inputs.length,...keyed.map(k=>k.v));
  }
  inputs.forEach((values,i)=>{
    add(names[i],values.slice(0,-1),true);
    records.push({name:names[i],values});
    if(i===0 && /doublon|duplicate/.test(briefText)) add(/casse|case.insensitive/.test(briefText)?names[i].toUpperCase():names[i],values.slice(0,-1),false);
  });
  if(violations.length){
    try {verify("Après ajouts")}
    catch(e) {if(e instanceof Error && !e.message.startsWith("Invalid formula:"))violations.push(e.message)}
    throw Error(violations.join(" / "));
  }
  requireEffect();
  verify("Après ajouts");remount();
  if(p.effect){
    const target=records[1];
    const click=()=>{
      const b=buttons(p.action,line(target.name))[0];
      check(b && !b.disabled,"Action attendue "+p.action+" pour "+target.name);
      fireEvent.click(b);
    };
    if(p.effect==="up"){
      click();records.splice(1,1);records.unshift(target);
    }else if(p.effect==="once"){
      click();target.values[target.values.length-1]=1;verify("Après "+p.action);
      const again=buttons(p.action,line(target.name))[0];
      if(again&&!again.disabled)fireEvent.click(again);
    }else{
      const match=/^([a-f])\s*=\s*(.+)$/.exec(p.effect);
      if(!match) throw Error("Invalid formula: assignment");
      const col=match[1].charCodeAt(0)-97;
      check(col<target.values.length-1,"Invalid formula: column");
      for(let turn=0;turn<10;turn++){
        const next=calculate(match[2],data(),1);
        if(next===target.values[col]){
          const again=buttons(p.action,line(target.name))[0];
          if(again&&!again.disabled)fireEvent.click(again);
          break;
        }
        click();target.values[col]=next;verify("Après "+p.action);
      }
    }
    verify("Après "+p.action);remount();
  }
  const removed=records.splice(1,1)[0];
  fireEvent.click(buttons(p.remove,line(removed.name))[0]);
  check(!textOf(view.container).includes(removed.name),"Suppression ciblée attendue "+removed.name);
  verify("Après suppression");remount();
}
test("Studio independent review",()=>{
  try { exercise(); console.log("__RECEIPT__"); }
  catch(e) { console.log("__RECEIPT__!"+JSON.stringify(e instanceof Error?e.message:String(e))); throw e; }
  finally {cleanup(); localStorage.clear()}
});
