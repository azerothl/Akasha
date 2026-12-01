import { useState } from "react";

type Reply = { ok: boolean; text: string };
type Props = {
  locale: "fr" | "en";
  request: (method: string, path: string, body?: string) => Promise<Reply>;
};
type Proposal = {
  proposal_id?: string;
  status?: string;
  file?: string;
  test?: string;
  validation?: string | Record<string, unknown>;
  verified_diff?: string;
  diff_sha256?: string;
  approval_expires_at?: string;
  proposal_path?: string;
  error?: { message?: string };
};
type ToolReply = {
  result?: { isError?: boolean; content?: { text?: string }[]; structuredContent?: Proposal };
  error?: { message?: string };
};

const server = "akasha_brain";

export function BrainPilotPanel({ locale, request }: Props) {
  const fr = locale === "fr";
  const [connected, setConnected] = useState(false);
  const [busy, setBusy] = useState(false);
  const [target, setTarget] = useState("");
  const [test, setTest] = useState("");
  const [inputs, setInputs] = useState("");
  const [replacement, setReplacement] = useState("");
  const [proposalId, setProposalId] = useState("");
  const [proposal, setProposal] = useState<Proposal>();
  const [error, setError] = useState("");

  async function post(path: string, body: object) {
    const response = await request("POST", "/api/mcp/runtime/" + path, JSON.stringify(body));
    const result = JSON.parse(response.text);
    if (!response.ok) throw new Error(result.detail ?? result.error ?? response.text);
    return result;
  }

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError("");
    try {
      await action();
    } catch (problem) {
      setError(problem instanceof Error ? problem.message : String(problem));
    } finally {
      setBusy(false);
    }
  }

  async function call(name: "project_prepare" | "project_status", args: object) {
    const reply: ToolReply = await post("tools/call", { server, name, arguments: args });
    const result = reply.result?.structuredContent;
    if (reply.result?.isError || !result?.status) {
      throw new Error(reply.error?.message ?? reply.result?.content?.[0]?.text
        ?? (fr ? "Réponse Brain invalide." : "Invalid Brain response."));
    }
    return result;
  }

  return (
    <details>
      <summary>Akasha Brain</summary>
      <p>{fr
        ? "Configurez le serveur MCP local akasha_brain pour un dossier autorisé. Les tests de modification exigent Windows Sandbox."
        : "Configure the local MCP server akasha_brain for an authorized folder. Change tests require Windows Sandbox."}</p>
      <button type="button" disabled={busy} onClick={() => void run(async () => {
        setConnected(false);
        const result = await post("stdio/start", { server });
        if (result.discovery_error) throw new Error(result.discovery_error);
        setConnected(true);
      })}>{connected ? (fr ? "Reconnecter Brain" : "Reconnect Brain") : (fr ? "Connecter Brain" : "Connect Brain")}</button>
      <form onSubmit={event => {
        event.preventDefault();
        void run(async () => {
          setProposal(undefined);
          setProposalId("");
          const result = await call("project_prepare", {
            target, test, replacement, inputs: inputs.split("\n").map(line => line.trim()).filter(Boolean),
          });
          setProposalId(result.proposal_id ?? "");
          setProposal(result);
        });
      }}>
        <fieldset disabled={busy || !connected}>
          <label>{fr ? "Fichier à modifier" : "Target file"} <input required value={target} onChange={event => setTarget(event.target.value)} /></label>
          <label>{fr ? "Fichier de test Python" : "Python test file"} <input required value={test} onChange={event => setTest(event.target.value)} /></label>
          <label>{fr ? "Entrées du test (une par ligne)" : "Test inputs (one per line)"} <textarea value={inputs} onChange={event => setInputs(event.target.value)} /></label>
          <label>{fr ? "Contenu de remplacement" : "Replacement content"} <textarea value={replacement} onChange={event => setReplacement(event.target.value)} /></label>
          <button type="submit">{fr ? "Tester dans Brain" : "Test in Brain"}</button>
        </fieldset>
      </form>
      <label>{fr ? "Identifiant de proposition" : "Proposal ID"} <input value={proposalId} onChange={event => {
        setProposalId(event.target.value);
        setProposal(undefined);
      }} /></label>
      <button type="button" disabled={busy || !connected || !proposalId.trim()} onClick={() => void run(async () => {
        setProposal(await call("project_status", { proposal_id: proposalId.trim() }));
      })}>{fr ? "Actualiser le statut" : "Refresh status"}</button>
      {error && <p role="alert">{error}</p>}
      {proposal && <div aria-live="polite">
        <p>{proposal.status === "awaiting_approval" ? (fr ? "Test réussi. Approbation attendue dans Brain." : "Test passed. Awaiting approval in Brain.") : proposal.status}</p>
        {proposal.error?.message && <p>{proposal.error.message}</p>}
        {proposal.file && <p>{proposal.file} · {proposal.test}</p>}
        {proposal.validation && <pre>{JSON.stringify(proposal.validation, null, 2)}</pre>}
        {proposal.verified_diff && <pre>{proposal.verified_diff}</pre>}
        {proposal.diff_sha256 && <p>SHA-256 <code>{proposal.diff_sha256}</code></p>}
        {proposal.proposal_path && <label>{fr ? "Ouvrir ce dossier dans Proposition du projet, dans le bureau Brain" : "Open this folder in Project Proposal in the Brain desktop"}
          <input readOnly value={proposal.proposal_path} onFocus={event => event.target.select()} />
        </label>}
      </div>}
    </details>
  );
}
