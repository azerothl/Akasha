import type { ResearchReportMeta } from "./researchReportExport";

export type Dossier = {
  compact: boolean;
  sources: { url: string; kind: string; score: number }[];
  facts: { source: number; excerpt: string }[];
  coverage: { question: string; subject: string; facts: number[]; status: string }[];
  conflicts: { left: number; right: number; detail: string }[];
  review: string[];
};

// For simple symbolic reactions only, distinguish a net production term
// from the evolution of the whole system. Keep the model's original phrasing
// in the existing review drawer if its claim contradicts its own equation.
function reactionBalance(sentence:string) {
  if (sentence.includes("](") || sentence.includes("$")) return;
  const match=sentence.match(/\b[Ll]a réaction\s+((?:\d{0,3}[A-Z]\s*\+\s*)*\d{0,3}[A-Z])\s*→\s*((?:\d{0,3}[A-Z]\s*\+\s*)*\d{0,3}[A-Z])\s+(?:tend(?:rait)? à |peut )?(?:épuiser|épuise|éliminer|élimine)\s+(?:rapidement |totalement )?([A-Z])\b/u);
  if (!match) return;
  const [,left,right,species]=match;
  const count=(side:string)=>side.split("+").reduce((n,term)=>{
    const token=term.trim();
    return n+(token.endsWith(species)?Number(token.slice(0,-1)||1):0);
  },0);
  const added=count(right)-count(left);
  if (added<=0) return;
  return "Dans la réaction "+left+" → "+right+", le bilan net pour "+species+" est positif (+"+added+"). Pour connaître l’évolution de sa concentration, il faut aussi tenir compte des autres termes de l’équation.";
}

// Keep unsupported diagnostic shortcuts out of the narrative. Readers can
// inspect the original wording. This is a conservative flag, not a truth score.
export function separateInferences(body: string, facts: Dossier["facts"]) {
  const cautions: string[] = [];
  const normalize = (text:string) => text.toLowerCase().replace(/’/g,"'").replace(/\s+/g," ").trim();
  let fenced = false;
  const lines = body.split("\n").map(line => {
    if (/^\s*(```|~~~)/.test(line)) fenced = !fenced;
    if (fenced || /^\s*(?:[#>|*-]|\d+[.)])/.test(line) || line.includes("`")) return line;
    const kept = line.split(/(?<=[.!?])\s+/u).map(sentence => {
      const correction=reactionBalance(sentence);
      if(correction)cautions.push(sentence);
      return correction??sentence;
    }).filter(sentence => {
      if (!/^(?:pour (?:vérifier|déterminer|identifier|déduire|conclure|confirmer)[^.!?]{1,140},\s*il suffit d|il suffit d[^.!?]{1,160}pour (?:vérifier|déterminer|identifier|déduire|conclure|confirmer)|(?:ceci|cela|cette observation|ce résultat) (?:prouve|démontre sans ambiguïté) que )/iu.test(sentence)) return true;
      if (sentence.includes("](") || facts.some(f=>normalize(f.excerpt).includes(normalize(sentence)))) return true;
      cautions.push(sentence);
      return false;
    });
    return kept.join(" ");
  });
  return {body:lines.join("\n"),cautions};
}

export function reportSections(markdown: string, meta?: ResearchReportMeta) {
  const seen = new Set<string>();
  let fenced = false;
  const parts = [""];
  for (const line of markdown.split("\n")) {
    if (/^\s*(```|~~~)/.test(line)) fenced = !fenced;
    if (!fenced && /^##\s+/.test(line)) parts.push("");
    parts[parts.length - 1] += line + "\n";
  }
  return parts.filter(p => p.trim()).map(body => {
    const title = body.match(/^##\s+(.+)/)?.[1];
    // Older reports sometimes introduce only the outline, already in the contents.
    const question = meta?.user_question?.match(/^[^?\n<>[\]#*]{12,210}\?/u)?.[0];
    if (question && title?.trim().toLowerCase() === "introduction") {
      // Historical simulation reports sometimes contain an unchecked lead
      // inferred from the outline alone. Never discard an attributed lead.
      if ((meta?.motion?.mode === "coupled" || meta?.motion?.mode === "flow") &&
          !/https?:|\[|^>/im.test(body) && /\d|validant|démontre/i.test(body)) {
        body = "## Introduction\n\n" + question + "\n";
      }
      body = body.replace(/^(Le lecteur s.interroge|La question centrale porte)[^\n[\]]*?\ble plan (?:suit une progression|détaille)[^\n[\]]+$/im,
        line => /https?:|\d/.test(line) ? line : question);
    }
    const section = title && !/^(?:\d+[.)]?\s*)?(introduction|plan|sommaire|conclusion|sources|références|bibliographie)\b/i.test(title);
    const links = Array.from(body.matchAll(/\]\(<?(https?:\/\/[^\s)>]+)>?\)/g), m => m[1]);
    const cited = meta?.sources.filter(s => links.includes(s.url)) ?? [];
    const image = section && seen.size < 4 ? cited.find(s => s.og_image && /^https:\/\//i.test(s.og_image) && !seen.has(s.og_image)) : undefined;
    if (image?.og_image) seen.add(image.og_image);
    return { ...separateInferences(body,meta?.dossier?.facts??[]), title: section ? title : undefined, image, cited };
  });
}

export function Illustration({ source }: { source: ResearchReportMeta["sources"][number] }) {
  // Always render an attributed source card. The remote artwork is optional
  // (some publishers expose expired or non-existent Open Graph links).
  const host = source.url.split("/")[2];
  return <figure className="research-illustration" style={{margin:"1em 0",breakInside:"avoid"}}>
    <a href={source.url} target="_blank" rel="noreferrer" style={{display:"block",maxWidth:550,borderRadius:12,overflow:"hidden",background:"#183752",color:"white",textDecoration:"none"}}>
      <img style={{display:"block",width:"100%",maxHeight:280,objectFit:"contain",background:"#f4f7fb"}} loading="lazy"
        referrerPolicy="no-referrer" src={source.og_image} alt="" onError={e=>{ e.currentTarget.style.display="none"; }}/>
      <div style={{display:"flex",gap:14,alignItems:"center",padding:16}}>
        <svg width="48" height="56" viewBox="0 0 48 56" aria-hidden="true" style={{flexShrink:0}}>
          <rect x="2" y="6" width="36" height="48" rx="5" fill="#76d4cb"/>
          <path d="M8 2H33L45 14V47H8Z" fill="#fff"/>
          <path d="M33 2V14H45M15 22H37M15 29H37M15 36H28" stroke="#1b6177" strokeWidth="2" fill="none"/>
        </svg>
        <div style={{overflowWrap:"anywhere"}}><small style={{color:"#a1eee0"}}>{host} ↗</small><br/>
          <strong>{source.title || source.url}</strong></div>
      </div>
    </a>
  </figure>;
}

export function Evidence({ data, en }: { data?: Dossier; en: boolean }) {
  if (!data?.coverage.length && !data?.facts.length) return null;
  const excerpt = (id: number) => {
    const f = data.facts[id];
    const s = f && data.sources[f.source];
    return s && /^https?:\/\//i.test(s.url) && <blockquote key={id} style={{ overflowWrap:"anywhere" }}>{f.excerpt}<br/>
      <a target="_blank" rel="noreferrer" href={s.url}>{s.url}</a> · {s.kind} · {en ? "rank" : "priorité"} {s.score}
    </blockquote>;
  };
  return <aside>
    {!!data.review.length && <><strong>{en ? "Review notes" : "Points à vérifier après relecture"}</strong>
      <ul>{data.review.map((note,i) => <li key={i}>{note}</li>)}</ul></>}
    {data.conflicts.map((c,i) => <details key={i}><summary>{en ? "Possible discrepancy" : "Divergence possible"} — {c.detail}</summary>
      {excerpt(c.left)}{excerpt(c.right)}</details>)}
    <details className="research-evidence"><summary>{en ? "Evidence by question" : "Justificatifs par question"} ({data.facts.length} {en ? "passages" : "extraits"})</summary>
      <p>{en ? "Pages matched by keywords. Check the original passages." : "Nombre de pages par question, estimé par mots-clés. Consultez les extraits pour vérifier leur pertinence."}</p>
      {data.coverage.map((cell,i) => {
        const count = new Set(cell.facts.map(id => data.facts[id].source)).size;
        return <details key={i}><summary>
          <meter min={0} max={Math.max(1,data.sources.length)} value={count} aria-label={cell.question}/> {count} · {cell.subject} {cell.question}
        </summary>{count ? cell.facts.map(excerpt) : (en ? "No matching passage" : "Aucun extrait correspondant")}</details>;
      })}
      <details><summary>{en ? "All passages" : "Tous les extraits"}</summary>{data.facts.map((_,i) => excerpt(i))}</details>
    </details>
  </aside>;
}
