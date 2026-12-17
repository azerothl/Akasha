import { lazy, memo, Suspense, useId, useRef, useState } from "react";
import { sanitizeFilenameFromFirstUser } from "../chatTranscriptExport";
import { FusionCover } from "./FusionCover";
import { FusionIcon } from "./FusionMark";
import { MonoIcon } from "./MonoIcon";
import { draftHeading } from "./useFusionStudio";
import "./fusionDocument.css";

// Keep the Markdown tree stable while chat messages are streaming beside it.
const Markdown = memo(lazy(() => import("../MarkdownContent")));

type Props = {
  folder?: string;
  title: string;
  markdown: string;
  source: string;
  locale: "fr" | "en";
  onChange: (markdown: string) => void;
  onUndo?: () => void;
  onClose: () => void;
  onOpenSource?: () => void;
  onSave?: () => void;
  onAttach?: () => void;
};

function downloadMarkdown(title: string, markdown: string) {
  const slug = sanitizeFilenameFromFirstUser([{ role: "user", text: title.normalize("NFD") }]);
  const link = document.createElement("a");
  const url = URL.createObjectURL(new Blob([markdown], { type: "text/markdown;charset=utf-8" }));
  link.href = url;
  link.download = "akasha-" + (slug || "document") + ".md";
  document.body.appendChild(link);
  try {
    link.click();
  } finally {
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
}

export function FusionDocument({
  folder, title, markdown, source, locale, onChange, onUndo, onClose, onOpenSource, onSave, onAttach,
}: Props) {
  const fr = locale === "fr";
  const undo = fr ? "Annuler la dernière modification" : "Undo last change";
  const close = fr ? "Fermer le document" : "Close document";
  const download = fr ? "Exporter en Markdown" : "Export as Markdown";
  const save = fr ? "Enregistrer une copie dans Notes" : "Save a copy in Notes";
  const attach = fr ? "Joindre à la discussion" : "Attach to chat";
  const editorId = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  const editor = useRef<HTMLTextAreaElement>(null);
  const [base, setBase] = useState<string | null>(null);
  const [exportFailed, setExportFailed] = useState(false);
  const conflict = base !== null && base !== markdown;
  const empty = !markdown.trim();
  const hasHeading = !!draftHeading(markdown);

  function edit() {
    if (!editor.current || !dialog.current) return;
    setBase(markdown);
    editor.current.value = markdown;
    dialog.current.showModal();
    editor.current.focus();
    editor.current.setSelectionRange(0, 0);
  }

  return (
    <section className="fusion-document" aria-label={title} tabIndex={0}>
      <article>
        <FusionCover folder={folder} />
        <div className="fusion-document-meta">
          <span><MonoIcon name="note" />{fr ? "Brouillon en mémoire" : "In-memory draft"}</span>
          {onUndo && (
            <button type="button" aria-label={undo} title={undo} onClick={onUndo}>
              <FusionIcon name="undo" />
            </button>
          )}
          <button type="button" onClick={edit}><FusionIcon name="edit" />{fr ? "Modifier" : "Edit"}</button>
          {onAttach && !empty && (
            <button type="button" aria-label={attach} title={attach} onClick={onAttach}>
              <MonoIcon name="paperclip" />
            </button>
          )}
          {onSave && (
            <button type="button" aria-label={save} title={save} onClick={onSave}>
              <FusionIcon name="save" />
            </button>
          )}
          <button type="button" aria-label={download} title={download} onClick={() => {
            try {
              downloadMarkdown(title, markdown);
              setExportFailed(false);
            } catch {
              setExportFailed(true);
            }
          }}><FusionIcon name="download" /></button>
          <button type="button" aria-label={close} title={close} onClick={onClose}><FusionIcon name="close" /></button>
        </div>
        {exportFailed && <p role="alert">{fr
          ? "Export impossible. Ouvrez l’éditeur pour copier le texte."
          : "Export failed. Open the editor to copy the text."}</p>}
        {!hasHeading && <h1>{title}</h1>}
        {empty ? (
          <p>{fr ? "Sélectionnez « Modifier » pour commencer à écrire." : "Select Edit to start writing."}</p>
        ) : (
          <Suspense fallback={<p role="status">{fr ? "Chargement du document…" : "Loading document…"}</p>}>
            <Markdown className="fusion-document-markdown" allowEmbeddedMedia={false} chapterTimes>{markdown}</Markdown>
          </Suspense>
        )}
        {source && (
          <footer className="fusion-document-source">
            <span>Source</span>
            {onOpenSource
              ? <button type="button" onClick={onOpenSource}><MonoIcon name="note" />{source}</button>
              : <span>{source}</span>}
          </footer>
        )}
      </article>
      <dialog ref={dialog} role="dialog" className="fusion-document-editor" aria-labelledby={editorId}
        onClose={() => setBase(null)}>
        <form onSubmit={event => {
          event.preventDefault();
          if (conflict || !editor.current) return;
          const value = editor.current.value;
          if (value !== markdown.replace(/\r\n?/g, "\n")) onChange(value);
          dialog.current?.close();
        }}>
          <label id={editorId} htmlFor={editorId + "-text"}>{fr ? "Modifier le Markdown" : "Edit Markdown"}</label>
          <textarea id={editorId + "-text"} ref={editor} dir="auto" required />
          {conflict && <p role="alert">{fr
            ? "Le document a changé. Copiez vos modifications et rouvrez l’éditeur."
            : "The document changed. Copy your edits and reopen the editor."}</p>}
          <div>
            <button type="button" onClick={() => dialog.current?.close()}>{fr ? "Annuler" : "Cancel"}</button>
            <button type="submit" className="btn-primary" disabled={conflict}>{fr ? "Appliquer" : "Apply"}</button>
          </div>
        </form>
      </dialog>
    </section>
  );
}
