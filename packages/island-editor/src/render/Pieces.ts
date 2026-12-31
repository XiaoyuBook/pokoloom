import { Color, Group, Matrix4, Vector3, Vector4 } from "three";
import type { Piece, Plan } from "../core";
import { Batch } from "./Batch";
import type { Look, Looks } from "./Looks";
import { boxMatrix, pieceMatrix } from "./orientation";
import type { Lamp } from "./world/lamps";

/** 已经放下的物件。同样的外观合成一批，增删一件只改动一个槽位。 */
export class Pieces {
  readonly group = new Group();
  readonly #looks: Looks;
  readonly #frames: Batch;
  readonly #batches = new Map<string, Batch>();
  readonly #placed = new Map<number, { readonly batch: Batch; readonly piece: Piece }>();
  /** 放下的灯，位置与画面一致。 */
  readonly lamps = new Map<number, Lamp>();

  /** `frames` 画物件的外框，样式由 `styleOf` 决定，不需要外框时返回 null。 */
  constructor(
    looks: Looks,
    frames: Batch,
    readonly styleOf: (piece: Piece) => Color | null,
  ) {
    this.#looks = looks;
    this.#frames = frames;
  }

  has(id: number): boolean {
    return this.#placed.has(id);
  }
  get size(): number {
    return this.#placed.size;
  }
  get ids(): Iterable<number> {
    return this.#placed.keys();
  }

  /** `born` 是放下的时刻，刚放下的会弹一下。 */
  show(piece: Piece, plan: Plan, born = 0): void {
    if (this.#placed.has(piece.id)) return;
    const look = this.#looks.of(plan.catalog.placeables.get(piece.placeableId)!);
    let batch = this.#batches.get(look.key);
    if (!batch) {
      batch = new Batch(this.group, look.parts, (m) => {
        m.castShadow = m.receiveShadow = true;
      });
      this.#batches.set(look.key, batch);
    }
    const matrix = pieceMatrix(plan.boxOf(piece), piece.rotation, plan.bounds.min, SCRATCH);
    const { color, skin } = worn(piece, look);
    batch.add(piece.id, matrix, color, { born, skin, accent: look.accent });
    if (look.lamp) {
      const { x, y, z, w } = look.lamp;
      const at = new Vector3(x, y, z).applyMatrix4(matrix);
      this.lamps.set(piece.id, new Vector4(at.x, at.y, at.z, w));
    }
    this.#placed.set(piece.id, { batch, piece });
    this.#frame(piece, plan);
  }
  hide(id: number): void {
    this.#placed.get(id)?.batch.remove(id);
    this.#frames.remove(id);
    this.#placed.delete(id);
    this.lamps.delete(id);
  }

  /** 选中或核对结果变了，重画外框。 */
  restyle(id: number, plan: Plan): void {
    const placed = this.#placed.get(id);
    if (!placed) return;
    this.#frames.remove(id);
    this.#frame(placed.piece, plan);
  }

  /** 这几种物件的外观变了。 */
  relook(placeableIds: ReadonlySet<string>, plan: Plan): boolean {
    const stale = [...this.#placed.values()].filter((p) => placeableIds.has(p.piece.placeableId));
    for (const { piece } of stale) this.hide(piece.id);
    for (const { piece } of stale) this.show(piece, plan);
    return stale.length > 0;
  }

  clear(): void {
    for (const batch of this.#batches.values()) batch.dispose();
    this.#batches.clear();
    this.#placed.clear();
    this.lamps.clear();
    this.#frames.clear();
  }

  #frame(piece: Piece, plan: Plan): void {
    const style = this.styleOf(piece);
    if (style) this.#frames.add(piece.id, boxMatrix(plan.boxOf(piece), plan.bounds.min, SCRATCH), style);
  }
}

const SCRATCH = new Matrix4();

/** 一件物件实际的颜色与贴图：有涂装时用涂装的颜色。 */
export function worn(piece: Pick<Piece, "at" | "paint">, look: Look): { color: Color; skin: number } {
  const paint = piece.paint?.find((p) => p.color !== undefined)?.color;
  const painted = paint !== undefined && look.paintable;
  // 相邻同色方块略有深浅，成片铺设时仍能看出单格。
  const { x, y, z } = piece.at;
  const shade = 0.97 + (((x * 7 + z * 13 + y * 5) % 8) / 7) * 0.06;
  return {
    color: (paint === undefined ? look.color.clone() : new Color(paint)).multiplyScalar(shade),
    skin: painted ? 0 : look.skin,
  };
}
