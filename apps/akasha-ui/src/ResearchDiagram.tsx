import type { ResearchReportMeta } from "./researchReportExport";
import type { reportSections } from "./ResearchEvidence";

type Source = ResearchReportMeta["sources"][number];

function secure(url: string) {
  try {
    const u = new URL(url);
    return u.protocol === "https:" && !u.username && !u.password ? u : undefined;
  } catch { return undefined; }
}

export function CitedMedia({ source }: { source: Source }) {
  const url = secure(source.url);
  if (!url) return null;
  const audio = /\.(mp3|wav|ogg|m4a)$/i.test(url.pathname);
  const video = /\.(mp4|webm|ogv)$/i.test(url.pathname);
  if (!audio && !video) return null;
  const props = { src:url.href, controls:true, preload:"none", style:{maxWidth:"100%"} };
  return <figure>
    {audio ? <audio {...props}/> : <video {...props} playsInline/>}
    <figcaption><a href={url.href} target="_blank" rel="noreferrer">{source.title || url.hostname}</a></figcaption>
  </figure>;
}

function lines(label:string) {
  const words = label.replace(/[*_\x60]/g, "").split(/\s+/);
  const rows = [""];
  for (const word of words) {
    const i = rows.length - 1;
    if (rows[i] && rows[i].length + word.length > 29) rows.push(word);
    else rows[i] = (rows[i]+" "+word).trim();
  }
  return rows.slice(0,3).map((s,i)=>s.length>30 || (i===2 && rows.length>3) ? s.slice(0,28)+"…" : s);
}

// Edges reflect actual inline links, not model scores or inferred agreement.
export function ResearchDiagram({ sections, en }: { sections: ReturnType<typeof reportSections>; en:boolean }) {
  const rows = sections.filter(s=>s.title && s.cited.some(c=>secure(c.url)));
  const sources = [...new Map(rows.flatMap(r=>r.cited).filter(s=>secure(s.url)).map(s=>[s.url,s])).values()];
  if (rows.length<2 || !sources.length || sources.length>12 || rows.length>12) return null;
  const height = Math.max(rows.length,sources.length)*86;
  const center = (i:number,total:number) => (i+.5)*height/total;
  const label = en ? "Which pages support each section?" : "Sur quelles pages s’appuie chaque partie ?";
  const colors = ["#007970","#554cb2","#96521e","#1a629c","#913964"];
  return <figure className="research-source-map" style={{margin:"1.2em 0",breakInside:"avoid"}}>
    <figcaption><strong>{label}</strong></figcaption>
    <div style={{overflowX:"auto"}}>
      <svg viewBox={`0 0 760 ${height}`} role="group" aria-label={label} style={{width:"100%",minWidth:620,display:"block",fontFamily:"system-ui, sans-serif",background:"#f5f8fc",borderRadius:12}}>
        {rows.map((row,i)=>sources.map((s,j)=>{
          if (!row.cited.some(c=>c.url===s.url)) return null;
          const y=center(i,rows.length), z=center(j,sources.length);
          return <path key={i+"-"+j} d={`M300 ${y} C380 ${y} 380 ${z} 460 ${z}`} stroke={colors[j%5]} strokeWidth="2.5" fill="none" opacity=".8"><title>{`${row.title} → ${s.title || s.url}`}</title></path>;
        }))}
        {rows.map((row,i)=>{
          const y=center(i,rows.length), text=lines(row.title!);
          return <g key={i}>
            <rect x="12" y={y-34} width="288" height="68" rx="9" fill="#162f47"/>
            {text.map((line,k)=><text key={k} x="25" y={y+5+(k-(text.length-1)/2)*17} fontSize="14" fill="white">{line}</text>)}
          </g>;
        })}
        {sources.map((s,j)=>{
          const u=secure(s.url)!;
          const y=center(j,sources.length), color=colors[j%5];
          const text=lines(s.title && !s.title.startsWith("http") ? s.title : u.pathname.split("/").filter(Boolean).slice(-3).join(" / ") || u.hostname);
          return <a key={s.url} href={s.url} target="_blank" rel="noreferrer" aria-label={s.title || s.url}>
            <title>{s.url}</title>
            <rect x="460" y={y-36} width="288" height="72" rx="9" fill="white" stroke={color} strokeWidth="2"/>
            <text x="474" y={y-17} fontSize="12" fontWeight="bold" fill={color}>{u.hostname.slice(0,34)}</text>
            {text.map((line,k)=><text key={k} x="474" y={y+1+k*15} fontSize="13" fill="#162f47">{line}</text>)}
          </a>;
        })}
      </svg>
    </div>
    <small>{en ? "Each line denotes a citation. Open a page on the right." : "Chaque trait indique une citation. Sélectionnez une page à droite pour la consulter."}</small>
  </figure>;
}


// A second view of the proposed checks, never a claim about observed results.
export function CheckDiagram({ body, en }: { body: string; en: boolean }) {
  const checks = body.split("\n").flatMap(line => {
    const row = line.match(/^\|\s*([^|]+)\|\s*([^|]+)\|\s*§\s*(\d+)\s*\|\s*$/);
    return row ? [{action:row[1].trim(), check:row[2].trim(), section:row[3]}] : [];
  });
  if (checks.length < 2 || checks.length > 8) return null;
  return <details className="research-check-diagram" style={{marginBlock:16}}>
    <summary style={{cursor:"pointer"}}>{en ? "View the verification flow" : "Voir le schéma détaillé des vérifications"}</summary>
    <ol style={{listStyle:"none", padding:0}}>
      {checks.map(({action,check,section},i)=><li key={i} style={{breakInside:"avoid"}}>
        <div style={{display:"flex",alignItems:"center",flexWrap:"wrap",gap:10}}>
          <div style={{flex:"1 1 175px",padding:14,background:"#153851",color:"white",borderRadius:10}}>
            <strong>{en ? "Check" : "Contrôle"} {i+1} · § {section}</strong><br/>{action}
          </div>
          <svg aria-hidden="true" width="32" height="24" viewBox="0 0 32 24">
            <path d="M1 12H30M22 4L30 12L22 20" fill="none" stroke="currentColor" strokeWidth="2"/>
          </svg>
          <div style={{flex:"2 1 215px",border:"1px solid currentColor",padding:14,borderRadius:10}}>
            {check}
            <div style={{display:"flex",gap:8,flexWrap:"wrap",marginTop:10,fontSize:13}}>
              <span style={{color:"#105641",background:"#dbf4eb",padding:"4px 8px",borderRadius:6}}>
                {en ? "As expected" : "Conforme"} → {i+1 === checks.length ? (en?"Finish":"Bilan") : (en?"Check ":"Contrôle ")+(i+2)}
              </span>
              <span style={{color:"#77380a",background:"#ffedce",padding:"4px 8px",borderRadius:6}}>
                {en?"Discrepancy":"Écart"} ↩ {en?"Review":"Revoir"} § {section}
              </span>
            </div>
          </div>
        </div>
        {i+1 < checks.length && <div aria-hidden="true" style={{paddingLeft:"15%",fontSize:24}}>↓</div>}
      </li>)}
    </ol>
  </details>;
}
