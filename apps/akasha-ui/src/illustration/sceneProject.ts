import { parseDocument, type Document } from "yaml";

export const MAX_PROJECT_BYTES = 512 * 1024;
const MAX_NODES = 384;
const MAX_DEPTH = 32;
export const AXES = ["x", "y", "z"] as const;
export type Axis = (typeof AXES)[number];
export type Vec = { x: number; y: number; z: number };
type Quat = Vec & { w: number };
type NodeKind = "empty" | "mesh_box" | "mesh_asset" | "camera" | "light";
type Trs = { translation: Vec; scale: Vec; rotation: Quat };
export type SceneNode = {
  id: string; name: string; kind: NodeKind; parent: string | null; children: string[];
  transform: Trs; visible: boolean;
};
export type SceneProject = {
  document: Document; source: string; nodes: Map<string, SceneNode>; roots: string[]; activeCamera: string | null;
  readOnly: boolean; initialSelection: string | null;
};
type Wire = Map<unknown, unknown>;
const kinds: NodeKind[] = ["empty", "mesh_box", "mesh_asset", "camera", "light"];
const zero = { x: 0, y: 0, z: 0 };
const identity: Trs = { translation: zero, scale: { x: 1, y: 1, z: 1 }, rotation: { ...zero, w: 1 } };

function reject(code = "invalid"): never { throw new Error(code); }
function mapping(value: unknown): Wire { return value instanceof Map ? value as Wire : reject(); }
function label(value: unknown, limit: number): string {
  if (typeof value !== "string" || !value.trim() || value.length > limit || [...value].some(char => char.charCodeAt(0) < 32)) reject();
  return value;
}
function list(value: unknown): string[] {
  if (!Array.isArray(value) || value.length > MAX_NODES) reject();
  const ids = value.map(id => label(id, 120));
  if (ids.length !== new Set(ids).size) reject("hierarchy");
  return ids;
}
function number(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && Math.abs(value) <= 1e4 ? value : reject("transform");
}
function vector(value: unknown): Vec {
  const v = mapping(value);
  return {x: number(v.get("x")), y: number(v.get("y")), z: number(v.get("z"))};
}
function trs(value: unknown): Trs {
  if (value === undefined) return identity;
  const transform = mapping(value);
  const r = mapping(transform.get("rotation"));
  const rotation = {...vector(r), w: number(r.get("w"))};
  if (Math.hypot(rotation.x, rotation.y, rotation.z, rotation.w) < 1e-5) reject("transform");
  return {translation: vector(transform.get("translation")), scale: vector(transform.get("scale")), rotation};
}
function optionalId(value: unknown): string | null {
  return value == null ? null : label(value, 120);
}
function effectiveLocks(value: unknown): boolean {
  if (value == null) return false;
  if (Array.isArray(value)) return value.length !== 0;
  if (value instanceof Map) return [...value.values()].some(effectiveLocks);
  return true;
}

export function parseSceneProject(source: string): SceneProject {
  if (source.length > MAX_PROJECT_BYTES || new TextEncoder().encode(source).length > MAX_PROJECT_BYTES) reject("size");
  let document: Document;
  let root: Wire;
  try {
    document = parseDocument(source, { schema: "core", uniqueKeys: true, strict: true });
    if (document.errors.length || document.warnings.length) reject();
    root = mapping(document.toJS({ mapAsMap: true, maxAliasCount: 0 }));
  } catch { return reject(); }
  if (root.get("format_version") !== 1 || (root.has("conventions") && root.get("conventions") !== "ADR-0011")) reject("version");
  const scene = mapping(root.get("scene"));
  const wireNodes = mapping(scene.get("nodes") ?? new Map());
  if (wireNodes.size > MAX_NODES) reject("size");
  const nodes = new Map<string, SceneNode>();
  for (const [key, record] of wireNodes) {
    const node = mapping(record);
    const id = label(node.get("id"), 120);
    const kind = label(node.get("kind"), 24) as NodeKind;
    if (id !== key || !kinds.includes(kind)) reject();
    const visible = node.get("visible");
    if (visible !== undefined && typeof visible !== "boolean") reject();
    nodes.set(id, {
      id, kind, name: label(node.get("name"), 200), visible: visible === true,
      parent: optionalId(node.get("parent")), children: list(node.get("children") ?? []),
      transform: trs(node.get("transform")),
    });
  }
  const roots = list(scene.get("roots") ?? []);
  const seen = new Set<string>();
  function visit(id: string, parent: string | null, depth: number) {
    const node = nodes.get(id);
    if (!node || node.parent !== parent || seen.has(id) || depth > MAX_DEPTH) reject("hierarchy");
    seen.add(id);
    for (const child of node.children) visit(child, id, depth + 1);
  }
  for (const rootId of roots) visit(rootId, null, 0);
  if (seen.size !== nodes.size) reject("hierarchy");
  const activeCamera = optionalId(scene.get("active_camera"));
  if (activeCamera && nodes.get(activeCamera)?.kind !== "camera") reject("hierarchy");
  const readOnly = effectiveLocks(root.get("locks"))
    || root.get("animation") != null || root.get("history") != null;
  const selection = optionalId(root.get("selected_id"));
  return { document, source, nodes, roots, activeCamera, readOnly, initialSelection: selection && nodes.has(selection) ? selection : null };
}

export function translateNode(project: SceneProject, id: string, translation: Vec): SceneProject {
  const node = project.nodes.get(id);
  if (!node || project.readOnly || (node.kind !== "mesh_box" && node.kind !== "empty")) reject("readOnly");
  for (const axis of AXES) number(translation[axis]);
  // Update only this position in the YAML AST. Do not rebuild other fields or the document.
  const document = project.document.clone();
  const path = ["scene", "nodes", id, "transform"];
  if (!document.hasIn(path)) document.setIn(path, identity);
  for (const axis of AXES) document.setIn([...path, "translation", axis], translation[axis]);
  return parseSceneProject(document.toString({ lineWidth: 0 }));
}

export function exportScene(project: SceneProject): string {
  return project.source;
}
