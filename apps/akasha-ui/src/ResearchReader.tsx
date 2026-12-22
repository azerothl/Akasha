import {articlePhotos,ArticleHeader,Photo,Snapshots,fieldIllustration} from "./ResearchArticle";
import {activateFields,solveFields,FieldLab,requestedFields} from "./ResearchFields";
import {activateSpatial,solveSpatial} from "./ResearchSpatial";
import {MotionFigure,activateMotion,solveMotion} from "./ResearchMotion";
import {Experiment,activateExperiments} from "./ResearchSimulation";
import {nearbyExcerpt} from "./ResearchLocal";
import {ConceptExplorer} from "./ResearchConcepts";
import {ResearchMechanism,LocalScale} from "./ResearchMechanism";
import { RelationFigure } from "./ResearchSubject";
import { useEffect, useRef, type ReactNode } from "react";
import { CheckDiagram, CitedMedia, ResearchDiagram } from "./ResearchDiagram";
import { Illustration, reportSections } from "./ResearchEvidence";
import { SubjectFigure, subjectPoints } from "./ResearchSubject";
import type { ResearchReportMeta } from "./researchReportExport";
import { readerCss } from "./researchReaderStyles";

type Sections = ReturnType<typeof reportSections>;

// Identical scrolling behaviour in the workspace and in a standalone report.
// Export this self-contained function without including any model-generated script.
export function followArticle(root:HTMLElement) {
  const links=Array.from(root.querySelectorAll<HTMLAnchorElement>(".rr-index div a"));
  const mobile=root.querySelector(".rr-narrow");
  const collapse=()=>{ mobile?.removeAttribute("open"); };
  const nav=mobile?.querySelectorAll("a");
  nav?.forEach(a=>a.addEventListener("click",collapse));
  const parts=Array.from(root.querySelectorAll<HTMLElement>(".rr-part[id]"));
  const pane = root.closest(".research-content");
  const update=()=>{
    const bounds=pane && pane.scrollHeight>pane.clientHeight ? pane.getBoundingClientRect() : undefined;
    const top=bounds?.top??0;
    const height=bounds?.height||innerHeight;
    const active=parts.filter(el=>el.getBoundingClientRect().top<=top+Math.max(95,height*.25)).length-1;
    links.forEach((a,i)=>{
      if(i===Math.max(0,active)) a.setAttribute("aria-current","location");
      else a.removeAttribute("aria-current");
    });
    const box=root.getBoundingClientRect();
    const progress=Math.max(0,Math.min(1,(top-box.top)/Math.max(1,box.height-height)));
    root.style.setProperty("--read",String(progress));
  };
  update();
  window.addEventListener("scroll",update,true);
  window.addEventListener("resize",update);
  return ()=>{nav?.forEach(a=>a.removeEventListener("click",collapse));window.removeEventListener("scroll",update,true);window.removeEventListener("resize",update);};
}

export function ResearchReader({topic,sections,meta,en,render,explore}:{
  sections:Sections; topic:string; meta?:ResearchReportMeta; en:boolean;
  render:(body:string,i:number)=>ReactNode;
  explore?:(s:Sections[number])=>void;
}) {
  const root=useRef<HTMLDivElement>(null);
  useEffect(()=>{ if(root.current) return followArticle(root.current); },[sections]);
  useEffect(()=>{ if(root.current) return activateExperiments(root.current); },[sections,meta]);
  useEffect(()=>{ if(root.current){const stop=activateMotion(root.current,solveMotion);const stop3=activateSpatial(root.current,solveSpatial);const stop4=activateFields(root.current,solveFields);return ()=>{stop();stop3();stop4()}} },[sections,meta]);
  const specified=!meta?.motion?requestedFields(meta?.user_question||topic,en):undefined;
  const parts=sections.map((s,i)=>({...s,i,label:s.body.match(/^##\s+(.+)/)?.[1]?.replace(/[*_]/g,"")}))
    .filter(s=>!/^plan$|^sommaire$/i.test(s.label??"") || sections.length<4 || !/^##[^\n]*\n(?:\s*\d+[.)] [^\n]*\n)+\s*$/i.test(s.body));
  const figureAt=parts.filter(p=>p.title)[1]?.i??parts.find(p=>p.title)?.i;
  const chapters=parts.filter(p=>p.title && p.cited.length);
  const exampleAt=chapters.length?chapters[Math.floor(chapters.length/2)].i:undefined;
  const points=subjectPoints(sections,meta);
  const pictures=sections.flatMap(s=>s.image?[s.image]:[]);
  const {hero,photos}=articlePhotos(parts,meta?.sources??[],!!fieldIllustration(meta));
  return <div className="rr-reader" ref={root}>
    {explore && <style>{readerCss}</style>}
    <div className="rr-progress" aria-hidden="true"/>
    <ArticleHeader topic={topic} meta={meta} photo={hero} en={en} inlineTitle={!!explore}/>
    <div className="rr-layout">
      <nav className="rr-index" aria-label={en?"Contents":"Sommaire"}>
        <strong>{en?"In this report":"Dans ce rapport"}</strong>
        <details className="rr-narrow"><summary>{en?"Browse sections":"Parcourir les sections"}</summary>
          {parts.map(s=>s.label && <a key={s.i} href={"#part-"+s.i} onClick={explore ? event=>{event.preventDefault();root.current?.querySelector("#part-"+s.i)?.scrollIntoView();} : undefined}>{s.label}</a>)}
        </details>
        <div>{parts.map(s=>s.label && <a key={s.i} href={"#part-"+s.i} onClick={explore ? event=>{event.preventDefault();root.current?.querySelector("#part-"+s.i)?.scrollIntoView();} : undefined}>{s.label}</a>)}</div>
      </nav>
      <article className="rr-story">
        {parts.map(s=><section className="rr-part" key={s.i} id={s.label?"part-"+s.i:undefined}>
          {s.i===figureAt && (meta?.edges && meta.edges.length>=1?<ResearchMechanism links={meta.edges} en={en}/>:<SubjectFigure sections={sections} en={en} meta={meta}/>)}
          {s.i===figureAt && meta?.edges?.length===0 && <p className="rr-extra">{en?"No relationship passed the evidence check. The map shows shared terms only.":"Aucune relation n’a passé le contrôle des extraits. La carte indique seulement les termes communs."}</p>}
          {render(s.body,s.i)}
          {photos.has(s.i)&&<Photo source={photos.get(s.i)!}/>}
          {s.i===exampleAt&&<Snapshots meta={meta} en={en}/>}
          {s.i===(chapters[0]?.i??figureAt??parts[0]?.i)&&(meta?.motion?<MotionFigure meta={meta} en={en}/>:specified?<FieldLab model={specified} en={en}/>:<Experiment meta={meta} en={en}/>)}
          {!!s.cautions?.length && <details className="rr-glossary">
            <summary>{en?"Inference to verify":"Déduction à vérifier"} ({s.cautions.length})</summary>
            <p>{en?"No verbatim match in the collected excerpts. Check the original sources before relying on this inference.":"Cette formulation ne figure pas telle quelle dans les extraits recueillis. Consultez les sources avant de retenir cette déduction."}</p>
            {s.cautions.map((claim,i)=><blockquote key={i}>{claim}</blockquote>)}
          </details>}
          {meta?.localMatches?.filter(m=>m.section===s.i).map((m,i)=><aside key={i} className="rr-glossary">
            <strong>{en?"Local excerpt":"Extrait local"} · {m.name||(en?"Note":"Note personnelle")} · {en?"line":"ligne"} {m.paragraph}</strong>
            <p>{m.text}</p><LocalScale text={m.text} en={en}/>
            {m.analysis&&<div className="rr-analysis"><strong>{m.analysis.kind==="excerpt"?(en?"Related original passage":"Passage original pertinent"):m.analysis.evidence?(en?"Documented context":"Ce que la source établit"):(en?"Model interpretation to check":"Hypothèse du modèle à vérifier")}</strong>
              <p><small>{en?"The cited page provides context. It cannot establish the cause of your observation.":"La source citée apporte du contexte. Elle ne suffit pas à établir la cause de votre observation."}</small></p>
              {m.analysis.kind==="fact"&&/\d/.test(m.analysis.interpretation)&&/\b(?:roughly|about|approximately|around|environ|approximativement|typically|généralement)\b/iu.test(m.analysis.evidence??"")&&<p><b>{en?"The original gives approximate values.":"La source donne des ordres de grandeur."}</b></p>}
              <p>{m.analysis.kind==="fact"?m.analysis.interpretation.replace(/(\d)\s*degr[ée]s?\s*([CF])\b/gu,"$1 °$2"):m.analysis.interpretation} <a href={m.analysis.url} target="_blank" rel="noreferrer">{en?"Web evidence":"Source Web"} ↗</a></p>
              {m.analysis.kind!=="excerpt"&&m.analysis.evidence&&<details><summary>{en?"Original excerpt":"Extrait à l’appui"}</summary><blockquote>{m.analysis.evidence}</blockquote></details>}
              <p><b>{en?"Limitations":"Limites"} · </b>{m.analysis.limit}</p></div>}
            {m.unavailable&&<RelatedPassage text={m.text} meta={meta} en={en}/>}</aside>)}
          {s.i===exampleAt && meta?.edges && <ConceptExplorer links={meta.edges} en={en}/>}
          {s.i===exampleAt && (meta?.edges && meta.edges.length>=1?<SubjectFigure sections={sections} en={en} meta={meta}/> :meta?.edges?null:<RelationFigure points={points} en={en}/>)}
          <CheckDiagram body={s.body} en={en}/>
          {s.cited.filter(c=>sections.findIndex(part=>part.cited.includes(c))===s.i).map(source=><CitedMedia key={source.url} source={source}/>)}
          {s.title && explore && <button className="rr-explore" type="button" onClick={()=>explore(s)}>{en?"Explore this section":"Approfondir cette partie"}</button>}
        </section>)}
        {points.length>=2 && !!meta?.visual_points?.length && <aside className="rr-glossary">
          <strong>{en?"Key concepts":"Notions à retenir"}</strong>
          {points.map((p,i)=><details key={i}><summary>{p.label}</summary>
            <p>{p.sentence} <a href={p.url} target="_blank" rel="noreferrer">{en?"Source":"Voir la source"} ↗</a></p>
          </details>)}
        </aside>}
        {meta?.localMatches?.filter(m=>m.section<0).map((m,i)=><p key={i}>{m.name||(en?"Note":"Note personnelle")} · {en?"No relevant passage":"Aucun passage pertinent détecté"}</p>)}
        {pictures.length>0 && <details className="rr-extra"><summary>{en?"Page previews":"Aperçus des pages citées"}</summary>
          {pictures.map(source=><Illustration key={source.url} source={source}/>)}
        </details>}
        {parts.some(p=>p.title && p.cited.length) && <details className="rr-extra"><summary>{en?"Citation map":"Carte des citations"}</summary>
          <ResearchDiagram sections={sections} en={en}/>
        </details>}
      </article>
    </div>
  </div>;
}

function RelatedPassage({text,meta,en}:{text:string;meta?:ResearchReportMeta;en:boolean}) {
  const match=nearbyExcerpt(text,meta?.dossier);
  return <div className="rr-related">
    <strong>{en?"No verified interpretation available.":"Aucune interprétation vérifiée disponible."}</strong>
    {match&&<>
      <p>{en?"This excerpt shares terms with your note. It does not explain your particular observation.":"Ce passage reprend des termes de votre note. Le rapprochement ne permet pas de conclure sur votre cas."}</p>
      <blockquote>{match.excerpt}</blockquote>
      <a target="_blank" rel="noreferrer" href={match.url}>{en?"Read the original":"Lire l’original"} ↗</a>
    </>}
  </div>;
}
