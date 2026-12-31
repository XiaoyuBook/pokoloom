import {
  BufferGeometry,
  DataTexture,
  Float32BufferAttribute,
  Mesh,
  type ShaderMaterial,
} from "three";
import { SURVEY, type SessionState, contains, fromBox, vec } from "../core";
import { CELL, layerMaterial } from "./materials";

/** 工作层所在的平面：按层放置时的格线，以及这一层的现场状态和区域。 */
export class LayerPlane {
  readonly mesh: Mesh<BufferGeometry, ShaderMaterial>;
  #cells: DataTexture | null = null;

  constructor() {
    const quad = new BufferGeometry();
    quad.setAttribute("position", new Float32BufferAttribute([0, 0, 0, 0, 0, 1, 1, 0, 1, 1, 0, 0], 3));
    quad.setAttribute("uv", new Float32BufferAttribute([0, 0, 0, 1, 1, 1, 1, 0], 2));
    quad.setIndex([0, 1, 2, 0, 2, 3]);
    this.mesh = new Mesh(quad, layerMaterial());
    this.mesh.renderOrder = 2;
  }

  update({ plan, plot, layer, snap, site }: SessionState): void {
    const { min } = plan.bounds;
    const zones = plan.zones
      .filter((z) => z.kind !== "place")
      .map((z) => ({
        kind: z.kind === "keep" ? CELL.keep : CELL.mustBeEmpty,
        box: fromBox(z.bounds),
      }))
      .filter(({ box }) => layer >= box.min.y && layer < box.min.y + box.size.y);
    const { uniforms } = this.mesh.material;
    this.mesh.visible = plot !== null && (snap === "layer" || site !== null || zones.length > 0);
    if (!plot || !this.mesh.visible) return;

    const { width, depth } = plot;
    if (this.#cells?.image.width !== width || this.#cells.image.height !== depth) {
      this.#cells?.dispose();
      this.#cells = new DataTexture(new Uint8Array(width * depth * 4), width, depth);
    }
    const data = this.#cells.image.data as Uint8Array;
    data.fill(0);
    for (let z = 0; z < depth; z++) {
      for (let x = 0; x < width; x++) {
        const at = (z * width + x) * 4;
        const box = { min: vec(plot.x + x, layer, plot.z + z), size: vec(1, 1, 1) };
        if (site) {
          const state = site.at(box.min);
          // 默认岛的地面上已经有圆点。贴着地面放时再把它上方画满斜线，什么都看不清。
          const plain = snap === "surface" && state === "unknown" && plan.terrain.surveyAt(box.min.x - min.x, box.min.z - min.z) === SURVEY.preset;
          if (!plain) data[at] = CELL[state];
        }
        if (zones.length > 0) data[at + 1] = zones.find((q) => contains(q.box, box))?.kind ?? 0;
      }
    }
    this.#cells.needsUpdate = true;
    uniforms.cells!.value = this.#cells;
    uniforms.size!.value.set(width, depth);
    uniforms.gridded!.value = snap === "layer" ? 1 : 0;
    this.mesh.position.set(plot.x - min.x, layer - min.y + 0.02, plot.z - min.z);
    this.mesh.scale.set(width, 1, depth);
  }

  dispose(): void {
    this.#cells?.dispose();
    this.mesh.geometry.dispose();
    this.mesh.material.dispose();
  }
}
