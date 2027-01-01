import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { DAEMON_PORT as port } from "../daemonPort";
import { usePortableArchive } from "./usePortableArchive";
import { useI18n } from "../useI18n";

interface Preferences {
  auto_check: boolean;
  auto_download: boolean;
  auto_install: boolean;
  channel: "stable" | "preview";
}

interface Runtime {
  supported: boolean;
  desktop?: boolean;
  target?: string;
  state?: string;
  installed_version?: string;
  updated_at?: string;
  remote_version?: string;
  notes?: string;
  progress?: number;
  recovery_required?: boolean;
  error?: string;
  channel?: string;
  preferences?: Preferences;
}

interface Status {
  portable_package?: string | null;
  portable_automatic?: boolean;
  remote_version?: string;
  download_url?: string;
  notes?: string;
  error?: string;
  runtime_update?: Runtime;
}

// The portable feed is stable-only. Installed builds can also be prereleases,
// which sort below the stable release with the same numeric components.
function newerStable(remote: string, current: string) {
  if (typeof remote !== "string" || typeof current !== "string") return false;
  const version = /^v?(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([A-Za-z0-9.-]+))?$/;
  const candidate = version.exec(remote.trim());
  const installed = version.exec(current.trim());
  if (!candidate || candidate[4] || !installed) return false;
  const prerelease = installed[4];
  if (prerelease?.split(".").some(id => !id || /^0\d+$/.test(id))) return false;
  const next = candidate.slice(1, 4).map(Number);
  const base = installed.slice(1, 4).map(Number);
  if (![...next, ...base].every(Number.isSafeInteger)) return false;
  for (const [i, part] of next.entries()) {
    if (part !== base[i]) return part > base[i];
  }
  return !!prerelease;
}

type Activity = { busy: boolean; unsaved: boolean; launching: boolean };

export function useDesktopUpdates(activity: Activity) {
  const { t } = useI18n();
  const [status, setStatus] = useState<Status>();
  const [version, setVersion] = useState("");
  const [dismissed, setDismissed] = useState("");
  const [error, setError] = useState("");
  const [action, setAction] = useState("");
  const operation = useRef("");
  const request = useRef(0);
  const interactions = useRef(0);
  const launch = useRef(Date.now());
  const checkedAtLaunch = useRef(false);
  const current = useRef(activity);
  current.current = activity;

  const refresh = useCallback(async () => {
    const id = ++request.current;
    const value = await invoke<Status>("get_update_status", { port });
    if (request.current === id) {
      setStatus(prev => JSON.stringify(prev) === JSON.stringify(value) ? prev : value);
      if (operation.current === "install" && ["failed", "installed", "up_to_date"].includes(value?.runtime_update?.state ?? "")) {
        operation.current = "";
        setAction("");
      }
    }
    return value;
  }, []);

  useEffect(() => {
    // Once the user starts working, even a later period of inactivity is
    // insufficient proof that every panel/session was saved.
    const interacted = () => { interactions.current++; };
    const events = ["pointerdown", "keydown", "input", "drop", "wheel", "click"];
    events.forEach(event => window.addEventListener(event, interacted, true));
    void invoke<string>("get_app_version").then(setVersion).catch(() => {});
    const poll = () => void refresh().catch(() => { /* daemon still starting */ });
    poll();
    const timer = window.setInterval(poll, 3000);
    return () => {
      window.clearInterval(timer);
      events.forEach(event => window.removeEventListener(event, interacted, true));
    };
  }, [refresh]);

  const runtime = status?.runtime_update;
  const prefs = runtime?.preferences;
  const native = runtime?.supported;
  const separate = native && runtime.desktop === false;
  const local = native ? runtime.installed_version : version;
  const packageName = native === false ? status?.portable_package ?? undefined : undefined;
  const automatic = status?.portable_automatic === true && prefs?.auto_check === true;
  const portable = usePortableArchive(packageName, automatic, dismissed, status?.remote_version ?? "", newerStable);
  const remote = (native ? runtime.remote_version : portable.release?.version ?? status?.remote_version) || "";
  const channel = portable.release?.channel ?? prefs?.channel ?? "stable";
  const matches = !runtime?.channel || runtime.channel === channel;
  const key = channel + "/" + remote;
  const state = native ? runtime.state : undefined;
  const show = native
    ? matches && !!remote && (runtime.recovery_required || state === "applying"
      || (remote !== local && ["ready", "downloading", "available", "failed"].includes(state ?? "")))
    : !!portable.release || (!status?.error && newerStable(remote, version));
  const notes = native ? runtime.notes : remote === status?.remote_version ? status?.notes : undefined;
  const reason = activity.busy ? t("update.busy") : activity.unsaved ? t("update.unsaved") : "";

  // The daemon can predate the window by hours. Recheck a cached offer before
  // acting on it, without competing with a check already running at boot.
  const checked = Date.parse(runtime?.updated_at ?? "");
  const fresh = checked >= launch.current - 60_000 && checked <= Date.now() + 60_000;
  useEffect(() => {
    if (!runtime?.desktop || !prefs?.auto_check || checkedAtLaunch.current) return;
    checkedAtLaunch.current = true;
    if (fresh || runtime.recovery_required || state === "checking" || state === "downloading" ||
        state === "applying" || operation.current) return;
    void invoke("check_runtime_update", { port, download: prefs.auto_download })
      .then(refresh).catch(() => { /* the next poll displays the helper's status */ });
  }, [runtime, prefs, state, fresh, refresh]);

  const run = useCallback(async (name: string, fn: () => Promise<void>) => {
    if (operation.current) return;
    operation.current = name;
    setAction(name);
    setError("");
    try {
      await fn();
    } catch (e) {
      operation.current = "";
      setError(String(e));
    } finally {
      if (operation.current !== "install") {
        operation.current = "";
        setAction("");
      }
    }
  }, []);

  const install = useCallback((automatic: boolean, download: boolean) => {
    const before = interactions.current;
    void run("prepare", async () => {
      if (download) {
        await invoke("check_runtime_update", { port, download: true });
        const next = (await refresh()).runtime_update;
        // Never carry consent over to a different package or to a user who
        // resumed working while the updater was downloading.
        // A verified, ready package can retain a previous install error.
        // This disables automatic retries, but a manual retry has fresh consent.
        if (next?.state !== "ready" || next.recovery_required || (automatic && next.error) || next.remote_version !== remote ||
            (next.channel && next.channel !== channel) || before !== interactions.current) return;
      }
      if (current.current.busy || current.current.unsaved || document.querySelector("dialog[open], [aria-modal=true]")) return;
      operation.current = "install";
      setAction("install");
      await invoke("install_runtime_update", { confirmed: true, automatic, version: remote, port });
    });
  }, [channel, refresh, remote, run]);

  useEffect(() => {
    if (!activity.launching || !fresh || reason || !show || dismissed === key || state !== "ready" ||
        !runtime?.desktop || runtime.error || runtime.recovery_required ||
        prefs?.auto_check !== true || prefs.auto_download !== true || prefs.auto_install !== true ||
        runtime.channel !== prefs.channel || operation.current) return;
    const timer = window.setTimeout(() => {
      if (interactions.current || Date.now() - launch.current > 60_000) return;
      interactions.current++;
      install(true, false);
    }, 1500);
    return () => window.clearTimeout(timer);
  }, [activity.launching, fresh, dismissed, install, key, prefs, reason, runtime, show, state]);

  // Prevent starting work between the last safety check and the native exit.
  useEffect(() => {
    if (action !== "install" || !runtime?.desktop) return;
    const body = document.querySelector<HTMLElement>(".app-body");
    if (body) body.inert = true;
    return () => { if (body) body.inert = false; };
  }, [action, runtime?.desktop]);

  function check() {
    setDismissed("");
    void run("check", async () => {
      await Promise.all([
        invoke("check_runtime_update", { port, download: false }).then(refresh),
        portable.check(false),
      ]);
    });
  }
  function save(changes: Partial<Preferences>) {
    if (!prefs) return;
    void run("save", async () => {
      const preferences = { ...prefs, ...changes };
      if (!preferences.auto_check || !preferences.auto_download || changes.channel) preferences.auto_install = false;
      await invoke("set_update_preferences", { port, preferences });
      await refresh();
    });
  }

  function accept() {
    if (portable.archive) {
      const path = portable.archive.directory;
      void run("open", () => invoke("open_path", { path }));
    } else if (portable.offer) {
      void portable.download(false);
    } else if (portable.release) {
      const url = portable.release.releaseUrl;
      void run("open", () => invoke("open_url", { url }));
    } else if (!native) {
      // Older daemons pass through a feed-provided URL. Only use the stable
      // version number, validated by newerStable, on our fixed public origin.
      if (!newerStable(remote, version)) return;
      const url = "https://github.com/azerothl/Akasha_app/releases/tag/v" + remote.trim().replace(/^v/, "");
      void run("open", () => invoke("open_url", { url }));
    } else if (state === "failed") {
      check();
    } else if (window.confirm(t(runtime.desktop ? "update.desktop_confirm" : "update.runtime_confirm"))) {
      install(false, state === "available");
    }
  }

  const alert = error || runtime?.error || (packageName && portable.error) || (!native && !portable.release && status?.error);
  const blocked = native && state !== "failed" && !!reason;
  const label = portable.archive ? "folder" : portable.offer && portable.error ? "retry" : !native ? "download" : state === "failed" ? "retry" : state === "available"
    ? "prepare" : runtime.desktop ? "desktop_install" : "runtime_install";
  const banner = show && dismissed !== key && (
    <section className="update-banner" aria-label={t("update.banner_label")}>
      <div className="update-banner-inner">
        <p className="update-banner-text" role="status">
          {t(native && !runtime.desktop ? "update.runtime_available" : "update.available")}{" "}
          <strong>{remote}</strong> ({t("update.you_have")} {local}).{" "}
          {portable.archive ? <>{t("update.verified")} {portable.archive.filename} · {t("update.manual")}</>
            : portable.offer ? <>{channel} · {portable.offer.package} ({Math.ceil(portable.offer.size / 1048576)} MiB) · {t("update.manual")}</>
            : !native ? t("update.banner_install") : runtime.recovery_required ? t("update.recovery")
            : state !== "available" && t("update.runtime_" + state)}
        </p>
        {portable.progress && <progress max={portable.progress.total} value={portable.progress.downloaded}
          aria-label={t("update.download")} />}
        {state === "downloading" && <progress max={100} value={runtime?.progress} aria-label={t("update.download")} />}
        <div className="update-banner-actions">
          {separate ? <p>{t("update.separate")}</p> : <button type="button" className="update-banner-download-btn" onClick={accept}
            disabled={!!action || !!portable.progress || blocked || state === "downloading" || state === "applying"}>
            {t("update." + label)}
          </button>}
          {portable.offer && <button type="button" className="update-banner-dismiss-btn"
            onClick={() => void run("open", () => invoke("open_url", { url: portable.offer?.releaseUrl }))}>
            {t("update.release_page")}
          </button>}
          <button type="button" className="update-banner-dismiss-btn"
            disabled={action === "install" || state === "applying"}
            onClick={() => setDismissed(key)}>{t("update.later")}</button>
        </div>
        {blocked && <p className="update-banner-text">{reason}</p>}
        {alert && <p role="alert">{alert}</p>}
        {notes && <details className="update-banner-steps"><summary>{t("update.notes")}</summary><p>{notes}</p></details>}
        {!native && <details className="update-banner-steps">
          <summary>{t("update.steps_title")}</summary>
          <ol>{[1, 2, 3].map(i => <li key={i}>{t("update.step" + i)}</li>)}</ol>
        </details>}
      </div>
    </section>
  );
  const settings = (
    <section className="update-settings" aria-label={t("update.title")}>
      <h3>{t("update.title")}</h3>
      <p role="status">
        Akasha {version} {runtime?.target}{" · "}
        {action === "check" ? t("update.checking") : show ? t("update.available") + " " + remote
          : !status ? t("update.waiting") : state === "checking" ? t("update.checking")
          : state === "disabled" || (!remote && prefs?.auto_check === false) ? t("update.disabled")
          : !alert && t(!native && !remote ? "update.waiting" : "update.current")}
      </p>
      {prefs && !separate && <fieldset disabled={!!action || state === "applying" || state === "downloading"}>
        <legend>{t("update.preferences")}</legend>
        {native && <label>{t("update.channel")}{" "}
          <select className="settings-theme-select" value={channel}
            onChange={e => save({ channel: e.target.value as Preferences["channel"] })}>
            <option value="stable">Stable</option><option value="preview">Preview</option>
          </select>
        </label>}
        <label><input type="checkbox" checked={prefs.auto_check}
          onChange={e => save({ auto_check: e.target.checked })} /> {t("update.auto_check")}</label>
        {native && <label><input type="checkbox" checked={prefs.auto_download} disabled={!prefs.auto_check}
          onChange={e => save({ auto_download: e.target.checked })} /> {t("update.auto_download")}</label>}
        {packageName && <label><input type="checkbox" checked={automatic && portable.background}
          disabled={!automatic} onChange={e => portable.optIn(e.target.checked)} /> {t("update.auto_download")}</label>}
        {runtime?.desktop && <label><input type="checkbox" checked={prefs.auto_install}
          disabled={!prefs.auto_check || !prefs.auto_download}
          onChange={e => save({ auto_install: e.target.checked })} /> {t("update.auto_install")}</label>}
      </fieldset>}
      {separate ? <p>{t("update.separate")}</p> :
        <button type="button" className="btn-secondary" disabled={!!action || !!portable.progress || state === "downloading" || state === "applying"}
          onClick={check}>{t("update.check")}</button>}
      {alert && !banner && <p role="alert">{alert}</p>}
    </section>
  );
  return { banner, settings };
}
