import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useI18n } from "../useI18n";
import "./CreateImagePanel.css";

export type ImageParams = {
  prompt: string; negativePrompt: string; width: number; height: number; steps: number; seed: number | null;
};
type Record = { id: string; createdAt: number; params: ImageParams };
type Preset = { name: string; params: ImageParams };
type Job =
  | { phase: "idle" | "running" | "cancelling" | "cancelled" }
  | { phase: "finished"; id: string }
  | { phase: "failed"; code: string };
type Snapshot = { available: boolean; job: Job; history: Record[]; presets: Preset[] };
type Request =
  | { action: "snapshot" | "cancel" }
  | { action: "generate"; params: ImageParams }
  | { action: "preview"; id: string }
  | { action: "save_preset"; name: string; params: ImageParams };
type CreateApi = <T>(request: Request) => Promise<T>;
const nativeApi: CreateApi = <T,>(request: Request) => invoke<T>("create_image", { request });
const defaults: ImageParams = { prompt: "", negativePrompt: "", width: 512, height: 512, steps: 20, seed: null };

export function CreateImagePanel({ active, api = nativeApi }: { active: boolean; api?: CreateApi }) {
  const { t, locale } = useI18n();
  const [params, setParams] = useState(defaults);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const [presetName, setPresetName] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  const [preview, setPreview] = useState<{ id: string; png: string } | null>(null);
  const observed = useRef("");
  const setParam = <K extends keyof ImageParams,>(key: K, value: ImageParams[K]) => {
    setParams(previous => ({ ...previous, [key]: value }));
  };
  const errorLabel = (code: string) => {
    const key = "createImage.error." + code;
    const label = t(key);
    return label === key ? t("createImage.error.generic") : label;
  };
  const applySnapshot = useCallback((data: Snapshot) => {
    setSnapshot(data);
    if (data.job.phase === "finished" && observed.current !== data.job.id) {
      observed.current = data.job.id;
      setSelected(data.job.id);
    } else {
      setSelected(current => current ?? data.history[0]?.id ?? null);
    }
  }, []);
  const busy = snapshot?.job.phase === "running" || snapshot?.job.phase === "cancelling";

  useEffect(() => {
    if (!active) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        const data = await api<Snapshot>({ action: "snapshot" });
        if (stopped) return;
        applySnapshot(data);
        if (data.job.phase === "running" || data.job.phase === "cancelling") timer = setTimeout(poll, 750);
      } catch {
        if (!stopped) setError("generic");
      }
    }
    void poll();
    return () => { stopped = true; clearTimeout(timer); };
  }, [active, api, applySnapshot, busy]);

  useEffect(() => {
    if (!active || !selected) return;
    let stale = false;
    void api<string>({ action: "preview", id: selected }).then(png => {
      if (!stale) setPreview({ id: selected, png });
    }).catch(() => { if (!stale) setError("invalid_image"); });
    return () => { stale = true; };
  }, [active, api, selected]);

  async function act(request: Request) {
    if (pending) return;
    setError("");
    setPending(true);
    try {
      await api(request);
      applySnapshot(await api<Snapshot>({ action: "snapshot" }));
    } catch (reason) {
      setError(typeof reason === "string" ? reason : "generic");
    } finally { setPending(false); }
  }
  function generate(event: FormEvent) {
    event.preventDefault();
    if (snapshot?.available && !busy) void act({ action: "generate", params });
  }
  const image = snapshot?.history.find(record => record.id === selected);
  const state = snapshot?.job.phase;
  const jobError = snapshot?.job.phase === "failed" ? snapshot.job.code : "";
  const disabled = !snapshot?.available || busy || pending || !params.prompt.trim();
  return <div className="create-image">
    <h2 className="panel-title">{t("tabs.createImage")}</h2>
    <p className="panel-description">{t("createImage.description")}</p>
    {snapshot && !snapshot.available && <p className="create-image-note" role="status">{t("createImage.setup")}</p>}
    <div className="create-image-grid">
      <form className="create-image-card" onSubmit={generate}>
        <label>{t("createImage.prompt")}<textarea required rows={4} maxLength={1024} value={params.prompt} onChange={event => setParam("prompt", event.target.value)} /></label>
        <label>{t("createImage.negative")}<input maxLength={1024} value={params.negativePrompt} onChange={event => setParam("negativePrompt", event.target.value)} /></label>
        <div className="create-image-fields">
          {(["width", "height"] as const).map(key => <label key={key}>{t("createImage." + key)}
            <input type="number" required min={256} max={1024} step={64} value={params[key] || ""} onChange={event => setParam(key, Number(event.target.value))} />
          </label>)}
          <label>{t("createImage.steps")}<input type="number" required min={1} max={50} value={params.steps || ""} onChange={event => setParam("steps", Number(event.target.value))} /></label>
          <label>{t("createImage.seed")}<input type="number" min={0} max={2147483647} value={params.seed ?? ""} placeholder={t("createImage.random")} onChange={event => setParam("seed", event.target.value === "" ? null : Number(event.target.value))} /></label>
        </div>
        <div className="create-image-actions">
          <button type="submit" disabled={disabled}>{t("createImage.generate")}</button>
          {busy && <button type="button" disabled={pending || state === "cancelling"} onClick={() => void act({ action: "cancel" })}>{t("createImage.cancel")}</button>}
        </div>
        <div role="status" aria-live="polite">
          {busy && <progress aria-label={t("createImage.running")} />}
          {state && state !== "idle" && state !== "failed" && t("createImage." + state)}
        </div>
        {(error || jobError) && <p role="alert">{errorLabel(error || jobError)}</p>}
        <details>
          <summary>{t("createImage.presets")}</summary>
          <label>{t("createImage.load")}<select value="" onChange={event => {
            const item = snapshot?.presets.find(entry => entry.name === event.target.value);
            if (item) setParams(item.params);
          }}>
            <option value="">{t("createImage.choose")}</option>
            {snapshot?.presets.map(item => <option key={item.name} value={item.name}>{item.name}</option>)}
          </select></label>
          <label>{t("createImage.presetName")}<input maxLength={32} value={presetName} onChange={event => setPresetName(event.target.value)} /></label>
          <button type="button" disabled={!presetName.trim() || pending} onClick={() => void act({ action: "save_preset", name: presetName, params })}>{t("createImage.save")}</button>
        </details>
      </form>
      <section className="create-image-card" aria-label={t("createImage.history")}>
        <h3>{t("createImage.history")}</h3>
        {preview && image && preview.id === image.id &&
          <figure><img src={"data:image/png;base64," + preview.png} alt={image.params.prompt} /><figcaption>{image.params.width} × {image.params.height}</figcaption></figure>}
        {snapshot?.history.length ? <ul>
          {snapshot.history.map(item => <li key={item.id}>
            <button type="button" aria-pressed={selected === item.id} onClick={() => { setError(""); setSelected(item.id); }}>
              {item.params.prompt}<small>{new Date(item.createdAt * 1000).toLocaleString(locale)}</small>
            </button>
          </li>)}
        </ul> : <p>{t("createImage.empty")}</p>}
        {image && <button type="button" onClick={() => setParams(image.params)}>{t("createImage.reuse")}</button>}
      </section>
    </div>
  </div>;
}
