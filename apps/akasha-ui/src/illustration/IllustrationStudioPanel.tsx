import { useMemo, useRef, useState, type ChangeEvent, type FormEvent } from "react";
import { useI18n } from "../useI18n";
import { AXES, MAX_PROJECT_BYTES, exportScene, parseSceneProject, translateNode } from "./sceneProject";
import { demoScene } from "./demoScene";
import { previewScene } from "./scenePreview";
import "./IllustrationStudioPanel.css";

const color = ["#5377a7","#698aba","#3c5a85","#a4b9d6","#799cc6","#486b9a"];
function download(blob: Blob, name: string) {
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  try {
    link.click();
  } finally {
    window.setTimeout(() => URL.revokeObjectURL(url), 1500);
  }
}
function stem(name: string) {
  return name.replace(/(?:\.scene)?\.ya?ml$|\.json$/i, "").slice(0, 100) || "scene";
}

export function IllustrationStudioPanel() {
  const { t } = useI18n();
  const [document, setDocument] = useState(() => parseSceneProject(demoScene));
  const [name, setName] = useState("illustration.scene.yaml");
  const [chosen, setChosen] = useState<string | null>(() => document.initialSelection);
  const [dirty, setDirty] = useState(false);
  const [sceneRevision, setSceneRevision] = useState(0);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const [acceptReplacement, setAcceptReplacement] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const svgRef = useRef<SVGSVGElement>(null);
  const view = useMemo(() => previewScene(document), [document]);
  const nodes = useMemo(() => {
    const ordered: { id: string; depth: number }[] = [];
    function append(id: string, depth: number) {
      ordered.push({ id, depth });
      for (const child of document.nodes.get(id)?.children ?? []) append(child, depth + 1);
    }
    for (const root of document.roots) append(root, 0);
    return ordered;
  }, [document]);
  const selected = chosen ? document.nodes.get(chosen) : undefined;
  const editable = !document.readOnly && (selected?.kind === "mesh_box" || selected?.kind === "empty");

  async function importProject(event: ChangeEvent<HTMLInputElement>) {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file || loading || (dirty && !acceptReplacement)) return;
    setError(""); setMessage(""); setLoading(true); setAcceptReplacement(false);
    try {
      if (file.size > MAX_PROJECT_BYTES) throw new Error("size");
      const next = parseSceneProject(await file.text());
      setDocument(next); setName(file.name); setDirty(false);
      setSceneRevision(revision => revision + 1);
      setChosen(next.initialSelection ?? next.roots[0] ?? null);
      setMessage("loaded");
    } catch (reason) { setError(reason instanceof Error ? reason.message : "invalid"); }
    finally { setLoading(false); }
  }
  function apply(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (loading || !selected || !editable) return;
    const values = new FormData(event.currentTarget);
    const read = (axis: string) => {
      const field = values.get(axis);
      return typeof field === "string" && field.trim() ? +field : NaN;
    };
    try {
      setDocument(translateNode(document,selected.id,{x:read("x"),y:read("y"),z:read("z")}));
      setError(""); setMessage("applied"); setDirty(true); setAcceptReplacement(false);
    } catch (reason) { setError(reason instanceof Error ? reason.message : "invalid"); }
  }
  function save() {
    try {
      download(new Blob([exportScene(document)],{type:"application/yaml;charset=utf-8"}),stem(name)+".scene.yaml");
      // A download request does not confirm that a file was written. Keep
      // replacement explicit even if the user cancels the system dialog.
      setAcceptReplacement(false); setError(""); setMessage("exported");
    } catch { setError("export"); }
  }
  function exportPreview() {
    if (!svgRef.current) return;
    try {
      const image = new XMLSerializer().serializeToString(svgRef.current);
      download(new Blob([image],{type:"image/svg+xml;charset=utf-8"}),stem(name)+".svg");
      setError(""); setMessage("previewExported");
    } catch { setError("export"); }
  }
  const errorKey = "illustration.error." + error;
  return <div className="illustration-studio">
    <h2 className="panel-title">Illustration Studio</h2>
    <p className="panel-description">{t("illustration.description")}</p>
    <div className="illustration-actions">
      <input ref={inputRef} type="file" accept=".yaml,.yml,.json" onChange={event => void importProject(event)} hidden />
      <button type="button" disabled={loading || (dirty && !acceptReplacement)} onClick={() => inputRef.current?.click()}>{t("illustration.open")}</button>
      <button type="button" disabled={loading} onClick={save}>{t("illustration.save")}</button>
      <button type="button" disabled={loading || (!view.faces.length && !view.markers.length)} onClick={exportPreview}>{t("illustration.svg")}</button>
    </div>
    <p className="illustration-file"><strong>{name}</strong>{dirty && <> · {t("illustration.unsaved")}</>}</p>
    {dirty && <label className="illustration-confirm"><input type="checkbox" disabled={loading} checked={acceptReplacement} onChange={event => setAcceptReplacement(event.target.checked)} />{t("illustration.replace")}</label>}
    {document.readOnly && <p role="status">{t("illustration.readOnly")}</p>}
    {message && <p role="status">{t("illustration." + message)}</p>}
    {error && <p role="alert">{t(errorKey) === errorKey ? t("illustration.error.invalid") : t(errorKey)}</p>}
    <div className="illustration-layout">
      <section className="illustration-card" aria-label={t("illustration.preview")}>
        <h3>{t("illustration.preview")}</h3>
        <p>{t("illustration.previewNote")}</p>
        <svg ref={svgRef} role="img" aria-label={t("illustration.preview")} viewBox="0 0 640 420">
          <title>{t("illustration.preview")}</title>
          <rect width="640" height="420" fill="#121a27" />
          {view.faces.map(face => <polygon key={face.id} points={face.points} fill={color[face.tone]}
            stroke={face.node === chosen ? "#ffe083" : "#1f2f47"} strokeWidth={face.node === chosen ? 2 : 1}
            onClick={() => setChosen(face.node)} />)}
          {view.markers.map(marker => <g key={marker.id} onClick={() => setChosen(marker.id)}>
            <circle cx={marker.x} cy={marker.y} r="6" fill={marker.id === chosen ? "#ffe083" : "#b9d6ff"} />
            <path d={`M${marker.x-8} ${marker.y}h16 m-8 -8v16`} stroke="#b9d6ff" />
          </g>)}
        </svg>
        {!view.faces.length && !view.markers.length && <p>{t("illustration.empty")}</p>}
      </section>
      <section className="illustration-card" aria-label={t("illustration.objects")}>
        <h3>{t("illustration.objects")}</h3>
        <ul className="illustration-objects">
          {nodes.map(({id,depth}) => {
            const node = document.nodes.get(id);
            if (!node) return null;
            return <li key={id} style={{paddingInlineStart:Math.min(depth,6)*.65+"rem"}}>
              <button type="button" aria-pressed={id === chosen} onClick={() => {setChosen(id);setMessage("");}}>
                {node.name}<small>{id} · {t("illustration.kind." + node.kind)}</small>
              </button>
            </li>;
          })}
        </ul>
        {selected && <form key={JSON.stringify([sceneRevision, selected.id, selected.transform.translation])} onSubmit={apply}>
          <fieldset disabled={loading || !editable}>
            <legend>{t("illustration.position")}</legend>
            <div className="illustration-coordinates">
              {AXES.map(axis => <label key={axis}>{axis.toUpperCase()}
                <input type="number" step="any" min={-10000} max={10000} required name={axis}
                  defaultValue={selected.transform.translation[axis]} />
              </label>)}
            </div>
            <button type="submit">{t("illustration.apply")}</button>
          </fieldset>
        </form>}
      </section>
    </div>
  </div>;
}
