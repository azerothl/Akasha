import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { createNote, type NoteMeta } from "../notesApi";
import type { FusionDraft } from "./useFusionStudio";

export function FusionDialog({ title, children, onCancel, busy, closeLabel }: {
  title: string; children: ReactNode; onCancel: () => void; busy?: boolean; closeLabel?: string;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);
  return (
    <dialog ref={ref} className="fusion-dialog" aria-labelledby={titleId}
      onCancel={event => { event.preventDefault(); if (!busy) onCancel(); }}>
      <h2 id={titleId}>{title}</h2>
      {closeLabel && (
        <button type="button" className="human-input-close" onClick={onCancel} disabled={busy}
          aria-label={closeLabel}>×</button>
      )}
      {children}
    </dialog>
  );
}

export function FusionProposal({ current, proposal, en, onApply, onCancel }: {
  current: FusionDraft; proposal: FusionDraft; en: boolean;
  onApply: (value: FusionDraft) => void; onCancel: () => void;
}) {
  const replace = proposal.source === "chat" ? { ...current, markdown: proposal.markdown } : proposal;
  return (
    <FusionDialog onCancel={onCancel} title={en ? "Update the draft?" : "Mettre à jour le brouillon ?"}>
      <p>{en ? "Your original source will stay unchanged. You can undo this edit." :
        "La source reste intacte. Vous pourrez annuler cette modification."}</p>
      <pre>{proposal.markdown}</pre>
      <footer>
        <button type="button" className="btn-secondary" onClick={onCancel}>{en ? "Cancel" : "Annuler"}</button>
        <button type="button" className="btn-secondary"
          onClick={() => onApply({ ...current, markdown: current.markdown + "\n\n" + proposal.markdown })}>
          {en ? "Append" : "Ajouter à la fin"}
        </button>
        <button type="button" className="btn-primary" onClick={() => onApply(replace)}>
          {en ? "Replace the draft" : "Remplacer le brouillon"}
        </button>
      </footer>
    </FusionDialog>
  );
}

export function FusionSaveNote({ draft, en, port, onSave, onCancel }: {
  draft: FusionDraft; en: boolean; port: number; onSave: (note: NoteMeta) => void; onCancel: () => void;
}) {
  const [title, setTitle] = useState(draft.title);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  return (
    <FusionDialog busy={busy} onCancel={onCancel} title={en ? "Save a copy in Notes" : "Enregistrer une copie dans Notes"}>
      <form onSubmit={async event => {
        event.preventDefault();
        if (busy || !title.trim()) return;
        setBusy(true);
        setFailed(false);
        try {
          const note = await createNote(title.trim(), draft.markdown, port);
          if (!note?.id) throw new Error("Missing note ID");
          onSave({ id: note.id, title: note.title, created_at: note.created_at, updated_at: note.updated_at });
        } catch {
          setFailed(true);
        } finally {
          setBusy(false);
        }
      }}>
        <label>{en ? "Title" : "Titre"}
          <input required value={title} onChange={event => setTitle(event.target.value)} />
        </label>
        <p>{en ? "This creates a new local note. The source will not be overwritten." :
          "Cette action crée une nouvelle note locale et conserve la source."}</p>
        {failed && <p role="alert">{en ? "Could not save. Check the connection to Akasha and try again." :
          "Échec de l’enregistrement. Vérifiez la connexion à Akasha et réessayez."}</p>}
        <footer>
          <button type="button" className="btn-secondary" disabled={busy} onClick={onCancel}>{en ? "Cancel" : "Annuler"}</button>
          <button className="btn-primary" disabled={busy || !title.trim()}>{en ? "Save copy" : "Enregistrer la copie"}</button>
        </footer>
      </form>
    </FusionDialog>
  );
}
