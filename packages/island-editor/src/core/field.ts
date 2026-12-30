import { type Box, type Vec3, vec } from "./geometry";
import type { SiteObservation } from "./site";
import { parseStrictJson } from "./strictJson";
import { SURFACE, Terrain } from "./terrain";

/** 实地量出来的一块地。没看清的格子写成 `?`，不能猜。 */
export interface FieldJson {
  readonly format: "pokoloom-field";
  readonly format_version: "0.1";
  readonly name: string;
  /** 与岛上锚点的换算，只供施工定位用。 */
  readonly anchor: {
    readonly name: string;
    readonly east: number;
    readonly south: number;
    readonly note?: string;
  };
  /** 左下角（最左、最近）一格的场地坐标。 */
  readonly origin: { readonly x: number; readonly z: number };
  /** 地面以上看清是空着的层数。 */
  readonly clear_layers: number;
  /** 俯视图，第一行最远，每字一格：地面高度 0 到 9，锚点地面为 0。 */
  readonly height: readonly string[];
  /** 同样大小：`g` 草地，`p` 泥路。 */
  readonly surface: readonly string[];
  /** 占着地面的东西。只知道它挡住第一层，上面算未知。 */
  readonly obstacles: readonly {
    readonly name: string;
    readonly x: number;
    readonly z: number;
    readonly width: number;
    readonly depth: number;
  }[];
}

export interface Field {
  readonly name: string;
  readonly size: Vec3;
  /** 未知的格子没有地面，高度为 0。 */
  readonly terrain: Terrain;
  /** 只列出看清是空的格子，其余一律未知。 */
  readonly site: SiteObservation;
  /**
   * 场地坐标换成编辑器坐标。场地的 z 朝远处，编辑器的 z 朝近处，方向相反。
   */
  toEditor(x: number, z: number): { readonly x: number; readonly z: number };
}

const HEADROOM = 12;

export class FieldError extends Error {}

/** 读取现场文件。格式不对就拒绝，不补默认值。 */
export function readField(source: string): Field {
  const fail = (message: string) => new FieldError(`现场文件无效：${message}`);
  const json = parseStrictJson<FieldJson>(source, fail);
  if (json?.format !== "pokoloom-field" || json.format_version !== "0.1") throw fail("格式或版本");
  const { origin, height, surface, obstacles, clear_layers: clear } = json;
  const whole = (n: unknown): n is number => Number.isSafeInteger(n);
  if (typeof json.name !== "string" || !whole(origin?.x) || !whole(origin.z)) throw fail("名称或原点");
  if (!whole(clear) || clear < 0 || clear > HEADROOM) throw fail("clear_layers");
  if (![height, surface, obstacles].every(Array.isArray)) throw fail("缺少俯视图或占用物");
  const depth = height.length;
  const width = height[0]?.length ?? 0;
  if (width === 0 || surface.length !== depth) throw fail("俯视图大小");

  const ground = new Uint8Array(width * depth);
  const top = new Uint8Array(width * depth).fill(SURFACE.rock);
  const known = new Uint8Array(width * depth);
  for (let z = 0; z < depth; z++) {
    const [h, s] = [height[z]!, surface[z]!];
    if (typeof h !== "string" || typeof s !== "string") throw fail(`第 ${z + 1} 行`);
    if (h.length !== width || s.length !== width) throw fail(`第 ${z + 1} 行长度`);
    if (!/^[0-9?]+$/.test(h) || !/^[gp?]+$/.test(s)) throw fail(`第 ${z + 1} 行有不认识的字`);
    for (let x = 0; x < width; x++) {
      if ((h[x] === "?") !== (s[x] === "?")) throw fail(`第 ${z + 1} 行两张图的未知格不一致`);
      if (h[x] === "?") continue;
      const i = z * width + x;
      known[i] = 1;
      ground[i] = Number(h[x]);
      top[i] = s[x] === "p" ? SURFACE.path : SURFACE.turf;
    }
  }

  const toEditor = (x: number, z: number) => ({ x: x - origin.x, z: depth - 1 - (z - origin.z) });
  const blocked = new Uint8Array(width * depth);
  for (const o of obstacles) {
    if (![o?.x, o?.z, o?.width, o?.depth].every(whole) || o.width < 1 || o.depth < 1) {
      throw fail("占用物的位置或大小");
    }
    for (let dx = 0; dx < o.width; dx++) {
      for (let dz = 0; dz < o.depth; dz++) {
        const at = toEditor(o.x + dx, o.z + dz);
        const i = at.z * width + at.x;
        const inside = at.x >= 0 && at.x < width && at.z >= 0 && at.z < depth;
        if (!inside || !known[i]) throw fail(`${o.name} 占到了未知的格子`);
        blocked[i] = 1;
      }
    }
  }

  const empty: Box[] = [];
  for (let i = 0; i < ground.length; i++) {
    if (!known[i]) continue;
    if (blocked[i]) {
      // 当成实心，规划时不能压上去。
      ground[i]!++;
      top[i] = SURFACE.soil;
    } else if (clear > 0) {
      empty.push({ min: vec(i % width, ground[i]!, Math.floor(i / width)), size: vec(1, clear, 1) });
    }
  }
  const terrain = new Terrain({
    name: json.name,
    width,
    depth,
    ground,
    water: new Uint8Array(width * depth),
    surface: top,
    sea: -1,
    floor: -3,
    places: [],
    decor: [],
  });
  const size = vec(width, terrain.peak + HEADROOM, depth);
  return { name: json.name, size, terrain, site: { confirmed: [], empty }, toEditor };
}
