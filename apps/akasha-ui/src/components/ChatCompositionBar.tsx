import { Tooltip } from "./Tooltip";

export type ComposerMode = "agent" | "architect" | "code" | "ask";

type Props = {
  locale: "fr" | "en";
  agentMode: boolean;
  onAgentModeChange: (v: boolean) => void;
  composerMode: ComposerMode;
  onComposerModeChange: (v: ComposerMode) => void;
  webSearchEnabled: boolean;
  onWebSearchChange: (v: boolean) => void;
  incognito: boolean;
  onIncognitoChange: (v: boolean) => void;
  disabled?: boolean;
};

const MODES: { id: ComposerMode; en: string; fr: string; tipEn: string; tipFr: string }[] = [
  {
    id: "ask",
    en: "Ask",
    fr: "Question",
    tipEn: "Q&A only — read tools, no file writes",
    tipFr: "Q&R seulement — lecture seule, pas d’écriture",
  },
  {
    id: "architect",
    en: "Architect",
    fr: "Architecte",
    tipEn: "Plan & design — no full implementation",
    tipFr: "Plan & conception — pas d’implémentation complète",
  },
  {
    id: "code",
    en: "Code",
    fr: "Code",
    tipEn: "Implement — files, shell, tests",
    tipFr: "Implémenter — fichiers, shell, tests",
  },
  {
    id: "agent",
    en: "Agent",
    fr: "Agent",
    tipEn: "Full agent with tools (default)",
    tipFr: "Agent complet avec outils (défaut)",
  },
];

export function ChatCompositionBar({
  locale,
  agentMode,
  onAgentModeChange,
  composerMode,
  onComposerModeChange,
  webSearchEnabled,
  onWebSearchChange,
  incognito,
  onIncognitoChange,
  disabled,
}: Props) {
  const en = locale === "en";
  const activeMode = MODES.find((mode) => mode.id === composerMode);
  const description = en ? activeMode?.tipEn : activeMode?.tipFr;
  const webTip = en ? "Prefer web search in replies" : "Privilégier la recherche web";
  const incognitoTip = en
    ? "Incognito — skip memory promotion for this session"
    : "Incognito — sans promotion mémoire pour cette session";
  return (
    <div className="chat-composition-bar" role="toolbar" aria-label={en ? "Chat options" : "Options de chat"}>
      <Tooltip content={description}>
        <select
          className="chat-composer-modes"
          aria-label={en ? "Agent mode" : "Mode agent"}
          aria-description={description}
          value={composerMode}
          disabled={disabled}
          onChange={(event) => {
            const mode = event.currentTarget.value as ComposerMode;
            onComposerModeChange(mode);
            onAgentModeChange(mode !== "ask");
          }}
        >
          {MODES.map((m) => (
            <option key={m.id} value={m.id} title={en ? m.tipEn : m.tipFr}>
              {en ? m.en : m.fr}
            </option>
          ))}
        </select>
      </Tooltip>
      <Tooltip content={webTip}>
        <button
          type="button"
          className={`btn-group-item ${webSearchEnabled ? "active" : ""}`}
          onClick={() => onWebSearchChange(!webSearchEnabled)}
          aria-label="Web"
          aria-description={webTip}
          aria-pressed={webSearchEnabled}
          disabled={disabled}
        >
          <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden>
            <circle cx="12" cy="12" r="9" />
            <ellipse cx="12" cy="12" rx="4" ry="9" />
            <path d="M3 12h18" />
          </svg>
          <span>Web</span>
        </button>
      </Tooltip>
      <Tooltip content={incognitoTip}>
        <button
          type="button"
          className={`btn-group-item ${incognito ? "active" : ""}`}
          onClick={() => onIncognitoChange(!incognito)}
          aria-label="Incognito"
          aria-description={incognitoTip}
          aria-pressed={incognito}
          disabled={disabled}
        >
          <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
            <path d="M3 3l18 18M9 5q8-2 13 7l-3 4m-3 2q-8 3-14-6l3-4m5 2a3 3 0 0 0 4 4" />
          </svg>
          <span>Incognito</span>
        </button>
      </Tooltip>
      {/* Keep legacy agentMode toggle for callers that still sync boolean state */}
      <span className="visually-hidden" aria-hidden={!agentMode}>
        {agentMode ? "agent-on" : "agent-off"}
      </span>
    </div>
  );
}
