import { type Box, type Vec3, contains, vec } from "./geometry";

/** 每列最上面一格的材质。 */
export const SURFACE = { turf: 0, sand: 1, soil: 2, rock: 3, path: 4 } as const;

/**
 * 每列的勘测状态，也说明数据从哪来。只有从扫描得到的地形才有。
 * `clear` 本人扫描看清；`edited` 本人改正过；`preset` 只有随软件带的默认岛数据，没有核实过；
 * `unknown` 没有读数；`conflict` 前后读数矛盾；`outside` 不属于岛。
 */
export const SURVEY = { clear: 0, unknown: 1, conflict: 2, preset: 3, edited: 4, outside: 5 } as const;

/** 在用户自己的岛上核实过。只有默认岛数据的列不算。 */
export const isVerified = (state: number): boolean => state === SURVEY.clear || state === SURVEY.edited;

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

/** 每列露在外面的方块各是什么。只影响外观，有素材包时按它贴图。 */
export interface TerrainBlocks {
  /** 方块的素材标识，最多 `MAX_BLOCK_KEYS` 种。 */
  readonly keys: readonly string[];
  /** 第 i 列的格子是 `cells` 的 `start[i]` 到 `start[i + 1]`，从最上面一格往下。 */
  readonly start: Uint32Array;
  /** `keys` 的下标加一，0 为不知道。 */
  readonly cells: Uint8Array;
}
/** 每种方块要两层贴图，显卡保证的层数是 256。 */
export const MAX_BLOCK_KEYS = 128;

/** 默认岛上原来就立着的一件东西。只画出来看，没有核实过。 */
export interface TerrainObject {
  /** 画成什么样，不认识的不画。 */
  readonly look: string;
  readonly key: string;
  /** 面朝南时占的宽、高、深。 */
  readonly size: Vec3;
  /** 主色，null 为默认。 */
  readonly color: string | null;
  /** 正面靠左的一格，坐标相对规划范围的最小角。其余的格往右、往后排。 */
  readonly at: Vec3;
  /** 朝向：0 南、1 东、2 北、3 西。 */
  readonly turn: number;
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
  /** 每列的勘测状态（`SURVEY`），下标同 `ground`。示意地形和空白平台不填。 */
  readonly survey?: Uint8Array;
  /** 本人的岛与默认岛不同的列。 */
  readonly changes?: readonly { readonly x: number; readonly z: number }[];
  /** 宝可梦中心门前的地面在哪一格。有它时，规划以这里为定位点，存成蓝图再打开仍对得上。 */
  readonly origin?: Vec3;
  readonly blocks?: TerrainBlocks;
  readonly objects?: readonly TerrainObject[];
  /** 整座岛在海面以下。水面只用来看，规划在水底进行。 */
  readonly undersea?: boolean;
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
  readonly survey: Uint8Array | null;
  readonly changes: readonly { readonly x: number; readonly z: number }[];
  readonly origin: Vec3 | null;
  readonly blocks: TerrainBlocks | null;
  readonly objects: readonly TerrainObject[];
  readonly undersea: boolean;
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
    this.survey = data.survey ?? null;
    this.changes = data.changes ?? [];
    this.origin = data.origin ?? null;
    this.blocks = data.blocks ?? null;
    this.objects = data.objects ?? [];
    this.undersea = data.undersea ?? false;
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
  /** 这一列的勘测状态。没有勘测数据的地形一律算看清，范围以外算未知。 */
  surveyAt(x: number, z: number): number {
    if (!this.survey) return SURVEY.clear;
    return this.inside(x, z) ? this.survey[z * this.width + x]! : SURVEY.unknown;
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

  /** 水面当不当成能放东西的一层。整座岛在海里时不当：要放到水底去。 */
  get floats(): boolean {
    return !this.undersea;
  }
  /** 从这一格往下，第一个能放东西的高度。水可以填，水面那一格也算；整座岛在海里时只算水底。 */
  standing(x: number, z: number): number {
    return Math.max(0, this.height(x, z), this.floats ? this.waterAt(x, z) - 1 : 0);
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
