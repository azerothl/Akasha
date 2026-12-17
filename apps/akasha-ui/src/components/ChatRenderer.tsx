import { Suspense, lazy, memo, type ReactNode } from "react";
import { ModelUsageBadge } from "./ModelUsageBadge";
import { FusionMark } from "./FusionMark";
import { MonoIcon } from "./MonoIcon";
import { preprocessDataUrlImages } from "../preprocessDataUrlImages";
import { preprocessMessagePaths } from "../preprocessMessagePaths";
import type { ModelUsageStats } from "../modelUsage";
import { blurSecrets, displayAssistantText } from "../utils/redactDisplay";

const LazyMarkdownContent = lazy(() => import("../MarkdownContent").then((m) => ({ default: m.default })));

export type ChatMessage = {
  role: "user" | "assistant" | "system";
  text: string;
  error?: boolean;
  streaming?: boolean;
  taskId?: string;
  mapVisual?: unknown;
  usage?: ModelUsageStats;
};

export type AskUserData = {
  question: string;
  context?: string;
  choices?: string[];
};

type Props = {
  messages: ChatMessage[];
  parseAskUser: (text: string) => AskUserData | null;
  onPathClick?: (path: string) => void;
  userAvatar?: string;
  agentAvatar?: string;
  agentName?: string;
  renderMapVisual?: (m: ChatMessage) => ReactNode;
  renderAskUserChoice?: (choice: string, index: number, row: ChatMessage, ask: AskUserData) => ReactNode;
  onOpenTaskDetail?: (taskId: string) => void;
  onOpenDocument?: (message: ChatMessage) => void;
  documentOpen?: boolean;
  taskDetailLabel?: string;
  locale?: string;
};

// Keep controls, live maps and task metadata outside the memoized subtree. The
// previous render is retained only for this mounted row, not in a global cache.
const ChatMarkdown = memo(function ChatMarkdown({ role, text, onPathClick }: {
  role: "user" | "assistant" | "question";
  text: string;
  onPathClick?: Props["onPathClick"];
}) {
  const display = role === "question" ? text : preprocessMessagePaths(
    preprocessDataUrlImages(role === "assistant" ? displayAssistantText(text) : blurSecrets(text)),
  );
  return (
    <Suspense fallback={<span className="markdown-rendered">…</span>}>
      <LazyMarkdownContent onPathClick={onPathClick}>{display}</LazyMarkdownContent>
    </Suspense>
  );
});

export function ChatRenderer({
  messages,
  parseAskUser,
  onPathClick,
  userAvatar,
  agentAvatar,
  agentName = "Akasha",
  renderMapVisual,
  renderAskUserChoice,
  onOpenTaskDetail,
  onOpenDocument,
  documentOpen,
  taskDetailLabel = "View task",
  locale = "fr",
}: Props) {
  const userLabel = locale === "en" ? "You" : "Vous";
  const systemLabel = locale === "en" ? "System" : "Système";
  const documentLabel = documentOpen
    ? locale === "en" ? "Apply to document" : "Appliquer au document"
    : locale === "en" ? "Open in workspace" : "Ouvrir dans l’atelier";
  return (
    <div className="chat-messages-column">
      {messages.map((m, i) => {
        const askUserData = m.role === "assistant" ? parseAskUser(m.text) : null;
        const finishedAnswer = m.role === "assistant" && !m.streaming;
        const canOpenDocument = finishedAnswer && onOpenDocument && !m.error && !askUserData && Boolean(m.text.trim());
        return (
          <div
            key={i}
            className={`message ${m.role} ${m.error ? "error" : ""} ${askUserData ? "message-ask-user" : ""} ${m.streaming ? "message-streaming" : ""}`}
          >
            <div className="message-head">
              {m.role === "user" && userAvatar ? (
                <img src={userAvatar} alt="" className="message-avatar message-avatar-user" />
              ) : null}
              {m.role === "assistant" ? (
                agentAvatar ? <img src={agentAvatar} alt="" className="message-avatar message-avatar-assistant" /> : <FusionMark />
              ) : null}
              <span className="role">
                {m.role === "user" ? userLabel : m.role === "system" ? systemLabel : agentName}
              </span>
            </div>
            {m.role === "system" ? (
              <div className="text system-text" style={{ whiteSpace: "pre-wrap" }}>
                {m.text}
              </div>
            ) : askUserData ? (
              <div className="message-ask-user-card">
                <div className="message-ask-user-question markdown-rendered">
                  <ChatMarkdown role="question" text={askUserData.question} />
                </div>
                {askUserData.context ? <p className="message-ask-user-context">{askUserData.context}</p> : null}
                {askUserData.choices?.length ? (
                  <div className="message-ask-user-choices">
                    {askUserData.choices.map((choice, j) =>
                      renderAskUserChoice ? (
                        renderAskUserChoice(choice, j, m, askUserData)
                      ) : (
                        <span key={j} className="message-ask-user-choice-tag">
                          {choice}
                        </span>
                      ),
                    )}
                  </div>
                ) : null}
              </div>
            ) : (
              <div className="text markdown-rendered">
                <ChatMarkdown role={m.role} text={m.text} onPathClick={onPathClick} />
                {m.streaming ? <span className="message-streaming-caret" aria-hidden /> : null}
              </div>
            )}
            {finishedAnswer && (canOpenDocument || m.usage || (m.taskId && onOpenTaskDetail)) ? (
              <div className="message-footer">
                {canOpenDocument ? (
                  <button
                    type="button"
                    className="chat-message-document-btn"
                    onClick={() => onOpenDocument({ ...m, text: displayAssistantText(m.text) })}
                  >
                    <MonoIcon name="note" />
                    {documentLabel}
                  </button>
                ) : null}
                {m.usage ? <ModelUsageBadge usage={m.usage} compact /> : null}
                {m.taskId && onOpenTaskDetail ? (
                  <button
                    type="button"
                    className="chat-message-task-btn"
                    onClick={() => onOpenTaskDetail(m.taskId!)}
                  >
                    {taskDetailLabel}
                  </button>
                ) : null}
              </div>
            ) : null}
            {renderMapVisual ? renderMapVisual(m) : null}
          </div>
        );
      })}
    </div>
  );
}
