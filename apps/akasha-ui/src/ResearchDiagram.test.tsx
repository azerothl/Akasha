import { expect, test } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { CheckDiagram, CitedMedia, ResearchDiagram } from "./ResearchDiagram";
import { reportSections } from "./ResearchEvidence";
import type { ResearchReportMeta } from "./researchReportExport";

test("maps only real inline citations and escapes source names",()=>{
  const sources=["a","b","c"].map(k=>({url:"https://site.test/"+k,title:"<script>"+k}));
  const md="## A\n[S1](<https://site.test/a>)\n## B\n[S2](<https://site.test/b>) [S1](<https://site.test/a>)";
  const sections=reportSections(md,{sources} as ResearchReportMeta);
  const html=renderToStaticMarkup(<ResearchDiagram sections={sections} en={false}/>);
  expect(html.match(/<path /g)).toHaveLength(3);
  expect(html).not.toContain("site.test/c");
  expect(html).not.toContain("<script>");
});

test("supports direct media without preload and ignores insecure or unrelated links",()=>{
  const media=(url:string)=>renderToStaticMarkup(<CitedMedia source={{url,title:"exemple"}}/>);
  expect(media("https://site.test/clip.mp4")).toContain("<video");
  expect(media("https://site.test/clip.mp3?q=1")).toContain('preload="none"');
  for(const url of ["https://site.test/post","http://site.test/clip.wav","javascript:clip.wav","https://user:pass@site.test/clip.mp4"]) expect(media(url)).toBe("");
});

test("links each check to its section without inventing a result",()=>{
  const body="| Ouvrir | Est-ce visible ? | § 1 |\n| Fermer | Le focus revient-il ? | § 3 |";
  const html=renderToStaticMarkup(<CheckDiagram body={body} en={false}/>);
  expect(html).toContain("Revoir § 3");
  expect(html.match(/<li/g)).toHaveLength(2);
  expect(renderToStaticMarkup(<CheckDiagram body="| A | B |" en={false}/>)).toBe("");
});
