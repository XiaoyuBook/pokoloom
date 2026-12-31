import { DataTexture, NearestFilter, RGBAFormat, UnsignedByteType, Vector2, type Vector3 } from "three";
import type { Decor, Terrain, TerrainObject } from "../../core";

/** 四周比自己高得越多，天光越少。255 为完全敞开。 */
export function valleys(terrain: Terrain): Uint8Array {
  const { width: w, depth: d, ground, peak } = terrain;
  const out = new Uint8Array(w * d).fill(255);
  if (peak === 0) return out;
  const reach = 4;
  const blur = (from: ArrayLike<number>, along: number, count: number, across: number, lines: number) => {
    const to = new Float32Array(w * d);
    for (let line = 0; line < lines; line++) {
      const start = line * across;
      let sum = 0;
      const at = (i: number) => from[start + Math.min(count - 1, Math.max(0, i)) * along]!;
      for (let i = -reach; i <= reach; i++) sum += at(i);
      for (let i = 0; i < count; i++) {
        to[start + i * along] = sum / (reach * 2 + 1);
        sum += at(i + reach + 1) - at(i - reach);
      }
    }
    return to;
  };
  const mean = blur(blur(ground, 1, w, w, d), w, d, 1, w);
  for (let i = 0; i < out.length; i++) {
    const depth = Math.max(0, mean[i]! - ground[i]! - 0.4);
    out[i] = Math.round(255 * (1 - 0.42 * (1 - Math.exp(-depth / 3.2))));
  }
  return out;
}

/**
 * 每列一个像素的地面图，着色器按列查：
 * 红 = 勘测状态 + 地表种类 × 8，绿 = 水面高度（没有水为 0），
 * 蓝 = 最上面一格方块的编号（0 为不知道），不透明度 = 洼地的明暗。
 */
export function groundData(terrain: Terrain): Uint8Array<ArrayBuffer> {
  const { width, depth, ground, water, surface, survey, blocks } = terrain;
  const valley = valleys(terrain);
  const data = new Uint8Array(width * depth * 4);
  for (let i = 0; i < width * depth; i++) {
    data[i * 4] = (survey?.[i] ?? 0) + surface[i]! * 8;
    data[i * 4 + 1] = water[i]! > ground[i]! ? water[i]! : 0;
    data[i * 4 + 2] = blocks && blocks.start[i + 1]! > blocks.start[i]! ? blocks.cells[blocks.start[i]!]! : 0;
    data[i * 4 + 3] = valley[i]!;
  }
  return data;
}

function columns(data: Uint8Array<ArrayBuffer>, width: number, depth: number): DataTexture {
  const texture = new DataTexture(data, width, depth, RGBAFormat, UnsignedByteType);
  texture.minFilter = texture.magFilter = NearestFilter;
  texture.needsUpdate = true;
  return texture;
}
/** 用完由调用方释放。 */
export const groundTexture = (terrain: Terrain): DataTexture =>
  columns(groundData(terrain), terrain.width, terrain.depth);

/** 没有东西挡着太阳时记下的余量。比它更亮没有区别。 */
const OPEN = -4;
/** 立着的东西有多高，按四分之一格记。 */
const QUARTER = 4;

/** 影子图里一个字节表示的余量：靠近 0 的地方分得细，影子的边缘才平滑。 */
export function packMargin(margin: number): number {
  const e = Math.sign(margin) * Math.sqrt(Math.abs(margin)) * 16;
  return Math.max(0, Math.min(255, Math.round(128 + e)));
}
export function unpackMargin(byte: number): number {
  const e = (byte - 128) / 16;
  return e * Math.abs(e);
}
/** 余量横向变化得多快，每格最多差 8。 */
const packSlant = (slant: number) => Math.max(0, Math.min(255, Math.round(128 + slant * 15.875)));
const unpackSlant = (byte: number) => (byte - 128) / 15.875;

/** 一件立着的东西：在哪里、多大一片、从多高到多高、底下的地面是不是整片照不到。 */
export interface Caster {
  /** 中心，可以有小数。一格的中心在 0.5。 */
  readonly x: number;
  readonly z: number;
  /** 以它为圆心盖住多大一片，0 为只占所在的一列。 */
  readonly radius: number;
  /** 离地多高才开始挡光。树冠悬在半空，光能从底下斜着照进来。 */
  readonly base: number;
  readonly height: number;
  readonly cover: boolean;
}

/** 影子边缘从亮到暗的范围：余量从 -SOFT[0] 到 SOFT[1]。 */
export const SOFT = [0.3, 0.5] as const;

/**
 * 整座岛的影子，算一次，之后只重算有变化的地方。
 * 太阳的方向不变，所以每一列只要记“影子比地面高出多少”（余量）：正的在影子里，负的照得到。
 * 墙面和立着的东西比地面高，用自己的高度去比同一个余量。
 *
 * 每列四个字节：含立着的东西的余量、余量横着变化多快、只算地形的余量（给立着的东西自己用，
 * 否则它们会被自己挡住）、地面高度。
 */
export class SunShade {
  readonly data: Uint8Array<ArrayBuffer>;
  /** 朝太阳的水平方向，长度是每走一格影子降多少。 */
  readonly toward: Vector2;
  /** 与它垂直的水平方向，单位长度。 */
  readonly across: Vector2;
  readonly #terrain: Terrain;
  readonly #dx: number;
  readonly #dz: number;
  readonly #slope: number;
  /** 岛上最低的地面。影子最远落到那里。 */
  readonly #lowest: number;
  /** 岛上原有的东西各自比地面高多少、从多高开始，和规划里放下的东西比地面高多少。 */
  readonly #fixed: Uint8Array;
  readonly #base: Uint8Array;
  readonly #built: Uint8Array;
  /** 第一位是原有的东西压着，第二位是规划里的物件压着。 */
  readonly #cover: Uint8Array;
  #tallest = 0;

  constructor(terrain: Terrain, sun: Vector3, casters: readonly Caster[] = []) {
    const { width, depth } = terrain;
    this.#terrain = terrain;
    const flat = Math.hypot(sun.x, sun.z);
    // 太阳在正头顶时没有影子，方向随便取一个。
    [this.#dx, this.#dz] = flat > 1e-6 ? [sun.x / flat, sun.z / flat] : [1, 0];
    this.#slope = flat > 1e-6 ? sun.y / flat : 1e6;
    this.toward = new Vector2(this.#dx, this.#dz).multiplyScalar(Math.min(this.#slope, 64));
    this.across = new Vector2(-this.#dz, this.#dx);
    this.#lowest = terrain.ground.reduce((a, b) => Math.min(a, b), 255);
    this.#fixed = new Uint8Array(width * depth);
    this.#base = new Uint8Array(width * depth);
    this.#built = new Uint8Array(width * depth);
    this.#cover = new Uint8Array(width * depth);
    this.data = new Uint8Array(width * depth * 4);
    this.restamp(casters);
  }

  /** 换一批原有的东西（例如隐藏了草木），整张重算。规划里的物件照旧。 */
  restamp(casters: readonly Caster[]): void {
    const { width, depth } = this.#terrain;
    this.#fixed.fill(0);
    this.#base.fill(0);
    this.#tallest = 0;
    for (let i = 0; i < this.#cover.length; i++) {
      this.#cover[i]! &= 2;
      this.#tallest = Math.max(this.#tallest, this.#built[i]!);
    }
    for (const caster of casters) this.#stamp(caster);
    for (let z = 0; z < depth; z++) for (let x = 0; x < width; x++) this.#column(x, z);
  }

  #stamp({ x, z, radius, base, height, cover }: Caster): void {
    const { width, depth } = this.#terrain;
    const tall = Math.min(255, Math.round(height * QUARTER));
    for (let cz = Math.floor(z - radius); cz <= Math.floor(z + radius); cz++) {
      for (let cx = Math.floor(x - radius); cx <= Math.floor(x + radius); cx++) {
        if (cx < 0 || cz < 0 || cx >= width || cz >= depth) continue;
        const away = Math.hypot(cx + 0.5 - x, cz + 0.5 - z);
        if (radius > 0 && away > radius + 0.2) continue;
        const i = cz * width + cx;
        // 树冠四周矮一些，影子的轮廓是圆的。
        const top = Math.round(radius > 0 ? tall * (1 - 0.4 * (away / (radius + 0.2)) ** 2) : tall);
        if (top <= this.#fixed[i]!) continue;
        this.#fixed[i] = top;
        this.#base[i] = Math.min(top, Math.round(base * QUARTER));
        this.#tallest = Math.max(this.#tallest, top);
        if (cover) this.#cover[i]! |= 1;
      }
    }
  }

  /** 从 (px, pz) 朝太阳看过去，别的列把影子投到比地面 `ground` 高出多少。依次是含立着的东西的、只算地形的。 */
  #march(px: number, pz: number, ground: number): [number, number] {
    const { width, depth, ground: heights, peak } = this.#terrain;
    const [dx, dz, slope] = [this.#dx, this.#dz, this.#slope];
    let [cx, cz] = [Math.floor(px), Math.floor(pz)];
    const [stepX, stepZ] = [dx > 0 ? 1 : -1, dz > 0 ? 1 : -1];
    const [everyX, everyZ] = [dx !== 0 ? 1 / Math.abs(dx) : Infinity, dz !== 0 ? 1 / Math.abs(dz) : Infinity];
    let nextX = dx !== 0 ? (dx > 0 ? cx + 1 - px : px - cx) * everyX : Infinity;
    let nextZ = dz !== 0 ? (dz > 0 ? cz + 1 - pz : pz - cz) * everyZ : Infinity;
    const top = peak + this.#tallest / QUARTER;
    let [all, land] = [OPEN, OPEN];
    for (;;) {
      let t: number;
      if (nextX < nextZ) {
        t = nextX;
        cx += stepX;
        nextX += everyX;
      } else {
        t = nextZ;
        cz += stepZ;
        nextZ += everyZ;
      }
      if (cx < 0 || cz < 0 || cx >= width || cz >= depth) break;
      // 光线走到这一列时已经升到这么高。
      const ray = slope * t + ground;
      // 再远的地方再高，影子也到不了这里。
      if (top - ray <= land) break;
      const i = cz * width + cx;
      const here = heights[i]! - ray;
      // 不比这里高的地面挡不住这里。算进去的话，一列里越靠太阳的地方余量越接近 0，
      // 平地上每一格朝太阳的那条边都会暗一道。
      if (heights[i]! > ground) {
        if (here > land) land = here;
        if (here > all) all = here;
      }
      const fixed = this.#fixed[i]!;
      // 悬在半空的东西（树冠）：光线从它底下穿过去，就不算挡。
      if (fixed > 0 && here + this.#base[i]! / QUARTER <= 0.25 && here + fixed / QUARTER > all) {
        all = here + fixed / QUARTER;
      }
      const built = this.#built[i]!;
      if (built > 0 && here + built / QUARTER > all) all = here + built / QUARTER;
    }
    return [all, land];
  }

  /** 重算一列。 */
  #column(x: number, z: number): void {
    const { width, ground } = this.#terrain;
    const i = z * width + x;
    const g = ground[i]!;
    const [ax, az] = [this.across.x * 0.25, this.across.y * 0.25];
    const [left, leftLand] = this.#march(x + 0.5 - ax, z + 0.5 - az, g);
    const [right, rightLand] = this.#march(x + 0.5 + ax, z + 0.5 + az, g);
    let middle = (left + right) / 2;
    let slant = (right - left) / 0.5;
    if (left > 0 !== right > 0) {
      // 影子的侧边从这一列中间穿过：只留边在哪里，两边差多少不重要。
      const [a, b] = [Math.max(-1, Math.min(1, left)), Math.max(-1, Math.min(1, right))];
      middle = (a + b) / 2;
      slant = (b - a) / 0.5;
    }
    // 压在这一列上的东西，底下的地面照不到。
    if (this.#cover[i]) {
      const stood = Math.max(this.#cover[i]! & 1 ? this.#fixed[i]! : 0, this.#cover[i]! & 2 ? this.#built[i]! : 0) / QUARTER;
      if (stood > middle) [middle, slant] = [stood, 0];
    }
    this.data[i * 4] = packMargin(middle);
    this.data[i * 4 + 1] = packSlant(slant);
    this.data[i * 4 + 2] = packMargin((leftLand + rightLand) / 2);
    this.data[i * 4 + 3] = g;
  }

  /**
   * 规划里的物件变了：(x0, z0) 到 (x1, z1)（不含）这一片上，每列现在比地面高出 `heightAt` 格。
   * 只重算影子够得着的地方。返回有没有变化。
   */
  recast(x0: number, z0: number, x1: number, z1: number, heightAt: (x: number, z: number) => number): boolean {
    const { width, depth, ground } = this.#terrain;
    [x0, z0, x1, z1] = [Math.max(0, x0), Math.max(0, z0), Math.min(width, x1), Math.min(depth, z1)];
    // 有变化的列所在的范围，其中最高的（改之前或改之后），和它们的顶最高到哪里。
    let [minX, minZ, maxX, maxZ, tallest, top] = [Infinity, Infinity, -Infinity, -Infinity, 0, 0];
    for (let z = z0; z < z1; z++) {
      for (let x = x0; x < x1; x++) {
        const i = z * width + x;
        const tall = Math.min(255, Math.max(0, Math.round(heightAt(x, z) * QUARTER)));
        const was = this.#built[i]!;
        if (tall === was) continue;
        tallest = Math.max(tallest, tall, was);
        top = Math.max(top, ground[i]! + Math.max(tall, was) / QUARTER);
        this.#built[i] = tall;
        this.#cover[i] = (this.#cover[i]! & 1) | (tall > 0 ? 2 : 0);
        [minX, minZ, maxX, maxZ] = [Math.min(minX, x), Math.min(minZ, z), Math.max(maxX, x), Math.max(maxZ, z)];
      }
    }
    if (tallest === 0) return false;
    this.#tallest = Math.max(this.#tallest, tallest);
    // 影子背着太阳伸出去这么远：山上的东西，影子一直落到山脚下最低的地方。
    const reach = (top - this.#lowest - OPEN) / Math.max(this.#slope, 1e-3) + 1;
    const [fx, fz] = [-this.#dx * reach, -this.#dz * reach];
    const from = [Math.floor(Math.min(minX, minX + fx)) - 1, Math.floor(Math.min(minZ, minZ + fz)) - 1] as const;
    const to = [Math.ceil(Math.max(maxX, maxX + fx)) + 2, Math.ceil(Math.max(maxZ, maxZ + fz)) + 2] as const;
    for (let z = Math.max(0, from[1]); z < Math.min(depth, to[1]); z++) {
      for (let x = Math.max(0, from[0]); x < Math.min(width, to[0]); x++) this.#column(x, z);
    }
    return true;
  }

  /**
   * 与着色器里同样的算法：(x, y, z) 处照不照得到，0 在影子里，1 照得到。不给 `y` 时取那一列的地面。
   * `standing` 为真时按立着的东西算，不被别的立着的东西挡。
   */
  lit(x: number, z: number, y?: number, standing = false): number {
    const { width, depth } = this.#terrain;
    const [cx, cz] = [Math.floor(x), Math.floor(z)];
    if (cx < 0 || cz < 0 || cx >= width || cz >= depth) return 1;
    const at = (cz * width + cx) * 4;
    const lift = (y ?? this.data[at + 3]!) - this.data[at + 3]!;
    const [ox, oz] = [x - cx - 0.5, z - cz - 0.5];
    const along = ox * this.toward.x + oz * this.toward.y;
    const margin = standing
      ? unpackMargin(this.data[at + 2]!) + along
      : unpackMargin(this.data[at]!) + along + unpackSlant(this.data[at + 1]!) * (ox * this.across.x + oz * this.across.y);
    const t = Math.max(0, Math.min(1, (margin - lift + SOFT[0]) / (SOFT[0] + SOFT[1])));
    return 1 - t * t * (3 - 2 * t);
  }

  texture(): DataTexture {
    return columns(this.data, this.#terrain.width, this.#terrain.depth);
  }
}

/**
 * 树冠：伸出占地多远（占地宽度的倍数）、从多高开始、到多高（占高度的比例）。
 * 树干太细，不算。
 */
const CANOPIES: Record<string, readonly [reach: number, base: number, top: number]> = {
  tree: [0.9, 0.36, 0.95],
  fruitTree: [0.9, 0.36, 0.95],
  palm: [1, 0.72, 0.95],
  fir: [0.85, 0.14, 0.9],
  partyTree: [0.7, 0.14, 0.9],
};
/** 默认岛上原有的东西里，哪些实心、有看得出的影子。草丛、栏杆之类太细，不算。 */
const SOLID: ReadonlySet<string> = new Set([
  "slope", "hip", "valley", "flatRoof", "ridge", "dormer", "block", "turf", "house", "hut", "pavilion", "tent",
  "windmill", "waterwheel", "canopy", "awning", "platform", "stairs", "stone-stairs", "crate", "barrel", "counter",
  "machine", "cabinet", "shelf", "pier", "hedge",
]);
/** 实心但矮的：只有占的高度的这么多。枯树只算粗的那截树干，按格数记。 */
const LOW: Record<string, number> = { boulder: 0.55, mound: 0.7 };
const STUMPS: Record<string, number> = { "bare-tree": 1.3 };

/** 一件原有的东西投影子时算作什么。不投影子的返回空。 */
export function castersOf({ look, at, size, turn }: TerrainObject): Caster[] {
  // 记下的是正面靠左的一格，其余往右、往后排，再按朝向转。
  const spin = [
    [1, 0, 0, -1],
    [0, -1, -1, 0],
    [-1, 0, 0, 1],
    [0, 1, 1, 0],
  ][((turn % 4) + 4) % 4]!;
  const cell = (i: number, j: number) =>
    [at.x + 0.5 + i * spin[0]! + j * spin[1]!, at.z + 0.5 + i * spin[2]! + j * spin[3]!] as const;
  const crown = CANOPIES[look];
  if (crown) {
    const [x, z] = cell((size.x - 1) / 2, (size.z - 1) / 2);
    const radius = crown[0] * Math.min(size.x, size.z);
    return [{ x, z, radius, base: crown[1] * size.y, height: crown[2] * size.y, cover: false }];
  }
  const low = STUMPS[look] ?? (LOW[look] === undefined ? undefined : LOW[look] * size.y);
  if (low === undefined && (!SOLID.has(look) || size.y < 1)) return [];
  const out: Caster[] = [];
  for (let j = 0; j < size.z; j++) {
    for (let i = 0; i < size.x; i++) {
      const [x, z] = cell(i, j);
      out.push({ x, z, radius: 0, base: 0, height: low ?? size.y, cover: low === undefined });
    }
  }
  return out;
}

/** 示意用的草木投的影子。花草太矮，不算。 */
export function decorCasters({ kind, at, scale }: Decor): Caster[] {
  const round = (radius: number, base: number, height: number, cover = false): Caster[] => [
    { x: at.x, z: at.z, radius: radius * scale, base: base * scale, height: height * scale, cover },
  ];
  if (kind === "tree") return round(1.5, 1.1, 4);
  if (kind === "palm") return round(1.5, 3.1, 4);
  if (kind === "bush") return round(0.4, 0, 0.7, true);
  if (kind === "rock") return round(0.3, 0, 0.4);
  return [];
}
