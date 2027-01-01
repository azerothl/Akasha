import { useCallback, useEffect, useRef, useState } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { DAEMON_PORT as port } from "../daemonPort";

type Release = { channel: "stable" | "preview"; version: string; releaseUrl: string } & (
  | { kind: "notice" }
  | { kind: "download"; package: string; size: number; fingerprint: string }
);
type Progress = { downloaded: number; total: number };
type Archive = { directory: string; filename: string };
type Transfer = { id: string; progress?: Progress; archive?: Archive; error?: string };

const preference = "akasha_portable_background_download";

export function usePortableArchive(packageName: string | undefined, automatic: boolean,
  dismissed: string, siteVersion: string, newerStable: (a: string, b: string) => boolean) {
  const [background, setBackground] = useState(() => localStorage.getItem(preference) === "true");
  const [result, setResult] = useState<Release | null>(null);
  const [error, setError] = useState("");
  const [transfer, setTransfer] = useState<Transfer>();
  const sequence = useRef(0);
  const active = useRef(false);

  const check = useCallback(async (auto: boolean) => {
    if (!packageName || active.current) return;
    const id = ++sequence.current;
    try {
      const next = await invoke<Release | null>("check_portable_release", { port, automatic: auto });
      if (sequence.current === id) {
        setResult(next);
        setError("");
      }
    } catch (e) {
      if (sequence.current === id) {
        setResult(null);
        setError(String(e));
      }
    }
  }, [packageName]);

  useEffect(() => {
    sequence.current++;
    if (!automatic || !packageName) return;
    void check(true);
    const timer = window.setInterval(() => void check(true), 6 * 60 * 60 * 1000);
    return () => window.clearInterval(timer);
  }, [automatic, packageName, check]);

  const release = packageName && result &&
    (result.channel === "preview" || !newerStable(siteVersion, result.version)) ? result : null;
  const offer = release?.kind === "download" && release.package === packageName ? release : null;
  const id = offer ? offer.channel + "/" + offer.version + "/" + offer.fingerprint : "";
  const current = transfer?.id === id ? transfer : undefined;

  const download = useCallback(async (auto: boolean) => {
    if (!offer || active.current) return;
    active.current = true;
    sequence.current++;
    setTransfer({ id, progress: { downloaded: 0, total: offer.size } });
    try {
      const onProgress = new Channel<Progress>();
      onProgress.onmessage = progress => {
        setTransfer(prev => prev?.id === id && prev.progress ? { id, progress } : prev);
      };
      const archive = await invoke<Archive>("download_portable_update", {
        port, automatic: auto, version: offer.version, fingerprint: offer.fingerprint, onProgress,
      });
      setTransfer({ id, archive });
    } catch (e) {
      setTransfer({ id, error: String(e) });
    } finally {
      active.current = false;
    }
  }, [id, offer]);

  useEffect(() => {
    // A failed attempt requires an explicit retry, even after the next poll.
    if (automatic && background && offer && !current && dismissed !== offer.channel + "/" + offer.version) {
      void download(true);
    }
  }, [automatic, background, offer, current, dismissed, download]);

  function optIn(value: boolean) {
    localStorage.setItem(preference, String(value));
    setBackground(value);
  }

  return { release, offer, check, download, background, optIn, progress: current?.progress,
    archive: current?.archive, error: current?.error || error };
}
