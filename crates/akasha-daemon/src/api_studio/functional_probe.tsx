// Temporary Vitest probe for two-quantity forms. Input is a JSON literal supplied
// by the daemon. Never evaluate text or code from a ticket.
import React from "react";
import {render, fireEvent, cleanup} from "@testing-library/react";
import {test, expect} from "vitest";
import App from "./App";

const brief: string = __BRIEF__;
const norm = (s: string) => s.normalize("NFD").replace(/\p{M}/gu,"").toLowerCase().replace(/\s+/g," ").trim();
const request = norm(brief);
const text = (e: Element) => (e.textContent || "").replace(/(\d),(\d)/g,"$1.$2").replace(/−/g,"-");
const values = (s: string) => (s.match(/[+-]?\d+(?:\.\d+)?/g) || []).map(Number);
function contains(s: string, value: number, label: string) {
  expect(values(s), label + " attendu " + value.toFixed(2) + " dans " + s.slice(0,240)).toContain(Number(value.toFixed(2)));
}
// Compare the displayed tokens, not just parsed numbers. Parsing "3.50" as a
// number loses the last zero, which can hide a regression after deletion.
function result(s: string, value: number, label: string) {
  contains(s, value, label);
  if (/(?:deux|2) decimales/.test(request)) {
    const displayed = (s.match(/[+-]?\d+(?:\.\d+)?/g) || []).map(x=>x.replace(/^\+/,""));
    expect(displayed, label + " attendu avec deux décimales, y compris les zéros finaux").toContain(value.toFixed(2));
  }
}
function scenario() {
  localStorage.clear();
  let view = render(<App/>);
  const buttons = (name:string) => Array.from(view.container.querySelectorAll("button")).filter(b=>norm(text(b)).includes(name));
  const rows = () => buttons("supprimer").length;
  function add(name:string, a:number, b:number, valid=true) {
    const count = rows();
    const button = buttons("ajouter")[0];
    const fields = Array.from((button.form || view.container).querySelectorAll<HTMLInputElement>("input"));
    const nameField = fields.find(f=>f.type==="text" && !f.disabled);
    const numbers = fields.filter(f=>f.type==="number" && !f.disabled && !f.readOnly);
    expect(numbers,"Deux quantités numériques attendues").toHaveLength(2);
    fireEvent.change(nameField!, {target:{value:name}});
    numbers.forEach((f,i)=>fireEvent.change(f,{target:{value:String(i ? b : a)}}));
    fireEvent.click(button);
    expect(rows(), (valid?"Ajout attendu":"Saisie à refuser") + " (" + [name,a,b].join(", ") + ")").toBe(count + Number(valid));
  }
  function line(name:string) {
    for(const button of buttons("supprimer")) {
      let e:Element|null=button.parentElement;
      while(e && e!==view.container) {
        if(text(e).includes(name) && buttons("supprimer").filter(b=>e!.contains(b)).length===1) return e;
        e=e.parentElement;
      }
    }
    throw Error("Ligne avec suppression introuvable pour " + name);
  }
  function summary(...names:string[]) {
    const skip = names.map(line);
    function visible(e:Element):string {
      if(skip.includes(e) || e.matches("form,button,script,style,[hidden],input,select")) return " ";
      return Array.from(e.childNodes).map(n=>n instanceof Element?visible(n):n.textContent).join(" ");
    }
    return visible(view.container).replace(/\s+/g," ").replace(/(\d),(\d)/g,"$1.$2").replace(/−/g,"-");
  }
  function remove(name:string) {
    const n=rows();
    fireEvent.click(buttons("supprimer").find(b=>line(name).contains(b))!);
    expect(rows(),"Suppression de "+name).toBe(n-1);
    expect(text(view.container)).not.toContain(name);
  }
  function remount() {
    if(request.includes("localstorage")) {
      view.unmount();
      view=render(<App/>);
    }
  }
  const integers = request.includes("entier");
  const tariffs=Array.from(request.matchAll(/(\d+(?:[.,]\d+)?)\s*(?:euros?|€)?\s+par\s+/g),m=>Number(m[1].replace(",",".")));
  if(integers) {
    add("FractionA",1.5,2,false);
    add("FractionB",2,1.5,false);
  }
  if(request.includes("noms vides")) add("",2,1,false);
  if(request.includes("doublon")) {
    add("Unique",1,1);
    add(/casse|majuscule/i.test(request)?"unique":"Unique",1,1,false);
    remove("Unique");
  }
  if(/valeur absolue/.test(request)) {
    if(/negativ|negatif/.test(request)) {
      add("NegatifA",-1,2,false);
      add("NegatifB",2,-1,false);
    }
    add("Bas",2,7);
    add("Haut",9,2);
    add("Milieu",4,1);
    remount();
    const totals = summary("Bas","Haut","Milieu");
    contains(totals,5,"Somme des écarts négatifs en valeur absolue");
    contains(totals,10,"Somme des écarts positifs");
    const cost = tariffs.length===2 && /cout global/.test(request);
    if(cost) result(totals,10*tariffs[0]+5*tariffs[1],"Coût des deux catégories");
    if(/decroiss/.test(request)) {
      expect(buttons("supprimer").map(b=>["Haut","Milieu","Bas"].find(n=>line(n).contains(b))),"Tri par différence").toEqual(["Haut","Milieu","Bas"]);
    }
    if(/signe/.test(request)) contains(text(line("Bas")),-5,"Différence signée");
    remove("Haut");
    remount();
    const left=summary("Bas","Milieu");
    contains(left,3,"Recalcul du cumul positif");
    contains(left,5,"Cumul négatif après retrait");
    if(cost) result(left,3*tariffs[0]+5*tariffs[1],"Coût après retrait");
  } else if(/sans (?:changer|modifier|affecter)/.test(request)) {
    const weighted = /moyenne ponderee/.test(request);
    const threshold = Number(request.split("case ").at(-1)?.match(/(?:sous|moins de|inferieures? a) (\d+)/)?.[1] || 8);
    const a=weighted?threshold:4, b=weighted?Math.max(1,threshold-2):7;
    if(weighted){
      const bounds = request.match(/hors de (\d+) a (\d+)/);
      if(bounds){
        add("SousMinimum",Number(bounds[1])-1,3,false);
        add("SurMaximum",Number(bounds[2])+1,3,false);
      }
      if(/inferieurs a 1/.test(request)) add("PoidsNul",a,0,false);
    }
    add("Alpha",a,3);
    add("Beta",b,weighted?5:0);
    const before=summary("Alpha","Beta");
    if(weighted){
      result(before,(a*3+b*5)/8,"Moyenne pondérée");
      contains(before,8,"Poids total");
      if(/fois|multiplie/.test(request)) contains(text(line("Alpha")),a*3,"Produit dans la ligne");
    } else if(/taux global pondere/.test(request)) {
      contains(text(line("Alpha")),300/(a+3),"Taux de la ligne sur son total");
      result(before,300/(a+3+b),"Taux global calculé sur la somme des deux catégories");
      contains(before,a+3+b,"Total des deux catégories");
    }
    const box=view.getByRole("checkbox");
    fireEvent.click(box);
    if(/(?:conserve|persiste|sauvegarde)[^.]*filtre/.test(request)) remount();
    expect((view.getByRole("checkbox") as HTMLInputElement).checked).toBe(true);
    expect(rows(),"Le filtre doit masquer une seule des deux lignes").toBe(1);
    expect(text(view.container)).not.toContain("Beta");
    const after=summary("Alpha");
    for(const n of values(before)) contains(after,n,"Agrégat inchangé après filtrage");
    fireEvent.click(view.getByRole("checkbox"));
    remove("Alpha");
    remount();
    expect(text(view.container)).toContain("Beta");
    const left=summary("Beta");
    if(weighted) {
      contains(left,5,"Poids après suppression");
      result(left,b,"Moyenne pondérée après suppression");
    } else if(/taux global pondere/.test(request)) {
      contains(left,b,"Total après suppression");
      result(left,0,"Taux global après suppression");
    }
  } else {
    const labels = Array.from(view.container.querySelectorAll<HTMLInputElement>("input[type=number]")).map(f=>
      norm(f.getAttribute("aria-label") || f.labels?.[0]?.textContent || "").split(/[^a-z]+/)[0].replace(/s$/,""));
    let minimum=false;
    for(const [i,label] of labels.entries()) {
      if(label && ["sans ","moins de 1 ","au moins un ","au moins 1 "].some(prefix=>request.includes(prefix+label))) {
        minimum=true;
        add("Minimum",i===0?0:2,i===1?0:2,false);
      }
    }
    expect(minimum,"Minimum demandé mais non associé à un libellé de champ").toBe(true);
    const capacity=Number(request.match(/(?:limite a|capacite (?:de )?|de) (\d+) [a-z]+(?: au total)?\./)?.[1]);
    add("Delta",2,3);
    if(capacity>=6) add("Trop",capacity-3,1,false);
    add("Sigma",1,0);
    remount();
    const totals=summary("Sigma","Delta");
    // The total number of units and the price are separate outputs. Look only
    // at the requested line, never at the remaining capacity or grand total.
    const lineRequest=request.match(/(?:liste|affiche) chaque [^.]*? avec ([^.]*?)(?:bouton|supprimer|\.)/)?.[1] || "";
    if(/\beffectif\b|\bnombre (?:de |d['’])|\b(?:quantite totale|total des unites)\b/.test(lineRequest)) {
      contains(text(line("Delta")),2+3,"Somme des deux quantités attendue par ligne (2 + 3)");
    }
    if(tariffs.length===2) {
      const [x,y]=tariffs;
      contains(text(line("Delta")),2*x+3*y,"Montant de la ligne");
      result(totals,3*x+3*y,"Montant global");
    }
    if(capacity>=6 && request.includes("libres")) contains(totals,capacity-6,"Capacité restante");
    remove("Delta");
    remount();
    if(tariffs.length===2) result(summary("Sigma"),tariffs[0],"Montant après retrait");
    if(capacity>=6 && request.includes("libres")) contains(summary("Sigma"),capacity-1,"Capacité après retrait");
  }
}
test("contrôle fonctionnel indépendant des règles du formulaire",()=>{
  try {scenario(); console.info("__RECEIPT__");}
  finally {cleanup(); localStorage.clear();}
});
