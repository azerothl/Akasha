import type { SceneNode, SceneProject, Vec } from "./sceneProject";

type Projected = { x: number; y: number; depth: number };
export type PreviewFace = { id: string; node: string; points: string; tone: number };
export type PreviewMarker = { id: string; x: number; y: number };

const corners: Vec[] = [
  {x: -.5,y: -.5,z: -.5},{x: .5,y: -.5,z: -.5},{x: .5,y: .5,z: -.5},{x: -.5,y: .5,z: -.5},
  {x: -.5,y: -.5,z: .5},{x: .5,y: -.5,z: .5},{x: .5,y: .5,z: .5},{x: -.5,y: .5,z: .5},
];
const faces = [[0,1,2,3],[4,5,6,7],[0,1,5,4],[3,2,6,7],[0,4,7,3],[1,5,6,2]];
const add = (a: Vec, b: Vec): Vec => ({x:a.x+b.x,y:a.y+b.y,z:a.z+b.z});
const scale = (a: Vec, b: number): Vec => ({x:a.x*b,y:a.y*b,z:a.z*b});
const cross = (a: Vec, b: Vec): Vec => ({x:a.y*b.z-a.z*b.y,y:a.z*b.x-a.x*b.z,z:a.x*b.y-a.y*b.x});

function transform(point: Vec, node: SceneNode): Vec {
  const {rotation:q,scale:s,translation:t} = node.transform;
  const length = Math.hypot(q.x,q.y,q.z,q.w);
  const u = scale(q, 1/length);
  const p = {x:point.x*s.x,y:point.y*s.y,z:point.z*s.z};
  // ADR-0011: local scale, right-handed quaternion rotation, then local translation.
  const twice = scale(cross(u,p),2);
  return add(add(p,add(scale(twice,q.w/length),cross(u,twice))),t);
}

function project(p: Vec): Projected {
  return {x:(p.x-p.z)*Math.SQRT1_2,y:(p.x+p.z)*.408248-p.y*.816497,depth:(p.x+p.y+p.z)/Math.sqrt(3)};
}

export function previewScene(projectData: SceneProject): { faces: PreviewFace[]; markers: PreviewMarker[] } {
  const objects: {node: SceneNode; points: Projected[]}[] = [];
  const all: Projected[] = [];
  function walk(id: string, parent: (p: Vec) => Vec, parentVisible: boolean) {
    const node = projectData.nodes.get(id);
    if (!node) return;
    const world = (p: Vec) => parent(transform(p,node));
    const visible = parentVisible && node.visible;
    if (visible && (node.kind === "mesh_box" || node.kind === "mesh_asset")) {
      const points = (node.kind === "mesh_box" ? corners : [{x:0,y:0,z:0}]).map(point => project(world(point)));
      if (points.every(point => Math.abs(point.x) <= 1e8 && Math.abs(point.y) <= 1e8)) {
        objects.push({node,points});
        all.push(...points);
      }
    }
    for (const child of node.children) walk(child,world,visible);
  }
  for (const id of projectData.roots) walk(id,(p)=>p,true);
  if (!all.length) return {faces:[], markers:[]};
  const bounds = {
    x0:Math.min(...all.map(p=>p.x)), x1:Math.max(...all.map(p=>p.x)),
    y0:Math.min(...all.map(p=>p.y)), y1:Math.max(...all.map(p=>p.y)),
  };
  const zoom = Math.min(544/Math.max(1,bounds.x1-bounds.x0),324/Math.max(1,bounds.y1-bounds.y0));
  const xy = (p: Projected) => ({
    x:320+(p.x-(bounds.x0+bounds.x1)/2)*zoom,
    y:210+(p.y-(bounds.y0+bounds.y1)/2)*zoom,
  });
  const result: (PreviewFace & {depth:number})[]=[];
  const markers: PreviewMarker[]=[];
  for (const {node,points} of objects) {
    if (node.kind === "mesh_asset") {
      markers.push({id:node.id,...xy(points[0])});
    } else {
      faces.forEach((face, tone) => {
        const pointsOnFace=face.map(i=>points[i]);
        result.push({
          id:node.id+":"+tone,node:node.id,tone,
          points:pointsOnFace.map(p=>{const c=xy(p);return c.x.toFixed(2)+","+c.y.toFixed(2);}).join(" "),
          depth:pointsOnFace.reduce((sum,p)=>sum+p.depth,0)/4,
        });
      });
    }
  }
  result.sort((a,b)=>a.depth-b.depth);
  return {faces:result,markers};
}
