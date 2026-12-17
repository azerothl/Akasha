import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useI18n } from "../useI18n";
import { FusionDocument } from "./FusionDocument";
import { FusionIcon } from "./FusionMark";
import type { FusionDraft, useFusionStudio } from "./useFusionStudio";

type Props = {
  studio: ReturnType<typeof useFusionStudio>;
  sessionId: string | null;
  folder?: string;
  locale: "fr" | "en";
  active: boolean;
  dualPane: boolean;
  onToggleDual: () => void;
  onOpenSource: (source: "notes" | "research") => void;
  onSave: (draft: FusionDraft) => void;
  onAttach: (draft: FusionDraft) => void;
  children: ReactNode;
};

/** Keep the composer and history mounted while switching views or resizing the window. */
export function FusionWorkspace({
  studio, sessionId, folder, locale, active, dualPane, onToggleDual, onOpenSource, onSave, onAttach, children,
}: Props) {
  const { t } = useI18n();
  const en = locale === "en";
  const { draft, expanded, view, setView } = studio;
  const source = draft?.source;
  const panel = useRef<HTMLElement>(null);
  const [compact, setCompact] = useState(false);
  useLayoutEffect(() => {
    const element = panel.current!;
    const measure = () => setCompact(element.clientWidth <= 820);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  const split = studio.open && (!expanded || compact);
  const showDocumentTab = compact && split;
  const dualLabel = en ? "Dual pane" : "Double panneau";
  const expandLabel = expanded
    ? (en ? "Restore document" : "Rétablir le document")
    : (en ? "Expand chat" : "Agrandir la discussion");

  return (
    <section ref={panel} id="panel-chat" role="tabpanel" aria-labelledby="tab-chat" className="panel fusion-workspace">
      <div className="fusion-stage" data-view={view} data-split={split} data-compact={compact}>
        {split && draft && (
          <FusionDocument key={sessionId} folder={folder} locale={locale} title={draft.title} markdown={draft.markdown}
            source={source && source !== "blank" ? t("tabs." + source) : ""}
            onChange={markdown => studio.apply({ ...draft, markdown })}
            onClose={studio.toggle} onUndo={studio.undo}
            onOpenSource={source === "notes" || source === "research" ? () => onOpenSource(source) : undefined}
            onSave={() => onSave(draft)}
            onAttach={() => { setView("discussion"); onAttach(draft); }} />
        )}
        <div className="fusion-tabs" role="group" aria-label={en ? "Workspace" : "Espace de travail"}>
          {showDocumentTab && (
            <button type="button" className="fusion-doc-tab" onClick={() => setView("document")}
              aria-pressed={view === "document"}><FusionIcon name="document" />Document</button>
          )}
          <button type="button" className="fusion-talk-tab" onClick={() => setView("discussion")}
            aria-pressed={view === "discussion" || (!showDocumentTab && view === "document")}>
            <FusionIcon name="chat" />Discussion
          </button>
          <button type="button" onClick={() => setView("mission")} aria-pressed={view === "mission"}>
            <FusionIcon name="mission" />Mission
            {active && <span className="fusion-live" />}
          </button>
          <div className="chat-dual-pane-toolbar">
            <button type="button" className="fusion-icon-button" aria-label={dualLabel} title={dualLabel}
              aria-pressed={dualPane} onClick={onToggleDual}>
              <FusionIcon name="split" />
            </button>
            {studio.open && !compact && (
              <button type="button" className="fusion-icon-button fusion-expand" aria-label={expandLabel}
                title={expandLabel} onClick={() => {
                  studio.setExpanded(!expanded);
                  if (view === "document") setView("discussion");
                }}>
                <FusionIcon name={expanded ? "shrink" : "expand"} />
              </button>
            )}
          </div>
        </div>
        <div className={`panel chat-panel chat-panel-centered fusion-chat${split ? " fusion-chat--split" : ""}`}>
          {children}
        </div>
      </div>
    </section>
  );
}
