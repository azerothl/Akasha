import { useEffect, useState } from "react";
import { endpoint, type usePersonalAgents } from "../hooks/usePersonalAgents";

type Tool = { name: string; description: string; allowed: boolean; runnable: boolean; approval: boolean };

export function AgentToolPicker({ en, selected, change, fetcher }: {
  en: boolean; selected: string[]; change: (tools: string[]) => void;
  fetcher: ReturnType<typeof usePersonalAgents>["fetcher"];
}) {
  const [tools, setTools] = useState<Tool[]>();
  const [query, setQuery] = useState("");
  const [onlySelected, setOnlySelected] = useState(false);
  const [refresh, setRefresh] = useState(0);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    setFailed(false);
    fetcher(endpoint + "/tools").then(res => {
      if (!res.ok) throw Error();
      const items = JSON.parse(res.text).tools;
      if (!Array.isArray(items)) throw Error();
      if (active) setTools(items);
    }).catch(() => { if (active) setFailed(true); });
    return () => { active = false; };
  }, [fetcher, refresh]);

  const labels: Record<string, string> = {
    read_file: en ? "Read a file" : "Lire un fichier", search_files: en ? "Find files" : "Chercher des fichiers",
    grep_content: en ? "Search text" : "Chercher dans les textes", date_time: en ? "Date and time" : "Date et heure",
  };
  const names = new Set(tools?.map(t => t.name));
  const checked = new Set(selected);
  const missing = selected.filter(name => !names.has(name)).map(name => ({
    name, description: "", allowed: false, runnable: false, approval: false,
  }));
  const items = [...(tools ?? []), ...missing].filter(t =>
    (!onlySelected || checked.has(t.name)) &&
    [t.name, labels[t.name], t.description].join(" ").toLowerCase().includes(query.trim().toLowerCase()));
  const all = items.length > 0 && items.every(t => checked.has(t.name));
  function toggle(keys: string[], on: boolean) {
    const next = new Set(selected);
    for (const key of keys) { if (on) next.add(key); else next.delete(key); }
    change([...next]);
  }
  return <fieldset className="agent-tools">
    <legend>{en ? "Tools" : "Outils"} · {selected.length} / {names.size + missing.length}</legend>
    {failed && <small role="alert">{en ? "Catalogue unavailable" : "Catalogue indisponible"}</small>}
    <input type="search" value={query} onChange={e => setQuery(e.target.value)}
      onKeyDown={e => { if (e.key === "Enter") e.preventDefault(); }}
      placeholder={en ? "Search tools" : "Rechercher un outil"} aria-label={en ? "Search tools" : "Rechercher un outil"} />
    <div className="agent-tools-actions">
      <button type="button" className="btn-secondary" disabled={!items.length} onClick={() => toggle(items.map(t => t.name), !all)}>
        {all ? (en ? "Deselect all" : "Tout désélectionner") : (en ? "Select all" : "Tout sélectionner")}
        {query.trim() && " (" + items.length + ")"}
      </button>
      <button type="button" className="btn-secondary" aria-pressed={onlySelected} onClick={() => setOnlySelected(!onlySelected)}>
        {onlySelected ? (en ? "Show all" : "Tout afficher") : (en ? "Selected" : "Sélection")}
      </button>
      <button type="button" className="btn-secondary" onClick={() => setRefresh(n => n + 1)}>{en ? "Refresh" : "Actualiser"}</button>
    </div>
    <div className="agent-tools-list">
      {!tools && !failed && <small>…</small>}
      {tools && !items.length && <small>{en ? "No tools found" : "Aucun outil trouvé"}</small>}
      {items.map(t => <label key={t.name} title={t.description}>
        <input type="checkbox" checked={checked.has(t.name)} aria-label={labels[t.name] || t.name}
          onChange={e => toggle([t.name], e.target.checked)} />
        <span>{labels[t.name] || t.name}
          <small>{t.description.slice(0,120)}</small>
        </span>
        {!t.allowed ? <small>{en ? "Blocked" : "Bloqué"}</small> : !t.runnable ?
          <small>{en ? "Unavailable" : "Indisponible"}</small> : t.approval ?
          <small>{en ? "Approval" : "Approbation"}</small> : null}
      </label>)}
    </div>
    <small>{en ? "Global permissions still apply. Commands and connected services can access resources outside the agent folder." :
      "Les règles globales restent prioritaires. Les commandes et services connectés peuvent agir hors du dossier de l’agent."}</small>
  </fieldset>;
}
