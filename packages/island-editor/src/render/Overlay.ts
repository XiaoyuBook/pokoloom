import {
  BoxGeometry,
  BufferGeometry,
  Color,
  DoubleSide,
  Float32BufferAttribute,
  Group,
  Matrix4,
  Mesh,
  MeshBasicMaterial,
} from "three";
import { type Box, type Draft, type SessionState, isUnit, supportBelow, vec } from "../core";
import { Batch } from "./Batch";
import type { Looks } from "./Looks";
import { MARK, type MarkerOptions, frameMaterial, markerMaterial } from "./materials";
import { boxMatrix, pieceMatrix } from "./orientation";
import { worn } from "./Pieces";
import type { Ghost } from "./world/propMaterial";

/** 预览逐件画出来的上限，超过后只画整体范围。 */
const MOST_GHOSTS = 1500;
const ONE = vec(1, 1, 1);

/** 还没有发生的事：准备放在哪里、放不下的格子、要擦掉的物件。 */
export class Overlay {
  readonly group = new Group();
  /** 物件外框，由 `Pieces` 使用。 */
  readonly frames: Batch;
  readonly #looks: Looks;
  readonly #ghost: Ghost;
  readonly #edges = new BoxGeometry(1, 1, 1).translate(0.5, 0.5, 0.5);
  readonly #owned: { dispose(): void }[] = [this.#edges];
  readonly #allowed: Batch;
  readonly #refused: Batch;
  readonly #hinted: Batch;
  /** 整栋落位的那栋建筑，用计划的颜色铺得实一些，远看也认得出轮廓。 */
  readonly #mass: Batch;
  /** 按层放置时从预览垂到地面的光柱，看得出悬在哪里、有多高。 */
  readonly #beam: Batch;
  readonly #arrow: Mesh<BufferGeometry, MeshBasicMaterial>;
  /** 每种外观一批。 */
  readonly #ghosts = new Map<string, Batch>();

  constructor(looks: Looks, ghost: Ghost) {
    this.#looks = looks;
    this.#ghost = ghost;
    this.frames = this.#boxes([this.#keep(frameMaterial())], 3);
    this.#allowed = this.#marker({ color: MARK.ok, fill: 0.12 }, 6);
    this.#refused = this.#marker({ color: MARK.danger, fill: 0.26, hatch: true }, 7);
    this.#hinted = this.#marker({ color: MARK.ok, fill: 0.16 }, 5);
    this.#mass = this.#marker({ color: MARK.plan, fill: 0.55 }, 5);
    this.#beam = this.#marker({ color: MARK.ok, fill: 0.2 }, 4);
    this.#arrow = new Mesh(
      this.#keep(new BufferGeometry()),
      this.#keep(new MeshBasicMaterial({ side: DoubleSide, transparent: true, opacity: 0.95 })),
    );
    // 朝 +z 的箭头，放在物件正面前方。
    this.#arrow.geometry.setAttribute(
      "position",
      new Float32BufferAttribute([-0.34, 0.05, 0.14, 0, 0.05, 0.62, 0.34, 0.05, 0.14], 3),
    );
    this.#arrow.renderOrder = 8;
    this.#arrow.visible = false;
    this.group.add(this.#arrow);
  }

  update(state: SessionState): void {
    const { preview, plan, cursor, tool, corner, selection, placeableId, snap } = state;
    const origin = plan.bounds.min;
    for (const batch of [this.#allowed, this.#refused, this.#hinted, this.#beam, this.#mass]) batch.clear();
    this.#arrow.visible = false;
    const mark = (batch: Batch, boxes: readonly Box[]) =>
      boxes.forEach((box, i) => batch.add(i, boxMatrix(box, origin, SCRATCH), WHITE));

    if (state.building) {
      // 整栋落位：整栋的轮廓、出发格，出问题的各列用红色斜线标出。
      const { boxes, blocked, start, whole } = state.building.shape;
      this.#clearGhosts();
      mark(whole ? this.#refused : this.#mass, boxes);
      if (!whole) mark(this.#refused, blocked);
      return mark(this.#allowed, [start]);
    }
    if (!preview) {
      this.#clearGhosts();
      const piece = tool === "select" && cursor ? plan.pieceAt(cursor) : null;
      if (piece && !selection.has(piece.id)) mark(this.#hinted, [plan.boxOf(piece)]);
      return;
    }
    if (preview.kind === "pick") {
      this.#clearGhosts();
      return mark(this.#hinted, [preview.box]);
    }
    if (preview.kind === "erase") {
      this.#clearGhosts();
      return mark(this.#refused, [preview.box]);
    }
    const { drafts, problems } = preview;
    const cells = problems.flatMap((p) => p.cells);
    const blocked = problems.length > 0;
    this.#ghost.blocked.value = blocked ? 1 : 0;
    // 说得出是哪几格不行时只标那几格，否则标整个范围。
    mark(blocked && cells.length === 0 ? this.#refused : this.#allowed, [preview.box]);
    if (cells.length > 0) mark(this.#refused, cells.map((min) => ({ min, size: ONE })));
    this.#showGhosts(drafts.length > MOST_GHOSTS ? [] : drafts, plan);
    if (snap === "layer") {
      const { min, size } = preview.box;
      const y = supportBelow(plan, preview.box);
      if (y < min.y) {
        mark(this.#beam, [{ min: vec(min.x, y, min.z), size: vec(size.x, min.y - y, size.z) }]);
      }
    }

    const placeable = plan.catalog.placeables.get(drafts[0]?.placeableId ?? placeableId ?? "");
    if (drafts.length === 1 && !corner && placeable && !isUnit(placeable)) {
      const draft = drafts[0]!;
      pieceMatrix(plan.boxOf(draft), draft.rotation, origin, this.#arrow.matrix);
      this.#arrow.matrix.multiply(SCRATCH.makeTranslation(0, 0, placeable.size.z / 2));
      this.#arrow.matrixAutoUpdate = false;
      this.#arrow.material.color.set(blocked ? MARK.danger : MARK.ok);
      this.#arrow.visible = true;
    }
  }

  /** 换素材包之前调用，不再引用原来的外观。 */
  clear(): void {
    this.#disposeGhosts();
  }
  dispose(): void {
    this.#disposeGhosts();
    const { frames } = this;
    for (const batch of [frames, this.#allowed, this.#refused, this.#hinted, this.#beam, this.#mass]) batch.dispose();
    for (const o of this.#owned) o.dispose();
  }

  #showGhosts(drafts: readonly Draft[], plan: SessionState["plan"]): void {
    const lookOf = (d: Draft) => this.#looks.of(plan.catalog.placeables.get(d.placeableId)!);
    const groups = Map.groupBy(drafts, (d) => lookOf(d).key);
    for (const [key, batch] of this.#ghosts) {
      if (groups.has(key)) batch.clear();
      else {
        batch.dispose();
        this.#ghosts.delete(key);
      }
    }
    for (const [key, group] of groups) {
      let batch = this.#ghosts.get(key);
      if (!batch) {
        batch = new Batch(this.group, lookOf(group[0]!).ghost, (m) => {
          m.renderOrder = 4;
        });
        this.#ghosts.set(key, batch);
      }
      group.forEach((draft, i) => {
        const matrix = pieceMatrix(plan.boxOf(draft), draft.rotation, plan.bounds.min, SCRATCH);
        const look = lookOf(draft);
        const { color, skin } = worn(draft, look);
        batch.add(i, matrix, color, { born: 0, skin, accent: look.accent });
      });
    }
  }
  #clearGhosts(): void {
    for (const batch of this.#ghosts.values()) batch.clear();
  }
  #disposeGhosts(): void {
    for (const batch of this.#ghosts.values()) batch.dispose();
    this.#ghosts.clear();
  }

  #marker(options: MarkerOptions, order: number): Batch {
    const materials = [false, true].map((behind) => this.#keep(markerMaterial({ ...options, behind })));
    return this.#boxes(materials, order);
  }
  #boxes(materials: readonly (ReturnType<typeof markerMaterial>)[], order: number): Batch {
    return new Batch(
      this.group,
      materials.map((material) => ({ geometry: this.#edges, material })),
      (m) => {
        m.renderOrder = order;
      },
    );
  }
  #keep<T extends { dispose(): void }>(o: T): T {
    this.#owned.push(o);
    return o;
  }
}

const SCRATCH = new Matrix4();
const WHITE = new Color(1, 1, 1);
