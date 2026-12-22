import {ArticleSources} from "../ResearchArticle";
import {checkedSimulation} from "../ResearchSimulation";
import {FocusPicker,publicAxes,LocalPicker, localMatches, type LocalDoc} from "../ResearchLocal";
import { ResearchReader } from "../ResearchReader";
import { Evidence, reportSections, type Dossier } from "../ResearchEvidence";
import { ResearchWatches } from "./ResearchWatches";
import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ResearchStarViz,
  type ResearchBranchViz,
  type ResearchPhase,
  type ResearchStepState,
} from "../components/ResearchStarViz";
import {
  downloadResearchReportHtml,
  exportResearchReportPdf,
  openResearchReportWindow,
  researchQualityNote,
  type ResearchReportDocument,
  type ResearchReportMeta,
} from "../researchReportExport";
import {
  loadResearchReportTheme,
  RESEARCH_REPORT_THEME_OPTIONS,
  saveResearchReportTheme,
  type ResearchReportTheme,
} from "../researchReportThemes";
import { InfoTip } from "../components/Tooltip";
import { useNotifyOnMessage } from "../notifications/useNotifyOnMessage";
import { useI18n } from "../useI18n";
import { researchQuality } from "../researchQuality";
import { RemoteConsentPicker, type RemoteConsent } from "../components/RemotePrivacy";

const LazyMarkdownContent = lazy(() => import("../MarkdownContent").then((m) => ({ default: m.default })));

const STORAGE_KEY = "akasha_deep_research_v2";
const MAX_HISTORY = 40;
const POLL_MS = 1500;

export type ReportMeta = ResearchReportMeta;

export type ResearchRun = {
  id: string;
  serverRunId?: string;
  localDocs?: LocalDoc[];
  analyzeLocal?: boolean;
  topic: string;
  maxRounds: number;
  createdAt: string;
  updatedAt: string;
  status: "running" | "complete" | "error" | "cancelled";
  branches: ResearchBranchViz[];
  evolvingReport?: string;
  reportMarkdown?: string;
  dossier?: Dossier;
  reportMeta?: ReportMeta;
  excerpts?: { url: string; text: string }[];
  searchDegraded?: boolean;
  diagnostics?: Record<string, number>;
  error?: string;
  pendingPermission?: RemoteConsent & { scope: string };
};

class ResearchPollingError extends Error {
  constructor(message: string, readonly run: ResearchRun) {
    super(message);
    this.name = "ResearchPollingError";
  }
}

type ServerRun = {
  id: string;
  topic: string;
  phase: string;
  round: number;
  max_rounds: number;
  branches: {
    id: string;
    label: string;
    status: string;
    sub_agents: { id: string; role: string; label: string; status: string }[];
  }[];
  evolving_report: string;
  report_markdown?: string | null;
  dossier?: Dossier;
  report_meta?: ReportMeta | null;
  findings?: { url: string; evidence?: string }[];
  search_degraded: boolean;
  diagnostics?: Record<string, number>;
  error?: string | null;
  pending_permission?: (RemoteConsent & { scope: string }) | null;
  finished_at?: string | null;
};

type ChatLaunch = {topic:string;rounds:number};
type Props = {
  chatLaunch?: ChatLaunch | null;
  onLaunchHandled?: () => void;
  onChatStarted?: (topic:string) => void;
  fetchEndpoint: (path: string, init?: RequestInit) => Promise<{ ok: boolean; status: number; text: string }>;
  locale: "fr" | "en";
  onDiscussReport?: (doc: ResearchReportDocument) => void;
};

function loadHistory(): ResearchRun[] {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as ResearchRun[];
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

function saveHistory(runs: ResearchRun[]) {
  const recent = runs.slice(0, MAX_HISTORY);
  do {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(recent, (k,v)=>k==="localDocs"?undefined:v));
      return;
    } catch { recent.pop(); }
  } while (recent.length);
}

function newId(): string {
  return `res_${Date.now()}_${Math.random().toString(36).slice(2, 9)}`;
}

function mapStepStatus(s: string): ResearchStepState {
  if (s === "running" || s === "done" || s === "error" || s === "pending") return s;
  return "pending";
}

function mapServerPhase(phase: string): ResearchPhase {
  const p = phase.toLowerCase();
  if (p === "planning") return "planning";
  if (p === "searching") return "searching";
  if (p === "reading") return "reading";
  if (p === "analyzing") return "analyzing";
  if (p === "writing") return "writing";
  if (p === "done") return "done";
  if (p === "error" || p === "cancelled") return "idle";
  return "steps";
}

function serverToRun(server: ServerRun, existing?: ResearchRun): ResearchRun {
  const status =
    server.phase === "done"
      ? "complete"
      : server.phase === "error"
        ? "error"
        : server.phase === "cancelled"
          ? "cancelled"
          : "running";

  return {
    id: existing?.id ?? server.id,
    serverRunId: server.id,
    topic: server.topic,
    maxRounds: server.max_rounds,
    createdAt: existing?.createdAt ?? new Date().toISOString(),
    updatedAt: new Date().toISOString(),
    status,
    branches: server.branches.map((b) => ({
      label: b.label,
      status: mapStepStatus(b.status),
      subAgents: b.sub_agents.map((a) => ({
        id: a.id,
        role: a.role,
        label: a.label,
        status: mapStepStatus(a.status),
      })),
    })),
    evolvingReport: server.evolving_report || undefined,
    reportMarkdown: server.report_markdown ?? undefined,
    dossier: server.report_meta ? undefined : server.dossier,
    analyzeLocal: status==="running"?existing?.analyzeLocal:undefined,
    localDocs: status==="running"?existing?.localDocs:undefined,
    reportMeta: server.report_meta && existing?.localDocs?.length && server.report_markdown && status==="complete"
      ? {...server.report_meta,localMatches:localMatches(existing.localDocs,reportSections(server.report_markdown,server.report_meta))}
      : server.report_meta ?? undefined,
    // Keep a bounded preview of source text, never an unfinished model draft.
    excerpts: status === "error" ? server.findings?.flatMap(({url, evidence}) => {
      if (!evidence?.trim() || url.length > 2048) return [];
      try {
        const page = new URL(url);
        if (!["http:", "https:"].includes(page.protocol) || page.username || page.password) return [];
      } catch { return []; }
      return [{url, text: evidence.length > 900 ? evidence.slice(0, 900) + "…" : evidence}];
    }).slice(0, 8) : undefined,
    searchDegraded: server.search_degraded,
    diagnostics: server.diagnostics,
    error: server.error ?? undefined,
    pendingPermission: server.pending_permission ?? undefined,
  };
}

function formatDaemonError(message: string, locale: "fr" | "en", run?: ResearchRun): string {
  const en = locale === "en";
  const lower = message.toLowerCase();
  const d = run?.diagnostics;
  const retained = d?.retained ?? run?.reportMeta?.sources?.length ?? 0;
  const empty = lower.includes("research_no_evidence");
  if (lower.includes("research_timeout") && retained > 0) return en
    ? `The research deadline expired before the report was ready. Sources retained: ${retained}.`
    : `Le délai de recherche a expiré avant la fin du rapport. Sources retenues : ${retained}.`;
  if (lower.includes("research_report_generation_failed") || (empty && retained > 0)) {
    const count = retained ? (en ? ` Sources retained: ${retained}.` : ` Sources retenues : ${retained}.`) : "";
    return (en ? "The final report could not be written from its sources."
      : "Le rapport final n’a pas pu être rédigé à partir des sources.") + count
      + (en ? " Retry with a narrower topic or check the model settings."
        : " Ciblez une question plus précise ou vérifiez les paramètres du modèle.");
  }
  if (empty) {
    const details = [en ? "No usable sources were found." : "Aucune source exploitable n’a été retenue."];
    if (run?.searchDegraded) details.push(en ? "Web search was unavailable." : "La recherche Web était indisponible.");
    if (d) {
      details.push(en
        ? `Queries: ${d.queries ?? 0}. Results: ${d.hits ?? 0}. Pages attempted: ${d.attempts ?? 0}.`
        : `Requêtes : ${d.queries ?? 0}. Résultats : ${d.hits ?? 0}. Tentatives de lecture : ${d.attempts ?? 0}.`);
      for (const [key, fr, english] of [
        ["search_failed", "Requêtes en échec", "Failed queries"],
        ["access_denied", "Accès refusés", "Access denied"],
        ["fetch_failed", "Pages inaccessibles", "Unreachable pages"],
        ["unreadable", "Pages illisibles ou trop courtes", "Unreadable or short pages"],
        ["irrelevant", "Résumés insuffisants ou hors sujet", "Insufficient or unrelated summaries"],
        ["extraction_failed", "Échecs d’analyse par le modèle", "Model extraction failures"],
        ["unverified", "Pages sans extrait vérifiable", "Pages without verifiable excerpts"],
      ]) {
        if (d[key]) details.push(en ? `${english}: ${d[key]}.` : `${fr} : ${d[key]}.`);
      }
    }
    if (d?.extraction_failed) details.push(en ? "Check the extraction model settings." : "Vérifiez la configuration du modèle d’analyse.");
    else if (run?.searchDegraded || d?.search_failed || d?.access_denied)
      details.push(en ? "Check web permissions in Settings." : "Vérifiez les autorisations Web dans Paramètres.");
    else if (d?.attempts) details.push(en ? "Try a direct link to a public page containing the answer."
      : "Ajoutez un lien direct vers une page publique qui traite de la question.");
    else details.push(en ? "Try fewer keywords or add a direct link." : "Essayez moins de mots-clés ou ajoutez un lien direct.");
    return details.join(" ");
  }
  if (lower.includes("timed out") || lower.includes("timeout") || lower.includes("time out")) {
    return en
      ? "Request timed out — use an external LLM in llm_router.yaml for faster research."
      : "Délai dépassé — configurez un LLM externe dans llm_router.yaml pour accélérer la recherche.";
  }
  return message;
}

function formatWhen(iso: string, locale: "fr" | "en"): string {
  try {
    return new Date(iso).toLocaleString(locale === "en" ? "en-GB" : "fr-FR", {
      dateStyle: "short",
      timeStyle: "short",
    });
  } catch {
    return iso;
  }
}

function phaseLabelKey(phase: ResearchPhase): string | null {
  switch (phase) {
    case "planning":
      return "research.phase.planning";
    case "searching":
      return "research.phase.searching";
    case "reading":
      return "research.phase.reading";
    case "analyzing":
      return "research.phase.analyzing";
    case "writing":
    case "synthesizing":
      return "research.phase.writing";
    default:
      return null;
  }
}

export function DeepResearchPanel({ fetchEndpoint, locale, onDiscussReport, chatLaunch, onLaunchHandled, onChatStarted }: Props) {
  const { t } = useI18n();
  const en = locale === "en";
  const [focus,setFocus]=useState<string[]>([]);
  const [analyzeLocal,setAnalyzeLocal]=useState(false);
  const [illustrating,setIllustrating]=useState(false);
  const [docs,setDocs]=useState<LocalDoc[]>([]);
  const [reading,setReading]=useState(false);
  const [topic, setTopic] = useState("");
  const [maxRounds, setMaxRounds] = useState(10);
  const [history, setHistory] = useState<ResearchRun[]>(() => loadHistory());
  const [selectedId, setSelectedId] = useState<string | null>(() => loadHistory()[0]?.id ?? null);
  const [activeRun, setActiveRun] = useState<ResearchRun | null>(null);
  const [phase, setPhase] = useState<ResearchPhase>("idle");
  const [loading, setLoading] = useState(false);
  const [remoteConsents, setRemoteConsents] = useState<RemoteConsent[]>([]);
  const [permissionBusy, setPermissionBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [apiReady, setApiReady] = useState<boolean | null>(null);
  const [reportTheme, setReportTheme] = useState<ResearchReportTheme>(() => loadResearchReportTheme());
  const [historyOpen, setHistoryOpen] = useState(() => {
    try {
      const raw = localStorage.getItem("akasha_research_history_open");
      if (raw === "0") return false;
      if (raw === "1") return true;
    } catch {
      /* ignore */
    }
    return loadHistory().length > 0;
  });
  const pollRef = useRef<ReturnType<typeof setInterval> | null>(null);
  const serverRunIdRef = useRef<string | null>(null);
  const autoOpenedReportIdsRef = useRef<Set<string>>(new Set());
  /** When true, do not auto-select the latest history run (user clicked "New research"). */
  const draftModeRef = useRef(false);

  const daemonOutdatedMsg = en
    ? "Research API unavailable — rebuild and restart the daemon (IterResearch routes)."
    : "API recherche indisponible — recompilez et redémarrez le daemon (routes IterResearch).";

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const res = await fetchEndpoint("/api/research/deep/start", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ topic: "" }),
        });
        if (cancelled) return;
        setApiReady(res.status === 400);
      } catch {
        if (!cancelled) setApiReady(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [fetchEndpoint]);

  useEffect(() => {
    return () => {
      if (pollRef.current) clearInterval(pollRef.current);
    };
  }, []);

  const persist = useCallback((runs: ResearchRun[]) => {
    setHistory(runs);
    saveHistory(runs);
  }, []);

  const reportExportBlocked = useCallback(() => {
    window.alert(t("research.report.popup_blocked"));
  }, [t]);

  const maybeAutoOpenReport = useCallback(
    (run: ResearchRun) => {
      const md = run.reportMarkdown?.trim();
      if (!md || run.status !== "complete" || researchQuality(md, run.reportMeta) !== "ready") return;
      const key = run.serverRunId ?? run.id;
      if (autoOpenedReportIdsRef.current.has(key)) return;
      autoOpenedReportIdsRef.current.add(key);
      const doc: ResearchReportDocument = {
        topic: run.topic,
        dateLabel: formatWhen(run.updatedAt || run.createdAt, locale),
        reportMarkdown: md,
        reportMeta: run.reportMeta,
        locale,
        displayTheme: reportTheme,
      };
      void openResearchReportWindow(doc).then((ok) => {
        if (!ok) reportExportBlocked();
      });
    },
    [locale, reportExportBlocked, reportTheme],
  );

  const upsertRun = useCallback(
    (run: ResearchRun) => {
      setHistory((prev) => {
        const next = [run, ...prev.filter((h) => h.id !== run.id)];
        saveHistory(next);
        return next;
      });
      setSelectedId(run.id);
      setActiveRun(run);
      maybeAutoOpenReport(run);
    },
    [maybeAutoOpenReport],
  );

  const selected = useMemo(() => {
    if (!selectedId) return null;
    if (activeRun?.id === selectedId) return activeRun;
    return history.find((h) => h.id === selectedId) ?? activeRun;
  }, [activeRun, history, selectedId]);

  const displayPhase: ResearchPhase = useMemo(() => {
    if (loading) return phase;
    if (selected?.status === "complete") return "done";
    if (selected?.status === "running") return phase;
    return "idle";
  }, [loading, phase, selected]);

  const phaseLabel = useMemo(() => {
    const key = phaseLabelKey(displayPhase);
    return key ? t(key) : null;
  }, [displayPhase, t]);

  useEffect(() => {
    if (draftModeRef.current) return;
    if (!selectedId && history.length > 0) setSelectedId(history[0].id);
  }, [history, selectedId]);

  const illustrate=useCallback(async(mapped:ResearchRun,serverRunId:string,consent:boolean)=>{
      if (mapped.status==="complete" && mapped.reportMeta && !mapped.reportMeta.excerpts_only && mapped.reportMeta.sources?.length) {
        const matches=consent ? mapped.reportMeta.localMatches?.filter(m=>m.section>=0)??[] : [];
        setIllustrating(true);
        try {
          const result=await fetchEndpoint("/api/research/deep/runs/"+encodeURIComponent(serverRunId)+"/illustrate",{
            method:"POST", headers:{"Content-Type":"application/json"},
            body:JSON.stringify({notes:matches.map(m=>m.text), local_consent:matches.length>0, topic:mapped.topic,markdown:mapped.reportMarkdown,sources:mapped.reportMeta.sources.map(s=>s.url)})
          });
          if(result.ok){
            const data=JSON.parse(result.text);
            const known=(url:string)=>/^https?:\/\//i.test(url)&&mapped.reportMeta?.sources.some(s=>s.url===url);
            if(data.motion && known(data.motion.url))mapped.reportMeta.motion=data.motion;
            if(Array.isArray(data.scenarios))mapped.reportMeta.scenarios=data.scenarios;
            const simulation=checkedSimulation(data.simulation);
            if(simulation&&known(simulation.url))mapped.reportMeta.simulation=simulation;
            if(Array.isArray(data.edges))mapped.reportMeta.edges=data.edges.filter((e:{url:string})=>known(e.url));
            if(Array.isArray(data.analyses))for(const item of data.analyses){
              if(Number.isInteger(item.note)&&matches[item.note]&&known(item.url)){matches[item.note].analysis=item;matches[item.note].unavailable=false;}
            }
          }
        } catch { /* The verified report and original excerpts remain usable. */ }
        finally {setIllustrating(false)}
        for(const m of matches)if(!m.analysis)m.unavailable=true;
      }
  },[fetchEndpoint]);

  const pollRun = useCallback(
    async (serverRunId: string, clientRun: ResearchRun) => {
      const res = await fetchEndpoint(`/api/research/deep/runs/${encodeURIComponent(serverRunId)}`);
      if (!res.ok) {
        throw new Error(`HTTP ${res.status}`);
      }
      const server = JSON.parse(res.text) as ServerRun;
      const mapped = serverToRun(server, clientRun);
      await illustrate(mapped,serverRunId,!!clientRun.analyzeLocal);
      upsertRun(mapped);
      setPhase(mapServerPhase(server.phase));
      return server;
    },
    [fetchEndpoint, upsertRun, illustrate],
  );

  const stopPolling = () => {
    if (pollRef.current) {
      clearInterval(pollRef.current);
      pollRef.current = null;
    }
  };

  const watchResearchRun = useCallback(
    (serverRunId: string, initialRun: ResearchRun): Promise<void> => {
      serverRunIdRef.current = serverRunId;
      let current = initialRun;
      let polling = false;
      let terminal = false;
      stopPolling();
      return new Promise<void>((resolve, reject) => {
        const tick = async () => {
          if (polling || terminal) return;
          polling = true;
          try {
            const server = await pollRun(serverRunId, current);
            current = serverToRun(server, current);
            if (server.phase === "done" || server.phase === "error" || server.phase === "cancelled") {
              terminal = true;
              stopPolling();
              if (server.phase === "error") {
                reject(new ResearchPollingError(server.error ?? (en ? "Research failed" : "Recherche échouée"), current));
              } else {
                if (server.phase === "done") setPhase("done");
                resolve();
              }
            }
          } catch (e) {
            terminal = true;
            stopPolling();
            reject(new ResearchPollingError(e instanceof Error ? e.message : String(e), current));
          } finally {
            polling = false;
          }
        };
        void tick();
        pollRef.current = setInterval(() => void tick(), POLL_MS);
      });
    },
    [pollRun, en],
  );

  /** After a full page reload, resume polling if a run was still in progress. */
  const resumeCheckedRef = useRef(false);
  useEffect(() => {
    if (resumeCheckedRef.current || pollRef.current) return;
    resumeCheckedRef.current = true;
    const running = loadHistory().find((h) => h.status === "running" && h.serverRunId);
    if (!running?.serverRunId) return;

    draftModeRef.current = false;
    setSelectedId(running.id);
    setActiveRun(running);
    setTopic(running.topic);
    setMaxRounds(running.maxRounds ?? 10);
    setLoading(true);
    setErr(null);
    setPhase("planning");

    void watchResearchRun(running.serverRunId, running)
      .catch((e) => {
        const message = formatDaemonError(e instanceof Error ? e.message : String(e), locale, e instanceof ResearchPollingError ? e.run : undefined);
        setErr(message);
        upsertRun({
          ...(e instanceof ResearchPollingError ? e.run : running),
          updatedAt: new Date().toISOString(),
          status: "error",
          error: message,
        });
        setPhase("idle");
      })
      .finally(() => {
        setLoading(false);
        stopPolling();
      });
  }, [locale, upsertRun, watchResearchRun]);

  const cancelRun = async () => {
    const sid = serverRunIdRef.current;
    if (!sid) return;
    setErr(null);
    try {
      const res = await fetchEndpoint(`/api/research/deep/runs/${encodeURIComponent(sid)}/cancel`, { method: "POST" });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      // The watcher must receive and persist the terminal snapshot before it
      // resolves. Stopping it here left history running and its promise pending.
    } catch {
      setErr(en
        ? "Cancellation could not be confirmed. Research is still being tracked; try cancelling again."
        : "L’annulation n’a pas pu être confirmée. Le suivi de la recherche continue ; réessayez d’annuler.");
    }
  };

  const run = async (launch?:ChatLaunch) => {
    const trimmed = (launch?.topic ?? topic).trim();
    const rounds = launch?.rounds ?? maxRounds;
    if (!trimmed) return;

    draftModeRef.current = false;
    const runId = newId();
    const now = new Date().toISOString();
    let current: ResearchRun = {
      id: runId,
      localDocs: launch ? [] : docs,
      analyzeLocal: launch ? false : analyzeLocal,
      topic: trimmed,
      maxRounds: rounds,
      createdAt: now,
      updatedAt: now,
      status: "running",
      branches: [],
    };
    upsertRun(current);
    setLoading(true);
    setErr(null);
    setPhase("planning");
    serverRunIdRef.current = null;
    stopPolling();

    try {
      const startRes = await fetchEndpoint("/api/research/deep/start", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ topic: trimmed, focus:launch?[]:publicAxes(docs,trimmed).map(([id])=>id).filter(id=>focus.includes(id)), max_rounds: rounds, max_time_secs: 1200, remote_consents: launch?[]:remoteConsents }),
      });
      if (startRes.status === 404) {
        setApiReady(false);
        throw new Error(daemonOutdatedMsg);
      }
      if (!startRes.ok) {
        throw new Error(`HTTP ${startRes.status}`);
      }
      const { run_id: serverRunId } = JSON.parse(startRes.text) as { run_id: string };
      setFocus([]);
      setDocs([]);
      setAnalyzeLocal(false);
      if(launch)onChatStarted?.(trimmed);
      current = { ...current, serverRunId };
      upsertRun(current);

      await watchResearchRun(serverRunId, current);
    } catch (e) {
      const message = formatDaemonError(e instanceof Error ? e.message : String(e), locale, e instanceof ResearchPollingError ? e.run : undefined);
      setErr(message);
      current = {
        ...(e instanceof ResearchPollingError ? e.run : current),
        updatedAt: new Date().toISOString(),
        status: "error",
        error: message,
      };
      upsertRun(current);
      setPhase("idle");
    } finally {
      setRemoteConsents([]);
      setLoading(false);
      stopPolling();
    }
  };

  // A chat launch is a single explicit action, including under StrictMode.
  const consumedLaunch=useRef<ChatLaunch|null>(null);
  useEffect(()=>{
    if(!chatLaunch || consumedLaunch.current===chatLaunch || apiReady===null)return;
    consumedLaunch.current=chatLaunch;
    onLaunchHandled?.();
    if(loading || reading || serverRunIdRef.current && pollRef.current){
      setErr(en?"A research task is already active. Your chat draft is unchanged.":"Une recherche est déjà en cours. Votre brouillon reste disponible dans le chat.");
      return;
    }
    setTopic(chatLaunch.topic);
    setMaxRounds(chatLaunch.rounds);
    setDocs([]);setAnalyzeLocal(false);setFocus([]);setRemoteConsents([]);
    if(apiReady)void run(chatLaunch);
    else setErr(daemonOutdatedMsg);
  },[chatLaunch,apiReady,loading,reading,onLaunchHandled]);

  const deleteRun = (id: string) => {
    const next = history.filter((h) => h.id !== id);
    persist(next);
    if (selectedId === id) {
      if (activeRun?.id === id) setActiveRun(null);
      if (draftModeRef.current || next.length === 0) {
        setSelectedId(null);
      } else {
        setSelectedId(next[0].id);
      }
    }
  };

  const report = selected?.reportMarkdown ?? "";
  const sections = useMemo(() => reportSections(report, selected?.reportMeta), [report, selected?.reportMeta]);
  const quality = researchQuality(report, selected?.reportMeta);
  const evolving = selected?.evolvingReport ?? "";

  const reportDoc: ResearchReportDocument | null = useMemo(() => {
    if (!report.trim() || !selected) return null;
    const dateIso = selected.updatedAt || selected.createdAt;
    return {
      topic: selected.topic,
      dateLabel: formatWhen(dateIso, locale),
      reportMarkdown: report,
      reportMeta: selected.reportMeta,
      locale,
      displayTheme: reportTheme,
    };
  }, [report, selected, locale, reportTheme]);

  const startNewResearch = () => {
    draftModeRef.current = true;
    stopPolling();
    serverRunIdRef.current = null;
    setLoading(false);
    setSelectedId(null);
    setActiveRun(null);
    setTopic("");
    setMaxRounds(10);
    setErr(null);
    setPhase("idle");
  };

  const selectHistoryRun = (h: ResearchRun) => {
    draftModeRef.current = false;
    setSelectedId(h.id);
    setActiveRun(null);
    setTopic(h.topic);
    setMaxRounds(h.maxRounds ?? 10);
    setErr(null);
    setPhase(h.status === "complete" ? "done" : h.status === "running" ? "steps" : "idle");
  };

  const onOpenReportWindow = useCallback(() => {
    if (!reportDoc) return;
    void openResearchReportWindow(reportDoc).then((ok) => {
      if (!ok) reportExportBlocked();
    });
  }, [reportDoc, reportExportBlocked]);

  const onExportHtml = useCallback(() => {
    if (!reportDoc) return;
    void downloadResearchReportHtml(reportDoc);
  }, [reportDoc]);

  const onExportPdf = useCallback(() => {
    if (!reportDoc) return;
    void exportResearchReportPdf(reportDoc, {
      hint: t("research.report.print_hint"),
      buttonLabel: t("research.report.print_button"),
    }).then((ok) => {
      if (!ok) reportExportBlocked();
    });
  }, [reportDoc, t, reportExportBlocked]);

  const inDraft = selectedId === null;
  const branches = inDraft ? [] : (selected?.branches ?? []);
  const reportReady = !inDraft && selected?.status === "complete" && quality !== "empty" && !loading;
  const reportError = !inDraft
    ? err || (!loading ? selected?.error || (selected?.status === "complete" && quality === "empty" ? "research_no_evidence" : null) : null)
    : null;

  useNotifyOnMessage(err, "error", t("tabs.research"));
  useNotifyOnMessage(
    !inDraft && selected?.error && !loading ? selected.error : null,
    "error",
    t("tabs.research"),
  );
  useNotifyOnMessage(apiReady === false ? daemonOutdatedMsg : null, "warning", t("tabs.research"));

  const toggleHistory = (open: boolean) => {
    setHistoryOpen(open);
    try {
      localStorage.setItem("akasha_research_history_open", open ? "1" : "0");
    } catch {
      /* ignore */
    }
  };

  const historyList = (
    <>
      {history.length === 0 ? (
        <p className="muted research-history-empty">{t("research.history_empty")}</p>
      ) : (
        <ul className="research-history-list">
          {history.map((h) => (
            <li key={h.id}>
              <button
                type="button"
                className={`research-history-item ${!inDraft && selectedId === h.id ? "active" : ""} research-history-item-${h.status}`}
                onClick={() => selectHistoryRun(h)}
              >
                <span className="research-history-title">
                  {h.reportMeta?.report_title?.trim() || h.topic}
                </span>
                <span className="research-history-meta">
                  {formatWhen(h.updatedAt, locale)}
                  {h.reportMeta
                    ? ` · ${h.reportMeta.rounds}/${h.maxRounds} ${en ? "rounds" : "tours"} · ${h.reportMeta.word_count} ${en ? "words" : "mots"}`
                    : ` · max ${h.maxRounds} ${en ? "rounds" : "tours"}`}
                  {h.status === "running" ? (en ? " · running" : " · en cours") : null}
                  {h.status === "error" ? (en ? " · error" : " · erreur") : null}
                  {h.status === "cancelled" ? (en ? " · cancelled" : " · annulée") : null}
                  {h.status === "complete" && researchQuality(h.reportMarkdown, h.reportMeta) !== "ready"
                    ? (en ? " · check coverage" : " · couverture à vérifier") : null}
                </span>
              </button>
              <button
                type="button"
                className="research-history-delete"
                aria-label={en ? "Delete" : "Supprimer"}
                onClick={() => deleteRun(h.id)}
              >
                ×
              </button>
            </li>
          ))}
        </ul>
      )}
    </>
  );

  return (
    <section className="workspace-panel research-panel">
      <div className={`research-layout${historyOpen ? " research-layout--history-open" : ""}`}>
        {historyOpen ? (
          <aside className="research-history-col" aria-label={t("research.history_title")}>
            <div className="research-history-head">
              <h3>{t("research.history_title")}</h3>
              <button
                type="button"
                className="research-history-toggle btn-secondary"
                onClick={() => toggleHistory(false)}
                aria-label={t("research.hide_history")}
                title={t("research.hide_history")}
              >
                ◀
              </button>
            </div>
            <div className="research-history-col-body">{historyList}</div>
          </aside>
        ) : null}

        <div className="research-content">
          <header className="research-main-head">
            <div className="research-main-head-actions">
              {!historyOpen ? (
                <button
                  type="button"
                  className="btn-secondary research-history-show-btn"
                  onClick={() => toggleHistory(true)}
                  aria-label={t("research.show_history")}
                >
                  {t("research.show_history")}
                  {history.length > 0 ? (
                    <span className="research-history-fold-count">{history.length}</span>
                  ) : null}
                </button>
              ) : null}
              <button
                type="button"
                className="btn-primary research-new-btn-main"
                onClick={startNewResearch}
                disabled={loading}
              >
                {t("research.new_research")}
              </button>
              {reportReady ? (
                <div
                  className="research-report-toolbar"
                  role="toolbar"
                  aria-label={t("research.report.actions_label")}
                >
                  <button
                    type="button"
                    className="btn-secondary"
                    onClick={onOpenReportWindow}
                  >
                    {t("research.report.reopen")}
                  </button>
                  <button
                    type="button"
                    className="btn-secondary"
                    onClick={onExportHtml}
                  >
                    {t("research.report.export_html")}
                  </button>
                  <button
                    type="button"
                    className="btn-secondary"
                    onClick={onExportPdf}
                  >
                    {t("research.report.export_pdf")}
                  </button>
                  {onDiscussReport && reportDoc ? (
                    <button
                      type="button"
                      className="btn-secondary"
                      onClick={() => onDiscussReport({...reportDoc,reportMeta:reportDoc.reportMeta && {...reportDoc.reportMeta,localMatches:undefined,edges:undefined}})}
                    >
                      {en ? "Discuss in chat" : "Discuter dans le chat"}
                    </button>
                  ) : null}
                </div>
              ) : null}
            </div>
            <div className="research-main-head-meta">
              <label className="research-theme-field">
                <span>{t("research.report.theme_label")}</span>
                <select
                  value={reportTheme}
                  onChange={(e) => {
                    const next = e.target.value as ResearchReportTheme;
                    setReportTheme(next);
                    saveResearchReportTheme(next);
                  }}
                  aria-label={t("research.report.theme_label")}
                >
                  {RESEARCH_REPORT_THEME_OPTIONS.map((opt) => (
                    <option key={opt.id} value={opt.id}>
                      {en ? opt.labelEn : opt.labelFr}
                    </option>
                  ))}
                </select>
              </label>
              {reportReady ? (
                <p className="research-report-ready-hint muted">{quality === "limited"
                  ? (en ? "Partial report — check the evidence limitations below." : "Rapport partiel — consultez les limites des sources ci-dessous.")
                  : (en ? "Report available below. You can also open it in a separate window or export it." : "Rapport disponible ci-dessous. Vous pouvez aussi l’ouvrir dans une fenêtre ou l’exporter.")}</p>
              ) : null}
            </div>
          </header>
          {selected?.status==="complete" && selected.serverRunId && selected.reportMeta?.localMatches?.some(m=>m.section>=0&&!m.analysis) &&
            <button type="button" className="btn-secondary" disabled={illustrating||loading} onClick={async()=>{
              const updated=structuredClone(selected);
              await illustrate(updated,selected.serverRunId!,true);
              upsertRun(updated);
            }}>{illustrating?(en?"Analyzing…":"Analyse en cours…"):(en?"Analyze excerpts with local Ollama":"Analyser les extraits avec Ollama local")}</button>}
          {reportError && <p role="alert" className="research-result-notice">{formatDaemonError(reportError, locale, selected ?? undefined)}</p>}
          {reportError && selected?.excerpts?.length ? <section className="research-report-preview">
            <h3>{en ? "Original excerpts" : "Extraits originaux"}</h3>
            <p>{en ? "Up to eight pages are shown. Check each excerpt in context."
              : "Aperçu de huit pages au maximum. Vérifiez chaque extrait dans son contexte."}</p>
            {selected.excerpts.map(({url, text}, index) => <details key={url} open={index === 0}>
              <summary style={{overflowWrap: "anywhere"}}>{url}</summary>
              <blockquote style={{whiteSpace: "pre-wrap", overflowWrap: "anywhere"}}>{text}</blockquote>
              {/^https?:\/\//i.test(url) && <a href={url} target="_blank" rel="noopener noreferrer">{en ? "Open source" : "Consulter la source"}</a>}
            </details>)}
          </section> : null}

          {reportReady && quality === "limited" && <details className="research-result-notice" open={selected?.reportMeta?.excerpts_only || undefined}>
            <summary>{selected?.reportMeta?.excerpts_only
              ? (en ? "The draft could not be verified. Only original excerpts and their links are shown."
                : "La synthèse n’a pas pu être vérifiée. Seuls les extraits originaux et leurs liens sont affichés.")
              : (en ? "Check the coverage of this report." : "Vérifiez la couverture du rapport.")}</summary>
            {!selected?.reportMeta?.excerpts_only && !!selected?.reportMeta?.quality_warnings?.length &&
              <ul>{selected.reportMeta.quality_warnings.map((note, i) => <li key={i}>{researchQualityNote(note, en)}</li>)}</ul>}
            <p>{en ? "Sources retained" : "Sources retenues"} : {selected?.reportMeta?.sources?.length ?? 0}</p>
            {selected?.reportMeta?.search_degraded && <p>{selected.reportMeta.sources.length > 0
              ? (en ? "Search providers unavailable: report based on pages read directly." : "Moteurs indisponibles : rapport fondé sur les pages lues directement.")
              : (en ? "Web search unavailable: model knowledge only." : "Recherche Web indisponible : connaissances du modèle uniquement.")}</p>}
          </details>}
          {reportReady && <section className="research-report-preview" aria-label={en ? "Research report" : "Rapport de recherche"}>
            <Suspense fallback={<p role="status">{en ? "Loading report…" : "Chargement du rapport…"}</p>}>
              <ResearchReader topic={selected?.topic??""} sections={sections} meta={selected?.reportMeta} en={en}
                render={body=><LazyMarkdownContent researchDiagrams>{body}</LazyMarkdownContent>}
                explore={({title,cited})=>{
                  const context = selected?.topic.replace(/https?:\/\/\S+/g, "").trim();
                  startNewResearch();
                  setTopic([en ? "Explore in depth" : "Approfondir", title, context, ...cited.map(s => s.url)].join("\n"));
                }}/>
            </Suspense>
          </section>}
          {!inDraft && <Evidence data={selected?.reportMeta?.dossier ?? selected?.dossier} en={en}/>}
          {reportReady&&<ArticleSources meta={selected?.reportMeta} en={en}/>}
          <ResearchWatches request={fetchEndpoint} runId={reportReady ? selected?.serverRunId : undefined} en={en}/>
          {!inDraft && selected?.searchDegraded ? (
            <p className="research-degraded-hint muted" role="status">{en ? "Discovery of new pages is unavailable." : "La recherche de nouvelles pages est indisponible."}</p>
          ) : null}
          {loading ? (
            <p className="research-slow-hint muted">
              {t("research.slow_hint")}
              {!inDraft ? (
                <span className="research-background-hint"> {t("research.background_hint")}</span>
              ) : null}
            </p>
          ) : null}

          <label className="settings-field">
            <span>
              {t("research.topic_label")}
              <InfoTip label={t("research.topic_label")} content={t("research.hero")} />
            </span>
            <textarea aria-label={en?"Research topic":"Sujet de recherche"} value={topic} onChange={(e) => {setFocus([]);setTopic(e.target.value)}} rows={3} disabled={loading} />
          </label>
          {loading && activeRun?.pendingPermission ? <section className="remote-privacy" aria-label={en ? "Source permission" : "Autorisation de la source"}>
            <p role="status">{en ? "Research is waiting for permission to open this source." : "La recherche attend votre accord pour consulter cette source."}</p>
            <p>{activeRun.pendingPermission.recipient}<br />{en ? "Only the page address is sent. Research resumes automatically after approval." : "Seule l’adresse de la page est transmise. La recherche reprend automatiquement après votre accord."}</p>
            <button type="button" className="btn-secondary" disabled={permissionBusy} onClick={() => {
              const permission = activeRun.pendingPermission!;
              setPermissionBusy(true);
              void fetchEndpoint("/api/permissions/remote", { method: "POST", body: JSON.stringify({ confirmed: true, scope: permission.scope, consents: [{ recipient: permission.recipient, data_classes: permission.data_classes }] }) })
                .then(result => { if (!result.ok) throw new Error("permission failed"); })
                .catch(() => setErr(en ? "Permission could not be saved. Retry or cancel this research." : "L’autorisation n’a pas pu être enregistrée. Réessayez ou annulez cette recherche."))
                .finally(() => setPermissionBusy(false));
            }}>{en ? "Allow this source for this research" : "Autoriser cette source pour cette recherche"}</button>
            <button type="button" className="btn-secondary" disabled={permissionBusy} onClick={() => {
              setPermissionBusy(true);
              void fetchEndpoint(`/api/research/deep/runs/${activeRun.serverRunId}/allow-all-sources`, {
                method: "POST", body: JSON.stringify({ confirmed: true }),
              })
                .then(result => { if (!result.ok) throw new Error("permission failed"); })
                .catch(() => setErr(en ? "Could not allow all sources." : "Impossible d’autoriser toutes les sources."))
                .finally(() => setPermissionBusy(false));
            }}>{en ? "Allow all sources for this research only" : "Autoriser toutes les sources pour cette recherche"}</button>
            <p>{en ? "Includes sites discovered later. Only page addresses are authorized." : "Inclut les sites découverts ensuite. Seules les adresses des pages sont autorisées."}</p>
            <button type="button" className="btn-secondary" disabled={permissionBusy} onClick={() => {
              setPermissionBusy(true);
              void fetchEndpoint(`/api/research/deep/runs/${activeRun.serverRunId}/authorized-only`, { method: "POST" })
                .then(result => { if (!result.ok) throw new Error("permission failed"); })
                .catch(() => setErr(en ? "Could not limit this research to authorized sites." : "Impossible de limiter cette recherche aux sites autorisés."))
                .finally(() => setPermissionBusy(false));
            }}>{en ? "Continue with authorized sites only" : "Continuer avec les sites déjà autorisés"}</button>
          </section> : null}
          {illustrating && <p role="status">{en?"Drawing the diagram and cross-checking selected evidence…":"Création du schéma et rapprochement des sources sélectionnées…"}</p>}
          <LocalPicker analyze={analyzeLocal} setAnalyze={setAnalyzeLocal} fetchEndpoint={fetchEndpoint} en={en} docs={docs} disabled={loading||reading} change={next=>{setFocus([]);setDocs(next);if(!next.length)setAnalyzeLocal(false)}} busy={setReading}/>
          <FocusPicker docs={docs} topic={topic} disabled={loading||reading} selected={focus} change={setFocus} en={en}/>
          <RemoteConsentPicker fetchEndpoint={fetchEndpoint} value={remoteConsents} onChange={setRemoteConsents} disabled={loading} locale={locale} />
          <div className="research-actions">
            <button
              type="button"
              className="btn-primary"
              onClick={() => void run()}
              disabled={reading || loading || !topic.trim() || apiReady === false}
            >
              {loading
                ? phaseLabel ?? (en ? "Researching…" : "Recherche…")
                : en
                  ? "Run research"
                  : "Lancer la recherche"}
            </button>
            {loading ? (
              <button type="button" className="btn-secondary" onClick={() => void cancelRun()}>
                {en ? "Cancel" : "Annuler"}
              </button>
            ) : null}
          </div>
          <details className="research-advanced">
            <summary>{en ? "Research options" : "Options de recherche"}</summary>
            <p className="muted">{en ? "Limit how many rounds the research can run." : "Limiter le nombre d’étapes de la recherche."}</p>
          <label className="settings-field research-max-rounds-field">
            <span className="research-max-rounds-label">
              {t("research.max_rounds_label")}
              <button
                type="button"
                className="research-field-tip"
                title={t("research.max_rounds_help")}
                aria-label={t("research.max_rounds_help")}
              >
                ?
              </button>
            </span>
            <input
              type="number"
              min={1}
              max={16}
              value={maxRounds}
              onChange={(e) => setMaxRounds(Math.min(16, Math.max(1, Number(e.target.value) || 10)))}
              disabled={loading}
              aria-describedby="research-max-rounds-help"
            />
            <span id="research-max-rounds-help" className="sr-only">
              {t("research.max_rounds_help")}
            </span>
            {selected?.reportMeta && !loading ? (
              <span className="research-max-rounds-used muted">
                {en
                  ? `Last run: ${selected.reportMeta.rounds} of ${selected.maxRounds} rounds used`
                  : `Dernière recherche : ${selected.reportMeta.rounds} / ${selected.maxRounds} tours utilisés`}
              </span>
            ) : null}
          </label>
          </details>
          {loading && <ResearchStarViz
            branches={branches}
            phase={inDraft && !loading ? "idle" : displayPhase}
            phaseLabel={inDraft && !loading ? undefined : (phaseLabel ?? undefined)}
            topic={loading ? topic.trim() : inDraft ? undefined : selected?.topic}
          />}

          {branches.length > 0 ? (
            <ol className="research-step-list">
              {branches.map((b, i) => (
                <li key={i} className={`research-step-item research-step-${b.status}`}>
                  <span className="research-step-badge">{i + 1}</span>
                  <span className="research-step-label">{b.label}</span>
                  {b.subAgents && b.subAgents.length > 0 ? (
                    <ul className="research-subagent-list">
                      {b.subAgents.map((a) => (
                        <li key={a.id} className={`research-subagent research-subagent-${a.status}`}>
                          <span className={`research-subagent-role research-subagent-role-${a.role}`}>
                            {t(`research.role.${a.role}`)}
                          </span>
                          <span className="research-subagent-label">{a.label}</span>
                        </li>
                      ))}
                    </ul>
                  ) : null}
                </li>
              ))}
            </ol>
          ) : null}

          {evolving && loading ? (
            <details className="research-evolving">
              <summary>{t("research.evolving_summary")}</summary>
              <div className="research-evolving-body markdown-rendered">
                <Suspense fallback={<span>…</span>}>
                  <LazyMarkdownContent>{evolving}</LazyMarkdownContent>
                </Suspense>
              </div>
            </details>
          ) : null}


        </div>
      </div>
    </section>
  );
}
