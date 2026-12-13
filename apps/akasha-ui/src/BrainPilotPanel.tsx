import { useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";

type Props = {
  locale: "fr" | "en";
  request: (method: string, path: string, body: string) => Promise<{ ok: boolean; text: string }>;
};

type Proposal = {
  proposal_id: string;
  status: string;
  project_path?: string;
  application_status?: string;
  file?: string;
  test?: string;
  validation?: { status?: string };
  verified_diff?: string;
  diff_sha256?: string;
  proposal_path?: string;
  approval_expires_at?: string;
  error?: { code?: string; message?: string };
};

function comparableProposalId(value: string) {
  return value.toLowerCase().replace(/^urn:uuid:/, "").replace(/^\{(.*)\}$/, "$1").replace(/-/g, "");
}

type Review = {
  status: string;
  ticket?: string;
  project?: string;
  user?: string;
  receipt_id?: string;
  public_key?: string;
};

async function review(proposal: Proposal, ticket?: string): Promise<Review> {
  const { proposal_id, file, test, proposal_path, diff_sha256, approval_expires_at } = proposal;
  const view = { proposal_id, file, test, proposal_path, diff_sha256, approval_expires_at };
  return invoke<Review>("brain_review", {
    request: { action: ticket ? "approve" : "status", proposal_id, view, ticket },
  });
}

async function validDiff(proposal: Proposal) {
  if (typeof proposal.verified_diff !== "string" || !proposal.verified_diff
      || proposal.validation?.status !== "passed" || !proposal.diff_sha256
      || ![proposal.file, proposal.test, proposal.proposal_path].every(v => typeof v === "string" && v)) return false;
  const bytes = new TextEncoder().encode(proposal.verified_diff);
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return Array.from(digest, b => b.toString(16).padStart(2, "0")).join("") === proposal.diff_sha256;
}

export function BrainPilotPanel({ locale, request }: Props) {
  const [id, setId] = useState("");
  const [proposal, setProposal] = useState<Proposal | null>(null);
  const [problem, setProblem] = useState("");
  const [busy, setBusy] = useState(false);
  const [decision, setDecision] = useState<Review | null>(null);
  const fr = locale === "fr";
  const label = (english: string, french: string) => fr ? french : english;
  const states: Record<string, string> = {
    waiting: label("Queued", "En attente"),
    running: label("Validating in Windows Sandbox", "Validation dans Windows Sandbox"),
    awaiting_approval: label("Verified diff ready for review in Brain", "Diff vérifié à examiner dans Brain"),
    ready: label("Review the verified diff before approving.", "Examinez le diff vérifié avant de donner votre accord."),
    applied: label("Diff applied by Brain", "Diff appliqué par Brain"),
    rejected: label("Approval declined", "Accord refusé"),
    refused: label("Approval not authorized", "Approbation non autorisée"),
    unpaired: label("Pair this window with Brain or use the Brain desktop.",
      "Associez cette fenêtre à Brain ou utilisez le bureau Brain."),
    unavailable: label("Integrated review unavailable", "Approbation intégrée indisponible"),
    expired: label("Approval expired", "Accord expiré"),
    stale_target: label("Target changed. Prepare a new diff.", "Cible modifiée. Préparez un nouveau diff."),
    mismatch: label("Review mismatch. Approval blocked.", "Diff ou proposition non conforme. Approbation bloquée."),
    application_in_doubt: label("Check the project in Brain before continuing.", "Vérifiez le projet dans Brain avant de continuer."),
    needs_reconciliation: label("Outcome unknown. Refresh the status before continuing.",
      "Résultat incertain. Actualisez le statut avant de continuer."),
    failed: label("Preparation failed", "Échec de la préparation"),
  };

  async function refresh() {
    if (busy) return;
    const requestedId = id.trim();
    setBusy(true);
    setProblem("");
    setProposal(null);
    setDecision(null);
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
      if (received.status === "awaiting_approval") {
        if (!await validDiff(received)) {
          setProblem(states.mismatch);
          return;
        }
        const effect = received.application_status;
        if (effect && effect !== "awaiting_approval") {
          setDecision({ status: ["applied", "expired", "application_in_doubt", "stale_target"].includes(effect)
            ? effect : "needs_reconciliation" });
          setProposal(received);
          return;
        }
        const status: Review | null = isTauri() ? await review(received).catch(() => ({ status: "unavailable" })) : null;
        const expired = Date.parse(received.approval_expires_at ?? "") <= Date.now();
        if (status?.project && received.project_path && status.project !== received.project_path) {
          setDecision({ status: "mismatch" });
        } else if (expired && (!status || ["awaiting_approval", "unavailable"].includes(status.status))) {
          setDecision({ status: "expired" });
        } else if (status?.status === "awaiting_approval" && !Number.isFinite(Date.parse(received.approval_expires_at ?? ""))) {
          setDecision({ status: "mismatch" });
        } else {
          setDecision(status);
        }
      }
      setProposal(received);
    } catch {
      setProblem(label("Could not read the proposal from Brain.", "Lecture de la proposition Brain impossible."));
    } finally {
      setBusy(false);
    }
  }

  async function approve() {
    if (busy || !proposal || decision?.status !== "awaiting_approval" || !decision.ticket) return;
    if (!(Date.parse(proposal.approval_expires_at ?? "") > Date.now())) {
      setDecision({ status: "expired" });
      return;
    }
    setBusy(true);
    setDecision(null);
    try {
      const result = await review(proposal, decision.ticket);
      setDecision(["applied", "rejected", "expired", "unavailable", "refused", "mismatch", "stale_target"].includes(result.status)
        ? result : { status: "needs_reconciliation" });
    } catch {
      setDecision({ status: "needs_reconciliation" });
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
            setDecision(null);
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
          <p>{decision ? states[decision.status === "awaiting_approval" ? "ready" : decision.status]
            ?? states.needs_reconciliation : states[proposal.status] ?? proposal.status}</p>
          {decision?.receipt_id && <p>{label("Receipt", "Reçu")} <code>{decision.receipt_id}</code></p>}
          {proposal.error?.message && <p>{proposal.error.message}</p>}
          {proposal.validation != null && (
            <details>
              <summary>{proposal.validation.status === "passed"
                ? label("Test passed in Windows Sandbox", "Test réussi dans Windows Sandbox")
                : label("Validation details", "Détails de validation")}</summary>
              <pre style={{ overflow: "auto" }}>{JSON.stringify(proposal.validation, null, 2)}</pre>
            </details>
          )}
          {proposal.status === "awaiting_approval" && proposal.verified_diff && (
            <>
              <dl style={{ overflowWrap: "anywhere" }}>
                {(decision?.project || proposal.project_path) && <>
                  <dt>{label("Project", "Projet")}</dt><dd>{decision?.project ?? proposal.project_path}</dd>
                </>}
                {decision?.status === "unpaired" && decision.public_key && <>
                  <dt>{label("Session public key", "Clé publique de session")}</dt>
                  <dd><code>{decision.public_key}</code></dd>
                </>}
                {decision?.user && <><dt>Session</dt><dd>{decision.user}</dd></>}
                <dt>{label("Target file", "Fichier cible")}</dt><dd>{proposal.file}</dd>
                <dt>Test</dt><dd>{proposal.test}</dd>
                <dt>SHA-256</dt><dd><code>{proposal.diff_sha256}</code></dd>
                <dt>{label("Approval expires", "Fin de validité")}</dt><dd>{proposal.approval_expires_at}</dd>
              </dl>
              <pre style={{ overflow: "auto", maxHeight: "24rem" }}>{proposal.verified_diff}</pre>
              {!busy && decision?.status === "awaiting_approval" && decision.ticket && decision.project && decision.user && (
                <div>
                  <button type="button" onClick={() => void approve()}>
                    {label("Approve this diff…", "Approuver ce diff…")}
                  </button>
                  <button type="button" onClick={() => setDecision({ status: "rejected" })}>
                    {label("Decline", "Refuser")}
                  </button>
                </div>
              )}
              {proposal.proposal_path && decision?.status !== "applied" && (
                <p>{label("Open this folder in Project Proposal in the Brain desktop app.",
                  "Dans le bureau Brain, ouvrez ce dossier depuis Proposition du projet.")}{" "}
                  <code style={{ overflowWrap: "anywhere" }}>{proposal.proposal_path}</code></p>
              )}
            </>
          )}
        </div>
      )}
    </section>
  );
}
