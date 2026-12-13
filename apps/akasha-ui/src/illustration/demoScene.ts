// An independently written fixture in the Akasha OS ProjectFile v1 wire format.
const transform = { translation: {x:0,y:0,z:0}, rotation: {x:0,y:0,z:0,w:1}, scale: {x:1,y:1,z:1} };
export const demoScene = JSON.stringify({
  format_version:1, conventions:"ADR-0011", selected_id:"parcel",
  scene: { roots:["layout"], nodes: {
    layout:{id:"layout",name:"Composition",kind:"empty",children:["platform","parcel","pillar"],visible:true},
    platform:{id:"platform",name:"Plateforme",kind:"mesh_box",parent:"layout",visible:true,
      transform:{...transform,scale:{x:4,y:.16,z:3}}},
    parcel:{id:"parcel",name:"Objet principal",kind:"mesh_box",parent:"layout",visible:true,
      transform:{...transform,translation:{x:.5,y:.65,z:.25},scale:{x:1.15,y:1.1,z:.82}}},
    pillar:{id:"pillar",name:"Colonne",kind:"mesh_box",parent:"layout",visible:true,
      transform:{...transform,translation:{x:-1,y:1,z:-.65},scale:{x:.55,y:1.8,z:.55}}},
  }},
}, null, 2);
