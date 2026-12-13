import { describe, expect, it } from "vitest";
import { parse } from "yaml";
import { demoScene } from "./demoScene";
import { exportScene, MAX_PROJECT_BYTES, parseSceneProject, translateNode } from "./sceneProject";
import { previewScene } from "./scenePreview";

describe("Illustration Studio interchange", () => {
  it("preserves other fields on edit and exports an untouched file exactly as opened", () => {
    const original = JSON.parse(demoScene);
    original.scene.nodes.parcel.material = { tint:[0.5,0.3,1], roughness:0.2 };
    original.render_preset = { name:"Ink", opaque_metadata:["keep"] };
    const source = "# audit\n" + JSON.stringify(original,null,2);
    const project = parseSceneProject(source);
    expect(exportScene(project)).toBe(source);
    const edited = translateNode(project,"parcel",{x:2,y:3,z:-1});
    original.scene.nodes.parcel.transform.translation = {x:2,y:3,z:-1};
    const yaml = exportScene(edited);
    expect(parse(yaml)).toEqual(original);
    expect(yaml).toContain("# audit");
    expect(parseSceneProject(yaml).nodes.get("parcel")?.transform.translation.x).toBe(2);
  });

  it("never edits a scene with locks, animation or undo history", () => {
    for (const [key,value] of [
      ["locks",{by_node:{parcel:[{kind:"transform"}]}}],
      ["animation",{keyframes:[]}],
      ["history",{entries:[]}],
    ] as const) {
      const o=JSON.parse(demoScene);
      o[key]=value;
      const project=parseSceneProject(JSON.stringify(o));
      expect(project.readOnly).toBe(true);
      expect(()=>translateNode(project,"parcel",{x:0,y:0,z:0})).toThrow("readOnly");
    }
  });

  it("rejects aliases, duplicate keys, invalid rotations, cyclic hierarchy and oversized documents", () => {
    const parseProject = (o:unknown) => parseSceneProject(JSON.stringify(o));
    expect(()=>parseSceneProject("format_version: &v 1\nconventions: *v")).toThrow("invalid");
    expect(()=>parseSceneProject("format_version: 1\nformat_version: 2")).toThrow("invalid");
    expect(()=>parseSceneProject(" ".repeat(MAX_PROJECT_BYTES+1))).toThrow("size");
    expect(()=>parseProject({...JSON.parse(demoScene),format_version:2})).toThrow("version");
    const wrong=JSON.parse(demoScene);
    wrong.scene.nodes.parcel.transform.rotation.w=0;
    expect(()=>parseProject(wrong)).toThrow("transform");
    const cyclic=JSON.parse(demoScene);
    cyclic.scene.nodes.parcel.children=["layout"];
    expect(()=>parseProject(cyclic)).toThrow("hierarchy");
    const missing=JSON.parse(demoScene);
    delete missing.scene.nodes.parcel;
    expect(()=>parseProject(missing)).toThrow("hierarchy");
  });

  it("projects parent transformations, omits hidden nodes and only marks external meshes", () => {
    const scene=JSON.parse(demoScene);
    const before=parseSceneProject(demoScene);
    scene.scene.nodes.layout.transform={translation:{x:0,y:0,z:0},rotation:{x:0,y:1,z:0,w:0},scale:{x:1,y:1,z:1}};
    const parentRotated=parseSceneProject(JSON.stringify(scene));
    expect(previewScene(parentRotated).faces.filter(p=>p.node==="parcel"))
      .not.toEqual(previewScene(before).faces.filter(p=>p.node==="parcel"));
    scene.scene.nodes.parcel.kind="mesh_asset";
    scene.scene.nodes.parcel.mesh_uri="https://invalid.example/no-fetch.glb";
    scene.scene.nodes.pillar.visible=false;
    const external=previewScene(parseSceneProject(JSON.stringify(scene)));
    expect(external.markers.map(x=>x.id)).toEqual(["parcel"]);
    expect([...new Set(external.faces.map(x=>x.node))]).toEqual(["platform"]);
  });
});
