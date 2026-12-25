import {
  BufferGeometry,
  Color,
  Group,
  InstancedMesh,
  type Material,
  Matrix4,
  Quaternion,
  Vector3,
} from "three";
import type { Decor, Terrain } from "../../core";
import { DECOR } from "./decorShapes";

/** 岛上的草木石头。同一种形状合成一批绘制。 */
export class Greenery {
  readonly group = new Group();
  readonly #owned: { dispose(): void }[] = [];
  readonly #plants: { decor: Decor; mesh: InstancedMesh; slot: number; matrix: Matrix4; shown: boolean }[] = [];

  constructor(terrain: Terrain, material: Material) {
    const batches = Map.groupBy(terrain.decor, (d) => {
      const { styles } = DECOR[d.kind];
      return `${d.kind}:${Math.min(styles - 1, Math.floor(d.variant * styles))}`;
    });
    for (const [key, items] of batches) {
      const [kind, style] = key.split(":") as [Decor["kind"], string];
      const look = DECOR[kind];
      const geometry: BufferGeometry = look.build(Number(style));
      const mesh = new InstancedMesh(geometry, material, items.length);
      mesh.castShadow = look.shadow;
      mesh.receiveShadow = true;
      mesh.frustumCulled = false;
      this.#owned.push(geometry, mesh);
      items.forEach((decor, slot) => {
        const matrix = new Matrix4().compose(
          new Vector3(decor.at.x, decor.at.y, decor.at.z),
          new Quaternion().setFromAxisAngle(UP, decor.turn),
          new Vector3().setScalar(decor.scale),
        );
        mesh.setMatrixAt(slot, matrix);
        const pick = Math.floor(decor.variant * 97) % look.tints.length;
        mesh.setColorAt(slot, new Color(look.tints[pick]));
        this.#plants.push({ decor, mesh, slot, matrix, shown: true });
      });
      this.group.add(mesh);
    }
  }

  /** 规划物件占了位置的草木不再显示，物件移走后恢复。返回是否有变化。 */
  makeRoom(occupied: (x: number, y: number, z: number) => boolean): boolean {
    let changed = false;
    for (const plant of this.#plants) {
      const { at, kind } = plant.decor;
      const { reach, tall } = DECOR[kind];
      const [cx, cz] = [Math.floor(at.x), Math.floor(at.z)];
      // 睡莲贴着水面，占的是水面那一格。
      const [y0, y1] = tall === 0 ? [at.y - 1, at.y] : [at.y, at.y + tall];
      let shown = true;
      for (let y = y0; y < y1 && shown; y++) {
        for (let z = cz - reach; z <= cz + reach && shown; z++) {
          for (let x = cx - reach; x <= cx + reach && shown; x++) shown = !occupied(x, y, z);
        }
      }
      if (shown === plant.shown) continue;
      plant.shown = shown;
      plant.mesh.setMatrixAt(plant.slot, shown ? plant.matrix : HIDDEN);
      plant.mesh.instanceMatrix.needsUpdate = true;
      changed = true;
    }
    return changed;
  }

  dispose(): void {
    for (const o of this.#owned) o.dispose();
  }
}

const UP = new Vector3(0, 1, 0);
const HIDDEN = new Matrix4().makeScale(0, 0, 0);
