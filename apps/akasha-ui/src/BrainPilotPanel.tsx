import { useState } from "react";

type Props = {
  locale: "fr" | "en";
  request: (method: string, path: string, body: string) => Promise<{ ok: boolean; text: string }>;
};

type Proposal = {
  proposal_id: string;
  status: string;
  file?: string;
  test?: string;
  validation?: unknown;
  verified_diff?: string;
  diff_sha256?: string;
  proposal_path?: string;
  approval_expires_at?: string;
  error?: { code?: string; message?: string };
};

function comparableProposalId(value: string) {
  return value.replace(/-/g, "").toLowerCase();
}

export function BrainPilotPanel({ locale, request }: Props) {
  const [id, setId] = useState("");
  const [proposal, setProposal] = useState<Proposal | null>(null);
  const [problem, setProblem] = useState("");
  const [busy, setBusy] = useState(false);
  const fr = locale === "fr";
  const label = (english: string, french: string) => fr ? french : english;
  const states: Record<string, string> = {
    waiting: label("Queued", "En attente"),
    running: label("Validating in Windows Sandbox", "Validation dans Windows Sandbox"),
    awaiting_approval: label("Verified diff ready for review in Brain", "Diff vérifié à examiner dans Brain"),
    failed: label("Preparation failed", "Échec de la préparation"),
  };

  async function refresh() {
    const requestedId = id.trim();
    setBusy(true);
    setProblem("");
    setProposal(null);
    try {
      const response = await request("POST", "/api/mcp/runtime/brain/status",
        JSON.stringify({ proposal_id: requestedId }));
      if (!response.ok) {
        setProblem(label("Brain is unavailable. Check the MCP server and proposal ID.",
          "Brain est indisponible. Vérifiez le serveur MCP et l’identifiant de la proposition."));
        return;
      }
      const envelope = JSON.parse(response.text);
      const result = envelope.result;
      if (envelope.error || result?.isError || typeof result?.structuredContent?.status !== "string") {
        const detail = envelope.error?.message ?? result?.content?.find(
          (entry: { type: string }) => entry.type === "text")?.text;
        setProblem(typeof detail === "string" ? detail : label("Proposal unavailable", "Proposition indisponible"));
        return;
      }
      const received: Proposal = result.structuredContent;
      if (typeof received.proposal_id !== "string"
          || comparableProposalId(received.proposal_id) !== comparableProposalId(requestedId)) {
        setProblem(label("Brain did not return the requested proposal.",
          "Brain n’a pas renvoyé la proposition demandée."));
        return;
      }
      setProposal(received);
    } catch {
      setProblem(label("Could not read the proposal from Brain.", "Lecture de la proposition Brain impossible."));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="settings-card">
      <h3>Akasha Brain</h3>
      <form onSubmit={event => { event.preventDefault(); void refresh(); }}>
        <label>
          {label("Proposal ID", "Identifiant de la proposition")}
          <input value={id} disabled={busy} onChange={event => {
            setId(event.target.value);
            setProposal(null);
            setProblem("");
          }} required />
        </label>
        <button type="submit" disabled={busy || !id.trim()}>
          {busy ? label("Refreshing…", "Actualisation…") : label("Refresh status", "Actualiser le statut")}
        </button>
      </form>
      {problem && <p role="alert">{problem}</p>}
      {proposal && (
        <div aria-live="polite">
          <p>{states[proposal.status] ?? proposal.status}</p>
          {proposal.error?.message && <p>{proposal.error.message}</p>}
          {proposal.validation != null && <pre>{JSON.stringify(proposal.validation, null, 2)}</pre>}
          {proposal.status === "awaiting_approval" && proposal.verified_diff && (
            <>
              <dl>
                <dt>{label("Target file", "Fichier cible")}</dt><dd>{proposal.file}</dd>
                <dt>Test</dt><dd>{proposal.test}</dd>
                <dt>SHA-256</dt><dd><code>{proposal.diff_sha256}</code></dd>
                <dt>{label("Approval expires", "Fin de validité")}</dt><dd>{proposal.approval_expires_at}</dd>
              </dl>
              <pre style={{ overflow: "auto", maxHeight: "24rem" }}>{proposal.verified_diff}</pre>
              {proposal.proposal_path && (
                <p>{label("Open this folder in Project Proposal in the Brain desktop app.",
                  "Dans le bureau Brain, ouvrez ce dossier depuis Proposition du projet.")}{" "}
                  <code>{proposal.proposal_path}</code></p>
              )}
            </>
          )}
        </div>
      )}
    </section>
  );
}
