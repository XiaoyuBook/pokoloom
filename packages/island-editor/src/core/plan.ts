import {
  type BlueprintJson,
  BlueprintError,
  type EntityJson,
  type FillJson,
  type Paint,
  type PointJson,
  type ZoneJson,
  boxJson,
  fromBox,
  fromPoint,
  pointJson,
} from "./blueprint";
import { type Catalog, type Placeable, isUnit, rotationAllowed } from "./catalog";
import {
  type Box,
  type Rotation,
  type Vec3,
  add,
  cellsOf,
  contains,
  overlaps,
  same,
  sub,
  vec,
  volume,
} from "./geometry";
import { ISLAND_SIZE, demoIsland, landscapeFor } from "./island";
import { Terrain, terrainFits } from "./terrain";

export interface Links {
  readonly attach?: { entity_uid: string; socket: string };
  readonly fine_offset?: PointJson;
  readonly support_entity_uid?: string;
}

/** 待落下的物件。`at` 是旋转后占地的最小角。 */
export interface Draft {
  readonly placeableId: string;
  readonly at: Vec3;
  readonly rotation: Rotation;
  readonly paint?: readonly Paint[];
  /** 有 uid 的写成实体；没有的单格物件导出时合并为填充。 */
  readonly uid?: string;
  readonly links?: Links;
  /** 替换已有物件时沿用原编号。 */
  readonly id?: number;
}
export interface Piece extends Draft {
  readonly id: number;
}

export type ProblemCode =
  | "out_of_bounds"
  | "overlap"
  | "zone"
  | "terrain"
  | "rotation"
  | "unknown_placeable"
  | "too_many"
  | "referenced";

export interface Problem {
  readonly code: ProblemCode;
  readonly message: string;
  /** 出问题的格子，最多列出 {@link MAX_PROBLEM_CELLS} 个。 */
  readonly cells: readonly Vec3[];
}
const MAX_PROBLEM_CELLS = 512;

/** 编辑器的承载上限，不代表游戏规则。 */
export interface Limits {
  readonly side: number;
  readonly height: number;
  readonly cells: number;
}
export const DEFAULT_LIMITS: Limits = { side: 1024, height: 256, cells: 200_000 };

export interface Change {
  readonly removed: readonly Piece[];
  readonly added: readonly Piece[];
}

const cellText = (c: Vec3) => `(${c.x}, ${c.y}, ${c.z})`;

/**
 * 一份正在编辑的计划。所有修改都经过 `commit`，要么整体成功，要么什么都不变。
 * 这里只描述打算建什么，不代表现场情况。
 */
export class Plan {
  readonly #pieces = new Map<number, Piece>();
  readonly #occupied = new Map<number, number>();
  readonly #uids = new Map<string, number>();
  readonly #linked = new Set<number>();
  readonly #layers: number[];
  readonly #undo: Change[] = [];
  readonly #redo: Change[] = [];
  #nextId = 1;
  #terrain: Terrain;

  constructor(
    readonly catalog: Catalog,
    readonly bounds: Box,
    readonly zones: readonly ZoneJson[] = [],
    readonly anchor?: Vec3,
    readonly limits: Limits = DEFAULT_LIMITS,
    terrain?: Terrain,
  ) {
    const { size } = bounds;
    if (size.x > limits.side || size.z > limits.side || size.y > limits.height) {
      throw new BlueprintError(
        "bounds",
        `范围超过编辑器上限：宽和深 ${limits.side} 格，高 ${limits.height} 层`,
      );
    }
    this.#layers = new Array<number>(size.y).fill(0);
    this.#terrain = terrain ?? Terrain.flat(size.x, size.z);
    if (!terrainFits(this.#terrain, bounds, [])) throw new BlueprintError("bounds", "地形与范围不符");
  }

  /** 在示意小岛上新建的空规划。 */
  static island(catalog: Catalog, limits = DEFAULT_LIMITS): Plan {
    const bounds = { min: vec(0, 0, 0), size: ISLAND_SIZE };
    return new Plan(catalog, bounds, [], undefined, limits, demoIsland());
  }

  /**
   * 蓝图里没有地形。`land` 是现在用的岛：范围一致、定位点对得上它的原点、又没有物件埋在地里时，
   * 按在它上面规划的打开；再看是不是示意小岛；都不是就当作空白平台。地形不影响蓝图是否有效，判定始终与 loom_core 一致。
   */
  static fromBlueprint(
    json: BlueprintJson,
    catalog: Catalog,
    limits = DEFAULT_LIMITS,
    land: Terrain | null = null,
  ): Plan {
    const ref = json.catalog_ref;
    if (ref.catalog_id !== catalog.id || ref.catalog_version !== catalog.version) {
      throw new BlueprintError(
        "catalog_ref",
        `蓝图使用的素材目录是 ${ref.catalog_id} ${ref.catalog_version}，与当前目录 ${catalog.id} ${catalog.version} 不同`,
      );
    }
    const bounds = fromBox(json.bounds);
    const anchor = json.anchor && fromPoint(json.anchor);
    if (anchor && !contains(bounds, { min: anchor, size: vec(1, 1, 1) })) {
      throw new BlueprintError("anchor", "定位点在蓝图范围之外");
    }
    checkZones(json.zones, bounds);
    const plan = new Plan(catalog, bounds, json.zones, anchor, limits);

    let total = 0;
    const drafts: { path: string; draft: Draft }[] = [];
    json.fills.forEach((fill, i) => {
      const path = `fills[${i}]`;
      const placeable = catalog.placeables.get(fill.placeable_id);
      if (placeable && !isUnit(placeable)) {
        throw new BlueprintError(path, `「${placeable.name}」不是单格物件，不能用作填充`);
      }
      const box = fromBox(fill.bounds);
      // 先确认范围和数量再展开，避免异常文件占满内存。
      if (!contains(bounds, box)) throw new BlueprintError(path, "填充超出蓝图范围");
      total += volume(box.size);
      if (total > limits.cells) throw new BlueprintError(path, tooMany(limits));
      checkPaint(fill.paint, placeable, path);
      for (const at of cellsOf(box)) {
        drafts.push({
          path,
          draft: {
            placeableId: fill.placeable_id,
            at,
            rotation: fill.rotation_deg,
            paint: fill.paint,
          },
        });
      }
    });
    const uids = new Set(json.entities.map((e) => e.uid));
    if (uids.size !== json.entities.length) throw new BlueprintError("entities", "uid 重复");
    json.entities.forEach((e, i) => {
      const path = `entities[${i}]`;
      for (const target of [e.attach?.entity_uid, e.support_entity_uid]) {
        if (target !== undefined && (target === e.uid || !uids.has(target))) {
          throw new BlueprintError(path, "引用的实体不存在");
        }
      }
      checkPaint(e.paint, catalog.placeables.get(e.placeable_id), path);
      const { attach, fine_offset, support_entity_uid } = e;
      const links: Links = {
        ...(attach && { attach }),
        ...(fine_offset && { fine_offset }),
        ...(support_entity_uid !== undefined && { support_entity_uid }),
      };
      drafts.push({
        path,
        draft: {
          placeableId: e.placeable_id,
          at: fromPoint(e.at),
          rotation: e.rotation_deg,
          paint: e.paint,
          uid: e.uid,
          ...(Object.keys(links).length > 0 && { links }),
        },
      });
    });
    for (const { path, draft } of drafts) {
      const problem = plan.check([draft])[0];
      if (problem) throw new BlueprintError(path, problem.message);
      plan.#insert({ ...draft, id: plan.#nextId++ });
    }
    // 岛的范围会随数据变，只比大小会错位；定位点对得上才是同一处。
    const onLand = land?.origin && anchor && same(anchor, add(bounds.min, land.origin));
    const boxes = [...plan.#pieces.values()].map((p) => plan.boxOf(p));
    const terrain = onLand && terrainFits(land, bounds, boxes) ? land : landscapeFor(bounds.size);
    if (terrain && terrainFits(terrain, bounds, boxes)) plan.#terrain = terrain;
    return plan;
  }

  toBlueprint(): BlueprintJson {
    const units: Piece[] = [];
    const entities: EntityJson[] = [];
    for (const p of [...this.#pieces.values()].sort((a, b) => a.id - b.id)) {
      if (p.uid === undefined) {
        units.push(p);
        continue;
      }
      entities.push({
        uid: p.uid,
        placeable_id: p.placeableId,
        at: pointJson(p.at),
        rotation_deg: p.rotation,
        paint: [...(p.paint ?? [])],
        ...p.links,
      });
    }
    return {
      schema_version: "1.0.0",
      catalog_ref: { catalog_id: this.catalog.id, catalog_version: this.catalog.version },
      bounds: boxJson(this.bounds),
      ...(this.anchor && { anchor: pointJson(this.anchor) }),
      fills: this.#mergeFills(units),
      entities,
      zones: [...this.zones],
    };
  }

  /** 规划所在的地形。只是背景和障碍，不写进蓝图。 */
  get terrain(): Terrain {
    return this.#terrain;
  }
  get pieces(): ReadonlyMap<number, Piece> {
    return this.#pieces;
  }
  get cellCount(): number {
    return this.#occupied.size;
  }
  /** 每层被占用的格数，下标 0 对应 `bounds.min.y`。 */
  get layerCounts(): readonly number[] {
    return this.#layers;
  }
  get canUndo(): boolean {
    return this.#undo.length > 0;
  }
  get canRedo(): boolean {
    return this.#redo.length > 0;
  }

  /** 旋转后的占用盒，尺寸只查目录。 */
  boxOf(d: Draft): Box {
    return { min: d.at, size: this.#placeable(d.placeableId).boundsByRotation[d.rotation] };
  }

  pieceAt(cell: Vec3): Piece | undefined {
    if (!contains(this.bounds, { min: cell, size: vec(1, 1, 1) })) return undefined;
    const id = this.#occupied.get(this.#key(cell));
    return id === undefined ? undefined : this.#pieces.get(id);
  }

  /**
   * 检查一组物件能否同时落下。`ignore` 是即将移走的物件。
   * 越界、重叠和区域规则与 loom_core 的 `Blueprint::diagnose` 一致。
   */
  check(drafts: readonly Draft[], ignore: ReadonlySet<number> = new Set()): Problem[] {
    const found = new Map<string, { problem: Problem; cells: Vec3[] }>();
    const report = (code: ProblemCode, message: string, cell?: Vec3) => {
      const key = `${code}:${message}`;
      let entry = found.get(key);
      if (!entry) {
        const cells: Vec3[] = [];
        entry = { problem: { code, message, cells }, cells };
        found.set(key, entry);
      }
      if (cell && entry.cells.length < MAX_PROBLEM_CELLS) entry.cells.push(cell);
    };

    let total = this.#occupied.size;
    for (const id of ignore) {
      const piece = this.#pieces.get(id);
      if (piece) total -= volume(this.boxOf(piece).size);
    }
    const claimed = new Set<number>();
    for (const draft of drafts) {
      const placeable = this.catalog.placeables.get(draft.placeableId);
      if (!placeable) {
        report("unknown_placeable", `素材目录里没有 ${draft.placeableId}`);
        continue;
      }
      if (!rotationAllowed(placeable, draft.rotation)) {
        report("rotation", `「${placeable.name}」不能转到 ${draft.rotation}°`);
      }
      const box = this.boxOf(draft);
      total += volume(box.size);
      if (total > this.limits.cells) {
        report("too_many", tooMany(this.limits));
        break;
      }
      if (!contains(this.bounds, box)) {
        for (const cell of cellsOf(box)) report("out_of_bounds", "超出规划范围", cell);
        continue;
      }
      for (const zone of this.zones) {
        const area = fromBox(zone.bounds);
        if (zone.kind === "place" || !overlaps(area, box)) continue;
        const name = zone.kind === "keep" ? "保留区" : "留空区";
        for (const cell of cellsOf(box)) {
          if (overlaps(area, { min: cell, size: vec(1, 1, 1) }))
            report("zone", `与${name}冲突`, cell);
        }
      }
      const local = { min: sub(box.min, this.bounds.min), size: box.size };
      for (const cell of this.#terrain.overlap(local, MAX_PROBLEM_CELLS)) {
        report("terrain", "与地形重叠", add(cell, this.bounds.min));
      }
      for (const cell of cellsOf(box)) {
        const key = this.#key(cell);
        const other = this.#occupied.get(key);
        if (other !== undefined && !ignore.has(other)) {
          const name = this.#placeable(this.#pieces.get(other)!.placeableId).name;
          report("overlap", `与「${name}」重叠`, cell);
        } else if (claimed.has(key)) {
          report("overlap", "彼此重叠", cell);
        }
        claimed.add(key);
      }
    }
    return [...found.values()].map(({ problem }) =>
      problem.cells.length > 0
        ? { ...problem, message: `${problem.message}，位置 ${cellText(problem.cells[0]!)}` }
        : problem,
    );
  }

  /** 移走 `remove` 并放下 `drafts`，作为一步可撤销操作。有问题时计划不变。 */
  commit(
    remove: Iterable<number>,
    drafts: readonly Draft[],
  ): { problems: readonly Problem[]; change: Change | null } {
    const ids = new Set([...remove].filter((id) => this.#pieces.has(id)));
    const problems = [...this.check(drafts, ids), ...this.#checkLinks(ids, drafts)];
    if (problems.length > 0 || (ids.size === 0 && drafts.length === 0)) {
      return { problems, change: null };
    }
    const removed = [...ids].map((id) => this.#pieces.get(id)!);
    const added = drafts.map((d) => this.#identify(d));
    const change = { removed, added };
    this.#apply(change);
    this.#undo.push(change);
    this.#redo.length = 0;
    return { problems: [], change };
  }

  /** 把最近的 `count` 步合成一步，一次撤销全部。 */
  squash(count: number): void {
    const steps = this.#undo.splice(Math.max(0, this.#undo.length - count));
    if (steps.length === 0) return;
    const removed = new Map<number, Piece>();
    const added = new Map<number, Piece>();
    for (const step of steps) {
      // 中途放下又移走的，前后抵消。
      for (const p of step.removed) if (!added.delete(p.id)) removed.set(p.id, p);
      for (const p of step.added) added.set(p.id, p);
    }
    if (removed.size === 0 && added.size === 0) return;
    this.#undo.push({ removed: [...removed.values()], added: [...added.values()] });
  }

  undo(): Change | null {
    const last = this.#undo.pop();
    if (!last) return null;
    this.#redo.push(last);
    return this.#apply({ removed: last.added, added: last.removed });
  }

  redo(): Change | null {
    const next = this.#redo.pop();
    if (!next) return null;
    this.#undo.push(next);
    return this.#apply(next);
  }

  forgetRedo(): void {
    this.#redo.length = 0;
  }

  #placeable(id: string): Placeable {
    const p = this.catalog.placeables.get(id);
    if (!p) throw new Error(`素材目录里没有 ${id}`);
    return p;
  }

  #key(cell: Vec3): number {
    const { min, size } = this.bounds;
    return cell.x - min.x + size.x * (cell.z - min.z + size.z * (cell.y - min.y));
  }

  #identify(draft: Draft): Piece {
    const id = draft.id ?? this.#nextId++;
    if (draft.uid !== undefined || isUnit(this.#placeable(draft.placeableId))) {
      return { ...draft, id };
    }
    let uid = `p${id}`;
    for (let n = 2; this.#uids.has(uid); n++) uid = `p${id}-${n}`;
    // 同一批里可能还有未登记的 uid，先占住。
    this.#uids.set(uid, id);
    return { ...draft, id, uid };
  }

  #checkLinks(removing: ReadonlySet<number>, drafts: readonly Draft[]): Problem[] {
    if (this.#linked.size === 0) return [];
    const lost = new Set<string>();
    for (const id of removing) {
      const uid = this.#pieces.get(id)?.uid;
      if (uid !== undefined) lost.add(uid);
    }
    for (const d of drafts) if (d.uid !== undefined) lost.delete(d.uid);
    const users = [...this.#linked].filter((id) => {
      const { attach, support_entity_uid } = this.#pieces.get(id)!.links ?? {};
      return (
        !removing.has(id) &&
        ((attach && lost.has(attach.entity_uid)) ||
          (support_entity_uid !== undefined && lost.has(support_entity_uid)))
      );
    });
    if (users.length === 0) return [];
    return [
      {
        code: "referenced",
        message: `还有 ${users.length} 个物件依附在上面，请一起选中再删除`,
        cells: users.slice(0, MAX_PROBLEM_CELLS).map((id) => this.#pieces.get(id)!.at),
      },
    ];
  }

  #apply(change: Change): Change {
    for (const p of change.removed) this.#remove(p);
    for (const p of change.added) this.#insert(p);
    return change;
  }

  #insert(p: Piece): void {
    this.#pieces.set(p.id, p);
    if (p.uid !== undefined) this.#uids.set(p.uid, p.id);
    if (p.links?.attach || p.links?.support_entity_uid !== undefined) this.#linked.add(p.id);
    for (const cell of cellsOf(this.boxOf(p))) {
      this.#occupied.set(this.#key(cell), p.id);
      this.#layers[cell.y - this.bounds.min.y]!++;
    }
  }

  #remove(p: Piece): void {
    this.#pieces.delete(p.id);
    if (p.uid !== undefined) this.#uids.delete(p.uid);
    this.#linked.delete(p.id);
    for (const cell of cellsOf(this.boxOf(p))) {
      this.#occupied.delete(this.#key(cell));
      this.#layers[cell.y - this.bounds.min.y]!--;
    }
  }

  /** 把相同的单格物件合并成尽量大的盒子，顺序固定，便于比较文件。 */
  #mergeFills(units: readonly Piece[]): FillJson[] {
    const groups = new Map<string, Map<number, Piece>>();
    for (const p of units) {
      const key = JSON.stringify([p.placeableId, p.rotation, p.paint ?? []]);
      let group = groups.get(key);
      if (!group) groups.set(key, (group = new Map()));
      group.set(this.#key(p.at), p);
    }
    const { min, size } = this.bounds;
    const fills: FillJson[] = [];
    for (const [, group] of [...groups].sort(([a], [b]) => (a < b ? -1 : 1))) {
      for (const key of [...group.keys()].sort((a, b) => a - b)) {
        const first = group.get(key);
        if (!first) continue;
        const from = sub(first.at, min);
        const extent = { x: 1, y: 1, z: 1 };
        for (const k of ["x", "z", "y"] as const) {
          while (from[k] + extent[k] < size[k]) {
            const slab: Box = {
              min: { ...first.at, [k]: first.at[k] + extent[k] },
              size: { ...extent, [k]: 1 },
            };
            if (![...cellsOf(slab)].every((c) => group.has(this.#key(c)))) break;
            extent[k]++;
          }
        }
        const box: Box = { min: first.at, size: extent };
        for (const c of cellsOf(box)) group.delete(this.#key(c));
        fills.push({
          placeable_id: first.placeableId,
          bounds: boxJson(box),
          rotation_deg: first.rotation,
          paint: [...(first.paint ?? [])],
        });
      }
    }
    return fills;
  }
}

const tooMany = (limits: Limits) => `超过编辑器上限 ${limits.cells.toLocaleString("en")} 格`;

function checkZones(zones: readonly ZoneJson[], bounds: Box): void {
  zones.forEach((zone, i) => {
    const area = fromBox(zone.bounds);
    if (!contains(bounds, area)) throw new BlueprintError(`zones[${i}]`, "区域超出蓝图范围");
    if (zone.kind === "place") return;
    const clash = zones
      .slice(0, i)
      .some((z) => z.kind !== "place" && z.kind !== zone.kind && overlaps(fromBox(z.bounds), area));
    if (clash) throw new BlueprintError(`zones[${i}]`, "保留区与留空区相交");
  });
}

function checkPaint(paint: readonly Paint[], p: Placeable | undefined, path: string): void {
  if (!p) return;
  for (const x of paint) {
    if (
      (x.color !== undefined && !p.paintParts.includes(x.part)) ||
      (x.pattern !== undefined && !p.patternParts.includes(x.part))
    ) {
      throw new BlueprintError(path, `「${p.name}」的第 ${x.part} 部位不支持这种涂装`);
    }
  }
}

/** 生成铺满 `area` 的一组物件，放不下整个物件的边角留空。 */
export function tile(
  placeable: Placeable,
  area: Box,
  rotation: Rotation,
  maxPieces: number,
): Draft[] | null {
  const size = placeable.boundsByRotation[rotation];
  const count = vec(
    Math.floor(area.size.x / size.x),
    Math.floor(area.size.y / size.y),
    Math.floor(area.size.z / size.z),
  );
  if (volume(count) > maxPieces) return null;
  return [...cellsOf({ min: vec(0, 0, 0), size: count })].map((c) => ({
    placeableId: placeable.id,
    at: add(area.min, vec(c.x * size.x, c.y * size.y, c.z * size.z)),
    rotation,
  }));
}
