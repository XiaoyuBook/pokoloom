import { type Box, type Vec3, UP, add, contains, raycastCells, sub, vec } from "./geometry";
import type { Piece, Plan } from "./plan";

/** 指针指着的地方。坐标是规划里的绝对坐标。 */
export interface Aim {
  /** 指着的物件；指着地面或水面时为 null。 */
  readonly piece: Piece | null;
  /** 被指着的那一格。指着水面时就是水面那一格，因为水可以填。 */
  readonly solid: Vec3;
  /** 贴着被指的面、新物件应当占的那一格。 */
  readonly free: Vec3;
  /** 被指的面朝外的方向。 */
  readonly face: Vec3;
}

/**
 * `origin` 相对规划范围的最小角。看不见的物件不挡视线；
 * `ceiling` 以上的地面已经切掉，也不挡（同样相对最小角）。
 */
export function aimAt(
  plan: Plan,
  origin: Vec3,
  direction: Vec3,
  visible: (piece: Piece) => boolean = () => true,
  ceiling = Infinity,
): Aim | null {
  const { min, size } = plan.bounds;
  const { terrain } = plan;
  const at = (x: number, y: number, z: number, face: Vec3, piece: Piece | null): Aim => {
    const solid = add(vec(x, y, z), min);
    return { piece, solid, free: add(solid, face), face };
  };
  return (
    raycastCells<Aim>(
      origin,
      direction,
      size,
      (x, y, z, entered) => {
        const face = entered ?? UP;
        const piece = plan.pieceAt(vec(x + min.x, y + min.y, z + min.z));
        if (piece && visible(piece)) return at(x, y, z, face, piece);
        if (y >= ceiling) return undefined;
        if (terrain.solid(x, y, z)) return at(x, y, z, face, null);
        if (terrain.floats && y === terrain.waterAt(x, z) - 1 && direction.y < 0) {
          const cell = add(vec(x, y, z), min);
          return { piece: null, solid: cell, free: cell, face: UP };
        }
        return undefined;
      },
      // 从底面穿出去，就是指着第 0 层的地面。
      (cell, face) => (face.y > 0 ? at(cell.x, cell.y - 1, cell.z, UP, null) : undefined),
    ) ?? null
  );
}

/** 旋转后占地为 `size` 的物件贴着 `face` 放在 `cell` 时的最小角：贴面，其余方向居中。 */
export function seat(cell: Vec3, face: Vec3, size: Vec3): Vec3 {
  const along = (k: "x" | "y" | "z") => {
    if (face[k] < 0) return cell[k] - size[k] + 1;
    if (face[k] > 0 || k === "y") return cell[k];
    return cell[k] - Math.floor((size[k] - 1) / 2);
  };
  return vec(along("x"), along("y"), along("z"));
}

/** 这一列从上往下看，第一个能放东西的高度（绝对坐标）。顶上也满了时返回 null。 */
export function standingOn(plan: Plan, x: number, z: number): number | null {
  const { min, size } = plan.bounds;
  if (!contains(plan.bounds, { min: vec(x, min.y, z), size: vec(1, 1, 1) })) return null;
  const local = sub(vec(x, min.y, z), min);
  const ground = plan.terrain.standing(local.x, local.z);
  for (let y = size.y - 1; y >= ground; y--) {
    if (plan.pieceAt(vec(x, y + min.y, z))) return y + 1 < size.y ? y + 1 + min.y : null;
  }
  return ground < size.y ? ground + min.y : null;
}

/** 悬空的 `box` 正下方最高的地面或物件顶面（绝对坐标），不高于 `box` 的底面。 */
export function supportBelow(plan: Plan, box: Box): number {
  const { min } = plan.bounds;
  let best = min.y;
  for (let z = box.min.z; z < box.min.z + box.size.z; z++) {
    for (let x = box.min.x; x < box.min.x + box.size.x; x++) {
      const ground = plan.terrain.standing(x - min.x, z - min.z) + min.y;
      let y = box.min.y;
      while (y > Math.max(best, ground) && !plan.pieceAt(vec(x, y - 1, z))) y--;
      best = Math.max(best, Math.min(y, box.min.y));
    }
  }
  return best;
}

/** 建造时操作的一块地，竖直方向不限。 */
export interface Plot {
  readonly x: number;
  readonly z: number;
  readonly width: number;
  readonly depth: number;
}
/** 地块的边长。 */
export const PLOT_SIDE = 32;
/** 不超过这个边长的规划整个就是一块地，没有俯瞰全岛这一步。 */
const SINGLE_PLOT = 48;

export function wholePlot({ min, size }: Box): Plot | null {
  return Math.max(size.x, size.z) <= SINGLE_PLOT
    ? { x: min.x, z: min.z, width: size.x, depth: size.z }
    : null;
}
/** 以 (x, z) 为中心的地块，靠边时往里收，不超出规划范围。 */
export function plotAround({ min, size }: Box, x: number, z: number): Plot {
  const width = Math.min(PLOT_SIDE, size.x);
  const depth = Math.min(PLOT_SIDE, size.z);
  const place = (from: number, length: number, side: number, at: number) =>
    Math.min(from + length - side, Math.max(from, Math.round(at - side / 2)));
  return { x: place(min.x, size.x, width, x), z: place(min.z, size.z, depth, z), width, depth };
}
export const inPlot = (plot: Plot, x: number, z: number): boolean =>
  x >= plot.x && z >= plot.z && x < plot.x + plot.width && z < plot.z + plot.depth;
export const plotHolds = (plot: Plot, { min, size }: Box): boolean =>
  inPlot(plot, min.x, min.z) && inPlot(plot, min.x + size.x - 1, min.z + size.z - 1);
