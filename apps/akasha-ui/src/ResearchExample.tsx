import type { reportSections } from "./ResearchEvidence";

type Sections = ReturnType<typeof reportSections>;

// Original illustrations of worked examples. They describe the scenario,
// never measured performance or a screenshot of either product.
function Desk(){
  return <svg viewBox="0 0 720 254" role="img" aria-label="Dans cette situation fictive, une note de réunion contient un livrable et une échéance. On en extrait une tâche à relire avant de la planifier.">
    <g fontSize="15" fill="#16304b">
      <path d="M206 116H271l-9-8m9 8-9 8M449 116H510l-9-8m9 8-9 8" stroke="#51677f" strokeWidth="2" fill="none"/>
      <rect x="26" y="24" width="157" height="164" rx="8" fill="#b9d1e4" transform="rotate(-7 104 106)"/>
      <path d="M38 17H162L193 48V186H38Z" fill="white" stroke="#8ba6ba"/>
      <path d="M162 17V48H193" stroke="#8ba6ba" fill="#e1edf6"/>
      <text x="54" y="62" fontWeight="bold">Compte rendu</text>
      <rect x="50" y="79" width="129" height="46" rx="5" fill="#fff0bc"/>
      <text x="56" y="98">Envoyer le devis</text>
      <text x="56" y="117">avant vendredi.</text>
      <path d="M54 144H165M54 159H144" stroke="#bdd0dd" strokeWidth="4"/>
      <rect x="280" y="36" width="160" height="140" rx="15" fill="#143a53"/>
      <text x="295" y="63" fontSize="12" fill="#a5efde">ACTION</text>
      <text x="295" y="85" fill="white" fontWeight="bold">Envoyer le devis</text>
      <path d="M295 102H423" stroke="#618199"/>
      <text x="295" y="126" fontSize="12" fill="#a5efde">ÉCHÉANCE</text>
      <text x="295" y="149" fill="white">Avant vendredi</text>
      <rect x="521" y="31" width="182" height="150" rx="10" stroke="#8ba6ba" fill="white"/>
      <path d="M521 66V41Q521 31 531 31H693Q703 31 703 41V66" fill="#087568"/>
      <text x="537" y="54" fill="white" fontWeight="bold">Agenda</text>
      <text x="538" y="96" fontSize="14">Jeudi • 14 h</text>
      <rect x="534" y="108" width="155" height="53" rx="6" fill="#d8f4eb"/>
      <rect x="545" y="126" width="14" height="14" rx="3" stroke="#087568" fill="white"/>
      <text x="566" y="139" fontSize="14">Envoyer le devis</text>
      <g textAnchor="middle" fontWeight="bold">
        <text x="113" y="226">Note d’origine</text>
        <text x="360" y="226">Éléments extraits</text>
        <text x="610" y="226">Créneau proposé</text>
      </g>
    </g>
  </svg>;
}

function Branch({wal}:{wal:boolean}){
  const paths=wal
    ? [["Oui","Journal WAL","Dernière version de la page","visible pour ce lecteur"],["Non","Base principale","Lire la page dans","le fichier de données"]]
    : [["Erreur","Retour au champ","Expliquer le problème","et suggérer une correction"],["Succès","Confirmation","Indiquer que la demande","a bien été reçue"]];
  return <svg viewBox="0 0 720 248" role="img" aria-label={wal?"Lecture d’une page depuis le journal si une version visible y existe, sinon depuis la base principale.":"Si la saisie est invalide, expliquer et guider la correction. Sinon, confirmer le succès."}>
    <rect x="76" y="11" width="568" height="52" rx="12" fill="#16304b"/>
    <text x="360" y="43" fill="white" fontWeight="bold" textAnchor="middle" fontSize="16">{wal?"Le journal contient-il cette page avant la borne du lecteur ?":"Quel est le résultat de la soumission du formulaire ?"}</text>
    {paths.map(([edge,title,first,last],i)=><g key={edge} transform={`translate(${i?532:188} 0)`} textAnchor="middle" fontSize="15">
      <path d={`M${i?-172:172} 63V86H0V129l-6-7m6 7 6-7`} stroke="#466481" strokeWidth="2" fill="none"/>
      <text x="12" y="113" textAnchor="start" fill="#16304b">{edge}</text>
      <rect x="-155" y="135" width="310" height="102" rx="12" fill={i?"#d8f4eb":"#e1e6fa"}/>
      <text y="165" fontWeight="bold" fill={i?"#086358":"#403684"}>{title}</text>
      <text y="192" fill="#16304b">{first}</text><text y="214" fill="#16304b">{last}</text>
    </g>)}
  </svg>;
}

export function ResearchExample({sections,topic,en}:{sections:Sections;topic:string;en:boolean}){
  if(en) return null;
  const pages=sections.flatMap(s=>s.cited);
  const wal=pages.find(s=>/^https:\/\/(www\.)?sqlite\.org\/wal\.html(?:$|[#?])/i.test(s.url));
  const form=pages.find(s=>/^https:\/\/www\.w3\.org\/WAI\/tutorials\/forms\/notifications\//i.test(s.url));
  const desk=/documents?/i.test(topic) && /tâches?/i.test(topic) && /organi|automati/i.test(topic);
  if(!desk && !wal && !form)return null;
  return <figure className="rr-topic rr-example">
    <figcaption>{desk?"De la note à la tâche planifiée":wal?"Où le lecteur trouve-t-il une page ?":"Une soumission, deux réponses possibles"}</figcaption>
    <div className="rr-canvas">{desk?<Desk/>:<Branch wal={!!wal}/>}</div>
    <p>{desk?"Exemple fictif. La note donne une date limite. Le créneau du jeudi est une proposition à confirmer, car la note ne précise pas d’heure.":wal?
      <>La borne est la dernière validation visible au début de la transaction de lecture. <a href={wal.url}>SQLite · lectures concurrentes</a></>:
      <>Une erreur doit aider à reprendre la saisie. En cas de succès, une confirmation explicite évite l’incertitude. <a href={form?.url}>W3C · notifications</a></>}</p>
  </figure>;
}
