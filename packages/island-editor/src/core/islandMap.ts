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

/** 随软件发布的默认岛 `pokoloom-default-island` 0.1，见 docs/default-island.md。 */
export interface DefaultIslandJson {
  readonly format: "pokoloom-default-island";
  readonly format_version: "0.1";
  readonly name: string;
  readonly chunk_size: 32;
  /** 第一层是露天层；后面可能有这个版本还不认识的层。 */
  readonly layers: readonly {
    readonly id: string;
    readonly chunks: readonly {
      readonly east: number;
      readonly south: number;
      readonly state: readonly string[];
      readonly surface: readonly string[];
      readonly height: readonly (readonly (number | null)[])[];
    }[];
  }[];
}

/** 各种来源和状态各有多少格。`cells` 是打开的范围里的总格数，不含岛外。 */
export interface SurveyCount {
  readonly cells: number;
  /** 本人扫描看清的。 */
  readonly clear: number;
  /** 本人改正过的。 */
  readonly edited: number;
  /** 只有默认岛的数据，没有核实过。 */
  readonly preset: number;
  readonly unknown: number;
  readonly conflict: number;
}

/** 打开后的整岛模型。形状与 `Field` 相容，可以直接交给 `EditorSession.field`。 */
export interface IslandSurvey {
  readonly name: string;
  readonly size: Vec3;
  /** 未知的列没有读数，不猜高度：有海时与海面齐平，否则放在高度 0，并带未知标记。水面高度没量过的列画在海面。 */
  readonly terrain: Terrain;
  /** 只列出本人扫描或改正过、并且空着的地面格。只有默认岛数据的格一律未知，不当成现场情况。 */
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
  /** 本人的岛与默认岛不同的列，即“这里改动过”。排列同上。 */
  readonly changes: readonly { readonly x: number; readonly z: number }[];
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
const whole = (n: unknown): n is number => Number.isSafeInteger(n);

/** 两层数据里的一格。`height` 为 null 时是没量过高度的水面。 */
interface Reading {
  readonly height: number | null;
  readonly surface: string;
  readonly occupied: boolean;
}
type Mine = "clear" | "edited" | "conflict";
/** 默认岛的一格："outside" 为岛外，没有数据的格不出现。 */
type Preset = Reading | "outside";

interface Chunk<T> {
  readonly east: number;
  readonly south: number;
  /** 32×32 格，先从西到东，再从北到南。没有可用数据的格为 null。 */
  readonly cells: readonly (T | null)[];
}

/** 核对过的用户岛模型。 */
export interface PersonalIsland {
  readonly name: string;
  readonly chunks: ReadonlyMap<string, Chunk<Reading & { readonly state: Mine }>>;
}
/** 核对过的默认岛。只读，不代表用户岛上的现状。 */
export interface DefaultIsland {
  readonly name: string;
  readonly chunks: ReadonlyMap<string, Chunk<Preset>>;
  /** 一格能用的数据都没有。 */
  readonly blank: boolean;
  /** 文件里有、但这个版本还不认识的层。 */
  readonly unreadLayers: readonly string[];
}

/** 逐块核对位置，再逐格读出。 */
function readChunks<C extends { readonly east: number; readonly south: number }, T>(
  chunks: readonly C[],
  fail: (message: string) => Error,
  layersOf: (chunk: C) => readonly unknown[],
  cell: (chunk: C, row: number, column: number, fail: () => Error) => T | null,
): Map<string, Chunk<T>> {
  const out = new Map<string, Chunk<T>>();
  for (const c of chunks) {
    const placed = whole(c?.east) && whole(c.south) && c.east % CHUNK === 0 && c.south % CHUNK === 0;
    if (!placed) throw fail("块的坐标");
    const where = `块（东 ${c.east}，南 ${c.south}）`;
    const key = `${c.east},${c.south}`;
    if (out.has(key)) throw fail(`${where}重复`);
    for (const layer of layersOf(c)) {
      if (!Array.isArray(layer) || layer.length !== CHUNK) throw fail(`${where}的层数不对`);
      layer.forEach((row: unknown, r) => {
        const long = (typeof row === "string" || Array.isArray(row)) && row.length === CHUNK;
        if (!long) throw fail(`${where}第 ${r + 1} 行长度`);
      });
    }
    const cells = Array.from({ length: CHUNK * CHUNK }, (_, i) => {
      const [r, column] = [Math.floor(i / CHUNK), i % CHUNK];
      return cell(c, r, column, () => fail(`${where}第 ${r + 1} 行第 ${column + 1} 格各层不一致`));
    });
    out.set(key, { east: c.east, south: c.south, cells });
  }
  return out;
}

/** 读取用户自己的岛模型文件。格式不对就拒绝，不补默认值。 */
export function readPersonalIsland(source: string): PersonalIsland {
  const fail = (message: string) => new IslandMapError(`岛模型文件无效：${message}`);
  const json = parseStrictJson<IslandMapJson>(source, fail);
  if (json?.format !== "pokoloom-island" || json.format_version !== "0.1") throw fail("格式或版本");
  if (typeof json.name !== "string" || json.chunk_size !== CHUNK) throw fail("名称或块大小");
  if (!Array.isArray(json.chunks) || !Array.isArray(json.dates)) throw fail("缺少块或日期表");
  const chunks = readChunks(
    json.chunks as IslandMapJson["chunks"],
    fail,
    (c) => [c.state, c.surface, c.occupied, c.height, c.date],
    (c, r, i, wrong): (Reading & { state: Mine }) | null => {
      const [state, surface, occupied] = [c.state[r]![i]!, c.surface[r]![i]!, c.occupied[r]![i]!];
      const [height, date] = [c.height[r]![i], c.date[r]![i]];
      const dated = whole(date) && date >= 0 && date < json.dates.length;
      if (state === "?" || state === "u") {
        const none = surface === "?" && occupied === "?" && height === null;
        if (!none || (state === "?" ? date !== null : !dated)) throw wrong();
        return null;
      }
      const known = { c: "clear", m: "edited", x: "conflict" } as const;
      if (!Object.hasOwn(known, state) || !Object.hasOwn(KIND, surface) || !dated) throw wrong();
      if (!whole(height) || Math.abs(height) > 1000 || !"#.".includes(occupied)) throw wrong();
      return { state: known[state as keyof typeof known], height, surface, occupied: occupied === "#" };
    },
  );
  for (const c of json.chunks as IslandMapJson["chunks"]) {
    const where = `块（东 ${c.east}，南 ${c.south}）`;
    if (!Array.isArray(c.conflicts)) throw fail(`${where}的层数不对`);
    const marked = new Set<number>();
    for (const other of c.conflicts) {
      const [dx, dz] = [other?.east - c.east, other?.south - c.south];
      const inside = whole(dx) && whole(dz) && dx >= 0 && dz >= 0 && dx < CHUNK && dz < CHUNK;
      if (!inside || c.state[dz]![dx] !== "x" || marked.has(dz * CHUNK + dx)) {
        throw fail(`${where}的矛盾记录对不上`);
      }
      marked.add(dz * CHUNK + dx);
    }
    const torn = c.state.join("").split("x").length - 1;
    if (torn !== marked.size) throw fail(`${where}的矛盾格缺少另一边`);
  }
  return { name: json.name, chunks };
}

/** 读取随软件发布的默认岛。格式不对就拒绝，不补默认值。 */
export function readDefaultIsland(source: string): DefaultIsland {
  const fail = (message: string) => new IslandMapError(`默认岛文件无效：${message}`);
  const json = parseStrictJson<DefaultIslandJson>(source, fail);
  if (json?.format !== "pokoloom-default-island" || json.format_version !== "0.1") throw fail("格式或版本");
  if (typeof json.name !== "string" || json.chunk_size !== CHUNK) throw fail("名称或块大小");
  if (!Array.isArray(json.layers)) throw fail("缺少层");
  const layers = json.layers as DefaultIslandJson["layers"];
  const ids = layers.map((l) => l?.id);
  const named = ids.every((id, i) => typeof id === "string" && id !== "" && (i === 0) === (id === "open-air"));
  if (ids.length === 0 || !named || new Set(ids).size !== ids.length) throw fail("层的名字");
  if (!Array.isArray(layers[0]!.chunks)) throw fail("缺少块");
  let blank = true;
  const chunks = readChunks(
    layers[0]!.chunks,
    fail,
    (c) => [c.state, c.surface, c.height],
    (c, r, i, wrong): Preset | null => {
      const [state, surface, height] = [c.state[r]![i]!, c.surface[r]![i]!, c.height[r]![i]];
      if (state === "c") {
        if (!Object.hasOwn(KIND, surface) || !whole(height) || Math.abs(height) > 1000) throw wrong();
        blank = false;
        return { height, surface, occupied: false };
      }
      if (!"?ugxpe-w".includes(state) || surface !== "?" || height !== null) throw wrong();
      if (state === "w") {
        blank = false;
        return { height: null, surface: "w", occupied: false };
      }
      return state === "-" ? "outside" : null;
    },
  );
  return { name: json.name, chunks, blank, unreadLayers: ids.slice(1) };
}

/** 两边都有数据、并且不一样。任一边地表认不出时不比地表。规则与 `island_map::Island::differences` 相同。 */
function differs(preset: Preset | null, mine: Reading & { readonly state: Mine }): boolean {
  if (!preset || mine.state === "conflict") return false;
  if (preset === "outside" || preset.height === null) return mine.surface !== "w" && mine.surface !== "o";
  const named = preset.surface !== "o" && mine.surface !== "o";
  return preset.height !== mine.height || (named && preset.surface !== mine.surface);
}

/** 只打开用户自己的岛模型，不用默认岛垫底。 */
export function readIslandMap(source: string): IslandSurvey {
  return layIsland(null, readPersonalIsland(source));
}

/**
 * 把用户数据盖在默认岛上面，得到可以规划的地形。用户没有读数的格用默认岛的；
 * 用户读数前后矛盾的格仍是矛盾，不退回默认岛。两者都可以没有，但不能都没有数据。
 * 打开的范围是两层数据的块的外接矩形；有默认岛时总把宝可梦中心所在的块算进去。
 */
export function layIsland(preset: DefaultIsland | null, mine: PersonalIsland | null): IslandSurvey {
  const name = preset?.name ?? mine?.name ?? "";
  const fail = (message: string) => new IslandMapError(`岛模型打不开：${message}`);
  const keys = new Set([...(preset?.chunks.keys() ?? []), ...(mine?.chunks.keys() ?? [])]);
  if (keys.size === 0) throw fail("里面没有任何数据");
  if (preset) keys.add("0,0");
  let [west, north, east, south] = [Infinity, Infinity, -Infinity, -Infinity];
  const spots = [...keys].map((key) => {
    const [e, s] = key.split(",").map(Number) as [number, number];
    west = Math.min(west, e);
    north = Math.min(north, s);
    east = Math.max(east, e + CHUNK);
    south = Math.max(south, s + CHUNK);
    return { key, east: e, south: s };
  });
  const [width, depth] = [east - west, south - north];
  if (width > 4096 || depth > 4096) throw fail("范围太大");

  // 先过一遍，定出高度的范围，和最常见的水面高度。
  let [low, high] = [0, 0];
  const levels = new Map<number, number>();
  let unmeasured = false;
  const each = (visit: (x: number, z: number, own: (Reading & { state: Mine }) | null, base: Preset | null) => void) => {
    for (const spot of spots) {
      const [own, base] = [mine?.chunks.get(spot.key), preset?.chunks.get(spot.key)];
      for (let i = 0; i < CHUNK * CHUNK; i++) {
        const [x, z] = [spot.east - west + (i % CHUNK), spot.south - north + Math.floor(i / CHUNK)];
        visit(x, z, own?.cells[i] ?? null, base?.cells[i] ?? null);
      }
    }
  };
  each((_x, _z, own, base) => {
    const cell = own ?? base;
    if (!cell || cell === "outside") return;
    if (cell.height === null) {
      unmeasured = true;
      return;
    }
    low = Math.min(low, cell.height);
    high = Math.max(high, cell.height);
    if (cell.surface === "w") levels.set(cell.height, (levels.get(cell.height) ?? 0) + 1);
  });
  // 水面要高于海底，留出两层。没量过高度的水面画在最低处的下面一层，再多留一层。
  const [sunk, most] = [...levels].reduce((best, [level, n]) => (n > best[1] ? [level, n] : best), [low - 1, 0]);
  const lift = 2 - (unmeasured && most === 0 ? low - 1 : low);
  if (high - low > MAX_RELIEF) throw fail(`高度落差超过 ${MAX_RELIEF} 层`);
  const sea = sunk + lift;
  // 未知的列没有读数，不猜高度：有海时与海面齐平，否则放在高度 0。
  const blank = most > 0 || unmeasured ? sea : lift;

  const ground = new Uint8Array(width * depth).fill(blank);
  const water = new Uint8Array(width * depth);
  const surface = new Uint8Array(width * depth).fill(SURFACE.rock);
  const survey = new Uint8Array(width * depth).fill(SURVEY.unknown);
  const empty: Box[] = [];
  const conflicts: { x: number; z: number }[] = [];
  const changes: { x: number; z: number }[] = [];
  // 同一行里高度相同、连着的空格合成一条，免得一格一个盒子。
  let run: { x: number; y: number; z: number; length: number } | null = null;
  const flush = () => {
    if (run) empty.push({ min: vec(run.x, run.y, run.z), size: vec(run.length, 1, 1) });
    run = null;
  };
  each((x, z, own, base) => {
    const at = z * width + x;
    const cell = own ?? base;
    if (own && differs(base, own)) changes.push({ x, z });
    if (!cell) return;
    if (cell === "outside") {
      survey[at] = SURVEY.outside;
      ground[at] = Math.max(0, sea - 2);
      water[at] = sea;
      return;
    }
    survey[at] = own ? SURVEY[own.state] : SURVEY.preset;
    if (own?.state === "conflict") conflicts.push({ x, z });
    const level = cell.height === null ? sea : cell.height + lift;
    surface[at] = KIND[cell.surface]!;
    if (cell.surface === "w") {
      // 高度是水面；水下没有读数，画成浅浅一层。
      ground[at] = level - 1;
      water[at] = level;
      return;
    }
    // 被占的格当成高一层的实心，规划时不能压上去；它上面有什么不知道。
    ground[at] = level + (cell.occupied ? 1 : 0);
    if (cell.occupied) surface[at] = SURFACE.soil;
    if (!own || own.state === "conflict" || cell.occupied) return;
    if (run && run.z === z && run.y === level && run.x + run.length === x) {
      run.length++;
      return;
    }
    flush();
    run = { x, y: level, z, length: 1 };
  });
  flush();
  const order = (a: { x: number; z: number }, b: { x: number; z: number }) => a.z - b.z || a.x - b.x;
  conflicts.sort(order);
  changes.sort(order);
  const terrain = new Terrain({
    name,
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
    changes,
    ...(keys.has("0,0") && { origin: vec(-west, lift, -north) }),
  });
  return {
    name,
    size: vec(width, terrain.peak + HEADROOM, depth),
    terrain,
    site: { confirmed: [], empty },
    count: surveyCount(terrain)!,
    lift,
    toEditor: (e, s) => ({ x: e - west, z: s - north }),
    toIsland: (x, z) => ({ east: x + west, south: z + north }),
    conflicts,
    changes,
  };
}

/** 一块矩形范围里各种状态各有多少格。没有勘测数据的地形返回 null。 */
export function surveyCount(
  terrain: Terrain,
  area: { x: number; z: number; width: number; depth: number } | null = null,
): SurveyCount | null {
  if (!terrain.survey) return null;
  const a = area ?? { x: 0, z: 0, width: terrain.width, depth: terrain.depth };
  const tally = new Array<number>(6).fill(0);
  for (let z = a.z; z < a.z + a.depth; z++) {
    for (let x = a.x; x < a.x + a.width; x++) tally[terrain.surveyAt(x, z)]!++;
  }
  const of = (state: keyof typeof SURVEY) => tally[SURVEY[state]]!;
  return {
    cells: a.width * a.depth - of("outside"),
    clear: of("clear"),
    edited: of("edited"),
    preset: of("preset"),
    unknown: of("unknown"),
    conflict: of("conflict"),
  };
}
