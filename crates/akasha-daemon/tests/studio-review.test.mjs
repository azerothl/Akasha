// Optional pure-function checks: node --test tests/studio-review.test.mjs (Node 22.13+).
// Use only the bundled, static sources. No project, model or browser is needed.
import { strict as assert } from "node:assert";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";

const source = name => readFileSync(new URL("../src/api_studio/" + name, import.meta.url), "utf8");
const probe = source("review_probe.tsx");
const start = probe.indexOf("const fold =");
const end = probe.indexOf("function exercise()");
assert.ok(start > 0 && end > start, "Cannot locate the independent probe helpers");
const moduleSource = [
  source("review_math.ts"),
  "export { calculate };",
  "export function scenario(spec: string, Element = class {}, HTMLElement = class {}) {",
  probe.slice(start, end),
  "return { compare, requirements, checkLabels }; }",
].join("\n");
const { calculate, scenario } = await import(
  "data:text/javascript;base64," + Buffer.from(stripTypeScriptTypes(moduleSource)).toString("base64")
);

function plan() {
  return {
    add: "Ajouter", remove: "Supprimer", row: ["a+b", "abs(a-b)"], totals: ["sum(a+b)"],
    valid: [[1, 1], [3, 5], [8, 8]], invalid: [[5, 5]], sort: "", order: "", action: "", effect: "",
  };
}
test("an interval is not a field and cannot turn an interior point into a refusal", () => {
  for (const range of ["de 1 à 8", "entre 1 et 8"]) {
    const p = plan();
    scenario("Formulaire Nom, X et Y entiers " + range + ", bouton Ajouter.").requirements(p)();
    assert.ok(!p.invalid.some(row => row.every(x => Number.isInteger(x) && x >= 1 && x <= 8)));
    for (const col of [0, 1]) {
      for (const value of [0, 9]) assert.ok(p.invalid.some(row => row[col] === value));
    }
  }
});
test("only an unambiguous output named by the sort clause resolves to a formula", () => {
  const normalize = (label, fields) => {
    const p = { ...plan(), sort: label, order: "desc" };
    scenario("Liste par total décroissant avec " + fields + " et bouton Supprimer.").requirements(p)();
    return p.sort;
  };
  assert.equal(normalize("total", "total, différence"), "a+b");
  assert.equal(normalize("total", "total, total"), "total");
  assert.equal(normalize("autre", "total, autre"), "autre");
  assert.equal(normalize("b-a", "total, différence"), "b-a");
});
test("formula operands cannot satisfy a missing output", () => {
  const { compare } = scenario("");
  const formula = "floor(min(a/3,b/2,c))";
  const label = "Formule " + formula + " : ";
  assert.throws(() => compare(label + "4", [3], "ligne", [formula]), /attendu 3/);
  compare(label + "3", [3], "ligne", [formula]);
  assert.throws(() => compare("Résultat 3", [3, 3], "ligne", ["a", "b"]), /attendu 3/);
});
test("row expressions, independent aggregates and malformed calculations", () => {
  const rows = [[3, 8, 5, 0], [1, 10, 4, 1]];
  assert.equal(calculate("highest(a+b+c-min(a,b,c))", rows), 14);
  assert.equal(calculate("sum(max(a,b,c)-min(a,b,c))", rows), 14);
  assert.equal(calculate("sum(x*b)", rows), 10);
  for (const s of ["sum(sum(a))", "0/0", "constructor()", "sum(f)", "a", "1 +", "max(1)"]) {
    assert.throws(() => calculate(s, rows), /Invalid formula/);
  }
});

test("diagnostic variables stay out of labels unless the formula itself is requested", () => {
  const view = textContent => ({ matches: () => false, childNodes: [{ textContent }] });
  const { checkLabels } = scenario("Calcule le poids et affiche le reste en kg");
  for (const text of ["Reste a+b+c-6*floor(min(a/3,b/2,c/1)) : 14", "Total sum(a*b)", "Coût Math.ceil(x)"]) {
    assert.throws(() => checkLabels(view(text)), /Libellé technique/);
  }
  checkLabels(view("Reste 14 kg. Vitesse 25 km/h. 3 × 5 cm. Module A+B"));
  scenario("Affiche les formules de calcul").checkLabels(view("Résultat floor(a/b)"));
  scenario("Libellé exact a+b+c").checkLabels(view("a+b+c : 14"));
});

test("remaining capacity must be visible outside item rows", async () => {
  const script = source("server_probe.cjs");
  const section = script.indexOf(" if(options.remaining){");
  const end = script.indexOf(" const buttons=", section);
  assert.ok(section > 0 && end > section);
  const check = new Function("page", "second", "full", "options", "result",
    "return (async()=>{" + script.slice(section, end) + "return result;})()");
  async function run(tail) {
    const body = "Orion 2 unités restantes\nVega 1 unité restante\nTotal 45 €\n" + tail;
    return check({locator:()=>({innerText:async()=>body})},
      [{name:"Orion"},{name:"Vega"}],body,{remaining:true,explicitRemainingUnit:true},{checks:[],errors:[]});
  }
  const missing = await run("");
  assert.deepEqual(missing.checks, []);
  assert.match(missing.errors[0], /absente du récapitulatif/);
  const ratio = await run("Total consommé : 17 / 30");
  assert.match(ratio.errors[0], /rapport utilisé/);
  assert.match((await run("Capacité restante : 13")).errors[0], /sans unité/);
  const ok = await run("Capacité restante : 0 unités");
  assert.deepEqual(ok.checks, ["remaining"]);
  assert.deepEqual(ok.errors, []);
});

test("two additive rates use their respective counts regardless of row order", () => {
  const script=source("server_probe.cjs");
  const check=new Function(script.slice(script.indexOf("function additivePrices("),
    script.indexOf("async function checkPrices("))+";return additivePrices;")();
  const brief="de 1 à 16 modules entiers (qty). facturer 7 euros par boîte plus 2 euros par module.";
  const rows=[{name:"A",qty:6},{name:"B",qty:3}];
  const lines=["B boîtes : 1","A boîtes : 2"];
  const amounts=[[1300],[2600]];
  const evidence=check(brief,rows,lines,amounts);
  assert.deepEqual(evidence.map(x=>[x.expected,x.actual]),[[26,26],[13,13]]);
  assert.equal(check(brief,rows,lines,[[1300],[3800]])[0].expected,26);
  assert.equal(check(brief+" remise spéciale",rows,lines,amounts),undefined);
  assert.equal(check(brief,rows,["B","A"],amounts),undefined);
  assert.equal(check(brief.replace("par module","par pièce"),rows,lines,amounts),undefined);
});

test("capacity is filled exactly only when input and capacity share a unit", () => {
  const script=source("server_probe.cjs");
  const plan=new Function(script.slice(script.indexOf("function exactFill("),
    script.indexOf("async function capacityChallenge("))+";return exactFill;")();
  const options={strictRange:true,min:1,max:24,capacity:true,limit:31,unit:"visiteurs",pricingBrief:"de 1 à 24 visiteurs entiers (qty)"};
  assert.deepEqual(plan(options),[16,15]);
  assert.equal(plan({...options,unit:"minutes"}),undefined);
  assert.equal(plan({...options,capacity:false}),undefined);
  assert.equal(plan({...options,min:18}),undefined);
  assert.equal(plan({...options,limit:240}),undefined);
});

test("labelled currency columns bind prices by name without confusing totals", async () => {
  const script=source("server_probe.cjs");
  const check=new Function("page","result","options",script.slice(script.indexOf("function additivePrices("),
    script.indexOf("function checkCapacitySnapshot("))+";return checkPrices;") ;
  const rows=[{name:"A",qty:1},{name:"B",qty:3}];
  for(const [label,total,ok] of [["Euros","18.00",true],["Minutes","18.00",false],["Euros","19.00",false]]){
    const row=(values,header=false)=>({cells:values.map(innerText=>({innerText})),querySelector:()=>header});
    const tables=[{rows:[row(["Nom",label],true),row(["B","12,00"]),row(["A","6.00"])]}];
    const page={getByRole:()=>({evaluateAll:async()=>["B 12,00","A 6.00"]}),
      locator:()=>({innerText:async()=>"Total minutes: 18 | Total euros: "+total,evaluateAll:(fn,names)=>fn(tables,names)})};
    const result={checks:[],errors:[]};
    await check(page,result,{rowPrices:true,pricingBrief:""})(rows);
    assert.equal(result.lineEvidence,ok);
    if(ok)assert.deepEqual(result.rowSamples.map(x=>x.cents),[600,1200]);
  }
});

test("derived units are visible for each entry of the generated collection", async () => {
  const script=source("server_probe.cjs");
  const check=new Function("page","result","options",script.slice(script.indexOf("function additivePrices("),
    script.indexOf("function checkCapacitySnapshot("))+";return checkPrices;");
  for(const [second,ok] of [["cases",false],["unités",true],["unitésXYZ",false]]){
    const lines=["A 3 unités 4 €","B 2 "+second+" 5 €"];
    const page={getByRole:()=>({evaluateAll:async()=>lines}),
      locator:()=>({innerText:async()=>[...lines,"Total 9 €"].join("\n"),evaluateAll:async()=>null})};
    const result={checks:[],errors:[]};
    await check(page,result,{rowPrices:true,collection:true,extra:"unités",pricingBrief:""})([{name:"A",qty:6},{name:"B",qty:4}]);
    assert.equal(result.checks.includes("rowMetric"),ok);
    assert.equal(result.errors.length,ok?0:1);
  }
});

test("collection distinguishes requested measures from duplicate labels and rates", () => {
  const script=source("../api_llm_loop/collection.mjs");
  const compute=new Function("rules","cfg",script.slice(script.indexOf("function compute("),
    script.indexOf("const list="))+";return compute;");
  const rows=compute(qty=>({price:qty*2,used:qty,details:{articles:qty,cartons:Math.ceil(qty/3)}}),
    {quantityUnit:"articles entiers",unit:"articles"});
  assert.deepEqual(rows(5),{price:10,used:5,details:{cartons:2}});
  const duration=compute(qty=>({price:9,used:qty+1,details:{"minutes totales":qty+1,"minutes par lot":qty}}),
    {quantityUnit:"lots",unit:"minutes"});
  assert.deepEqual(duration(2).details,{"minutes":3});
  assert.throws(()=>compute(()=>({price:NaN,used:0}),{})(3));
});

test("explicit workflow uses the brief and rejects changed branches or permissions", () => {
  const script=source("server_probe.cjs");
  const [parse,verify]=new Function(script.slice(script.indexOf("function explicitWorkflow("),
    script.indexOf("async function workflow("))+";return [explicitWorkflow,verifyExplicitWorkflow];")();
  for(const n of [1,2,3]){
    const plan=JSON.parse(readFileSync(new URL("../../../scripts/acceptance/workflow-"+n+".json",import.meta.url),"utf8"));
    const expected=parse(plan.brief);
    assert(expected);
    verify(expected,{...plan,edges:[...plan.edges].reverse()});
    const invalid=structuredClone(plan);
    invalid.edges[0][2]="autre";
    assert.throws(()=>verify(expected,invalid));
    assert.throws(()=>verify(expected,{...plan,edges:plan.edges.slice(1)}));
    assert.throws(()=>verify(expected,{...plan,max:plan.max+1}));
    assert.equal(parse(plan.brief.replace(" puis "," ensuite ")),null);
  }
  assert.equal(parse("Texte sans parcours structuré"),null);
});
