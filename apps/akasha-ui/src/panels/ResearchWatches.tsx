import { useState, useEffect } from "react";
import type { Dossier } from "../ResearchEvidence";

type Watch = { id: string; topic: string; days: number; due: number; active?: string; error?: string };
type Snapshot = { report_meta?: { dossier?: Dossier }; report_markdown: string; finished_at: string };
type Pair = { latest: Snapshot; previous?: Snapshot };
const path = "/api/research/deep/watches";
export function passages(s?: Snapshot) {
  const d = s?.report_meta?.dossier;
  return new Set(d?.facts.map(f => d.sources[f.source].url + " — " + f.excerpt));
}

export function ResearchWatches({ request, en, runId }: {
  request: (path: string, init?: RequestInit) => Promise<{ ok: boolean; text: string }>;
  en: boolean; runId?: string;
}) {
  const [open, toggle] = useState(false);
  const [rows, setRows] = useState<Watch[]>([]);
  const [pair, setPair] = useState<Pair>();
  const [failed, fail] = useState(false);
  const [busy, setBusy] = useState(false);
  const [version, bump] = useState(0);
  useEffect(() => {
    if (!open) return;
    let live = true;
    const refresh = async () => {
      try {
        const r = await request(path);
        const list = JSON.parse(r.text);
        if (!r.ok || !Array.isArray(list)) throw Error();
        if (live) setRows(list);
      } catch { if (live) fail(true); }
    };
    void refresh();
    const timer = setInterval(refresh,15000);
    return () => { live = false; clearInterval(timer); };
  },[open,request,version]);

  async function action(suffix: string, days?: number, read = false) {
    fail(false);
    setBusy(true);
    setPair(undefined);
    try {
      const r = await request(path + suffix, read ? undefined : {
        method:"POST", headers:{"Content-Type":"application/json"},
        body: JSON.stringify(days ? {run_id:runId, days, allow_recurring_web:true} : {}),
      });
      if (!r.ok) throw Error();
      if (read) setPair(JSON.parse(r.text));
      bump(v => v + 1);
    } catch { fail(true); } finally { setBusy(false); }
  }
  const before = passages(pair?.previous), after = passages(pair?.latest);
  return <details onToggle={e => toggle(e.currentTarget.open)} className="research-watches">
    <summary>{en ? "Scheduled research" : "Veille récurrente"}</summary>
    {runId && <><p>{en ? "Scheduling allows Web access to all sources for this topic on each run while the daemon is running." :
      "En activant la veille, vous autorisez toutes les sources Web pour ce sujet à chaque passage. Le démon doit être démarré. Les deux derniers rapports sont conservés localement."}</p>
      {[1,7].map(days => <button type="button" disabled={busy} key={days} onClick={() => void action("",days)}>
        {days === 1 ? (en ? "Enable daily" : "Activer chaque jour") : (en ? "Enable weekly" : "Activer chaque semaine")}
      </button>)}</>}
    {failed && <p role="alert">{en ? "Watch unavailable. Check the daemon and run." : "Veille indisponible. Vérifiez le démon et la disponibilité de la recherche."}</p>}
    {rows.map(w => <article key={w.id}><p style={{overflowWrap:"anywhere"}}>{w.topic} · {w.days} j · {w.active ? (en ? "Running" : "En cours") : new Date(w.due*1000).toLocaleString(en?"en-GB":"fr-FR")} {w.error}</p>
      <button type="button" disabled={busy} onClick={() => void action("/"+w.id,undefined,true)}>{en?"Compare":"Comparer les relevés"}</button>
      <button type="button" disabled={busy || !!w.active} onClick={() => void action("/"+w.id+"/refresh")}>{en?"Refresh":"Actualiser la veille"}</button>
      <button type="button" disabled={busy} onClick={() => void action("/"+w.id+"/stop")}>{en?"Stop and delete":"Arrêter et supprimer"}</button>
    </article>)}
    {pair && <div style={{overflowWrap:"anywhere"}}>
      {pair.previous && <><p>{en?"Passage selection may vary without a change to the page.":"La sélection des extraits peut varier même si la page reste identique."}</p>
        {[...after].filter(x=>!before.has(x)).map(x=><p key={x}>+ {x}</p>)}
        {[...before].filter(x=>!after.has(x)).map(x=><p key={x}>− {x}</p>)}</>}
      {[pair.latest,pair.previous].map(s=>s && <details key={s.finished_at}><summary>{s.finished_at}</summary>
        <div style={{whiteSpace:"pre-wrap"}}>{s.report_markdown}</div></details>)}
    </div>}
  </details>;
}
