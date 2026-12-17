import { useMemo } from "react";
import type { ChatThreadEntry } from "../App";
import { useI18n } from "../useI18n";
import { FusionIcon } from "./FusionMark";

type Props = {
  /** Use the same pinned-first, most recent first ordering as the full history. */
  threads: readonly ChatThreadEntry[];
  activeId: string;
  onSelect: (id: string) => void;
  onHistory: () => void;
  locale: "fr" | "en";
};

function threadGroups(threads: Props["threads"], activeId: string) {
  const pinned: ChatThreadEntry[] = [];
  const recent: ChatThreadEntry[] = [];
  const folders = new Map<string, ChatThreadEntry[]>();
  let unpinned = 0;
  for (const thread of threads) {
    const folder = thread.folder?.trim();
    if (thread.pinned) {
      if (pinned.length < 3 || thread.id === activeId) pinned.push(thread);
    } else if (unpinned < 5 || thread.id === activeId) {
      unpinned++;
      if (folder) {
        const group = folders.get(folder) ?? [];
        group.push(thread);
        folders.set(folder, group);
      } else {
        recent.push(thread);
      }
    }
  }
  return { pinned, recent, folders };
}

export function FusionThreads({ threads, activeId, onSelect, onHistory, locale }: Props) {
  const { t } = useI18n();
  const { pinned, recent, folders } = useMemo(() => threadGroups(threads, activeId), [threads, activeId]);
  const en = locale === "en";

  function renderThread(thread: ChatThreadEntry) {
    const title = thread.pendingTitle ? t("chat.thread_new") : thread.title.trim() || t("chat.thread_default");
    const label = thread.pinned && thread.folder ? `${thread.folder} / ${title}` : title;
    return (
      <button key={thread.id} type="button" className="fusion-thread" onClick={() => onSelect(thread.id)}
        aria-current={thread.id === activeId ? "page" : undefined} title={label}>
        {thread.pinned ? <FusionIcon name="pin" /> : thread.folder ? <FusionIcon name="chat" /> : null}
        <span>{label}</span>
      </button>
    );
  }

  return (
    <nav className="fusion-threads" aria-label={t("chat.threads_title")}>
      {pinned.length > 0 && <>
        <h2>{en ? "Pinned" : "Épinglées"}</h2>
        {pinned.map(renderThread)}
      </>}
      {folders.size > 0 && <>
        <h2>{en ? "Folders" : "Dossiers"}</h2>
        {Array.from(folders, ([folder, group]) => (
          <details key={folder} open={group.some(thread => thread.id === activeId)}>
            <summary title={folder}>
              <FusionIcon name="folder" />
              <span>{folder}</span>
            </summary>
            <div className="fusion-folder-threads">{group.map(renderThread)}</div>
          </details>
        ))}
      </>}
      {recent.length > 0 && <>
        <h2>{en ? "Recent conversations" : "Discussions récentes"}</h2>
        {recent.map(renderThread)}
      </>}
      <button type="button" className="fusion-all-threads" onClick={onHistory}>
        {en ? "View all conversations" : "Toutes les discussions"}
      </button>
    </nav>
  );
}
