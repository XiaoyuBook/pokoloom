import { type Box, type Vec3, vec } from "./geometry";
import type { SiteObservation } from "./site";
import { parseStrictJson } from "./strictJson";
import { SURFACE, SURVEY, Terrain } from "./terrain";

/** 整岛模型文件 `pokoloom-island` 0.1，见 docs/island-schema.md。 */
export interface IslandMapJson {
  readonly format: "pokoloom-island";
  readonly format_version: "0.1";
  readonly name: string;
  readonly chunk_size: 32;
  readonly dates: readonly string[];
  readonly chunks: readonly {
    /** 最西、最北一格的坐标，32 的倍数。 */
    readonly east: number;
    readonly south: number;
    /** 以下各层 32 行，第一行最北，每行自西向东。 */
    readonly state: readonly string[];
    readonly surface: readonly string[];
    readonly occupied: readonly string[];
    readonly height: readonly (readonly (number | null)[])[];
    readonly date: readonly (readonly (number | null)[])[];
    readonly conflicts: readonly { readonly east: number; readonly south: number }[];
  }[];
  readonly sites: readonly unknown[];
  readonly objects: readonly unknown[];
}

/** 三种对外状态各有多少格。`cells` 是打开的范围里的总格数。 */
export interface SurveyCount {
  readonly cells: number;
  readonly clear: number;
  readonly unknown: number;
  readonly conflict: number;
}

/** 打开后的整岛模型。形状与 `Field` 相容，可以直接交给 `EditorSession.field`。 */
export interface IslandSurvey {
  readonly name: string;
  readonly size: Vec3;
  /** 未知的列没有读数，不猜高度：有海时与海面齐平，否则放在高度 0，并带未知标记。 */
  readonly terrain: Terrain;
  /** 只列出看清并且空着的地面格，其余一律未知。 */
  readonly site: SiteObservation;
  readonly count: SurveyCount;
  /** 编辑器里高度为 0 的那一层对应的实际高度；实际高度 = 编辑器 y − `lift`。 */
  readonly lift: number;
  /** 岛坐标换成编辑器坐标：东是 x，南是 z（朝向复位视角的近侧）。 */
  toEditor(east: number, south: number): { readonly x: number; readonly z: number };
  /** 编辑器坐标换回岛坐标。 */
  toIsland(x: number, z: number): { readonly east: number; readonly south: number };
  /** 矛盾的列，按从北到南、从西到东排列。 */
  readonly conflicts: readonly { readonly x: number; readonly z: number }[];
}

export class IslandMapError extends Error {}

const CHUNK = 32;
const HEADROOM = 12;
/** 高度落差超过它就不打开：地形的高度用一个字节存。 */
const MAX_RELIEF = 200;
const KIND: Record<string, number> = {
  g: SURFACE.turf,
  p: SURFACE.path,
  s: SURFACE.sand,
  r: SURFACE.rock,
  o: SURFACE.soil,
  w: SURFACE.sand,
};

/**
 * 读取整岛模型文件。格式不对就拒绝，不补默认值。
 * 打开的范围是有数据的块的外接矩形；其中没有写出的块全部是未知。
 */
export function readIslandMap(source: string): IslandSurvey {
  const fail = (message: string) => new IslandMapError(`岛模型文件无效：${message}`);
  const json = parseStrictJson<IslandMapJson>(source, fail);
  if (json?.format !== "pokoloom-island" || json.format_version !== "0.1") throw fail("格式或版本");
  if (typeof json.name !== "string" || json.chunk_size !== CHUNK) throw fail("名称或块大小");
  if (!Array.isArray(json.chunks) || !Array.isArray(json.dates)) throw fail("缺少块或日期表");
  if (json.chunks.length === 0) throw fail("里面没有任何数据");
  const whole = (n: unknown): n is number => Number.isSafeInteger(n);

  let [west, north, east, south] = [Infinity, Infinity, -Infinity, -Infinity];
  const seen = new Set<string>();
  for (const c of json.chunks) {
    if (!whole(c?.east) || !whole(c.south) || c.east % CHUNK !== 0 || c.south % CHUNK !== 0) {
      throw fail("块的坐标");
    }
    const key = `${c.east},${c.south}`;
    if (seen.has(key)) throw fail(`块（东 ${c.east}，南 ${c.south}）重复`);
    seen.add(key);
    west = Math.min(west, c.east);
    north = Math.min(north, c.south);
    east = Math.max(east, c.east + CHUNK);
    south = Math.max(south, c.south + CHUNK);
  }
  const [width, depth] = [east - west, south - north];
  if (width > 4096 || depth > 4096) throw fail("范围太大");

  // 先过一遍，定出高度的范围。
  let [low, high] = [0, 0];
  for (const c of json.chunks) {
    const where = `块（东 ${c.east}，南 ${c.south}）`;
    const layers = [c.state, c.surface, c.occupied, c.height, c.date];
    if (!layers.every((l) => Array.isArray(l) && l.length === CHUNK) || !Array.isArray(c.conflicts)) {
      throw fail(`${where}的层数不对`);
    }
    for (let r = 0; r < CHUNK; r++) {
      const [state, surface, occupied, height, date] = [
        c.state[r]!,
        c.surface[r]!,
        c.occupied[r]!,
        c.height[r]!,
        c.date[r]!,
      ];
      const text = [state, surface, occupied].every((t) => typeof t === "string" && t.length === CHUNK);
      if (!text || !Array.isArray(height) || !Array.isArray(date)) throw fail(`${where}第 ${r + 1} 行`);
      if (height.length !== CHUNK || date.length !== CHUNK) throw fail(`${where}第 ${r + 1} 行长度`);
      if (!/^[?ucmx]+$/.test(state) || !/^[gpwsro?]+$/.test(surface) || !/^[#.?]+$/.test(occupied)) {
        throw fail(`${where}第 ${r + 1} 行有不认识的字`);
      }
      for (let i = 0; i < CHUNK; i++) {
        const read = state[i] === "c" || state[i] === "m" || state[i] === "x";
        const h = height[i];
        const d = date[i];
        const full = surface[i] !== "?" && occupied[i] !== "?" && whole(h) && Math.abs(h) <= 1000;
        const none = surface[i] === "?" && occupied[i] === "?" && h === null;
        const dated = whole(d) && d >= 0 && d < json.dates.length;
        if (read ? !full || !dated : !none || (state[i] === "?" ? d !== null : !dated)) {
          throw fail(`${where}第 ${r + 1} 行第 ${i + 1} 格各层不一致`);
        }
        if (read) {
          low = Math.min(low, h as number);
          high = Math.max(high, h as number);
        }
      }
    }
  }
  // 水面要高于海底，留出两层。
  const lift = 2 - low;
  if (high - low > MAX_RELIEF) throw fail(`高度落差超过 ${MAX_RELIEF} 层`);

  // 最常见的水面当作海面。
  const levels = new Map<number, number>();
  for (const c of json.chunks) {
    for (let r = 0; r < CHUNK; r++) {
      for (let i = 0; i < CHUNK; i++) {
        if (c.surface[r]![i] !== "w") continue;
        const level = c.height[r]![i]! + lift;
        levels.set(level, (levels.get(level) ?? 0) + 1);
      }
    }
  }
  let sea = lift - 1;
  let most = 0;
  for (const [level, cells] of levels) {
    if (cells > most) [sea, most] = [level, cells];
  }
  // 未知的列没有读数，不猜高度：有海时与海面齐平，否则放在高度 0。
  const blank = most > 0 ? sea : lift;

  const ground = new Uint8Array(width * depth).fill(blank);
  const water = new Uint8Array(width * depth);
  const surface = new Uint8Array(width * depth).fill(SURFACE.rock);
  const survey = new Uint8Array(width * depth).fill(SURVEY.unknown);
  const empty: Box[] = [];
  const conflicts: { x: number; z: number }[] = [];
  let [clear, conflict] = [0, 0];
  for (const c of json.chunks) {
    const marked = new Set<number>();
    for (const other of c.conflicts) {
      const [dx, dz] = [other?.east - c.east, other?.south - c.south];
      const inside = whole(dx) && whole(dz) && dx >= 0 && dz >= 0 && dx < CHUNK && dz < CHUNK;
      if (!inside || c.state[dz]![dx] !== "x" || marked.has(dz * CHUNK + dx)) {
        throw fail(`块（东 ${c.east}，南 ${c.south}）的矛盾记录对不上`);
      }
      marked.add(dz * CHUNK + dx);
    }
    for (let r = 0; r < CHUNK; r++) {
      const z = c.south - north + r;
      // 同一行里高度相同、连着的空格合成一条，免得一格一个盒子。
      let run: { x: number; y: number; length: number } | null = null;
      const flush = () => {
        if (run) empty.push({ min: vec(run.x, run.y, z), size: vec(run.length, 1, 1) });
        run = null;
      };
      for (let i = 0; i < CHUNK; i++) {
        const state = c.state[r]![i]!;
        const x = c.east - west + i;
        const at = z * width + x;
        if (state === "?" || state === "u") {
          flush();
          continue;
        }
        if (state === "x") {
          if (!marked.has(r * CHUNK + i)) throw fail(`块（东 ${c.east}，南 ${c.south}）的矛盾格缺少另一边`);
          survey[at] = SURVEY.conflict;
          conflict++;
          conflicts.push({ x, z });
        } else {
          survey[at] = SURVEY.clear;
          clear++;
        }
        const kind = c.surface[r]![i]!;
        const level = c.height[r]![i]! + lift;
        surface[at] = KIND[kind]!;
        if (kind === "w") {
          // 高度是水面；水下没有读数，画成浅浅一层。
          ground[at] = level - 1;
          water[at] = level;
        } else {
          // 被占的格当成高一层的实心，规划时不能压上去；它上面有什么不知道。
          const blocked = c.occupied[r]![i] === "#";
          ground[at] = level + (blocked ? 1 : 0);
          if (blocked) surface[at] = SURFACE.soil;
          if (state !== "x" && !blocked) {
            if (run && run.y === level && run.x + run.length === x) run.length++;
            else {
              flush();
              run = { x, y: level, length: 1 };
            }
            continue;
          }
        }
        flush();
      }
      flush();
    }
  }
  conflicts.sort((a, b) => a.z - b.z || a.x - b.x);
  const terrain = new Terrain({
    name: json.name,
    width,
    depth,
    ground,
    water,
    surface,
    sea,
    floor: sea - 2,
    places: [],
    decor: [],
    survey,
  });
  const cells = width * depth;
  return {
    name: json.name,
    size: vec(width, terrain.peak + HEADROOM, depth),
    terrain,
    site: { confirmed: [], empty },
    count: { cells, clear, conflict, unknown: cells - clear - conflict },
    lift,
    toEditor: (e, s) => ({ x: e - west, z: s - north }),
    toIsland: (x, z) => ({ east: x + west, south: z + north }),
    conflicts,
  };
}

/** 一块矩形范围里三种状态各有多少格。没有勘测数据的地形返回 null。 */
export function surveyCount(
  terrain: Terrain,
  area: { x: number; z: number; width: number; depth: number } | null = null,
): SurveyCount | null {
  const { survey, width } = terrain;
  if (!survey) return null;
  const a = area ?? { x: 0, z: 0, width, depth: terrain.depth };
  let [clear, conflict] = [0, 0];
  for (let z = a.z; z < a.z + a.depth; z++) {
    for (let x = a.x; x < a.x + a.width; x++) {
      const s = terrain.surveyAt(x, z);
      if (s === SURVEY.clear) clear++;
      else if (s === SURVEY.conflict) conflict++;
    }
  }
  const cells = a.width * a.depth;
  return { cells, clear, conflict, unknown: cells - clear - conflict };
}
