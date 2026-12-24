import { Channel, invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";

type ReleaseInfo = {
  version: string;
  channel: "stable" | "preview";
  releaseUrl: string;
};
type Offer = ReleaseInfo & { kind: "download"; package: string; size: number };
type FoundRelease = Offer | (ReleaseInfo & { kind: "notice" });
type Progress = { downloaded: number; total: number };
type Download = { directory: string; filename: string };
type Preferences = { check: boolean; download: boolean };
const PREFS_KEY = "akasha_desktop_update_preferences";
const CHECK_INTERVAL_MS = 6 * 60 * 60 * 1000;

function readPreferences(): Preferences {
  try {
    const saved = JSON.parse(localStorage.getItem(PREFS_KEY) ?? "null");
    return { check: saved?.check !== false, download: saved?.download === true };
  } catch {
    return { check: true, download: false };
  }
}

export function useDesktopUpdates(port: number, daemonReady: boolean) {
  const [preferences, setPreferences] = useState(readPreferences);
  const [offer, setOffer] = useState<FoundRelease | null>(null);
  const [reviewed, setReviewed] = useState(false);
  const [checking, setChecking] = useState(false);
  const [checkError, setCheckError] = useState("");
  const [downloadError, setDownloadError] = useState("");
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [download, setDownload] = useState<(Download & { version: string }) | null>(null);
  const [dismissed, setDismissed] = useState("");
  const [automaticAttempt, setAutomaticAttempt] = useState("");
  const checkRunning = useRef(false);
  const checkPending = useRef(false);
  const downloadRunning = useRef(false);

  const updatePreference = (key: keyof Preferences, value: boolean) => {
    const next = { ...preferences, [key]: value };
    setPreferences(next);
    try { localStorage.setItem(PREFS_KEY, JSON.stringify(next)); } catch { /* session only */ }
  };

  const check = useCallback(async function checkRelease() {
    if (checkRunning.current) {
      checkPending.current = true;
      return;
    }
    checkRunning.current = true;
    setChecking(true);
    setCheckError("");
    try {
      const result = await invoke<FoundRelease | null>("check_desktop_release", { port });
      setOffer(result);
      setReviewed(true);
    } catch (error) {
      // Do not present an old offer as still valid after a failed check.
      setOffer(null);
      setCheckError(String(error));
    } finally {
      checkRunning.current = false;
      setChecking(false);
      if (checkPending.current) {
        checkPending.current = false;
        void checkRelease();
      }
    }
  }, [port]);

  const startDownload = useCallback(async (selected: Offer) => {
    if (downloadRunning.current) return;
    downloadRunning.current = true;
    setBusy(true);
    setDownloadError("");
    setProgress({ downloaded: 0, total: selected.size });
    try {
      const onProgress = new Channel<Progress>();
      onProgress.onmessage = setProgress;
      const result = await invoke<Download>("download_desktop_update", {
        port, version: selected.version, onProgress,
      });
      setDownload({ ...result, version: selected.version });
    } catch (error) {
      setDownloadError(String(error));
    } finally {
      setBusy(false);
      downloadRunning.current = false;
    }
  }, [port]);

  useEffect(() => {
    if (!preferences.check) return;
    // Retry once after daemon readiness: the Windows variant is verified against
    // the installation serving that daemon, not guessed from the computer's GPU.
    const startup = window.setTimeout(() => { void check(); }, daemonReady ? 1000 : 250);
    const interval = window.setInterval(() => { void check(); }, CHECK_INTERVAL_MS);
    return () => { window.clearTimeout(startup); window.clearInterval(interval); };
  }, [check, daemonReady, preferences.check]);

  useEffect(() => {
    if (!preferences.download || offer?.kind !== "download" || download?.version === offer.version
      || automaticAttempt === offer.version || busy) return;
    setAutomaticAttempt(offer.version);
    void startDownload(offer);
  }, [automaticAttempt, busy, download, offer, preferences.download, startDownload]);

  const openFolder = async () => {
    if (!download || offer?.kind !== "download" || download.version !== offer.version) return;
    try {
      await invoke("open_path_in_explorer", { path: download.directory });
    } catch (error) {
      setDownloadError(String(error));
    }
  };

  const openRelease = async () => {
    if (!offer) return;
    try {
      await invoke("open_url", { url: offer.releaseUrl });
    } catch (error) {
      setDownloadError(String(error));
    }
  };

  return {
    preferences, updatePreference, check, checking, checkError, reviewed, offer,
    downloadError, busy, progress, readyDownload: offer?.kind === "download" && download?.version === offer.version ? download : null,
    startDownload, dismissed, dismiss: () => setDismissed(offer?.version ?? ""),
    openFolder, openRelease,
  };
}

type Controller = ReturnType<typeof useDesktopUpdates>;

function UpdateOffer({ update, en }: { update: Controller; en: boolean }) {
  const { offer, readyDownload, progress, busy } = update;
  if (!offer) return null;
  const number = new Intl.NumberFormat(en ? "en" : "fr", { maximumFractionDigits: 1 });
  const size = offer.kind === "download" ? number.format(offer.size / 1024 / 1024) : null;
  return (
    <>
      <p className="update-banner-text">
        {en ? "Akasha Desktop" : "Akasha pour ordinateur"} <strong>{offer.version}</strong>
        {" · "}{offer.channel === "stable" ? "Stable" : en ? "Preview" : "Préversion"}
        {size && ` · ${size} MiB`}
      </p>
      {offer.kind === "download" ? (
        <p className="desktop-update-filename"><code>{offer.package}</code></p>
      ) : (
        <p>{en
          ? "Akasha could not verify a compatible package. No automatic download is available."
          : "Akasha n’a pas pu vérifier le paquet compatible. Aucun téléchargement automatique n’est proposé."}</p>
      )}
      {busy && progress && (
        <p role="status">
          <label>
            {en ? "Downloading update" : "Téléchargement de la mise à jour"}
            {" "}{number.format((100 * progress.downloaded) / progress.total)} %
            {" "}<progress max={progress.total} value={progress.downloaded} />
          </label>
        </p>
      )}
      {readyDownload && (
        <p className="desktop-update-filename" role="status">
          {en
            ? "Archive verified. It has not been installed; follow the installation instructions when you are ready."
            : "Archive vérifiée. Elle n’a pas été installée ; suivez les instructions d’installation quand vous êtes prêt."}
          {" "}<code>{readyDownload.filename}</code>
        </p>
      )}
      {update.downloadError && <p role="alert">{update.downloadError}</p>}
      <div className="update-banner-actions">
        {readyDownload ? (
          <button type="button" className="update-banner-download-btn" onClick={() => void update.openFolder()}>
            {en ? "Show verified archive" : "Afficher l’archive vérifiée"}
          </button>
        ) : offer.kind === "download" ? (
          <button type="button" className="update-banner-download-btn" disabled={busy} onClick={() => void update.startDownload(offer)}>
            {en ? "Download update" : "Télécharger la mise à jour"}
          </button>
        ) : null}
        <button type="button" className="update-banner-dismiss-btn" onClick={() => void update.openRelease()}>
          {en ? "Release and installation notes" : "Version et instructions d’installation"}
        </button>
      </div>
    </>
  );
}

export function DesktopUpdateBanner({ update, en }: { update: Controller; en: boolean }) {
  if (!update.offer || update.dismissed === update.offer.version) return null;
  const title = en ? "Akasha Desktop update available" : "Mise à jour Akasha disponible";
  return (
    <section className="update-banner" aria-label={title}>
      <div className="update-banner-inner">
        <p role="status">{title}</p>
        <UpdateOffer update={update} en={en} />
        <button type="button" className="update-banner-dismiss-btn" onClick={update.dismiss}>
          {en ? "Later" : "Plus tard"}
        </button>
      </div>
    </section>
  );
}

export function DesktopUpdateSettings({ update, en }: { update: Controller; en: boolean }) {
  return (
    <fieldset className="settings-list">
      <legend>{en ? "Akasha Desktop updates" : "Mises à jour d’Akasha"}</legend>
      <p>
        <label>
          <input type="checkbox" checked={update.preferences.check} onChange={(e) => update.updatePreference("check", e.target.checked)} />
          {" "}{en ? "Check automatically" : "Vérifier automatiquement"}
        </label>
      </p>
      <p>
        <label>
          <input type="checkbox" checked={update.preferences.download} onChange={(e) => update.updatePreference("download", e.target.checked)} />
          {" "}{en ? "Download verified updates automatically (never install)" : "Télécharger automatiquement les mises à jour vérifiées (sans les installer)"}
        </label>
      </p>
      <button type="button" disabled={update.checking || update.busy} onClick={() => void update.check()}>
        {en ? "Check for updates" : "Rechercher des mises à jour"}
      </button>
      {update.checking && <p role="status">{en ? "Checking…" : "Vérification…"}</p>}
      {update.checkError && <p role="alert">{update.checkError}</p>}
      {update.reviewed && !update.checkError && !update.checking && !update.offer && (
        <p role="status">{en ? "No newer version on this channel." : "Aucune version plus récente sur ce canal."}</p>
      )}
      <UpdateOffer update={update} en={en} />
    </fieldset>
  );
}
