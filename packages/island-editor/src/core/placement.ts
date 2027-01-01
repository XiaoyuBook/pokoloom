import { type BoxJson, parseBlueprint } from "./blueprint";
import { type Box, vec } from "./geometry";
import type { PersonalIsland } from "./islandMap";

// 整栋落位：把一张蓝图当成一个整体放到岛上。格式见 docs/placement-schema.md。
// 这里的检查只为拖动时立刻标出问题；出计划前施工规划（crates/auto_build 的 placed）会从头再核一遍，
// 两边照同一张表（test/fixtures/placement-cases.json）对过。

/** 施工程序收的蓝图外框上限，与 crates/auto_build/src/quote.rs 相同。 */
export const BUILD_LIMITS = { width: 128, height: 64, depth: 128, volume: 16384 } as const;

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
  if (blueprint.entities.length > 0) throw no("含有家具等实体");
  if (blueprint.zones.length > 0) throw no("含有保留区等区域");
  const first = blueprint.fills[0];
  if (!first) throw new BuildingError("蓝图里没有要施工的方块");
  const cells = new Set<number>();
  const boxes: Box[] = [];
  for (const fill of blueprint.fills) {
    if (fill.placeable_id !== first.placeable_id || fill.paint.length > 0) throw no("含有多种材料或涂装");
    const box = inside(fill.bounds, min, { width, height, depth });
    if (!box) throw no("填充超出蓝图外框");
    boxes.push(box);
    for (let y = box.min.y; y < box.min.y + box.size.y; y++) {
      for (let z = box.min.z; z < box.min.z + box.size.z; z++) {
        for (let x = box.min.x; x < box.min.x + box.size.x; x++) cells.add((y * depth + z) * width + x);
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
  readonly clearLayers: number;
}

/** 用户自己核实过的地面。只有默认岛数据的格、没量过的格和前后矛盾的格，一律查不到。 */
export interface Ground {
  at(east: number, south: number): { readonly height: number; readonly occupied: boolean } | null;
  readonly sites: readonly MeasuredSite[];
}

const CHUNK = 32;

export function groundOf(mine: PersonalIsland | null): Ground {
  return {
    sites: mine?.sites ?? [],
    at(east, south) {
      const [ce, cs] = [Math.floor(east / CHUNK) * CHUNK, Math.floor(south / CHUNK) * CHUNK];
      const cell = mine?.chunks.get(`${ce},${cs}`)?.cells[(south - cs) * CHUNK + east - ce];
      if (!cell || cell.state === "conflict" || cell.height === null) return null;
      return { height: cell.height, occupied: cell.occupied };
    },
  };
}

export type PlacementIssueKind = "no_site" | "unknown" | "occupied" | "uneven" | "clearance";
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

/**
 * 把建筑放在以 `(east, south)` 为最西、最北一格的地方，看占地能不能用。
 *
 * 这只是必要条件，用来在拖动时立刻标出问题：占地没问题的地方，飘浮施工在占地外悬停的位置
 * 仍可能被障碍或没量过的格挡住，那只有施工规划判得出。“可以放”以施工规划的答复为准
 * （见 `EditorSession.judgeBuilding`），不以这里为准。
 * 外框里没有方块的列（围院中间）不要求空着，规划会绕开其中的障碍。
 * 首版朝向固定为镜头朝南：施工坐标的 x 向西、z 向南，建筑近侧左角是占地最东、最北的一格。
 */
export function checkPlacement(building: Building, ground: Ground, east: number, south: number): PlacementCheck {
  const corner = east + building.width - 1;
  const start = { east: corner, south: south - 1 };
  const toIsland = (x: number, z: number) => ({ east: corner - x, south: south + z });
  // 同一块地量过几次、记录重叠时，用看清层数最多的一条。
  const site = ground.sites
    .filter((s) => {
      const [x, z] = [s.anchorEast - corner, south - s.anchorSouth];
      const within = (a: number, b: number) =>
        a >= s.originX && a < s.originX + s.width && b >= s.originZ && b < s.originZ + s.depth;
      return within(x, z - 1) && within(x + building.width - 1, z + building.depth - 1);
    })
    .reduce<MeasuredSite | null>((best, s) => (best && best.clearLayers >= s.clearLayers ? best : s), null);
  if (!site) {
    const message = "这块地（连同北边的出发格）不在量过的场地里，地面以上看清了几层不知道";
    return { start, ground: null, issues: [{ kind: "no_site", message, cells: [] }] };
  }
  const found = new Map<PlacementIssueKind, { east: number; south: number }[]>();
  const add = (kind: PlacementIssueKind, cell: { east: number; south: number }) =>
    found.set(kind, [...(found.get(kind) ?? []), cell]);
  const stands = ground.at(start.east, start.south);
  const base = stands && !stands.occupied ? stands.height : null;
  if (!stands) add("unknown", start);
  else if (stands.occupied) add("occupied", start);
  // 近侧左角那一列即使没有方块也要量过、空着（施工规划以它定位），但不要求一样高，与 `Field::lay` 相同。
  if (!building.columns.some((c) => c.x === 0 && c.z === 0)) {
    const cell = toIsland(0, 0);
    const here = ground.at(cell.east, cell.south);
    if (!here) add("unknown", cell);
    else if (here.occupied) add("occupied", cell);
  }
  for (const { x, z } of building.columns) {
    const cell = toIsland(x, z);
    const here = ground.at(cell.east, cell.south);
    if (!here) add("unknown", cell);
    else if (here.occupied) add("occupied", cell);
    else if (base !== null && here.height !== base) add("uneven", cell);
  }
  const count = (cells: readonly unknown[]) => `${cells.length} 格`;
  const issues: PlacementIssue[] = [];
  const say = (kind: PlacementIssueKind, message: (cells: { east: number; south: number }[]) => string) => {
    const cells = found.get(kind);
    if (cells) issues.push({ kind, message: message(cells), cells });
  };
  say("unknown", (cells) => `${count(cells)}在自己的岛数据里没有量过`);
  say("occupied", (cells) => `${count(cells)}有东西占着`);
  say("uneven", (cells) => `${count(cells)}的地面与出发格（高 ${base}）不一样高`);
  if (building.tall > site.clearLayers) {
    const message = `建筑高 ${building.tall} 层，「${site.name}」只看清了地面以上 ${site.clearLayers} 层`;
    issues.push({ kind: "clearance", message, cells: [] });
  }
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
