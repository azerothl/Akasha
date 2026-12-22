import { expect, test } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { Evidence, reportSections, type Dossier } from "./ResearchEvidence";
import type { ResearchReportMeta } from "./researchReportExport";
import { passages } from "./panels/ResearchWatches";

const data: Dossier = {
  compact:true, sources:[{url:"https://site.test/a", score:83, kind:"primary"}],
  facts:[{source:0,excerpt:"<script>original</script>"},{source:0,excerpt:"second"}],
  conflicts:[],review:[],coverage:[{question:"Quel usage ?",subject:"Exemple",facts:[0,1],status:"single"}],
};

test("counts distinct pages, preserves attribution and escapes external content",()=>{
  const html = renderToStaticMarkup(<Evidence data={data} en={false}/>);
  expect(html).toContain('value="1"');
  expect(html).toContain('&lt;script&gt;original');
  expect(html).toContain('href="https://site.test/a"');
  expect(passages({finished_at:"", report_markdown:"",report_meta:{dossier:data}})).toContain("https://site.test/a — second");
});

test("only associates a source preview once with an explicitly cited section",()=>{
  const meta = {sources:[{url:data.sources[0].url, title:"Site", og_image:"https://site.test/p.png"}]} as ResearchReportMeta;
  const cite = "[S1](<https://site.test/a>)";
  const parts = reportSections(["## Introduction",cite,"## Méthode","~~~","## faux titre","~~~",cite,"## Usage",cite].join("\n"),meta);
  expect(parts.map(p=>p.title)).toEqual([undefined,"Méthode","Usage"]);
  expect(parts.map(p=>p.image)).toEqual([undefined,meta.sources[0],undefined]);
});

test("checks net stoichiometry without rewriting losses or reversible reactions",()=>{
  const text="La réaction A+3B→2A+3B tendrait à épuiser rapidement A avant que le flux ne puisse compenser."
  const [part]=reportSections(text)
  expect(part.cautions).toEqual([text])
  expect(part.body).toContain("positif (+1)")
  for(const s of ["La réaction A+B→2B épuise A.","La réaction A+B↔2B épuise B.","La réaction A+B→2B ne peut pas épuiser B."]){
    expect(reportSections(s)[0].body.trim()).toBe(s)
  }
})
