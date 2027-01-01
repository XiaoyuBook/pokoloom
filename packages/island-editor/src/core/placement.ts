import { type BoxJson, parseBlueprint } from "./blueprint";
import { type Box, vec } from "./geometry";
import type { PersonalIsland } from "./islandMap";

// 整栋落位：把一张蓝图当成一个整体放到岛上。格式见 docs/placement-schema.md。
// 这里的检查只为拖动时立刻标出问题；出计划前施工规划（crates/auto_build 的 placed）会从头再核一遍，
// 两边照同一张表（test/fixtures/placement-cases.json）对过。

/** 施工程序收的蓝图外框上限，与 crates/auto_build/src/quote.rs 相同。 */
export const BUILD_LIMITS = { width: 128, height: 64, depth: 128, volume: 16384 } as const;

/** 蓝图文本最多多大，与 crates/auto_build/src/quote.rs 的 `MAX_TEXT_BYTES` 相同。 */
export const MAX_TEXT_BYTES = 32 * 1024 * 1024;
const byteLength = (text: string) => new TextEncoder().encode(text).length;

/** 蓝图不能整栋落位。 */
export class BuildingError extends Error {}

/** 施工坐标里的一格：建筑近侧左角为 (0, 0)，x 向右，z 朝远处。 */
export interface BuildCell {
  readonly x: number;
  readonly y: number;
  readonly z: number;
}

/** 一张可以整栋落位的蓝图。蓝图本身不改，`source` 原样留着。 */
export interface Building {
  readonly source: string;
  /** 外框的宽、高、深。 */
  readonly width: number;
  readonly height: number;
  readonly depth: number;
  readonly blocks: number;
  /** 最高的方块在第几层（从 1 数起）。 */
  readonly tall: number;
  /** 有方块的各列，施工坐标。 */
  readonly columns: readonly { readonly x: number; readonly z: number }[];
  /** 各块填充，施工坐标，只用来画。 */
  readonly boxes: readonly Box[];
}

/**
 * 读一张要整栋落位的蓝图。超过施工上限、含有规划器不收的内容或形状的，这里就拒绝。
 * 规则照 `quote::blueprint`、`Structure::cells_of` 与 `Structure::new`，两边照同一张表
 * （test/fixtures/placement-blueprints.json）对过，同一份蓝图收不收必须一样。
 */
export function readBuilding(source: string): Building {
  // 字数不超过字节数，先用字数挡一道，免得给很大的文本再编码一遍。
  const tooLong = source.length > MAX_TEXT_BYTES || (source.length > MAX_TEXT_BYTES / 3 && byteLength(source) > MAX_TEXT_BYTES);
  if (tooLong) throw new BuildingError("蓝图无效：超过 32 MB");
  const blueprint = parseBlueprint(source);
  const { min, size } = blueprint.bounds;
  const [width, height, depth] = [size.width_x, size.height_y, size.depth_z];
  const { volume } = BUILD_LIMITS;
  const over = width > BUILD_LIMITS.width || height > BUILD_LIMITS.height || depth > BUILD_LIMITS.depth;
  if (over || width * height * depth > volume) {
    throw new BuildingError(
      `蓝图 ${width}×${height}×${depth} 超出施工上限（每边 ${BUILD_LIMITS.width}×${BUILD_LIMITS.height}×${BUILD_LIMITS.depth}，共 ${volume} 格）`,
    );
  }
  const no = (why: string) => new BuildingError(`蓝图暂不支持自动施工：${why}`);
  // 以下三样与 loom_core 的结构校验相同：定位点在外框里、物件标识不为空、填充不重叠。
  const anchor = blueprint.anchor;
  const within = (at: number, low: number, span: number) => at >= low && at < low + span;
  if (
    anchor &&
    !(within(anchor.width_x, min.width_x, width) && within(anchor.height_y, min.height_y, height) && within(anchor.depth_z, min.depth_z, depth))
  ) {
    throw new BuildingError("蓝图无效：定位点在外框以外");
  }
  if (blueprint.fills.some((fill) => fill.placeable_id === "")) throw new BuildingError("蓝图无效：物件标识是空的");
  if (blueprint.entities.length > 0) throw no("含有家具等实体");
  if (blueprint.zones.length > 0) throw no("含有保留区等区域");
  const first = blueprint.fills[0];
  if (!first) throw new BuildingError("蓝图里没有要施工的方块");
  const cells = new Set<number>();
  const boxes: Box[] = [];
  for (const fill of blueprint.fills) {
    if (fill.placeable_id !== first.placeable_id || fill.paint.length > 0) throw no("含有多种材料或涂装");
    // 施工只会按固定的朝向放方块，转过朝向的放不出来；照 0° 放就是搭错了。
    if (fill.rotation_deg !== 0) throw no("含有转过朝向的方块");
    const box = inside(fill.bounds, min, { width, height, depth });
    if (!box) throw no("填充超出蓝图外框");
    boxes.push(box);
    for (let y = box.min.y; y < box.min.y + box.size.y; y++) {
      for (let z = box.min.z; z < box.min.z + box.size.z; z++) {
        for (let x = box.min.x; x < box.min.x + box.size.x; x++) {
          const key = (y * depth + z) * width + x;
          if (cells.has(key)) throw new BuildingError("蓝图无效：有重叠的方块");
          cells.add(key);
        }
      }
    }
  }
  const layers = new Set<number>();
  const columns = new Map<number, { x: number; z: number }>();
  for (const key of cells) {
    const [x, z] = [key % width, Math.floor(key / width) % depth];
    layers.add(Math.floor(key / (width * depth)));
    columns.set(z * width + x, { x, z });
  }
  const tall = Math.max(...layers) + 1;
  // 与 `Structure::new` 相同：每层都要有方块、连成一片（只算边挨着边），并且至少一块压在下一层上。
  const at = (x: number, y: number, z: number) =>
    x >= 0 && x < width && z >= 0 && z < depth && cells.has((y * depth + z) * width + x);
  for (let y = 0; y < tall; y++) {
    if (!layers.has(y)) throw new BuildingError(`第 ${y + 1} 层没有方块，上面的一层悬空了`);
    const layer = [...columns.values()].filter((c) => at(c.x, y, c.z));
    if (y > 0 && !layer.some((c) => at(c.x, y - 1, c.z))) {
      throw new BuildingError(`第 ${y + 1} 层没有方块压在下一层上`);
    }
    const seen = new Set([layer[0]!.z * width + layer[0]!.x]);
    const edge = [layer[0]!];
    for (let from = edge.pop(); from; from = edge.pop()) {
      for (const [dx, dz] of [[1, 0], [-1, 0], [0, 1], [0, -1]] as const) {
        const [x, z] = [from.x + dx, from.z + dz];
        if (!at(x, y, z) || seen.has(z * width + x)) continue;
        seen.add(z * width + x);
        edge.push({ x, z });
      }
    }
    if (seen.size < layer.length) throw new BuildingError(`第 ${y + 1} 层分成了不相连的几块`);
  }
  return { source, width, height, depth, blocks: cells.size, tall, columns: [...columns.values()], boxes };
}

/** 填充换成施工坐标。蓝图的 z 朝近处，施工的 z 朝远处，要翻过来，否则画出来是镜像。 */
function inside(
  fill: BoxJson,
  min: BoxJson["min"],
  { width, height, depth }: { width: number; height: number; depth: number },
): Box | null {
  const [x, y, z] = [fill.min.width_x - min.width_x, fill.min.height_y - min.height_y, fill.min.depth_z - min.depth_z];
  const [w, h, d] = [fill.size.width_x, fill.size.height_y, fill.size.depth_z];
  if (x < 0 || y < 0 || z < 0 || x + w > width || y + h > height || z + d > depth) return null;
  return { min: vec(x, y, depth - z - d), size: vec(w, h, d) };
}

/** 岛模型里记下的一块实测场地。地面以上看清几层只有这里有。 */
export interface MeasuredSite {
  readonly name: string;
  /** 场地 (x, z) 在岛上是 east = anchorEast − x，south = anchorSouth + z。 */
  readonly anchorEast: number;
  readonly anchorSouth: number;
  readonly originX: number;
  readonly originZ: number;
  readonly width: number;
  readonly depth: number;
  /** 地面以上看清的层数。它是相对量的那一刻的地面说的，现在还作不作数要看 `Ground.clearance`。 */
  readonly clearLayers: number;
  /** 哪一天量的，`YYYY-MM-DD`。旧文件没有，那样的记录分不出新旧。 */
  readonly measured: string | null;
  /** 量的时候各格的地面高度，写法同场地文件：第一行最远，每字一格，没看清写 `?`。旧文件没有。 */
  readonly ground: readonly string[] | null;
}

// 净空的规则全部从 docs/island-schema.md 里“净空的不变量”推出来，与 crates/island_map/src/site.rs
// 逐条对应，两边照同一张表（test/fixtures/placement-clearance.json）核对：
//   1. 一条场地记录只对它量的时候看清的格有发言权；没有 ground 的旧记录对任何格都没有。
//   2. 一格的净空是有发言权的记录里最新那条的说法；日期相同或比不了时取最少的；
//      那条记录量净空时这一格的地面与现在不同，这一格不作数。
//   5. 场地记录的宽深不超过 MAX_SITE_SIDE，读岛模型时就查。
// （3、4 说的是合并，编辑器不做合并。）

/** 场地记录的宽、深最多多少格，与 `island_map::MAX_SITE_SIDE` 相同。 */
export const MAX_SITE_SIDE = 4096;
/** 角色飘浮时身子占几层：所在的一层和上一层。与 `auto_build::quote::BODY_LAYERS` 相同。 */
export const BODY_LAYERS = 2;

/** 一格上面看清了几层。 */
export type Above =
  /** 没有一条记录亲眼看过这一格，或者这一格现在没有可用的地面读数。 */
  | { readonly state: "unmeasured" }
  /** 说了算的记录量净空时，这里的地面与现在不同。 */
  | { readonly state: "stale"; readonly then: number; readonly now: number }
  /** 看清了这么多层。说了算的记录不止一条、说法又不一样时 `doubt` 为真，取的是最少的。 */
  | { readonly state: "clear"; readonly layers: number; readonly doubt: boolean };

/** 一条场地记录范围里现在还作数的净空。 */
export type SiteClearance =
  /** 旧格式的记录，不能证明净空。 */
  | { readonly state: "legacy" }
  /** 范围里没有一格作数。`stale` 是第一处地面变过的格（有的话）。 */
  | {
      readonly state: "none";
      readonly stale: { readonly east: number; readonly south: number; readonly then: number; readonly now: number } | null;
    }
  /** 作数的各格里最少的层数；`doubt` 说明有的格为什么按最少的算。 */
  | { readonly state: "clear"; readonly layers: number; readonly doubt: string | null };

/** 用户自己核实过的地面。只有默认岛数据的格、没量过的格和前后矛盾的格，一律查不到。 */
export interface Ground {
  at(east: number, south: number): { readonly height: number; readonly occupied: boolean } | null;
  readonly sites: readonly MeasuredSite[];
  /** 这一格上面看清了几层。不把没量过的空间当成净空。 */
  above(east: number, south: number): Above;
  /** 这条场地记录范围里现在还作数的净空。 */
  clearance(site: MeasuredSite): SiteClearance;
  /** 范围盖着这一格的旧格式记录。只为把话说清楚：它不能证明净空。 */
  legacyOver(east: number, south: number): MeasuredSite | null;
}

const CHUNK = 32;

/** 岛上占的范围。 */
function reach(s: MeasuredSite) {
  const east = s.anchorEast - s.originX;
  const north = s.anchorSouth + s.originZ;
  return { west: east - s.width + 1, east, north, south: north + s.depth - 1 };
}
const covers = (s: MeasuredSite, east: number, south: number) => {
  const r = reach(s);
  return east >= r.west && east <= r.east && south >= r.north && south <= r.south;
};
/** 量的时候看清了这一格的话，给出当时的地面高度。给得出，这条记录对这一格才有发言权。 */
function saw(s: MeasuredSite, east: number, south: number): number | null {
  const r = reach(s);
  const digit = s.ground?.[s.depth - 1 - (south - r.north)]?.[r.east - east];
  return digit !== undefined && digit >= "0" && digit <= "9" ? Number(digit) : null;
}
/**
 * 对这一格说了算的记录，和它们量净空时这里的地面：有发言权的记录里，写了日期的只留最新的那一天，
 * 没写日期的比不了、全都留下。
 */
function governing(sites: readonly MeasuredSite[], east: number, south: number) {
  const voiced = sites.flatMap((site) => {
    const then = saw(site, east, south);
    return then === null ? [] : [{ site, then }];
  });
  const newest = voiced.reduce((a, { site }) => (site.measured !== null && site.measured > a ? site.measured : a), "");
  return voiced.filter(({ site }) => site.measured === null || site.measured === newest);
}

export function groundOf(mine: PersonalIsland | null): Ground {
  const sites = mine?.sites ?? [];
  // 旧格式的记录对任何格都没有发言权，算净空时不看它们。
  const voiced = sites.filter((site) => site.ground !== null);
  const at: Ground["at"] = (east, south) => {
    const [ce, cs] = [Math.floor(east / CHUNK) * CHUNK, Math.floor(south / CHUNK) * CHUNK];
    const cell = mine?.chunks.get(`${ce},${cs}`)?.cells[(south - cs) * CHUNK + east - ce];
    if (!cell || cell.state === "conflict" || cell.height === null) return null;
    return { height: cell.height, occupied: cell.occupied };
  };
  const aboveAmong = (among: readonly MeasuredSite[], east: number, south: number): Above => {
    const now = at(east, south)?.height;
    if (now === undefined) return { state: "unmeasured" };
    const say = governing(among, east, south);
    if (say.length === 0) return { state: "unmeasured" };
    // 几条说了算的记录记的旧地面不一样时，报最低的那个：结论不随记录的先后变。
    const changed = say.map(({ then }) => then).filter((then) => then !== now);
    if (changed.length > 0) return { state: "stale", then: Math.min(...changed), now };
    const layers = Math.min(...say.map(({ site }) => site.clearLayers));
    return { state: "clear", layers, doubt: say.some(({ site }) => site.clearLayers !== layers) };
  };
  const known = new Map<MeasuredSite, SiteClearance>();
  const measure = (site: MeasuredSite): SiteClearance => {
    // 旧格式的记录不遍历：它的范围可以很大，又证明不了什么。
    if (site.ground === null) return { state: "legacy" };
    const here = reach(site);
    const near = voiced.filter((t) => {
      const r = reach(t);
      return r.west <= here.east && r.east >= here.west && r.north <= here.south && r.south >= here.north;
    });
    let least: number | null = null;
    let doubt: string | null = null;
    let stale: Extract<SiteClearance, { state: "none" }>["stale"] = null;
    for (let south = here.north; south <= here.south; south++) {
      for (let east = here.west; east <= here.east; east++) {
        const found = aboveAmong(near, east, south);
        if (found.state === "stale") stale ??= { east, south, then: found.then, now: found.now };
        if (found.state !== "clear") continue;
        least = least === null ? found.layers : Math.min(least, found.layers);
        if (found.doubt && doubt === null) {
          const said = governing(near, east, south).map(({ site }) => site.clearLayers);
          doubt = `「${site.name}」这块地有几条场地记录，对东 ${east} 南 ${south} 看清的层数说法不一（${said.join("、")} 层），日期相同或没写日期，分不出新旧，只能按最少的 ${found.layers} 层算；请重新量一次`;
        }
      }
    }
    return least === null ? { state: "none", stale } : { state: "clear", layers: least, doubt };
  };
  return {
    sites,
    at,
    above: (east, south) => aboveAmong(voiced, east, south),
    clearance(site) {
      let found = known.get(site);
      if (!found) known.set(site, (found = measure(site)));
      return found;
    },
    legacyOver: (east, south) => sites.find((site) => site.ground === null && covers(site, east, south)) ?? null,
  };
}

export type PlacementIssueKind = "no_site" | "legacy" | "unknown" | "occupied" | "uneven" | "clearance" | "stale";
export interface PlacementIssue {
  readonly kind: PlacementIssueKind;
  readonly message: string;
  /** 出问题的格，岛坐标。说的是整块地时为空。 */
  readonly cells: readonly { readonly east: number; readonly south: number }[];
}
export interface PlacementCheck {
  /** 出发格：占地最东、最北一格再往北一格。施工从这里起飞，地面高度以它为准。 */
  readonly start: { readonly east: number; readonly south: number };
  /** 出发格的地面高度；没量过时为 null。 */
  readonly ground: number | null;
  /** 空着才能确认落位。 */
  readonly issues: readonly PlacementIssue[];
}

const legacyReason = (site: MeasuredSite) =>
  `场地记录「${site.name}」是旧格式，没有记下量净空时看清了哪些格，不能用来证明上面是空的；请重新导入这块场地的场地文件再并进来`;
const staleReason = (name: string, count: number, at: { east: number; south: number; then: number; now: number }) =>
  `「${name}」里 ${count} 格的地面在量净空之后变了（东 ${at.east} 南 ${at.south} 量的时候高 ${at.then}，现在高 ${at.now}），上面看清了几层不再作数，请重新量这块场地`;

/**
 * 把建筑放在以 `(east, south)` 为最西、最北一格的地方，看占地能不能用。
 *
 * 这只是必要条件，用来在拖动时立刻标出问题：占地没问题的地方，飘浮施工在占地外悬停的位置
 * 仍可能被障碍或没量过的格挡住，那只有施工规划判得出。“可以放”以施工规划的答复为准
 * （见 `EditorSession.answerBuilding`），不以这里为准。
 * 外框里没有方块的列（围院中间）不要求空着，规划会绕开其中的障碍。
 * 首版朝向固定为镜头朝南：施工坐标的 x 向西、z 向南，建筑近侧左角是占地最东、最北的一格。
 */
export function checkPlacement(building: Building, ground: Ground, east: number, south: number): PlacementCheck {
  return inspect(building, ground, east, south, null);
}

/** 代选位置时各次占地检查加起来最多看多少格的地面。最大的蓝图有 16384 列，够完整看 16 处。 */
export const FIT_CELLS = 262_144;
/** 代选位置最多试多少处。 */
export const FIT_TRIES = 4096;

/**
 * 量过的场地里占地检查通过的第一处（最西、最北一格），各场地依次从最北一排的最东头找起。
 * 只在宿主没有让施工规划选位置时用；它通过的地方规划未必能搭。
 *
 * 工作量有上限（[`FIT_TRIES`]、[`FIT_CELLS`]），超过就不找了：每一处只要知道行不行，见到第一个
 * 问题就换下一处；看清的层数不够的场地整块跳过。
 */
export function findPlacement(building: Building, ground: Ground): { east: number; south: number } | null {
  const meter = { left: FIT_CELLS };
  let tries = FIT_TRIES;
  const needs = Math.max(building.tall, BODY_LAYERS);
  for (const site of ground.sites) {
    // 这块场地的净空不够：整个落在它里面的位置都不行。同时落在另一块够高的场地里的位置，轮到那一块时再看。
    const clear = ground.clearance(site);
    if (clear.state !== "clear" || clear.layers < needs) continue;
    // 占地和北边的出发格都要在场地里：近侧左角只能在这个范围。
    const last = { x: site.originX + site.width - building.width, z: site.originZ + site.depth - building.depth };
    for (let z = site.originZ + 1; z <= last.z; z++) {
      for (let x = site.originX; x <= last.x; x++) {
        if (tries-- <= 0 || meter.left <= 0) return null;
        const [east, south] = [site.anchorEast - x - (building.width - 1), site.anchorSouth + z];
        if (inspect(building, ground, east, south, meter).issues.length === 0) return { east, south };
      }
    }
  }
  return null;
}

/**
 * 占地检查。`meter` 不为空时只要知道行不行：见到第一个问题就返回（`issues` 不全），
 * 每看一格地面从 `meter.left` 里扣一。
 */
function inspect(
  building: Building,
  ground: Ground,
  east: number,
  south: number,
  meter: { left: number } | null,
): PlacementCheck {
  const corner = east + building.width - 1;
  const start = { east: corner, south: south - 1 };
  const toIsland = (x: number, z: number) => ({ east: corner - x, south: south + z });
  if (meter) meter.left--;
  const stands = ground.at(start.east, start.south);
  const whole = (kind: PlacementIssueKind, message: string, cells: PlacementIssue["cells"] = []): PlacementCheck => ({
    start,
    ground: stands?.height ?? null,
    issues: [{ kind, message, cells }],
  });
  // 装得下占地和出发格的场地记录。旧格式的不能证明净空；其余的用作数净空最多的一条。
  const holding = ground.sites.filter((s) => {
    const [x, z] = [s.anchorEast - corner, south - s.anchorSouth];
    const within = (a: number, b: number) =>
      a >= s.originX && a < s.originX + s.width && b >= s.originZ && b < s.originZ + s.depth;
    return within(x, z - 1) && within(x + building.width - 1, z + building.depth - 1);
  });
  if (holding.length === 0) {
    return whole("no_site", "这块地（连同北边的出发格）不在量过的场地里，地面以上看清了几层不知道");
  }
  let site: MeasuredSite | null = null;
  let layers = -1;
  let doubt: string | null = null;
  for (const candidate of holding) {
    const found = ground.clearance(candidate);
    if (found.state === "clear" && found.layers > layers) [site, layers, doubt] = [candidate, found.layers, found.doubt];
  }
  if (!site) {
    // 说第一条记录为什么用不了。
    const [first] = holding;
    const found = ground.clearance(first!);
    if (found.state === "legacy") return whole("legacy", legacyReason(first!));
    if (found.state === "none" && found.stale) {
      return whole("stale", staleReason(first!.name, 1, found.stale), [{ east: found.stale.east, south: found.stale.south }]);
    }
    return whole("unknown", `「${first!.name}」的范围里现在没有一格可用：不是地面没有量过，就是上面看清几层没有量过`);
  }

  // 净空要够施工时实际用到的高度：建筑本身，和站在地面上的角色。与哪一列无关，先看。
  let short: PlacementIssue | null = null;
  if (Math.max(building.tall, BODY_LAYERS) > layers) {
    const needs = building.tall >= BODY_LAYERS ? "" : `施工时角色的身子要占地面以上 ${BODY_LAYERS} 层，`;
    const message = `建筑高 ${building.tall} 层，${needs}「${site.name}」只看清了地面以上 ${layers} 层${doubt === null ? "" : `。${doubt}`}`;
    short = { kind: "clearance", message, cells: [] };
    if (meter) return { start, ground: stands?.height ?? null, issues: [short] };
  }

  const found = new Map<PlacementIssueKind, { east: number; south: number }[]>();
  const add = (kind: PlacementIssueKind, cell: { east: number; south: number }) => {
    const cells = found.get(kind);
    if (cells) cells.push(cell);
    else found.set(kind, [cell]);
  };
  let firstStale: { east: number; south: number; then: number; now: number } | null = null;
  let legacy: MeasuredSite | null = null;
  /** 地面量过、上面的净空也作数的格。用不了的记下原因。 */
  const usable = (cell: { east: number; south: number }) => {
    if (meter) meter.left--;
    const here = ground.at(cell.east, cell.south);
    const above = ground.above(cell.east, cell.south);
    if (here && above.state === "clear") return here;
    if (above.state === "stale") {
      firstStale ??= { ...cell, then: above.then, now: above.now };
      add("stale", cell);
    } else {
      // 有地面读数、却只有旧格式的记录盖着：地面是量过的，缺的是净空，说明是旧格式，
      // 不再算进“没有量过”（与 `auto_build::placed` 的说法一致）。
      const old = here ? ground.legacyOver(cell.east, cell.south) : null;
      if (old) {
        legacy ??= old;
        add("legacy", cell);
      } else add("unknown", cell);
    }
    return null;
  };
  const standing = usable(start);
  const base = standing && !standing.occupied ? standing.height : null;
  if (standing?.occupied) add("occupied", start);
  // 近侧左角那一列即使没有方块也要量过、空着（施工规划以它定位），但不要求一样高，与 `Field::lay` 相同。
  if (!building.columns.some((c) => c.x === 0 && c.z === 0)) {
    const cell = toIsland(0, 0);
    if (usable(cell)?.occupied) add("occupied", cell);
  }
  for (const { x, z } of building.columns) {
    if (meter && found.size > 0) break;
    const cell = toIsland(x, z);
    const here = usable(cell);
    if (!here) continue;
    if (here.occupied) add("occupied", cell);
    else if (base !== null && here.height !== base) add("uneven", cell);
  }
  const count = (cells: readonly unknown[]) => `${cells.length} 格`;
  const issues: PlacementIssue[] = [];
  const say = (kind: PlacementIssueKind, message: (cells: { east: number; south: number }[]) => string) => {
    const cells = found.get(kind);
    if (cells) issues.push({ kind, message: message(cells), cells });
  };
  say("stale", (cells) => staleReason(site.name, cells.length, firstStale!));
  if (legacy) issues.push({ kind: "legacy", message: legacyReason(legacy), cells: found.get("legacy") ?? [] });
  say("unknown", (cells) => `${count(cells)}在自己的岛数据里没有量过`);
  say("occupied", (cells) => `${count(cells)}有东西占着`);
  say("uneven", (cells) => `${count(cells)}的地面与出发格（高 ${base}）不一样高`);
  if (short) issues.push(short);
  return { start, ground: stands?.height ?? null, issues };
}

/** 落位文件 `pokoloom-placement` 0.1：蓝图原样放进去，另记岛坐标和朝向。 */
export function writePlacement(building: Building, at: { east: number; south: number; ground: number }): string {
  const placement = {
    format: "pokoloom-placement",
    format_version: "0.1",
    island: { format: "pokoloom-island", format_version: "0.1" },
    at: { east: at.east, south: at.south, ground: at.ground },
    facing: "south",
    blueprint: JSON.parse(building.source) as unknown,
  };
  return `${JSON.stringify(placement, null, 2)}\n`;
}

/** 施工规划给出的一遍（搭或拆）：步数、方块数、预计秒数和预计耗去的能量（百分点）。 */
export interface PhaseFigures {
  readonly steps: number;
  readonly blocks: number;
  readonly seconds: number;
  readonly energy: number;
}
export interface PlacementQuote {
  readonly build: PhaseFigures;
  readonly demolish: PhaseFigures;
}
