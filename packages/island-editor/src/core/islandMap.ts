import { type Box, type Vec3, vec } from "./geometry";
import { type Ground, MAX_SITE_SIDE, type MeasuredSite, groundOf } from "./placement";
import type { SiteObservation } from "./site";
import { parseStrictJson } from "./strictJson";
import { ASSET_KEY } from "./assetPack";
import {
  MAX_BLOCK_KEYS,
  SURFACE,
  SURVEY,
  Terrain,
  type TerrainBlocks,
  type TerrainObject,
} from "./terrain";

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
  /** 本人核实过的地面和量过的场地，整栋落位时据此检查占地。默认岛的数据不在里面。 */
  readonly ground: Ground;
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

/** 整栋落位要用的那一部分：坐标怎么换、哪些地面是本人核实过的。 */
export type LandFrame = Pick<IslandSurvey, "toEditor" | "toIsland" | "lift" | "ground">;
/** 一块地带着岛坐标和核实过的地面时给出来；示意小岛、空白平台和单独的场地文件没有。 */
export function frameOf(land: object | null): LandFrame | null {
  const has = (key: keyof LandFrame) => land !== null && key in land;
  return has("toEditor") && has("toIsland") && has("lift") && has("ground") ? (land as LandFrame) : null;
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
  /** 导入的实测场地。 */
  readonly sites: readonly MeasuredSite[];
}
/** 核对过的默认岛。只读，不代表用户岛上的现状。 */
export interface DefaultIsland {
  readonly name: string;
  readonly chunks: ReadonlyMap<string, Chunk<Preset>>;
  /** 一格能用的数据都没有。 */
  readonly blank: boolean;
  /** 文件里有、但这个版本还不认识的层。 */
  readonly unreadLayers: readonly string[];
  /** 可选的外观层：每列从上到下各是什么方块。 */
  readonly blocks: {
    readonly keys: readonly string[];
    /** 每段两个数：`keys` 的下标（不知道为 −1）和格数。 */
    readonly chunks: ReadonlyMap<string, Chunk<readonly number[]>>;
  } | null;
  /** 可选的物件外观层：原来就立着的树和栅栏。 */
  readonly objects: readonly PresetObject[];
  /** 可选的水底层：水面的格底下，第一层地面的高度和地表。没有这一层时为 null。 */
  readonly beds: ReadonlyMap<string, Chunk<Bed>> | null;
}
/** 水底的一格。高度与露天层用同一个基准。 */
interface Bed {
  readonly height: number;
  readonly surface: string;
}
interface PresetObject extends Pick<TerrainObject, "look" | "key" | "size" | "color" | "turn"> {
  readonly east: number;
  readonly south: number;
  readonly height: number;
}

const OBJECTS_LAYER = "open-air-objects";
/** 水底层的名字，见 docs/default-island.md。 */
const BEDS_LAYER = "open-air-beds";
interface BedsLayerJson {
  readonly chunks: readonly {
    readonly east: number;
    readonly south: number;
    readonly surface: readonly string[];
    readonly height: readonly (readonly (number | null)[])[];
  }[];
}
/** 远处的海最深画到水面以下几层。再深水色已经不变。 */
const DEEP_SEA = 12;
/** 外观层的名字，见 docs/default-island.md。 */
const BLOCKS_LAYER = "open-air-blocks";
interface BlocksLayerJson {
  readonly keys: readonly string[];
  readonly chunks: readonly {
    readonly east: number;
    readonly south: number;
    readonly block: readonly (readonly (readonly number[] | null)[])[];
  }[];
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
  if (!Array.isArray(json.sites)) throw fail("缺少场地记录");
  const sites = json.sites.map((raw: unknown): MeasuredSite => {
    const s = (raw ?? {}) as Record<string, unknown>;
    const numbers = [s.anchor_east, s.anchor_south, s.origin_x, s.origin_z, s.width, s.depth, s.clear_layers];
    if (typeof s.name !== "string" || !numbers.every(whole)) throw fail("场地记录");
    const [anchorEast, anchorSouth, originX, originZ, width, depth, clearLayers] = numbers as number[];
    // 层数的上限与 Rust 一侧能读进来的（i32）相同。
    if (width! < 1 || depth! < 1 || clearLayers! < 0 || clearLayers! > 2_147_483_647) {
      throw fail(`场地「${s.name}」的大小或看清的层数`);
    }
    // 宽深的上限与导入场地文件时相同；再大的记录只会让逐格的检查卡住。
    if (width! > MAX_SITE_SIDE || depth! > MAX_SITE_SIDE) {
      throw fail(`场地「${s.name}」太大（宽、深最多 ${MAX_SITE_SIDE} 格）`);
    }
    if ([anchorEast, anchorSouth, originX, originZ].some((n) => Math.abs(n!) > 1_000_000)) {
      throw fail(`场地「${s.name}」太远`);
    }
    // 新加的两项可以没有（旧文件），有就要写对。
    const { measured = null, ground = null } = s;
    const dated = typeof measured === "string" && realDate(measured);
    if (measured !== null && !dated) throw fail(`场地「${s.name}」的测量日期`);
    const shaped =
      Array.isArray(ground) &&
      ground.length === depth &&
      ground.every((row) => typeof row === "string" && row.length === width && /^[0-9?]*$/.test(row));
    if (ground !== null && !shaped) throw fail(`场地「${s.name}」的 ground 与大小对不上`);
    return {
      name: s.name,
      anchorEast: anchorEast!,
      anchorSouth: anchorSouth!,
      originX: originX!,
      originZ: originZ!,
      width: width!,
      depth: depth!,
      clearLayers: clearLayers!,
      measured: measured as string | null,
      ground: ground as string[] | null,
    };
  });
  return { name: json.name, chunks, sites };
}

/** `YYYY-MM-DD`，并且是历法上真有的一天。规则与 `island_map::Date` 相同：年份 1 到 9999。 */
function realDate(text: string): boolean {
  const parts = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text);
  if (!parts) return false;
  const [year, month, day] = parts.slice(1).map(Number) as [number, number, number];
  const leap = year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0);
  const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1];
  return year >= 1 && days !== undefined && day >= 1 && day <= days;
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
  const look = layers.find((l) => l.id === BLOCKS_LAYER) as unknown as BlocksLayerJson | undefined;
  const stand = layers.find((l) => l.id === OBJECTS_LAYER);
  const under = layers.find((l) => l.id === BEDS_LAYER) as unknown as BedsLayerJson | undefined;
  const known: readonly string[] = [BLOCKS_LAYER, OBJECTS_LAYER, BEDS_LAYER];
  return {
    name: json.name,
    chunks,
    blank,
    unreadLayers: ids.slice(1).filter((id) => !known.includes(id)),
    blocks: look ? readBlocks(look, fail) : null,
    objects: stand ? readObjects(stand, fail) : [],
    beds: under ? readBeds(under, chunks, fail) : null,
  };
}

/** 水底只能记在有水面高度的格底下，并且低于水面。对不上的文件整份拒绝。 */
function readBeds(
  { chunks }: BedsLayerJson,
  base: ReadonlyMap<string, Chunk<Preset>>,
  fail: (message: string) => Error,
): Map<string, Chunk<Bed>> {
  if (!Array.isArray(chunks)) throw fail("缺少水底的块");
  return readChunks(
    chunks as BedsLayerJson["chunks"],
    fail,
    (c) => [c.surface, c.height],
    (c, r, i, wrong): Bed | null => {
      const [surface, height] = [c.surface[r]![i]!, c.height[r]![i]];
      if (surface === "?" && height === null) return null;
      const above = base.get(`${c.east},${c.south}`)?.cells[r * CHUNK + i];
      const wet = above && above !== "outside" && above.surface === "w" && above.height !== null;
      if (!wet || surface === "w" || !Object.hasOwn(KIND, surface)) throw wrong();
      if (!whole(height) || Math.abs(height) > 1000 || height >= above.height!) throw wrong();
      return { height, surface };
    },
  );
}

function readObjects(layer: object, fail: (message: string) => Error): PresetObject[] {
  const { kinds, objects } = layer as { kinds?: unknown; objects?: unknown };
  if (!Array.isArray(kinds) || !Array.isArray(objects)) throw fail("缺少物件");
  for (const kind of kinds) {
    if (typeof kind?.look !== "string" || typeof kind.asset_key !== "string" || !ASSET_KEY.test(kind.asset_key)) throw fail("物件的种类");
    const { size = [1, 1, 1], color = "#ffffff" } = kind;
    const sized = Array.isArray(size) && size.length === 3 && size.every((n) => whole(n) && n > 0 && n <= 16);
    if (!sized || typeof color !== "string" || !/^#[0-9a-f]{6}$/.test(color)) throw fail("物件的大小或颜色");
  }
  const taken = new Set<string>();
  return objects.map((o: unknown): PresetObject => {
    if (!Array.isArray(o) || o.length !== 5 || !o.every(whole)) throw fail("物件的位置");
    const [k, east, south, height, turn] = o as [number, number, number, number, number];
    const kind = kinds[k];
    if (!kind || turn < 0 || turn > 3 || taken.has(`${east},${south},${height}`)) throw fail(`东 ${east} 南 ${south} 的物件`);
    taken.add(`${east},${south},${height}`);
    const [w, h, d] = kind.size ?? [1, 1, 1];
    return { look: kind.look, key: kind.asset_key, size: vec(w, h, d), color: kind.color ?? null, east, south, height, turn };
  });
}

/** 原有的物件。占的格或背靠的墙扫描后发现改过、有矛盾、被占的，不再画。 */
function layObjects(
  preset: DefaultIsland,
  mine: PersonalIsland | null,
  { west, north, lift }: { west: number; north: number; lift: number },
): TerrainObject[] {
  const look = (east: number, south: number) => {
    const [ce, cs] = [Math.floor(east / CHUNK), Math.floor(south / CHUNK)];
    const key = `${ce * CHUNK},${cs * CHUNK}`;
    const i = (south - cs * CHUNK) * CHUNK + east - ce * CHUNK;
    return [preset.chunks.get(key)?.cells[i] ?? null, mine?.chunks.get(key)?.cells[i] ?? null] as const;
  };
  return preset.objects.flatMap(({ east, south, height, ...rest }) => {
    const { size, turn } = rest;
    const [found] = look(east, south);
    if (!found || found === "outside" || found.height === null) return [];
    // 水里的物件立在水底。
    const p = { ...found, height: bedUnder(preset, east, south, found)?.height ?? found.height };
    if (p.height > height) return [];
    // 面朝的方向。从正面看过去的右手边是 (fz, -fx)。
    const [fx, fz] = [[0, 1], [1, 0], [0, -1], [-1, 0]][turn]! as [number, number];
    // 架在半空的靠背后那一格撑着，那格改了也算。
    const deep = size.z + (height > p.height ? 1 : 0);
    for (let k = 0; k < deep; k++) {
      for (let i = 0; i < size.x; i++) {
        const [was, m] = look(east + i * fz - k * fx, south - i * fx - k * fz);
        if (m && (m.state === "conflict" || m.occupied || differs(was, m))) return [];
      }
    }
    return [{ ...rest, at: vec(east - west, height + lift, south - north) }];
  });
}

/** 这一格是水面、并且默认岛记了它的水底时，返回水底。 */
function bedUnder(preset: DefaultIsland, east: number, south: number, cell: Preset | Reading | null): Bed | null {
  if (!preset.beds || !cell || cell === "outside" || cell.surface !== "w" || cell.height === null) return null;
  const [ce, cs] = [Math.floor(east / CHUNK), Math.floor(south / CHUNK)];
  const bed = preset.beds.get(`${ce * CHUNK},${cs * CHUNK}`)?.cells[(south - cs * CHUNK) * CHUNK + east - ce * CHUNK];
  // 自己量到的水面比默认岛记的水底还低，那里已经不是原来的样子。
  return bed && bed.height < cell.height ? bed : null;
}

function readBlocks({ keys, chunks }: BlocksLayerJson, fail: (message: string) => Error) {
  const named = Array.isArray(keys) && keys.every((k) => typeof k === "string" && ASSET_KEY.test(k));
  if (!named || new Set(keys).size !== keys.length || keys.length > MAX_BLOCK_KEYS) throw fail("方块的标识");
  if (!Array.isArray(chunks)) throw fail("缺少方块的块");
  const read = readChunks(
    chunks as BlocksLayerJson["chunks"],
    fail,
    (c) => [c.block],
    (c, r, i, wrong): readonly number[] | null => {
      const runs = c.block[r]![i]!;
      if (runs === null) return null;
      if (!Array.isArray(runs) || runs.length === 0 || runs.length % 2 > 0) throw wrong();
      let total = 0;
      runs.forEach((n: unknown, at) => {
        if (!whole(n) || (at % 2 ? n < 1 : n < -1 || n >= keys.length)) throw wrong();
        if (at % 2) total += n;
      });
      if (total > 256) throw wrong();
      return runs;
    },
  );
  return { keys: [...keys], chunks: read };
}

/** 把各列的方块首尾相接。本人扫描过、并且与默认岛不同的列不用，那里已经不是原来的方块。 */
function layBlocks(
  preset: DefaultIsland,
  mine: PersonalIsland | null,
  spots: readonly { readonly key: string; readonly east: number; readonly south: number }[],
  { west, north, width, depth }: { west: number; north: number; width: number; depth: number },
): TerrainBlocks | undefined {
  if (!preset.blocks) return undefined;
  const { keys, chunks } = preset.blocks;
  const columns: (readonly number[] | undefined)[] = new Array(width * depth);
  let total = 0;
  for (const { key, east, south } of spots) {
    const [look, base, own] = [chunks.get(key), preset.chunks.get(key), mine?.chunks.get(key)];
    look?.cells.forEach((runs, i) => {
      const [p, m] = [base?.cells[i] ?? null, own?.cells[i] ?? null];
      if (!runs || !p || p === "outside" || p.height === null) return;
      // 水面的列记的是水底的方块，没有水底就没有可画的。
      if (p.surface === "w" && !bedUnder(preset, east + (i % CHUNK), south + Math.floor(i / CHUNK), p)) return;
      if (m && (m.state === "conflict" || m.occupied || differs(p, m))) return;
      columns[(south - north + Math.floor(i / CHUNK)) * width + east - west + (i % CHUNK)] = runs;
      for (let k = 1; k < runs.length; k += 2) total += runs[k]!;
    });
  }
  const start = new Uint32Array(width * depth + 1);
  const cells = new Uint8Array(total);
  let at = 0;
  for (let i = 0; i < width * depth; i++) {
    start[i] = at;
    const runs = columns[i] ?? [];
    for (let k = 0; k < runs.length; k += 2) {
      cells.fill(runs[k]! + 1, at, at + runs[k + 1]!);
      at += runs[k + 1]!;
    }
  }
  start[width * depth] = at;
  return { keys, start, cells };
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
  const dry = new Map<number, number>();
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
  /** 画出来的这一格是水面时，它的水底。 */
  const bedAt = (x: number, z: number, cell: Preset | Reading | null) =>
    preset ? bedUnder(preset, x + west, z + north, cell) : null;
  each((x, z, own, base) => {
    const cell = own ?? base;
    if (!cell || cell === "outside") return;
    if (cell.height === null) {
      unmeasured = true;
      return;
    }
    low = Math.min(low, bedAt(x, z, cell)?.height ?? cell.height);
    high = Math.max(high, cell.height);
    const tally = cell.surface === "w" ? levels : dry;
    tally.set(cell.height, (tally.get(cell.height) ?? 0) + 1);
  });
  // 山上的水池不是海：比水面低的陆地要是比这片水还多，就不能把它当海面。
  for (const [level, n] of levels) {
    let under = 0;
    for (const [height, count] of dry) if (height < level) under += count;
    if (under > n) levels.delete(level);
  }
  // 水面要高于海底，留出两层。没有这样的水面时，海画在最低处的下面一层，再多留一层。
  const [sunk, most] = [...levels].reduce((best, [level, n]) => (n > best[1] ? [level, n] : best), [low - 1, 0]);
  const lift = 2 - (most === 0 ? low - 1 : low);
  if (high - low > MAX_RELIEF) throw fail(`高度落差超过 ${MAX_RELIEF} 层`);
  const sea = sunk + lift;
  // 未知的列没有读数，不猜高度：有海时与海面齐平，否则放在高度 0。
  const blank = most > 0 || unmeasured ? sea : lift;

  const ground = new Uint8Array(width * depth).fill(blank);
  const water = new Uint8Array(width * depth);
  const surface = new Uint8Array(width * depth).fill(SURFACE.rock);
  const survey = new Uint8Array(width * depth).fill(SURVEY.unknown);
  /** 是水面、但不知道水底在哪的格。 */
  const bedless: number[] = [];
  let deepest = 0;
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
      water[at] = sea;
      return;
    }
    survey[at] = own ? SURVEY[own.state] : SURVEY.preset;
    if (own?.state === "conflict") conflicts.push({ x, z });
    const level = cell.height === null ? sea : cell.height + lift;
    surface[at] = KIND[cell.surface]!;
    if (cell.surface === "w") {
      // 高度是水面。水底在默认岛的水底层里；没有记的先垫在水面下一格。
      const bed = bedAt(x, z, cell);
      ground[at] = bed ? bed.height + lift : level - 1;
      water[at] = level;
      if (bed) surface[at] = KIND[bed.surface]!;
      else bedless.push(at);
      if (bed && level === sea) deepest = Math.max(deepest, level - ground[at]!);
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
  if (preset?.beds) spreadBeds(bedless, { ground, water, surface, width, depth });
  // 岛外的海底：没有水底数据时垫两层，有的话与岛边最深处接上，免得岛外反而浅一截。
  const floor = sea - Math.min(DEEP_SEA, Math.max(2, deepest));
  for (let at = 0; at < survey.length; at++) {
    if (survey[at] === SURVEY.outside) ground[at] = Math.max(0, floor);
  }
  const order = (a: { x: number; z: number }, b: { x: number; z: number }) => a.z - b.z || a.x - b.x;
  conflicts.sort(order);
  changes.sort(order);
  const blocks = preset ? layBlocks(preset, mine, spots, { west, north, width, depth }) : undefined;
  const origin = keys.has("0,0") ? vec(-west, lift, -north) : null;
  const terrain = new Terrain({
    name,
    width,
    depth,
    ground,
    water,
    surface,
    sea,
    floor,
    places: [],
    decor: [],
    survey,
    changes,
    ...(blocks && { blocks }),
    ...(preset && { objects: layObjects(preset, mine, { west, north, lift }) }),
    ...(origin && { origin }),
    // 海面比宝可梦中心门前的地面还高：整座岛在海里，规划在水底进行。
    undersea: origin !== null && most > 0 && sea - origin.y >= UNDERSEA_DEPTH,
  });
  return {
    name,
    size: vec(width, terrain.peak + HEADROOM, depth),
    terrain,
    site: { confirmed: [], empty },
    ground: groundOf(mine),
    count: surveyCount(terrain)!,
    lift,
    toEditor: (e, s) => ({ x: e - west, z: s - north }),
    toIsland: (x, z) => ({ east: x + west, south: z + north }),
    conflicts,
    changes,
  };
}

/** 海面高出宝可梦中心门前的地面这么多层，就算整座岛在海里。 */
const UNDERSEA_DEPTH = 2;

/**
 * 不知道水底的水面格，照着最近一格知道的画，只为画面连贯：数据里仍然没有它。
 * 四周一格知道的都没有时不动。
 */
function spreadBeds(
  bedless: readonly number[],
  { ground, water, surface, width, depth }: { ground: Uint8Array; water: Uint8Array; surface: Uint8Array; width: number; depth: number },
): void {
  const waiting = new Set(bedless);
  let edge = bedless.filter((at) => around(at).some((next) => water[next]! > 0 && !waiting.has(next)));
  function around(at: number): number[] {
    const [x, z] = [at % width, Math.floor(at / width)];
    return [
      ...(x > 0 ? [at - 1] : []),
      ...(x + 1 < width ? [at + 1] : []),
      ...(z > 0 ? [at - width] : []),
      ...(z + 1 < depth ? [at + width] : []),
    ];
  }
  while (edge.length > 0) {
    const settled: number[] = [];
    for (const at of edge) {
      const from = around(at).find((next) => water[next]! > 0 && !waiting.has(next));
      if (from === undefined) continue;
      ground[at] = Math.min(ground[from]!, water[at]! - 1);
      surface[at] = surface[from]!;
      settled.push(at);
    }
    for (const at of settled) waiting.delete(at);
    edge = [...new Set(settled.flatMap(around))].filter((at) => waiting.has(at));
  }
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
