import { type Box, type Vec3, add, cellsOf, contains, sub, vec } from "./geometry";

/**
 * 现场核对结果，由外部提供，编辑器只读。
 * 没有列在这里的格子一律视为未知，不能当成空地或已完成。
 */
export interface SiteObservation {
  readonly confirmed: readonly Box[];
  readonly empty: readonly Box[];
}
export type SiteCell = "confirmed" | "empty" | "unknown";

/** 规划范围内的现场状态索引。 */
export class SiteIndex {
  readonly #cells = new Map<number, SiteCell>();

  constructor(
    observation: SiteObservation,
    readonly bounds: Box,
  ) {
    for (const state of ["confirmed", "empty"] as const) {
      for (const box of observation[state]) {
        for (const cell of cellsOf(clip(box, bounds))) {
          const key = this.#key(cell);
          const known = this.#cells.get(key);
          // 互相矛盾的记录不可信，按未知处理。
          this.#cells.set(key, known && known !== state ? "unknown" : state);
        }
      }
    }
  }

  at(cell: Vec3): SiteCell {
    if (!contains(this.bounds, { min: cell, size: vec(1, 1, 1) })) return "unknown";
    return this.#cells.get(this.#key(cell)) ?? "unknown";
  }

  /** 占用的每一格都已确认，才算现场已确认。 */
  confirmed(box: Box): boolean {
    for (const cell of cellsOf(box)) if (this.at(cell) !== "confirmed") return false;
    return true;
  }

  #key(c: Vec3): number {
    const { min, size } = this.bounds;
    return c.x - min.x + size.x * (c.z - min.z + size.z * (c.y - min.y));
  }
}

function clip(box: Box, to: Box): Box {
  const a = add(box.min, box.size);
  const b = add(to.min, to.size);
  const min = vec(
    Math.max(box.min.x, to.min.x),
    Math.max(box.min.y, to.min.y),
    Math.max(box.min.z, to.min.z),
  );
  const end = vec(Math.min(a.x, b.x), Math.min(a.y, b.y), Math.min(a.z, b.z));
  return { min, size: sub(end, min) };
}
