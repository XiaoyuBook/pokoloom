import { type Plot, inPlot, plotAround, seat, standingOn, wholePlot } from "./aim";
import { groundLevel } from "./areas";
import { parseBlueprint, writeBlueprint } from "./blueprint";
import { type Catalog, type Placeable, nextRotation, rotationAllowed } from "./catalog";
import type { Field } from "./field";
import {
  type Box,
  type Rotation,
  type Vec3,
  UP,
  add,
  boundingBox,
  boxBetween,
  contains,
  overlaps,
  rotateBoxInside,
  same,
  sub,
  turn,
  vec,
} from "./geometry";
import { type LandFrame, frameOf } from "./islandMap";
import {
  type Building,
  BuildingError,
  type PlacementCheck,
  type PlacementQuote,
  checkPlacement,
  readBuilding,
  writePlacement,
} from "./placement";
import { type Change, DEFAULT_LIMITS, type Draft, type Piece, Plan, type Problem, tile } from "./plan";
import { SiteIndex, type SiteObservation } from "./site";
import { starterItems } from "./starter";

export type Tool = "select" | "place" | "area" | "erase";
/** surface：贴着指针所指的面放；layer：只在当前工作层的平面上放。 */
export type Snap = "surface" | "layer";
/** all：全部；below：当前层及以下；only：只看当前层。 */
export type LayerView = "all" | "below" | "only";

/** 即将发生的修改。画面显示它，提交时用的也是它。 */
export interface Preview {
  readonly kind: "place" | "area" | "move" | "pick" | "erase";
  readonly box: Box;
  readonly drafts: readonly Draft[];
  readonly problems: readonly Problem[];
}
export interface Notice {
  readonly tone: "info" | "error";
  readonly text: string;
}

/**
 * 施工规划对一个落位的答复。“可以放”只看它：占地检查通过只是必要条件，飘浮施工在占地外悬停的
 * 地方被挡住时，只有规划判得出。
 *
 * - `unasked` 还没问（刚放下或刚挪过，或占地有问题不必问）。
 * - `asking` 问了还没答。`ask` 是这一次请求的编号，只有带着同一个编号回来的答复才作数。
 * - `none` 这个宿主没有施工规划可问。
 * - `ok` 规划算得出计划。`refused` 规划判定搭不了。`failed` 没问到（读不到岛数据、后端出错）。
 */
export type PlanVerdict =
  | { readonly state: "unasked" | "none" }
  | { readonly state: "asking"; readonly ask: number }
  | PlanAnswer;
/** 一次请求的结果。 */
export type PlanAnswer =
  | { readonly state: "ok"; readonly quote: PlacementQuote }
  | { readonly state: "refused" | "failed"; readonly reason: string };

/**
 * 正在整栋落位的一张蓝图。它是计划之外的一条独立数据：不进 `plan`，不改蓝图，也不进撤销记录。
 */
export interface Placing {
  readonly building: Building;
  /** 占地最西、最北一格的岛坐标，总是整数。 */
  readonly east: number;
  readonly south: number;
  /** 占地检查：拖动时立刻标出问题。没有问题不等于可以放。 */
  readonly check: PlacementCheck;
  /** 施工规划对这个位置的答复。挪动以后作废。 */
  readonly verdict: PlanVerdict;
  /** 施工规划说能搭、并且用户点了确认。挪动以后要重新确认。 */
  readonly confirmed: boolean;
  /** 画出来用的，都是编辑器坐标。 */
  readonly shape: {
    readonly footprint: Box;
    readonly boxes: readonly Box[];
    /** 出问题的各列，从地面到建筑顶。 */
    readonly blocked: readonly Box[];
    readonly start: Box;
    /** 问题说的是整块地（不在场地里、太高）。 */
    readonly whole: boolean;
  };
}

export interface SessionState {
  readonly plan: Plan;
  /** 计划每次变化都会递增。 */
  readonly revision: number;
  readonly site: SiteIndex | null;
  /** 正在建造的地块。为 null 时在俯瞰全岛，不能放置。 */
  readonly plot: Plot | null;
  readonly tool: Tool;
  readonly snap: Snap;
  readonly placeableId: string | null;
  /** 快捷栏，空位为 null。 */
  readonly slots: readonly (string | null)[];
  readonly rotation: Rotation;
  /** 当前工作层，绝对高度坐标。 */
  readonly layer: number;
  readonly view: LayerView;
  readonly repeat: number;
  readonly selection: ReadonlySet<number>;
  readonly cursor: Vec3 | null;
  /** 光标贴着的面朝外的方向。 */
  readonly face: Vec3;
  /** 区域的第一个角。 */
  readonly corner: Vec3 | null;
  /** 拖动选中物件时的起点。 */
  readonly grab: Vec3 | null;
  readonly preview: Preview | null;
  readonly notice: Notice | null;
  /** 有未保存的修改。 */
  readonly dirty: boolean;
  /** 正在整栋落位的蓝图。有它时左键拖的是它，不放置也不擦除。 */
  readonly building: Placing | null;
}

/** 渲染层据此做增量更新；change 为 null 表示整份计划已替换。 */
export type PlanListener = (change: Change | null) => void;

/** 快捷栏的格数，对应数字键 1 到 9。 */
export const SLOT_COUNT = 9;

const PREVIEW_INPUTS = [
  "plan",
  "revision",
  "plot",
  "tool",
  "snap",
  "placeableId",
  "rotation",
  "repeat",
  "selection",
  "cursor",
  "face",
  "corner",
  "grab",
  "building",
] as const;

/**
 * 编辑会话：计划、工具状态和撤销记录。不依赖界面，组件卸载后仍可保留，
 * 重新挂载时继续编辑。
 */
export class EditorSession {
  #state: SessionState;
  #site: SiteObservation | null = null;
  readonly #listeners = new Set<() => void>();
  readonly #planListeners = new Set<PlanListener>();
  // 新建和导入会整份替换计划，这里保留前后版本，使替换也能撤销。
  #before: { plan: Plan; dirty: boolean }[] = [];
  #after: { plan: Plan; dirty: boolean }[] = [];
  /** 按住拖动的一笔：第一件的位置、拖到了哪一格，以及已经改了几步。 */
  #stroke: {
    readonly at: Vec3;
    readonly size: Vec3;
    cell: Vec3;
    last: Vec3;
    steps: number;
    readonly wasDirty: boolean;
  } | null = null;
  /** 快捷栏里各物件上次使用的先后。 */
  readonly #used: string[] = [];
  /** 问施工规划的请求编号，整个会话里只增不减：旧请求的编号永远对不上新的。 */
  #asks = 0;
  /** 现在这块地的岛坐标和核实过的地面，以及它属于哪份地形。 */
  #land: { readonly frame: LandFrame; readonly terrain: Plan["terrain"] } | null = null;

  constructor(plan: Plan) {
    const slots = starterItems(plan.catalog, SLOT_COUNT);
    this.#state = {
      plan,
      revision: 0,
      site: null,
      plot: wholePlot(plan.bounds),
      tool: "place",
      snap: "surface",
      placeableId: slots[0] ?? null,
      slots: Array.from({ length: SLOT_COUNT }, (_, i) => slots[i] ?? null),
      rotation: 0,
      layer: plan.bounds.min.y,
      view: "all",
      repeat: 1,
      selection: new Set(),
      cursor: null,
      face: UP,
      corner: null,
      grab: null,
      preview: null,
      notice: null,
      dirty: false,
      building: null,
    };
  }

  static empty(catalog: Catalog, size: Vec3): EditorSession {
    return new EditorSession(new Plan(catalog, { min: vec(0, 0, 0), size }));
  }
  /** 在示意小岛上从头开始。 */
  static island(catalog: Catalog): EditorSession {
    return new EditorSession(Plan.island(catalog));
  }

  /** 在实地量出来的一块地上从头开始。 */
  static field(catalog: Catalog, field: Field): EditorSession {
    const session = new EditorSession(planOn(catalog, field));
    session.setSite(field.site);
    session.setLand(field);
    return session;
  }

  get state(): SessionState {
    return this.#state;
  }
  get placeable(): Placeable | null {
    const { plan, placeableId } = this.#state;
    return (placeableId !== null && plan.catalog.placeables.get(placeableId)) || null;
  }
  get canUndo(): boolean {
    return this.#state.plan.canUndo || this.#before.length > 0;
  }
  get canRedo(): boolean {
    return this.#state.plan.canRedo || this.#after.length > 0;
  }
  /** 目录里有东西可摆。空目录只能用来看示意小岛。 */
  get canBuild(): boolean {
    return this.#state.plan.catalog.placeables.size > 0;
  }
  /** 规划大到需要先俯瞰、再选地块。小规划整个就是一块地。 */
  get hasOverview(): boolean {
    return wholePlot(this.#state.plan.bounds) === null;
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };
  onPlanChange(listener: PlanListener): () => void {
    this.#planListeners.add(listener);
    return () => this.#planListeners.delete(listener);
  }

  /** 到 (x, z) 附近的地块去建造。 */
  enterPlot(x: number, z: number): void {
    const { bounds } = this.#state.plan;
    this.#travel(wholePlot(bounds) ?? plotAround(bounds, x, z));
  }
  /** 回到俯瞰。小规划没有俯瞰，不变。 */
  leavePlot(): void {
    if (this.hasOverview) this.#travel(null);
  }
  /**
   * 镜头看到了 (x, z) 附近：“这附近”跟过去。只换范围，手上的操作、光标和选择都不动。
   * 在俯瞰时、或规划小到没有俯瞰时不变。
   */
  follow(x: number, z: number): void {
    const { plot: from, plan } = this.#state;
    if (!from || !this.hasOverview) return;
    const plot = plotAround(plan.bounds, x, z);
    if (plot.x !== from.x || plot.z !== from.z) this.#set({ plot });
  }
  /** 把地块平移几格，不会移出规划范围。 */
  shiftPlot(dx: number, dz: number): void {
    const { plot } = this.#state;
    if (plot) this.enterPlot(plot.x + plot.width / 2 + dx, plot.z + plot.depth / 2 + dz);
  }

  setTool(tool: Tool): void {
    this.endStroke();
    this.#set({
      tool,
      corner: null,
      grab: null,
      ...(tool !== "select" && { selection: new Set() }),
    });
  }

  /**
   * 吸管：照着指着的那件（或单选的那一件）拿同一种、同一个朝向，换到放置工具。
   * 没指着东西时不变，返回 false。
   */
  pick(): boolean {
    const { plan, cursor, selection } = this.#state;
    const only = selection.size === 1 ? plan.pieces.get([...selection][0]!) : undefined;
    const piece = only ?? (cursor ? plan.pieceAt(cursor) : null);
    if (!piece || !plan.catalog.placeables.has(piece.placeableId)) return false;
    this.choose(piece.placeableId);
    this.#set({ rotation: piece.rotation, tool: "place" });
    return true;
  }

  choose(placeableId: string): void {
    const p = this.#state.plan.catalog.placeables.get(placeableId);
    if (!p) return;
    this.endStroke();
    const { tool, rotation } = this.#state;
    const usable = p.allowedRotations === null || p.allowedRotations.includes(rotation);
    this.#set({
      placeableId,
      slots: this.#shelve(placeableId),
      rotation: usable ? rotation : (p.allowedRotations?.[0] ?? 0),
      tool: tool === "area" ? "area" : "place",
      selection: new Set(),
      corner: null,
      grab: null,
      notice: null,
    });
  }

  setLayer(layer: number): void {
    this.endStroke();
    const { min, size } = this.#state.plan.bounds;
    const next = Math.min(min.y + size.y - 1, Math.max(min.y, layer));
    const { cursor } = this.#state;
    this.#set({
      layer: next,
      snap: "layer",
      corner: null,
      grab: null,
      cursor: cursor && { ...cursor, y: next },
      face: UP,
    });
  }
  /** 只看一部分层时，在工作层的平面上放置，才看得见放到了哪里。 */
  setView(view: LayerView): void {
    this.endStroke();
    this.#set({ view, ...(view !== "all" && { snap: "layer" }) });
  }
  setSnap(snap: Snap): void {
    this.endStroke();
    this.#set({ snap, corner: null, grab: null, ...(snap === "surface" && { view: "all" }) });
  }
  setRepeat(repeat: number): void {
    const max = this.#state.plan.bounds.size.y;
    this.#set({ repeat: Math.min(max, Math.max(1, Math.round(repeat) || 1)) });
  }
  setSite(site: SiteObservation | null): void {
    this.#site = site;
    this.#set({ site: site && new SiteIndex(site, this.#state.plan.bounds) });
  }

  /**
   * 告诉会话现在规划所在的是哪块地。带着岛坐标和核实过的地面（打开了岛模型）时才能整栋落位；
   * 换了别的地形以后自动失效。
   */
  setLand(land: object | null): void {
    const frame = frameOf(land);
    const changed = frame !== (this.#land?.frame ?? null);
    this.#land = frame && { frame, terrain: this.#state.plan.terrain };
    // 换了岛数据：正在落位的那一栋是照旧数据检查、确认的，收起来重新放。
    if (changed && this.#state.building) this.#set({ building: null });
  }
  /** 现在能不能整栋落位。 */
  get land(): LandFrame | null {
    return this.#land?.terrain === this.#state.plan.terrain ? this.#land.frame : null;
  }

  /**
   * 把一张蓝图当成整体放到岛上。`at` 是施工规划选的初始位置（最西、最北一格）；没有给时先停在
   * 占地检查通过的第一处，再没有就停在眼前。无论停在哪里，都要等施工规划核对过才算可以放。
   * 蓝图超限或规划器不收时抛出 `BuildingError`，什么都不变。
   */
  startBuilding(source: string, fit: { readonly east: number; readonly south: number } | null = null): void {
    const frame = this.land;
    if (!frame) throw new BuildingError("整栋落位要先打开自己的岛数据：只有自己量过的地面才能施工");
    const building = readBuilding(source);
    this.endStroke();
    const { plan, plot } = this.#state;
    const { min, size } = plan.bounds;
    const seen = plot ?? { x: min.x, z: min.z, width: size.x, depth: size.z };
    const near = frame.toIsland(
      seen.x - min.x + ((seen.width - building.width) >> 1),
      seen.z - min.z + ((seen.depth - building.depth) >> 1),
    );
    const given = fit && Number.isSafeInteger(fit.east) && Number.isSafeInteger(fit.south) ? fit : null;
    const at = given ?? firstFit(building, frame) ?? near;
    this.#set({
      building: this.#placed(building, at.east, at.south, false),
      corner: null,
      grab: null,
      selection: new Set(),
      notice: null,
    });
    const { footprint } = this.#state.building!.shape;
    this.enterPlot(footprint.min.x + footprint.size.x / 2, footprint.min.z + footprint.size.z / 2);
  }
  /** 整栋挪到以 `(east, south)` 为最西、最北一格的地方。只停在整格上；挪过以后要重新确认。 */
  moveBuilding(east: number, south: number): void {
    const placing = this.#state.building;
    if (!placing) return;
    const [e, s] = [Math.round(east), Math.round(south)];
    if (!Number.isSafeInteger(e) || !Number.isSafeInteger(s)) return;
    if (e === placing.east && s === placing.south) return;
    this.#set({ building: this.#placed(placing.building, e, s, false), notice: null });
  }
  /** 拖动：让占地的最小角落在编辑器的 `(x, z)` 这一格。 */
  dragBuilding(x: number, z: number): void {
    const frame = this.land;
    if (!frame) return;
    const { min } = this.#state.plan.bounds;
    // 东是 x，南是 z，编辑器里占地的最小角就是最西、最北一格。
    const at = frame.toIsland(Math.floor(x) - min.x, Math.floor(z) - min.z);
    this.moveBuilding(at.east, at.south);
  }
  /**
   * 开始问施工规划：给这一次请求发一个编号，记成“正在问”，并给出要问的落位。
   * 只在还没问过、占地也没问题时才问；否则返回 null。
   */
  askBuilding(): { readonly ask: number; readonly placement: string } | null {
    const placing = this.#state.building;
    const placement = this.draftPlacement();
    if (!placing || placing.verdict.state !== "unasked" || placement === null) return null;
    const ask = ++this.#asks;
    this.#set({ building: { ...placing, verdict: { state: "asking", ask } } });
    return { ask, placement };
  }
  /**
   * 记下编号为 `ask` 的那一次请求的答复。只有它正是当前这一次请求时才记；建筑挪过（哪怕又挪回
   * 原处）、重新放过、岛数据换过以后，之前的请求都不再是“当前这一次”，它们的答复一律丢弃。
   */
  answerBuilding(ask: number, answer: PlanAnswer): boolean {
    const placing = this.#state.building;
    if (placing?.verdict.state !== "asking" || placing.verdict.ask !== ask) return false;
    this.#set({ building: { ...placing, verdict: answer } });
    return true;
  }
  /** 这个宿主没有施工规划可问：记下来，这样的落位确认不了。 */
  withoutPlanner(): void {
    const placing = this.#state.building;
    if (placing?.verdict.state === "unasked") this.#set({ building: { ...placing, verdict: { state: "none" } } });
  }
  /** 给施工规划看的落位。占地有问题时没有；它还不是确认过的落位，不能拿去导出。 */
  draftPlacement(): string | null {
    const placing = this.#state.building;
    if (!placing || placing.check.issues.length > 0 || placing.check.ground === null) return null;
    const { building, east, south, check } = placing;
    return writePlacement(building, { east, south, ground: check.ground! });
  }
  /**
   * 确认落位。占地没有问题、并且施工规划说能搭时才确认；否则不确认，并说出原因。
   */
  confirmBuilding(): boolean {
    const placing = this.#state.building;
    if (!placing) return false;
    const [issue] = placing.check.issues;
    const { verdict } = placing;
    const why =
      issue || placing.check.ground === null
        ? (issue?.message ?? "出发格没有量过")
        : verdict.state === "refused"
          ? verdict.reason
          : verdict.state === "failed"
            ? `没能问到施工规划（${verdict.reason}）`
            : verdict.state === "none"
            ? "这里没有施工规划可问，能不能搭没有核对过；请在桌面软件里落位"
            : verdict.state !== "ok"
              ? "施工规划还没有核对完，稍等一下"
              : null;
    if (why !== null) {
      this.#fail(`这里不能落位：${why}`);
      return false;
    }
    if (!placing.confirmed) this.#set({ building: { ...placing, confirmed: true }, notice: null });
    return true;
  }
  /** 收起正在落位的蓝图。计划不受影响。 */
  cancelBuilding(): void {
    if (this.#state.building) this.#set({ building: null, notice: null });
  }
  /** 确认过的落位，写成 `pokoloom-placement` 文件。没有确认时抛出。 */
  exportPlacement(): string {
    const placing = this.#state.building;
    if (!placing?.confirmed || placing.check.ground === null) {
      throw new BuildingError("落位还没有确认，不能导出");
    }
    const { building, east, south, check } = placing;
    return writePlacement(building, { east, south, ground: check.ground! });
  }
  #placed(building: Building, east: number, south: number, confirmed: boolean): Placing {
    const frame = this.land!;
    const { plan } = this.#state;
    const { min } = plan.bounds;
    const check = checkPlacement(building, frame.ground, east, south);
    const column = (c: { east: number; south: number }) => {
      const at = frame.toEditor(c.east, c.south);
      return vec(min.x + at.x, 0, min.z + at.z);
    };
    const corner = column({ east, south });
    const start = column(check.start);
    // 地面没量过时照画出来的地形放，只为看得见；能不能放以检查为准。
    const level =
      min.y + (check.ground !== null ? check.ground + frame.lift : plan.terrain.height(start.x - min.x, start.z - min.z));
    const blocked = check.issues.flatMap((issue) => issue.cells).map((c): Box => {
      const at = column(c);
      return { min: vec(at.x, level, at.z), size: vec(1, building.tall, 1) };
    });
    return {
      building,
      east,
      south,
      check,
      verdict: { state: "unasked" },
      confirmed,
      shape: {
        footprint: { min: vec(corner.x, level, corner.z), size: vec(building.width, building.tall, building.depth) },
        // 镜头朝南：施工的 x 向西，所以东西方向要翻过来。
        boxes: building.boxes.map(({ min: b, size }) => ({
          min: vec(corner.x + building.width - b.x - size.x, level + b.y, corner.z + b.z),
          size,
        })),
        blocked,
        start: { min: vec(start.x, level, start.z), size: vec(1, 1, 1) },
        whole: check.issues.some((issue) => issue.cells.length === 0),
      },
    };
  }

  visible(piece: Piece): boolean {
    const { view, layer, plan } = this.#state;
    if (view === "all") return true;
    if (piece.at.y > layer) return false;
    return view === "below" || piece.at.y + plan.boxOf(piece).size.y > layer;
  }

  get #room(): Plot {
    return roomOf(this.#state.plan);
  }

  /** 指针或键盘光标所在的格，以及它贴着的面。 */
  hover(cell: Vec3 | null, face: Vec3 = UP): void {
    const { cursor, plot, corner, grab } = this.#state;
    const room = this.#room;
    let next = plot ? cell : null;
    if (next && !grab && !inPlot(room, next.x, next.z)) {
      // 拖动区域时停在规划范围的边上，其余情况视为移出。
      next = corner ? clampToPlot(next, room) : null;
    }
    const kept = cursor && next && same(cursor, next) ? cursor : next;
    if (kept === cursor && (kept === null || same(face, this.#state.face))) return;
    this.#set({ cursor: kept, face });
  }

  /** 方向键：有选中物件时移动物件，否则移动光标。 */
  nudge(delta: Vec3): void {
    this.endStroke();
    const placing = this.#state.building;
    if (placing) return this.moveBuilding(placing.east + delta.x, placing.south + delta.z);
    const { selection, cursor, plan, layer } = this.#state;
    if (this.#state.tool === "select" && selection.size > 0) {
      this.#replaceSelection(this.#moved(delta));
      return;
    }
    const { plot, snap, corner } = this.#state;
    if (!plot) return;
    const center = vec(plot.x + (plot.width >> 1), layer, plot.z + (plot.depth >> 1));
    const to = clampToPlot(cursor ? add(cursor, delta) : center, this.#room);
    // 贴面时跟着地面和已有物件起伏，画区域时留在第一个角的高度。
    const y = snap === "layer" ? layer : (corner?.y ?? standingOn(plan, to.x, to.z));
    if (y !== null) this.#set({ cursor: vec(to.x, y, to.z), face: UP });
  }

  startArea(corner: Vec3): void {
    this.endStroke();
    const { plot } = this.#state;
    if (!plot || !inPlot(this.#room, corner.x, corner.z)) return;
    this.#set({ corner, cursor: corner, face: UP, notice: null });
  }

  /** 按下：放置或擦除一件，并开始一笔。之后每一笔算一步撤销。 */
  beginStroke(): void {
    if (this.#stroke) this.endStroke();
    const preview = this.#pending();
    const { cursor, dirty } = this.#state;
    if (!preview || !cursor) return;
    const { kind, box } = preview;
    if (kind !== "place" && kind !== "erase") return;
    const at = kind === "place" ? box.min : cursor;
    const size = kind === "place" ? box.size : vec(1, 1, 1);
    const steps = this.apply() ? 1 : 0;
    this.#stroke = { at, size, cell: cursor, last: vec(0, 0, 0), steps, wasDirty: dirty };
  }
  /** 拖到 `cell`：沿路补上经过的位置。放不下的地方跳过，不打断这一笔。 */
  strokeTo(cell: Vec3): void {
    const stroke = this.#stroke;
    const { plot, tool, plan } = this.#state;
    if (!stroke || !plot) return;
    stroke.cell = cell;
    const index = (k: "x" | "y" | "z") => Math.floor((cell[k] - stroke.at[k]) / stroke.size[k]);
    const to = vec(index("x"), index("y"), index("z"));
    const delta = sub(to, stroke.last);
    const count = Math.max(Math.abs(delta.x), Math.abs(delta.y), Math.abs(delta.z));
    const from = stroke.last;
    stroke.last = to;
    for (let i = 1; i <= count; i++) {
      const step = (k: "x" | "y" | "z") =>
        stroke.at[k] + Math.round(from[k] + (delta[k] * i) / count) * stroke.size[k];
      const at = vec(step("x"), step("y"), step("z"));
      if (!inPlot(this.#room, at.x, at.z)) continue;
      if (tool === "erase") {
        const piece = plan.pieceAt(at);
        if (piece && this.visible(piece) && this.#quietly([piece.id], [])) stroke.steps++;
      } else {
        const { placeable } = this;
        const { rotation } = this.#state;
        if (placeable && this.#quietly([], [{ placeableId: placeable.id, at, rotation }])) {
          stroke.steps++;
        }
      }
    }
  }
  endStroke(): void {
    this.#finishStroke(true);
  }
  #finishStroke(reposition: boolean): void {
    const stroke = this.#stroke;
    this.#stroke = null;
    if (!stroke) return;
    const { plan, plot, tool } = this.#state;
    if (stroke.steps > 1) plan.squash(stroke.steps);
    if (reposition && stroke.steps > 0 && tool === "place") {
      const { cell } = stroke;
      this.#set({ cursor: plot && inPlot(this.#room, cell.x, cell.z) ? cell : null });
      this.#rest();
    }
  }

  select(ids: Iterable<number>, extend = false): void {
    this.endStroke();
    const { selection, plan } = this.#state;
    const next = new Set(extend ? selection : []);
    for (const id of ids) {
      if (!plan.pieces.has(id)) continue;
      if (extend && selection.has(id)) next.delete(id);
      else next.add(id);
    }
    this.#set({ selection: next, notice: null });
  }
  selectVisible(): void {
    this.endStroke();
    const pieces = [...this.#state.plan.pieces.values()].filter((p) => this.visible(p));
    this.#set({ tool: "select", selection: new Set(pieces.map((p) => p.id)) });
  }

  startMove(from: Vec3): void {
    this.endStroke();
    if (this.#state.selection.size > 0) this.#set({ grab: from, cursor: from, notice: null });
  }

  /** 执行当前预览。返回是否改动了计划。 */
  apply(): boolean {
    if (this.#stroke) this.#finishStroke(false);
    const preview = this.#pending();
    const { tool } = this.#state;
    if (!preview) return false;
    if (preview.kind === "pick") {
      const { plan } = this.#state;
      const hit = [...plan.pieces.values()].filter(
        (p) => this.visible(p) && overlaps(plan.boxOf(p), preview.box),
      );
      this.#set({ corner: null, selection: new Set(hit.map((p) => p.id)) });
      return false;
    }
    if (preview.kind === "move") {
      const { grab, cursor } = this.#state;
      this.#set({ grab: null });
      return (
        !!grab && !!cursor && !same(grab, cursor) && this.#replaceSelection(preview.drafts)
      );
    }
    if (preview.kind === "erase") {
      const { cursor, plan } = this.#state;
      const piece = cursor && plan.pieceAt(cursor);
      return !!piece && this.#commit([piece.id], []);
    }
    const done = this.#commit([], preview.drafts, preview.problems);
    if (tool === "area") this.#set({ corner: null });
    if (done) this.#rest();
    return done;
  }
  /** 刚放下的位置必然与自己重叠，等光标移开再预览。 */
  #rest(): void {
    this.#set({ preview: null });
  }
  /** 要执行的预览。没有移开就再放一次时，补上藏起来的那个，才说得出为什么放不下。 */
  #pending(): Preview | null {
    if (!this.#state.preview) this.#set({ preview: this.#buildPreview(this.#state) });
    return this.#state.preview;
  }

  cancel(): void {
    const { corner, grab, selection, notice } = this.#state;
    // 先放弃进行中的操作，再清空选择，最后回到俯瞰。
    if (this.#stroke) {
      const { steps, wasDirty } = this.#stroke;
      this.#stroke = null;
      if (steps > 0) {
        const { plan } = this.#state;
        if (steps > 1) plan.squash(steps);
        const change = plan.undo();
        plan.forgetRedo();
        if (change) this.#changed(change, wasDirty);
      }
    } else if (corner || grab) this.#set({ corner: null, grab: null });
    else if (this.#state.building) this.cancelBuilding();
    else if (selection.size > 0 || notice) this.#set({ selection: new Set(), notice: null });
    else this.leavePlot();
  }

  rotate(direction: 1 | -1 = 1): void {
    this.endStroke();
    const { tool, plan, rotation } = this.#state;
    if (tool === "place" || tool === "area") {
      const p = this.placeable;
      if (!p) return;
      const next = nextRotation(p, rotation, direction);
      if (next === rotation) this.#fail(`「${p.name}」只有一个朝向`);
      else this.#set({ rotation: next, notice: null });
      return;
    }
    const pieces = this.#selected();
    if (pieces.length === 0) return;
    if (pieces.length === 1) {
      const piece = pieces[0]!;
      const p = plan.catalog.placeables.get(piece.placeableId)!;
      const next = nextRotation(p, piece.rotation, direction);
      if (next === piece.rotation) this.#fail(`「${p.name}」只有一个朝向`);
      else this.#replaceSelection([{ ...piece, rotation: next }]);
      return;
    }
    const group = boundingBox(pieces.map((p) => plan.boxOf(p)))!;
    let drafts = pieces.map((piece) => ({ piece, box: relative(plan.boxOf(piece), group.min) }));
    let size = group.size;
    for (let i = 0; i < (direction === 1 ? 1 : 3); i++) {
      drafts = drafts.map(({ piece, box }) => ({ piece, box: rotateBoxInside(box, size) }));
      size = vec(size.z, size.y, size.x);
    }
    for (const { piece } of drafts) {
      const placeable = plan.catalog.placeables.get(piece.placeableId)!;
      const next = turn(piece.rotation, direction);
      if (!rotationAllowed(placeable, next) && !same(placeable.boundsByRotation[piece.rotation], placeable.boundsByRotation[next])) {
        this.#fail(`「${placeable.name}」不能转到该角度`);
        return;
      }
    }
    this.#replaceSelection(
      drafts.map(({ piece, box }) => {
        const placeable = plan.catalog.placeables.get(piece.placeableId)!;
        const next = turn(piece.rotation, direction);
        const keepOrientation =
          !rotationAllowed(placeable, next) &&
          same(placeable.boundsByRotation[piece.rotation], placeable.boundsByRotation[next]);
        return {
          ...piece,
          at: add(group.min, box.min),
          rotation: keepOrientation ? piece.rotation : next,
        };
      }),
    );
  }

  /** 从规划中删除选中物件。只改计划，不产生任何现场动作。 */
  removeSelected(): void {
    this.endStroke();
    const { selection } = this.#state;
    if (selection.size > 0) this.#commit(selection, []);
  }

  undo(): void {
    this.endStroke();
    if (this.#refuseHistory()) return;
    const { plan, dirty } = this.#state;
    const change = plan.undo();
    if (change) return this.#changed(change);
    const last = this.#before.pop();
    if (!last) return;
    this.#after.push({ plan, dirty });
    this.#swap(last.plan, last.dirty);
  }
  redo(): void {
    this.endStroke();
    if (this.#refuseHistory()) return;
    const { plan, dirty } = this.#state;
    const change = plan.redo();
    if (change) return this.#changed(change);
    const next = this.#after.pop();
    if (!next) return;
    this.#before.push({ plan, dirty });
    this.#swap(next.plan, next.dirty);
  }

  /**
   * 整栋落位不进撤销记录。落位时按撤销，本意多半是撤回刚才那一下挪动，真撤的话动的却是底下
   * 规划里的方块，所以这时不撤，并说明。
   */
  #refuseHistory(): boolean {
    if (!this.#state.building) return false;
    this.#fail("整栋落位时不能撤销或重做规划里的改动：落位本身不在撤销记录里。先确认或取消落位");
    return true;
  }

  /** 换成另一份计划。原计划可用撤销找回。 */
  replace(plan: Plan): void {
    this.endStroke();
    this.#before.push({ plan: this.#state.plan, dirty: this.#state.dirty });
    this.#after = [];
    this.#state.plan.forgetRedo();
    this.#swap(plan, false);
  }
  /** 导入失败会抛出 BlueprintError，当前计划不变。 */
  importBlueprint(source: string): void {
    const { catalog, limits } = this.#state.plan;
    const plan = Plan.fromBlueprint(parseBlueprint(source), catalog, limits);
    this.replace(plan);
    this.notify("info", `已导入 ${plan.pieces.size.toLocaleString("en")} 个物件`);
  }
  exportBlueprint(): string {
    return writeBlueprint(this.#state.plan.toBlueprint());
  }
  markExported(): void {
    this.#set({ dirty: false });
  }

  notify(tone: Notice["tone"], text: string): void {
    this.#set({ notice: { tone, text } });
  }
  dismissNotice(): void {
    this.#set({ notice: null });
  }

  #selected(): Piece[] {
    const { selection, plan } = this.#state;
    return [...selection].flatMap((id) => plan.pieces.get(id) ?? []);
  }
  #moved(delta: Vec3): Draft[] {
    return this.#selected().map((p) => ({ ...p, at: add(p.at, delta) }));
  }
  #replaceSelection(drafts: readonly Draft[]): boolean {
    return this.#commit(this.#state.selection, drafts);
  }

  #commit(
    remove: Iterable<number>,
    drafts: readonly Draft[],
    known: readonly Problem[] = [],
  ): boolean {
    if (known.length > 0) {
      this.#fail(known[0]!.message);
      return false;
    }
    const { problems, change } = this.#state.plan.commit(remove, drafts);
    if (problems.length > 0) this.#fail(problems[0]!.message);
    if (!change) return false;
    this.#after = [];
    this.#changed(change);
    return true;
  }
  #fail(reason: string): void {
    this.notify("error", reason);
  }
  /** 拖动途中的一步：能放就放，不能放就算了，不提示。 */
  #quietly(remove: readonly number[], drafts: readonly Draft[]): boolean {
    const { plan } = this.#state;
    const { change } = plan.commit(remove, drafts);
    if (!change) return false;
    this.#after = [];
    this.#changed(change);
    return true;
  }

  #travel(plot: Plot | null): void {
    const { plot: from, plan } = this.#state;
    if (from === plot || (from && plot && from.x === plot.x && from.z === plot.z)) return;
    this.endStroke();
    this.#set({
      plot,
      cursor: null,
      face: UP,
      corner: null,
      grab: null,
      notice: null,
      // 挪到旁边的地块时工作层不变，从俯瞰进来时从地面开始。
      ...(plot && !from && { layer: groundLevel(plan, plot) }),
      // 俯瞰时总是看到完整的岛。
      ...(!plot && { snap: "surface", view: "all", selection: new Set() }),
    });
  }

  /** 放进快捷栏：已经在里面就不动，否则占空位，没有空位时换掉最久没用的。 */
  #shelve(placeableId: string): readonly (string | null)[] {
    const { slots } = this.#state;
    const seen = this.#used.indexOf(placeableId);
    if (seen >= 0) this.#used.splice(seen, 1);
    this.#used.push(placeableId);
    if (slots.includes(placeableId)) return slots;
    const age = (id: string | null) => (id === null ? -2 : this.#used.indexOf(id));
    let oldest = 0;
    slots.forEach((id, i) => {
      if (age(id) < age(slots[oldest]!)) oldest = i;
    });
    return slots.map((id, i) => (i === oldest ? placeableId : id));
  }

  #changed(change: Change, dirty = true): void {
    const { plan, selection, revision } = this.#state;
    this.#set({
      revision: revision + 1,
      dirty,
      selection: new Set([...selection].filter((id) => plan.pieces.has(id))),
      notice: null,
    });
    for (const listener of this.#planListeners) listener(change);
  }
  #swap(plan: Plan, dirty: boolean): void {
    this.#stroke = null;
    this.#set({
      plan,
      dirty,
      revision: this.#state.revision + 1,
      site: this.#site && new SiteIndex(this.#site, plan.bounds),
      plot: wholePlot(plan.bounds),
      layer: plan.bounds.min.y,
      snap: "surface",
      view: "all",
      selection: new Set(),
      cursor: null,
      face: UP,
      corner: null,
      grab: null,
      notice: null,
      building: null,
    });
    for (const listener of this.#planListeners) listener(null);
  }

  #set(patch: Partial<SessionState>): void {
    const before = this.#state;
    let next = { ...before, ...patch };
    // 搬动结束或取消后，停在规划范围外的光标必须收口，避免违背“非搬动时光标在范围内”。
    if (next.cursor && !next.grab && !inPlot(roomOf(next.plan), next.cursor.x, next.cursor.z)) {
      next = { ...next, cursor: null };
    }
    if (PREVIEW_INPUTS.some((k) => next[k] !== before[k])) {
      this.#state = next;
      next = { ...next, preview: this.#buildPreview(next) };
    }
    this.#state = next;
    for (const listener of this.#listeners) listener();
  }

  /** 贴着地面框选时，把这一片上所有看得见的物件从低到高都框进来。 */
  #pickBox({ plan, snap }: SessionState, corner: Vec3, cursor: Vec3): Box {
    const flat = boxBetween(corner, cursor);
    if (snap === "layer") return flat;
    const { min, size } = plan.bounds;
    const column: Box = {
      min: vec(flat.min.x, min.y, flat.min.z),
      size: vec(flat.size.x, size.y, flat.size.z),
    };
    let [low, high] = [flat.min.y, flat.min.y + flat.size.y];
    for (const piece of plan.pieces.values()) {
      const box = plan.boxOf(piece);
      if (!this.visible(piece) || !overlaps(box, column)) continue;
      low = Math.min(low, box.min.y);
      high = Math.max(high, box.min.y + box.size.y);
    }
    return {
      min: vec(flat.min.x, low, flat.min.z),
      size: vec(flat.size.x, high - low, flat.size.z),
    };
  }

  #buildPreview(s: SessionState): Preview | null {
    const { plan, plot, tool, cursor, face, corner, grab, rotation } = s;
    // 整栋落位时左键拖的是那栋建筑，不预览别的。
    if (!cursor || !plot || s.building) return null;
    if (tool === "erase") {
      const piece = plan.pieceAt(cursor);
      if (!piece) return null;
      return { kind: "erase", box: plan.boxOf(piece), drafts: [], problems: [] };
    }
    if (tool === "select") {
      if (corner) {
        return { kind: "pick", box: this.#pickBox(s, corner, cursor), drafts: [], problems: [] };
      }
      if (!grab || s.selection.size === 0) return null;
      const drafts = this.#moved(sub(cursor, grab));
      return {
        kind: "move",
        box: boundingBox(drafts.map((d) => plan.boxOf(d)))!,
        drafts,
        problems: plan.check(drafts, s.selection),
      };
    }
    const placeable = this.placeable;
    if (!placeable) return null;
    const problem = (code: Problem["code"], message: string): Problem[] => [
      { code, message, cells: [] },
    ];
    if (tool === "place" || !corner) {
      const at = seat(cursor, face, placeable.boundsByRotation[rotation]);
      const draft = { placeableId: placeable.id, at, rotation };
      const box = plan.boxOf(draft);
      return { kind: "place", box, drafts: [draft], problems: plan.check([draft]) };
    }
    const flat = boxBetween(corner, cursor);
    const height = placeable.boundsByRotation[rotation].y * s.repeat;
    const box = { min: flat.min, size: { ...flat.size, y: height } };
    const all = tile(placeable, box, rotation, plan.limits.cells);
    // 坡地上铺一片时，埋在地里的位置自动跳过。
    const { min } = plan.bounds;
    const drafts = all?.filter((d) => {
      const { min: at, size } = plan.boxOf(d);
      return plan.terrain.overlap({ min: sub(at, min), size }, 1).length === 0;
    });
    if (!drafts || !all) {
      return { kind: "area", box, drafts: [], problems: problem("too_many", "区域太大") };
    }
    if (drafts.length === 0) {
      const message =
        all.length > 0
          ? "这一片都在地里，放不下"
          : `区域太小，放不下一个「${placeable.name}」`;
      return { kind: "area", box, drafts, problems: problem("out_of_bounds", message) };
    }
    return { kind: "area", box, drafts, problems: plan.check(drafts) };
  }
}

/** 在一块量过的地上新建的空规划。地形写明了原点时，以它为定位点。 */
export function planOn(catalog: Catalog, { size, terrain }: Field, limits = DEFAULT_LIMITS): Plan {
  const bounds = { min: vec(0, 0, 0), size };
  return new Plan(catalog, bounds, [], terrain.origin ?? undefined, limits, terrain);
}

/**
 * 量过的场地里占地检查通过的第一处，从最北一排的最东头找起。场地太大时只找前面一部分。
 * 只在宿主没有让施工规划选位置时用；它通过的地方规划未必能搭。
 */
function firstFit(building: Building, frame: LandFrame): { east: number; south: number } | null {
  let tries = 4096;
  for (const site of frame.ground.sites) {
    for (let z = site.originZ; z < site.originZ + site.depth; z++) {
      for (let x = site.originX; x < site.originX + site.width; x++) {
        if (tries-- <= 0) return null;
        const [east, south] = [site.anchorEast - x - (building.width - 1), site.anchorSouth + z];
        if (checkPlacement(building, frame.ground, east, south).issues.length === 0) return { east, south };
      }
    }
  }
  return null;
}

/** 整个规划范围。放置、光标都以它为界，不再限在镜头附近那一块里。 */
const roomOf = ({ bounds: { min, size } }: Plan): Plot => ({ x: min.x, z: min.z, width: size.x, depth: size.z });
const clampToPlot = (cell: Vec3, plot: Plot): Vec3 =>
  vec(
    Math.min(plot.x + plot.width - 1, Math.max(plot.x, cell.x)),
    cell.y,
    Math.min(plot.z + plot.depth - 1, Math.max(plot.z, cell.z)),
  );
const relative = (box: Box, origin: Vec3): Box => ({ min: sub(box.min, origin), size: box.size });
export const inBounds = (plan: Plan, cell: Vec3): boolean =>
  contains(plan.bounds, { min: cell, size: vec(1, 1, 1) });
