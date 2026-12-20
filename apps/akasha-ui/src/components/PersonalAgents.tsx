import { AgentToolPicker } from "./AgentToolPicker";
import { useCallback, useEffect, useRef, useState } from "react";
import type { ChatThreadEntry } from "../App";
import "./personalAgents.css";

import { owner, uuid, endpoint, type Profile, type usePersonalAgents } from "../hooks/usePersonalAgents";

export function PersonalAgents({ agents, en, threads, active, start, select }: {
  agents: ReturnType<typeof usePersonalAgents>; en: boolean; threads: readonly ChatThreadEntry[];
  active?: string | null; start: (id: string) => void; select: (sid: string) => void;
}) {
  const [draft, setDraft] = useState<Profile>();
  const [error, setError] = useState(false);
  const [busy, setBusy] = useState(false);
  const [accounts, setAccounts] = useState<Record<string,string>>({});
  const dialog = useRef<HTMLDialogElement>(null);
  const provider = draft?.chat.provider;
  const invalidModel = draft && !/^[a-zA-Z0-9._:/][a-zA-Z0-9._:/-]{0,127}$/.test(draft.chat.model);
  const editing = agents.profiles.some(p => p.id === draft?.id);
  function open(p?: Profile) {
    setError(false);
    setDraft(p ?? { id: uuid(), name: "", system_prompt: "", chat: { provider: "default", model: "default", tools: [], archived: false } });
  }
  useEffect(() => { if (draft && !dialog.current?.open) dialog.current?.showModal(); }, [draft]);
  const { fetcher } = agents;
  const check = useCallback(async () => {
    setAccounts({});
    try {
      const res = await fetcher(endpoint + "/accounts");
      if (!res.ok) throw Error();
      setAccounts(JSON.parse(res.text));
    } catch { setAccounts({ codex: "unknown", "claude-code": "unknown" }); }
  }, [fetcher]);
  useEffect(() => { if (provider && provider !== "default") void check(); }, [provider, check]);
  async function submit(profile: Profile) {
    setBusy(true);
    setError(false);
    try {
      await agents.save(profile);
      setDraft(undefined);
      if (!editing) start(profile.id);
    } catch { setError(true); }
    finally { setBusy(false); }
  }
  const status = provider && accounts[provider];
  return <section className="fusion-threads personal-agents" aria-label="Agents">
    <button className="fusion-thread" onClick={() => open()}>＋ {en ? "Create an agent" : "Créer un agent"}</button>
    {agents.failed && <small role="alert">{en ? "Profiles unavailable" : "Profils indisponibles"}</small>}
    {agents.profiles.map(p => {
      const group = threads.filter(t => owner(t.id) === p.id);
      return <details key={p.id} open={owner(active) === p.id}>
        <summary><span>{p.name}{p.chat.archived && (en ? " (archived)" : " (archivé)")}</span><small>{group.length}</small></summary>
        <div className="fusion-folder-threads">
          {!p.chat.archived && <button className="fusion-thread" onClick={() => start(p.id)}>＋ {en ? "New chat" : "Nouvelle discussion"}</button>}
          <button className="fusion-thread" onClick={() => open(p)}>{en ? "Edit agent" : "Modifier l’agent"}</button>
          {group.map(t => <button className="fusion-thread" key={t.id} onClick={() => select(t.id)} aria-current={active === t.id ? "page" : undefined}>
            <span>{t.title || (en ? "New chat" : "Nouvelle discussion")}</span>
          </button>)}
        </div>
      </details>;
    })}
    {draft && <dialog ref={dialog} className="agent-editor" aria-labelledby="agent-title" onCancel={() => setDraft(undefined)}>
      <form onSubmit={e => { e.preventDefault(); void submit(draft); }}>
        <h2 id="agent-title">{editing ? (en ? "Edit agent" : "Modifier l’agent") : (en ? "Create an agent" : "Créer un agent")}</h2>
        <label>{en ? "Name" : "Nom"}<input autoFocus required maxLength={64} value={draft.name} onChange={e => setDraft({...draft, name:e.target.value})} /></label>
        <label>{en ? "Role and instructions" : "Rôle et consignes"}<textarea rows={4} maxLength={4000} value={draft.system_prompt}
          placeholder={en ? "Review my drafts and explain your edits." : "Relis mes textes et explique tes corrections."}
          onChange={e => setDraft({...draft, system_prompt:e.target.value})} /></label>
        <label>{en ? "Model provider" : "Fournisseur du modèle"}<select value={provider} onChange={e => setDraft({...draft, chat:{...draft.chat,provider:e.target.value,model:"default"}})}>
          <option value="default">Akasha · {en ? "default routing" : "routage par défaut"}</option>
          <option value="codex">Codex · ChatGPT</option><option value="claude-code">Claude Code</option>
        </select></label>
        {provider !== "default" && <>
          <label>{en ? "Model (default uses the CLI choice)" : "Modèle (default reprend le choix du CLI)"}<input required aria-invalid={invalidModel} maxLength={128} value={draft.chat.model} onChange={e => setDraft({...draft,chat:{...draft.chat,model:e.target.value}})} /></label>
          {invalidModel && <small role="alert">{en ? "Invalid model name" : "Nom de modèle invalide"}</small>}
          <small role="status">{status === "connected" ? (en ? "CLI connected" : "CLI connecté") : !status ? "…" :
            (en ? "Check installation and sign in with " : "Vérifiez l’installation et connectez-vous avec ")}{status && status !== "connected" && <code>{provider === "codex" ? "codex login" : "claude auth login"}</code>}
            {" "}<button type="button" className="btn-secondary" onClick={check}>{en ? "Check" : "Vérifier"}</button></small>
          <small>{en ? "Text only. Allow this remote service in the composer for each request." : "Texte uniquement. Autorisez ce service distant sous le champ de saisie pour chaque demande."}</small>
        </>}
        <AgentToolPicker fetcher={fetcher} en={en} selected={draft.chat.tools}
          change={tools => setDraft({...draft, chat:{...draft.chat,tools}})} />
        <small>{en ? "Subject to Akasha policy. Personal folder in the data directory" : "Selon les permissions d’Akasha. Dossier dédié dans les données de l’application"} <code>agent_files/{draft.id}</code></small>
        {editing && <label><input type="checkbox" checked={draft.chat.archived} onChange={e=>setDraft({...draft,chat:{...draft.chat,archived:e.target.checked}})} />{en?"Archive and keep chats":"Archiver et conserver les discussions"}</label>}
        {error && <p role="alert">{en ? "Could not save this agent." : "Impossible d’enregistrer cet agent."}</p>}
        <footer><button type="button" className="btn-secondary" onClick={()=>setDraft(undefined)}>{en ? "Cancel" : "Annuler"}</button>
          <button className="btn-primary" disabled={busy || !draft.name.trim() || invalidModel}>{editing ? (en ? "Save" : "Enregistrer") : (en ? "Create and chat" : "Créer et discuter")}</button></footer>
      </form>
    </dialog>}
  </section>;
}
