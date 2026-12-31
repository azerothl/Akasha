import { useCallback, useState } from "react";

export type FusionDraft = {
  title: string;
  markdown: string;
  source: "chat" | "notes" | "research" | "blank";
};

type Entry = { draft: FusionDraft; undo: FusionDraft[]; open: boolean };
type Library = Map<string | null, Entry>;

/** A leading Markdown H1 replaces the placeholder or chat name in the draft UI. */
export function draftHeading(markdown: string) {
  const heading = /^(?:[ \t]*\r?\n)* {0,3}#[ \t]+([^\r\n]+)/.exec(markdown)?.[1];
  return heading?.trim().replace(/[ \t]+#+$/, "").trim();
}

// Drafts and undo history stay in memory, isolated by thread. A user must
// explicitly export a file or save a new note to keep a permanent copy.
export function useFusionStudio(sessionId: string | null) {
  const [library, setLibrary] = useState<Library>(() => new Map());
  const [proposal, setProposal] = useState<{ sessionId: string | null; draft: FusionDraft } | null>(null);
  const [view, setView] = useState<"document" | "discussion" | "mission">("discussion");
  const [expanded, setExpanded] = useState(false);
  const entry = library.get(sessionId);
  const draft = entry?.draft;
  const open = !!entry?.open;

  const edit = useCallback((update: (previous: Entry | undefined) => Entry) => {
    setLibrary(prev => new Map(prev).set(sessionId, update(prev.get(sessionId))));
  }, [sessionId]);

  const apply = useCallback((next: FusionDraft) => {
    // Imported notes and research reports keep their explicit source titles.
    const heading = (next.source === "blank" || next.source === "chat") && draftHeading(next.markdown);
    edit(previous => ({
      draft: heading ? { ...next, title: heading } : next,
      undo: previous ? [...previous.undo.slice(-9), previous.draft] : [],
      open: true,
    }));
    setProposal(null);
    setExpanded(false);
    setView("document");
  }, [edit]);

  const show = useCallback((next: FusionDraft) => {
    if (draft && draft.markdown === next.markdown) {
      edit(previous => ({ ...previous!, open: true }));
      setExpanded(false);
      setView("document");
    } else if (draft?.markdown.trim()) {
      setProposal({ sessionId, draft: next });
    } else {
      apply(next);
    }
  }, [apply, draft, edit, sessionId]);

  const toggle = () => {
    if (!entry) return;
    edit(previous => ({ ...previous!, open: !open }));
    setExpanded(false);
    setView(open ? "discussion" : "document");
  };

  const undo = entry?.undo.length ? () => {
    edit(previous => ({
      draft: previous!.undo[previous!.undo.length - 1],
      undo: previous!.undo.slice(0, -1),
      open: true,
    }));
  } : undefined;

  const remove = useCallback((id: string) => {
    setProposal(prev => prev?.sessionId === id ? null : prev);
    setLibrary(prev => {
      if (!prev.has(id)) return prev;
      const next = new Map(prev);
      next.delete(id);
      return next;
    });
  }, []);

  const resetView = useCallback(() => {
    setProposal(null);
    setExpanded(false);
    setView("discussion");
  }, []);

  // A fresh conversation may not have a daemon-assigned ID until its first acknowledgement.
  const adopt = useCallback((id: string) => {
    setProposal(prev => prev?.sessionId === null ? null : prev);
    setLibrary(prev => {
      const initial = prev.get(null);
      if (!initial || prev.has(id)) return prev;
      const next = new Map(prev).set(id, initial);
      next.delete(null);
      return next;
    });
  }, []);

  return {
    hasDocuments: Array.from(library.values()).some(item => !!item.draft.markdown || !!item.undo.length),
    draft, open, view, setView, expanded, setExpanded, show, toggle, apply, undo, remove, resetView, adopt,
    proposal: proposal?.sessionId === sessionId ? proposal.draft : null,
    dismiss: () => setProposal(null),
  };
}
