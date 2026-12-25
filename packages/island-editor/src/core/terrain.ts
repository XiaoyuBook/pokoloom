import { type Box, type Vec3, contains, vec } from "./geometry";

/** 每列最上面一格的材质。 */
export const SURFACE = { turf: 0, sand: 1, soil: 2, rock: 3, path: 4 } as const;

export type DecorKind = "tree" | "palm" | "bush" | "flower" | "tuft" | "rock" | "lily" | "reed";

/** 地形上的草木石头。只作装饰，规划物件占了它的位置时不再显示。 */
export interface Decor {
  readonly kind: DecorKind;
  /** 底部中心，可以有小数。 */
  readonly at: Vec3;
  readonly scale: number;
  /** 绕竖直方向转过的弧度。 */
  readonly turn: number;
  /** 0 到 1，用来错开颜色和款式。 */
  readonly variant: number;
}

/** 有名字的地点，可以从远处直接飞过去。 */
export interface Place {
  readonly name: string;
  /** 地点中央的那一列，y 是地面高度。 */
  readonly at: Vec3;
}

export interface TerrainData {
  /** 地形的名字。空白平台没有名字。 */
  readonly name: string | null;
  readonly width: number;
  readonly depth: number;
  /** 每列实地的高度，下标 z × width + x。低于这个高度的格子都是实心的。 */
  readonly ground: Uint8Array;
  /** 每列水面的高度，没有水时为 0。水可以填，不算实心。 */
  readonly water: Uint8Array;
  readonly surface: Uint8Array;
  /** 海面高度。 */
  readonly sea: number;
  /** 范围以外的海底高度。 */
  readonly floor: number;
  readonly places: readonly Place[];
  readonly decor: readonly Decor[];
}

/**
 * 规划时的地形：既是背景，也是不能重叠的障碍。坐标相对规划范围的最小角。
 * 它不写进蓝图，也不代表现场情况。
 */
export class Terrain {
  readonly name: string | null;
  readonly width: number;
  readonly depth: number;
  readonly ground: Uint8Array;
  readonly water: Uint8Array;
  readonly surface: Uint8Array;
  readonly sea: number;
  readonly floor: number;
  readonly places: readonly Place[];
  readonly decor: readonly Decor[];
  /** 最高的地面，用来跳过不可能相交的检查。 */
  readonly peak: number;

  constructor(data: TerrainData) {
    this.name = data.name;
    this.width = data.width;
    this.depth = data.depth;
    this.ground = data.ground;
    this.water = data.water;
    this.surface = data.surface;
    this.sea = data.sea;
    this.floor = data.floor;
    this.places = data.places;
    this.decor = data.decor;
    this.peak = data.ground.reduce((a, b) => Math.max(a, b), 0);
  }

  /** 四周临海的空白平台，第 0 层就是地面。 */
  static flat(width: number, depth: number): Terrain {
    const zero = new Uint8Array(width * depth);
    return new Terrain({
      name: null,
      width,
      depth,
      ground: zero,
      water: zero,
      surface: zero,
      sea: -1,
      floor: -3,
      places: [],
      decor: [],
    });
  }

  inside(x: number, z: number): boolean {
    return x >= 0 && z >= 0 && x < this.width && z < this.depth;
  }
  height(x: number, z: number): number {
    return this.inside(x, z) ? this.ground[z * this.width + x]! : this.floor;
  }
  /** 水面高度，没有水的列返回 0。 */
  waterAt(x: number, z: number): number {
    return this.inside(x, z) ? this.water[z * this.width + x]! : 0;
  }
  solid(x: number, y: number, z: number): boolean {
    return y < this.height(x, z);
  }

  /** 与 `box` 相交的实心格，最多给出 `max` 个。 */
  overlap(box: Box, max: number): Vec3[] {
    const cells: Vec3[] = [];
    if (box.min.y >= this.peak) return cells;
    const [ex, ey, ez] = [
      box.min.x + box.size.x,
      box.min.y + box.size.y,
      box.min.z + box.size.z,
    ];
    for (let z = box.min.z; z < ez; z++) {
      for (let x = box.min.x; x < ex; x++) {
        const top = Math.min(ey, this.height(x, z));
        for (let y = box.min.y; y < top; y++) {
          if (cells.length === max) return cells;
          cells.push(vec(x, y, z));
        }
      }
    }
    return cells;
  }

  /** 从这一格往下，第一个能放东西的高度。 */
  standing(x: number, z: number): number {
    return Math.max(0, this.height(x, z), this.waterAt(x, z) - 1);
  }
}

/** 地形恰好铺满范围、并且没有物件埋在地里时，才能套用。 */
export function terrainFits(terrain: Terrain, bounds: Box, boxes: Iterable<Box>): boolean {
  if (terrain.width !== bounds.size.x || terrain.depth !== bounds.size.z) return false;
  if (terrain.peak >= bounds.size.y) return false;
  for (const box of boxes) {
    if (!contains(bounds, box)) return false;
    const { min } = bounds;
    const local = vec(box.min.x - min.x, box.min.y - min.y, box.min.z - min.z);
    if (terrain.overlap({ min: local, size: box.size }, 1).length > 0) return false;
  }
  return true;
}
