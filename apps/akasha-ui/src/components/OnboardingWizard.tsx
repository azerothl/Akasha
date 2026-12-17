import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useFocusScope } from "../hooks/useFocusScope";
import { ConsumerOnboardingWizard } from "./ConsumerOnboardingWizard";
import type { PrivacyFetch } from "./RemotePrivacy";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { E2E_WEB, e2eDaemonGetJson } from "../e2eDaemon";
import { DAEMON_PORT } from "../daemonPort";
import { FusionIcon, FusionMark } from "./FusionMark";
import "./fusionOnboarding.css";

const WIZARD_DONE_KEY = "akasha_setup_wizard_done";

type Props = {
  locale: "fr" | "en";
  daemonOk: boolean;
  onComplete: () => void;
  t: (key: string) => string;
  fetchEndpoint?: PrivacyFetch;
};

type EmbeddedStatus = {
  embedded_available?: boolean;
  embedded_loaded?: boolean;
  backend?: string | null;
  device?: string | null;
  hint?: string;
  compiled_backends?: string[];
  model_path?: string | null;
  llama_cpp_compiled?: boolean;
  gguf_present?: boolean;
  ready_for_chat?: boolean;
  action?: string | null;
  hardware_tier?: string | null;
  recommended_model_id?: string | null;
  active_engine_policy?: string | null;
  calibration_done?: boolean;
  last_bench_tok_per_s?: number | null;
};

// An installed backend awaiting a model download still supports setup.
function lacksEmbeddedEngine(status: EmbeddedStatus | null) {
  return status?.embedded_available === false && status.compiled_backends?.length === 0;
}

type ManifestModel = {
  id: string;
  label: string;
  label_en?: string;
  label_fr?: string;
  size_bytes_hint?: number;
};

type DownloadProgress = {
  state: string;
  percent?: number;
  error?: string | null;
};

type CalibrateProgress = {
  state: string;
  percent?: number;
  current?: number;
  total?: number;
  current_config?: string | null;
  error?: string | null;
  winner?: {
    model_id: string;
    n_gpu_layers: number;
    backend: string;
    tok_per_s: number;
    device: string;
  } | null;
};

type HardwareInfo = {
  profile?: { tier_id?: string; ram_gb?: number; vram_mb?: number | null; gpu_name?: string | null };
  models_for_tier?: string[];
};

export function readSetupWizardPending(): boolean {
  try {
    return localStorage.getItem(WIZARD_DONE_KEY) !== "1";
  } catch {
    return true;
  }
}

export function markSetupWizardDone(): void {
  try {
    localStorage.setItem(WIZARD_DONE_KEY, "1");
    localStorage.setItem("akasha_onboarding_dismissed", "1");
  } catch {
    /* ignore */
  }
}

export function OnboardingWizard(props: Props) {
  const [consumer, setConsumer] = useState(false);
  const [checked, setChecked] = useState(!props.fetchEndpoint);
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    if (!props.fetchEndpoint) return;
    let disposed=false;
    let timer: number;
    props.fetchEndpoint("/api/privacy").then((result) => {
      if (!result.ok) throw new Error("edition detection unavailable");
      const edition=JSON.parse(result.text).consumer_beta_build;
      if (typeof edition !== "boolean") throw new Error("edition detection invalid");
      if (!disposed) {setConsumer(edition);setChecked(true);}
    }).catch(() => {if (!disposed) timer=window.setTimeout(()=>setRetry(value=>value+1),1500);});
    return () => { disposed=true;window.clearTimeout(timer); };
  }, [props.fetchEndpoint,props.daemonOk,retry]);
  if (!checked) return <PendingSetup {...props} />;
  if (consumer && props.fetchEndpoint) return <ConsumerOnboardingWizard locale={props.locale} daemonOk={props.daemonOk} fetchEndpoint={props.fetchEndpoint} onComplete={() => { markSetupWizardDone(); props.onComplete(); }} onDismiss={props.onComplete} />;
  return <LegacyOnboardingWizard {...props} />;
}

function PendingSetup({ locale, onComplete, t }: Props) {
  const dialogRef = useRef<HTMLDivElement>(null);
  useFocusScope(dialogRef, true, onComplete, { inertOutside: true });
  return createPortal(
    <div ref={dialogRef} tabIndex={-1} className="human-input-overlay onboarding-overlay"
      role="dialog" aria-modal="true" aria-labelledby="onboarding-title">
      <div className="human-input-modal onboarding-wizard-modal">
        <div className="onboarding-wizard-header">
          <FusionMark />
          <h2 id="onboarding-title" tabIndex={-1} data-initial-focus>{t("onboarding.title")}</h2>
        </div>
        <p role="status">
          {locale === "en" ? "Preparing setup. Waiting for Akasha…" : "Préparation du démarrage. En attente d’Akasha…"}
        </p>
        <button type="button" className="btn-secondary" onClick={onComplete}>
          {locale === "en" ? "Finish setup later" : "Terminer le démarrage plus tard"}
        </button>
      </div>
    </div>,
    document.body,
  );
}

function LegacyOnboardingWizard({ locale, daemonOk, onComplete, t }: Props) {
  const dialogRef = useRef<HTMLDivElement>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  useFocusScope(dialogRef, true, onComplete, { inertOutside: true });
  const [step, setStep] = useState(0);
  useEffect(() => { headingRef.current?.focus(); }, [step]);
  const [busy, setBusy] = useState(false);
  const [doctorMsg, setDoctorMsg] = useState<string | null>(null);
  const [howToCall, setHowToCall] = useState("");
  const [embeddedStatus, setEmbeddedStatus] = useState<EmbeddedStatus | null>(null);
  const [hardwareInfo, setHardwareInfo] = useState<HardwareInfo | null>(null);
  const [models, setModels] = useState<ManifestModel[]>([]);
  const [selectedModelId, setSelectedModelId] = useState<string>("");
  const [downloadProgress, setDownloadProgress] = useState<DownloadProgress | null>(null);
  const [calibrateProgress, setCalibrateProgress] = useState<CalibrateProgress | null>(null);
  const [firstMessageResult, setFirstMessageResult] = useState<string | null>(null);
  const [firstMessageError, setFirstMessageError] = useState<string | null>(null);
  const canTestFirstMessage = !E2E_WEB && isTauri();

  const steps = [
    t("onboarding.step.welcome"),
    t("onboarding.step.health"),
    t("onboarding.step.llm"),
    t("onboarding.step.calibrate"),
    t("onboarding.step.firstMessage"),
    t("onboarding.step.channels"),
    t("onboarding.step.profile"),
    t("onboarding.step.ready"),
  ];

  const loadEmbedded = useCallback(async () => {
    if (!daemonOk) return;
    try {
      const status = E2E_WEB
        ? await e2eDaemonGetJson<EmbeddedStatus>("/api/router/embedded-status")
        : await invoke<EmbeddedStatus>("get_embedded_status", { port: DAEMON_PORT });
      setEmbeddedStatus(status);
      if (lacksEmbeddedEngine(status)) return;
      const hw = E2E_WEB
        ? await e2eDaemonGetJson<HardwareInfo>("/api/router/embedded/hardware")
        : await invoke<HardwareInfo>("get_embedded_hardware", { port: DAEMON_PORT });
      setHardwareInfo(hw);
      const manifest = E2E_WEB
        ? await e2eDaemonGetJson<{ models?: ManifestModel[]; default_id?: string }>(
            "/api/router/embedded/models",
          )
        : await invoke<{ models?: ManifestModel[]; default_id?: string }>("get_embedded_models", {
            port: DAEMON_PORT,
          });
      const tierIds = new Set(hw.models_for_tier ?? []);
      const list = (manifest.models ?? []).filter(
        (m) => tierIds.size === 0 || tierIds.has(m.id),
      );
      setModels(list.length > 0 ? list : (manifest.models ?? []));
      const recommended = status.recommended_model_id ?? manifest.default_id ?? list[0]?.id ?? "";
      setSelectedModelId(recommended);
    } catch (e) {
      setDoctorMsg(e instanceof Error ? e.message : String(e));
    }
  }, [daemonOk]);

  useEffect(() => {
    if (step === 2 && daemonOk) {
      void loadEmbedded();
    }
    if (step === 3 && daemonOk) {
      void loadEmbedded();
    }
  }, [step, daemonOk, loadEmbedded]);

  const runDoctorFix = useCallback(async () => {
    setBusy(true);
    setDoctorMsg(null);
    try {
      const out = await invoke<string>("run_akasha_doctor_fix", { port: DAEMON_PORT });
      setDoctorMsg(out || t("onboarding.doctor.done"));
    } catch (e) {
      setDoctorMsg(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }, [t]);

  const startDownload = useCallback(async () => {
    setBusy(true);
    setDownloadProgress({ state: "running", percent: 0 });
    try {
      await invoke("embedded_download_start", {
        port: DAEMON_PORT,
        modelId: selectedModelId || null,
      });
      const poll = window.setInterval(async () => {
        try {
          const prog = await invoke<DownloadProgress>("embedded_download_status", { port: DAEMON_PORT });
          setDownloadProgress(prog);
          if (prog.state === "done" || prog.state === "error") {
            window.clearInterval(poll);
            setBusy(false);
            if (prog.state === "done") void loadEmbedded();
          }
        } catch {
          window.clearInterval(poll);
          setBusy(false);
        }
      }, 500);
    } catch (e) {
      setDownloadProgress({ state: "error", error: e instanceof Error ? e.message : String(e) });
      setBusy(false);
    }
  }, [loadEmbedded, selectedModelId]);

  const startCalibration = useCallback(async () => {
    setBusy(true);
    setCalibrateProgress({ state: "running", percent: 0, current: 0, total: 3 });
    try {
      await invoke("embedded_calibrate_start", { port: DAEMON_PORT, maxConfigs: 3 });
      const poll = window.setInterval(async () => {
        try {
          const prog = await invoke<CalibrateProgress>("embedded_calibrate_status", { port: DAEMON_PORT });
          setCalibrateProgress(prog);
          if (prog.state === "done" || prog.state === "error") {
            window.clearInterval(poll);
            setBusy(false);
            if (prog.state === "done") void loadEmbedded();
          }
        } catch {
          window.clearInterval(poll);
          setBusy(false);
        }
      }, 800);
    } catch (e) {
      setCalibrateProgress({ state: "error", error: e instanceof Error ? e.message : String(e) });
      setBusy(false);
    }
  }, [loadEmbedded]);

  const runFirstMessageTest = useCallback(async () => {
    if (!canTestFirstMessage) return;
    setBusy(true);
    setFirstMessageError(null);
    setFirstMessageResult(null);
    try {
      const reply = await invoke<string>("wizard_test_embedded_message", { port: DAEMON_PORT });
      if (typeof reply !== "string" || !reply.trim()) throw new Error("embedded_unverified");
      setFirstMessageResult(reply);
    } catch (e) {
      const code = e instanceof Error ? e.message : String(e);
      const messageKey =
        code === "embedded_timeout" ? "onboarding.firstMessage.timeout"
          : code === "embedded_busy" ? "onboarding.firstMessage.busy"
          : code === "embedded_unavailable" ? "onboarding.firstMessage.unavailable"
          : code === "embedded_backend_unmeasured" ? "onboarding.firstMessage.backendUnmeasured"
          : "onboarding.firstMessage.unverified";
      setFirstMessageError(t(messageKey));
    } finally {
      setBusy(false);
    }
  }, [canTestFirstMessage, t]);

  const saveProfile = useCallback(async () => {
    if (!howToCall.trim()) return;
    setBusy(true);
    try {
      await invoke("post_user_profile", {
        port: DAEMON_PORT,
        body: {
          how_to_call: howToCall.trim(),
          onboarding_completed: true,
        },
      });
      markSetupWizardDone();
      onComplete();
    } catch {
      setDoctorMsg(t("onboarding.profile.error"));
    } finally {
      setBusy(false);
    }
  }, [howToCall, onComplete, t]);

  const modelLabel = (m: ManifestModel) =>
    locale === "fr" ? m.label_fr ?? m.label : m.label_en ?? m.label;

  const needsDownload =
    embeddedStatus?.llama_cpp_compiled &&
    !embeddedStatus?.gguf_present &&
    embeddedStatus?.action === "embedded-download";

  const needsCalibrate =
    embeddedStatus?.gguf_present &&
    embeddedStatus?.llama_cpp_compiled &&
    !embeddedStatus?.calibration_done;

  const showLoadingHint =
    embeddedStatus && !embeddedStatus.embedded_loaded && embeddedStatus.ready_for_chat;

  const canAdvanceFromCalibrate = embeddedStatus?.calibration_done === true;

  const calibrateBlocked = step === 3 && needsCalibrate && !canAdvanceFromCalibrate;
  const noEmbeddedEngine = lacksEmbeddedEngine(embeddedStatus);

  return createPortal(
    <div ref={dialogRef} tabIndex={-1} className="human-input-overlay onboarding-overlay" role="dialog" aria-modal="true" aria-labelledby="onboarding-title">
      <div className="human-input-modal onboarding-wizard-modal onboarding-stepped">
        <div className="onboarding-wizard-body" key={step}>
          <div className="onboarding-wizard-header">
            <FusionMark />
            <h2 id="onboarding-title">{t("onboarding.title")}</h2>
            <span id="onboarding-position">{step + 1} / {steps.length}</span>
          </div>
          <div className="onboarding-progress" aria-hidden="true">
            {steps.map((_, index) => <span key={index} className={index <= step ? "filled" : undefined} />)}
          </div>
          <h3 className="onboarding-wizard-steps-label" ref={headingRef}
            tabIndex={-1} data-initial-focus aria-describedby="onboarding-position">
            {steps[step]}
          </h3>
          {step === 0 && (
            <>
              <p>{t("onboarding.intro")}</p>
              <p className="onboarding-connection" role="status" data-connected={daemonOk}>
                {daemonOk ? t("onboarding.daemon.ok") : t("onboarding.daemon.off")}
              </p>
            </>
          )}
          {step === 1 && (
            <>
              <p>{t("onboarding.health.hint")}</p>
              <button type="button" className="btn-primary" disabled={busy || !daemonOk} onClick={() => void runDoctorFix()}>
                {busy ? "…" : t("onboarding.health.runFix")}
              </button>
              {doctorMsg ? <pre className="onboarding-doctor-output" role="status">{doctorMsg}</pre> : null}
            </>
          )}
          {step === 2 && noEmbeddedEngine && <p>{t("onboarding.embedded.unavailable")}</p>}
          {step === 2 && !noEmbeddedEngine && (
            <>
              {embeddedStatus ? (
                <div className="onboarding-embedded-status">
                  <p>
                    <strong>{t("onboarding.embedded.backend")}:</strong>{" "}
                    {embeddedStatus.backend ?? "—"} ({embeddedStatus.device ?? "—"})
                  </p>
                  {hardwareInfo?.profile?.tier_id ? (
                    <p className="muted">
                      {t("onboarding.embedded.tier")}: {hardwareInfo.profile.tier_id}
                      {hardwareInfo.profile.gpu_name ? ` — ${hardwareInfo.profile.gpu_name}` : ""}
                    </p>
                  ) : null}
                  <p className="muted">{embeddedStatus.hint}</p>
                  {embeddedStatus.compiled_backends?.length ? (
                    <p className="muted">
                      {t("onboarding.embedded.compiled")}: {embeddedStatus.compiled_backends.join(", ")}
                    </p>
                  ) : null}
                  {showLoadingHint ? (
                    <p className="onboarding-loading-hint">{t("onboarding.embedded.loadingHint")}</p>
                  ) : null}
                  {models.length > 0 ? (
                    <label htmlFor="wizard-model-pick">
                      {t("onboarding.embedded.pickModel")}
                      <select
                        id="wizard-model-pick"
                        className="onboarding-wizard-input"
                        value={selectedModelId}
                        onChange={(e) => setSelectedModelId(e.target.value)}
                      >
                        {models.map((m) => (
                          <option key={m.id} value={m.id}>
                            {modelLabel(m)}
                          </option>
                        ))}
                      </select>
                    </label>
                  ) : null}
                  {needsDownload ? (
                    <>
                      <button type="button" className="btn-primary" disabled={busy || !daemonOk} onClick={() => void startDownload()}>
                        {busy ? "…" : t("onboarding.embedded.download")}
                      </button>
                      {downloadProgress ? (
                        <p className="muted" role="status">
                          {downloadProgress.state === "running"
                            ? `${t("onboarding.embedded.downloading")} ${Math.round(downloadProgress.percent ?? 0)}%`
                            : downloadProgress.state === "error"
                              ? downloadProgress.error
                              : downloadProgress.state === "done"
                                ? t("onboarding.embedded.downloadDone")
                                : null}
                        </p>
                      ) : null}
                    </>
                  ) : embeddedStatus.ready_for_chat ? (
                    <p>{t("onboarding.embedded.ready")}</p>
                  ) : null}
                </div>
              ) : (
                <p className="muted">{t("onboarding.embedded.loading")}</p>
              )}
            </>
          )}
          {step === 3 && noEmbeddedEngine && <p>{t("onboarding.calibrate.unavailable")}</p>}
          {step === 3 && !noEmbeddedEngine && (
            <>
              <p>{t("onboarding.calibrate.hint")}</p>
              <p className="onboarding-loading-hint">{t("onboarding.calibrate.duration")}</p>
              {embeddedStatus?.calibration_done && embeddedStatus.last_bench_tok_per_s != null ? (
                <p>
                  {t("onboarding.calibrate.done")}: {embeddedStatus.recommended_model_id ?? "—"},{" "}
                  {embeddedStatus.active_engine_policy ?? "—"}, ~{embeddedStatus.last_bench_tok_per_s.toFixed(1)}{" "}
                  tok/s
                </p>
              ) : needsCalibrate ? (
                <button
                  type="button"
                  className="btn-primary"
                  disabled={busy || !daemonOk}
                  onClick={() => void startCalibration()}
                >
                  {busy ? t("onboarding.calibrate.running") : t("onboarding.calibrate.run")}
                </button>
              ) : (
                <p className="muted">{t("onboarding.calibrate.skipHint")}</p>
              )}
              {calibrateProgress ? (
                <p className="muted" role="status">
                  {calibrateProgress.state === "running"
                    ? `${t("onboarding.calibrate.progress")} ${calibrateProgress.current ?? 0}/${calibrateProgress.total ?? 3}${
                        calibrateProgress.current_config ? ` — ${calibrateProgress.current_config}` : ""
                      } (${Math.round(calibrateProgress.percent ?? 0)}%)`
                    : calibrateProgress.state === "error"
                      ? calibrateProgress.error
                      : calibrateProgress.state === "done" && calibrateProgress.winner
                        ? `${t("onboarding.calibrate.winner")}: ${calibrateProgress.winner.model_id}, ${
                            calibrateProgress.winner.backend
                          }, ~${calibrateProgress.winner.tok_per_s.toFixed(1)} tok/s`
                        : null}
                </p>
              ) : null}
            </>
          )}
          {step === 4 && noEmbeddedEngine && <p>{t("onboarding.firstMessage.noEngine")}</p>}
          {step === 4 && !noEmbeddedEngine && (
            <>
              <p>{t("onboarding.firstMessage.hint")}</p>
              <p className="onboarding-loading-hint">{t("onboarding.embedded.loadingHint")}</p>
              {!canTestFirstMessage && <p>{t("onboarding.firstMessage.desktopOnly")}</p>}
              <button type="button" className="btn-primary" disabled={busy || !daemonOk || !canTestFirstMessage} onClick={() => void runFirstMessageTest()}>
                {busy ? t("onboarding.firstMessage.running") : t("onboarding.firstMessage.run")}
              </button>
              {firstMessageResult ? (
                <pre className="onboarding-doctor-output" role="status">{firstMessageResult}</pre>
              ) : null}
              {firstMessageError ? <p className="onboarding-error" role="alert">{firstMessageError}</p> : null}
            </>
          )}
          {step === 5 && (
            <>
              <p>{t("onboarding.channels.hint")}</p>
              <p className="muted">{t("onboarding.channels.detail")}</p>
            </>
          )}
          {step === 6 && (
            <>
              <label htmlFor="wizard-how-to-call">{t("onboarding.profile.label")}</label>
              <input
                id="wizard-how-to-call"
                className="onboarding-wizard-input"
                value={howToCall}
                onChange={(e) => setHowToCall(e.target.value)}
                placeholder={t("onboarding.profile.placeholder")}
              />
            </>
          )}
          {step === 7 && <p>{t("onboarding.ready")}</p>}
        </div>
        <div className="onboarding-actions onboarding-wizard-actions">
          <button
            type="button"
            className="onboarding-dismiss btn-secondary"
            onClick={() => {
              markSetupWizardDone();
              onComplete();
            }}
          >
            {t("onboarding.dismiss")}
          </button>
          {step > 0 ? (
            <button type="button" className="btn-secondary" onClick={() => setStep((s) => s - 1)}>
              {t("onboarding.back")}
            </button>
          ) : null}
          {step < steps.length - 1 ? (
            <button
              type="button"
              className="btn-primary"
              disabled={(step === 1 && !daemonOk) || calibrateBlocked}
              onClick={() => setStep((s) => s + 1)}
            >
              {t("onboarding.next")}
              <FusionIcon name="arrow" />
            </button>
          ) : (
            <button
              type="button"
              className="btn-primary"
              onClick={() => {
                if (howToCall.trim()) void saveProfile();
                else {
                  markSetupWizardDone();
                  onComplete();
                }
              }}
            >
              {t("onboarding.finish")}
            </button>
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}
