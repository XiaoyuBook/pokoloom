import { parseBlueprint, writeBlueprint } from "./blueprint";
import { type Catalog, type Placeable, nextRotation, rotationAllowed } from "./catalog";
import {
  type Box,
  type Rotation,
  type Vec3,
  add,
  boundingBox,
  boxBetween,
  contains,
  overlaps,
  rotateBoxInside,
  sub,
  same,
  turn,
  vec,
} from "./geometry";
import { type Change, type Draft, type Piece, Plan, type Problem, tile } from "./plan";
import { SiteIndex, type SiteObservation } from "./site";

export type Tool = "select" | "place" | "area";
/** all：全部；below：当前层及以下；only：只看当前层。 */
export type LayerView = "all" | "below" | "only";

/** 即将发生的修改。画面显示它，提交时用的也是它。 */
export interface Preview {
  readonly kind: "place" | "area" | "move" | "pick";
  readonly box: Box;
  readonly drafts: readonly Draft[];
  readonly problems: readonly Problem[];
}
export interface Notice {
  readonly tone: "info" | "error";
  readonly text: string;
}

export interface SessionState {
  readonly plan: Plan;
  /** 计划每次变化都会递增。 */
  readonly revision: number;
  readonly site: SiteIndex | null;
  readonly tool: Tool;
  readonly placeableId: string | null;
  readonly rotation: Rotation;
  /** 当前工作层，绝对高度坐标。 */
  readonly layer: number;
  readonly view: LayerView;
  readonly repeat: number;
  readonly selection: ReadonlySet<number>;
  readonly cursor: Vec3 | null;
  /** 区域的第一个角。 */
  readonly corner: Vec3 | null;
  /** 拖动选中物件时的起点。 */
  readonly grab: Vec3 | null;
  readonly preview: Preview | null;
  readonly notice: Notice | null;
  /** 有未保存的修改。 */
  readonly dirty: boolean;
}

/** 渲染层据此做增量更新；change 为 null 表示整份计划已替换。 */
export type PlanListener = (change: Change | null) => void;

const PREVIEW_INPUTS = [
  "plan",
  "revision",
  "tool",
  "placeableId",
  "rotation",
  "repeat",
  "selection",
  "cursor",
  "corner",
  "grab",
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

  constructor(plan: Plan) {
    this.#state = {
      plan,
      revision: 0,
      site: null,
      tool: "place",
      placeableId: plan.catalog.placeables.keys().next().value ?? null,
      rotation: 0,
      layer: plan.bounds.min.y,
      view: "all",
      repeat: 1,
      selection: new Set(),
      cursor: null,
      corner: null,
      grab: null,
      preview: null,
      notice: null,
      dirty: false,
    };
  }

  static empty(catalog: Catalog, size: Vec3): EditorSession {
    return new EditorSession(new Plan(catalog, { min: vec(0, 0, 0), size }));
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

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };
  onPlanChange(listener: PlanListener): () => void {
    this.#planListeners.add(listener);
    return () => this.#planListeners.delete(listener);
  }

  setTool(tool: Tool): void {
    this.#set({
      tool,
      corner: null,
      grab: null,
      ...(tool !== "select" && { selection: new Set() }),
    });
  }

  choose(placeableId: string): void {
    const p = this.#state.plan.catalog.placeables.get(placeableId);
    if (!p) return;
    const { tool, rotation } = this.#state;
    const usable = p.allowedRotations === null || p.allowedRotations.includes(rotation);
    this.#set({
      placeableId,
      rotation: usable ? rotation : (p.allowedRotations?.[0] ?? 0),
      tool: tool === "select" ? "place" : tool,
      selection: new Set(),
      corner: null,
      grab: null,
      notice: null,
    });
  }

  setLayer(layer: number): void {
    const { min, size } = this.#state.plan.bounds;
    const next = Math.min(min.y + size.y - 1, Math.max(min.y, layer));
    const { cursor } = this.#state;
    this.#set({
      layer: next,
      corner: null,
      grab: null,
      cursor: cursor && { ...cursor, y: next },
    });
  }
  setView(view: LayerView): void {
    this.#set({ view });
  }
  setRepeat(repeat: number): void {
    const max = this.#state.plan.bounds.size.y;
    this.#set({ repeat: Math.min(max, Math.max(1, Math.round(repeat) || 1)) });
  }
  setSite(site: SiteObservation | null): void {
    this.#site = site;
    this.#set({ site: site && new SiteIndex(site, this.#state.plan.bounds) });
  }

  visible(piece: Piece): boolean {
    const { view, layer, plan } = this.#state;
    if (view === "all") return true;
    if (piece.at.y > layer) return false;
    return view === "below" || piece.at.y + plan.boxOf(piece).size.y > layer;
  }

  /** 指针或键盘光标所在的格。 */
  hover(cell: Vec3 | null): void {
    const { cursor } = this.#state;
    if (cursor === cell || (cursor && cell && sameCell(cursor, cell))) return;
    this.#set({ cursor: cell });
  }

  /** 方向键：有选中物件时移动物件，否则移动光标。 */
  nudge(delta: Vec3): void {
    const { selection, cursor, plan, layer } = this.#state;
    if (this.#state.tool === "select" && selection.size > 0) {
      this.#replaceSelection(this.#moved(delta));
      return;
    }
    const { min, size } = plan.bounds;
    const from = cursor ?? vec(min.x, layer, min.z);
    const to = cursor ? add(from, delta) : from;
    this.#set({
      cursor: vec(
        Math.min(min.x + size.x - 1, Math.max(min.x, to.x)),
        layer,
        Math.min(min.z + size.z - 1, Math.max(min.z, to.z)),
      ),
    });
  }

  startArea(corner: Vec3): void {
    this.#set({ corner, cursor: corner, notice: null });
  }

  select(ids: Iterable<number>, extend = false): void {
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
    const pieces = [...this.#state.plan.pieces.values()].filter((p) => this.visible(p));
    this.#set({ tool: "select", selection: new Set(pieces.map((p) => p.id)) });
  }

  startMove(from: Vec3): void {
    if (this.#state.selection.size > 0) this.#set({ grab: from, cursor: from, notice: null });
  }

  /** 执行当前预览。返回是否改动了计划。 */
  apply(): boolean {
    const { preview, tool } = this.#state;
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
        !!grab && !!cursor && !sameCell(grab, cursor) && this.#replaceSelection(preview.drafts)
      );
    }
    const done = this.#commit([], preview.drafts, preview.problems);
    if (tool === "area") this.#set({ corner: null });
    // 刚放下的位置必然与自己重叠，等光标移开再预览。
    if (done) this.#set({ preview: null });
    return done;
  }

  cancel(): void {
    const { corner, grab } = this.#state;
    // 先退出进行中的操作，再清空选择。
    if (corner || grab) this.#set({ corner: null, grab: null });
    else this.#set({ selection: new Set(), notice: null });
  }

  rotate(direction: 1 | -1 = 1): void {
    const { tool, plan, rotation } = this.#state;
    if (tool !== "select") {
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
    const { selection } = this.#state;
    if (selection.size > 0) this.#commit(selection, []);
  }

  undo(): void {
    const { plan, dirty } = this.#state;
    const change = plan.undo();
    if (change) return this.#changed(change);
    const last = this.#before.pop();
    if (!last) return;
    this.#after.push({ plan, dirty });
    this.#swap(last.plan, last.dirty);
  }
  redo(): void {
    const { plan, dirty } = this.#state;
    const change = plan.redo();
    if (change) return this.#changed(change);
    const next = this.#after.pop();
    if (!next) return;
    this.#before.push({ plan, dirty });
    this.#swap(next.plan, next.dirty);
  }

  /** 换成另一份计划。原计划可用撤销找回。 */
  replace(plan: Plan): void {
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

  #changed(change: Change): void {
    const { plan, selection, revision } = this.#state;
    this.#set({
      revision: revision + 1,
      dirty: true,
      selection: new Set([...selection].filter((id) => plan.pieces.has(id))),
      notice: null,
    });
    for (const listener of this.#planListeners) listener(change);
  }
  #swap(plan: Plan, dirty: boolean): void {
    this.#set({
      plan,
      dirty,
      revision: this.#state.revision + 1,
      site: this.#site && new SiteIndex(this.#site, plan.bounds),
      layer: plan.bounds.min.y,
      selection: new Set(),
      cursor: null,
      corner: null,
      grab: null,
      notice: null,
    });
    for (const listener of this.#planListeners) listener(null);
  }

  #set(patch: Partial<SessionState>): void {
    const before = this.#state;
    let next = { ...before, ...patch };
    if (PREVIEW_INPUTS.some((k) => next[k] !== before[k])) {
      this.#state = next;
      next = { ...next, preview: this.#buildPreview(next) };
    }
    this.#state = next;
    for (const listener of this.#listeners) listener();
  }

  #buildPreview(s: SessionState): Preview | null {
    const { plan, tool, cursor, corner, grab, rotation } = s;
    if (!cursor) return null;
    if (tool === "select") {
      if (corner) {
        return { kind: "pick", box: boxBetween(corner, cursor), drafts: [], problems: [] };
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
    if (tool === "place" || !corner) {
      const draft = { placeableId: placeable.id, at: cursor, rotation };
      return {
        kind: "place",
        box: plan.boxOf(draft),
        drafts: [draft],
        problems: plan.check([draft]),
      };
    }
    const flat = boxBetween(corner, cursor);
    const height = placeable.boundsByRotation[rotation].y * s.repeat;
    const box = { min: flat.min, size: { ...flat.size, y: height } };
    const drafts = tile(placeable, box, rotation, plan.limits.cells);
    const problem = (code: Problem["code"], message: string): Problem[] => [
      { code, message, cells: [] },
    ];
    if (!drafts) {
      return { kind: "area", box, drafts: [], problems: problem("too_many", "区域太大") };
    }
    if (drafts.length === 0) {
      const message = `区域太小，放不下一个「${placeable.name}」`;
      return { kind: "area", box, drafts, problems: problem("out_of_bounds", message) };
    }
    return { kind: "area", box, drafts, problems: plan.check(drafts) };
  }
}

const sameCell = (a: Vec3, b: Vec3) => a.x === b.x && a.y === b.y && a.z === b.z;
const relative = (box: Box, origin: Vec3): Box => ({ min: sub(box.min, origin), size: box.size });
export const inBounds = (plan: Plan, cell: Vec3): boolean =>
  contains(plan.bounds, { min: cell, size: vec(1, 1, 1) });
