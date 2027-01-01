import type { Vector3 } from "three";
import { type Aim, type EditorSession, type Vec3, vec } from "../core";
import type { CameraRig } from "./CameraRig";

type Axis = "x" | "y" | "z";

/** 从画面上的位置看出去。坐标相对画布左上角，单位为像素。 */
export interface Sight {
  aim(x: number, y: number, ignore?: ReadonlySet<number>): Aim | null;
  /** 视线与垂直于 `axis` 的平面相交的那一格。`level` 是平面的坐标，`fixed` 是结果在该轴上的格。 */
  onPlane(x: number, y: number, axis: Axis, level: number, fixed: number): Vec3 | null;
  /** 光标贴着的格与面，按当前工具和放置方式决定。 */
  spot(x: number, y: number): { readonly cell: Vec3; readonly face: Vec3 } | null;
  /** 缩放时在画面上保持不动的点。 */
  anchor(x: number, y: number): Vector3;
}
interface Stagehand {
  /** 指针移动或离开（null）。 */
  hover(at: { x: number; y: number } | null): void;
  /** 滚轮或双指缩放之后。`anchor` 是缩放的中心。 */
  zoomed(factor: number, anchor: Vector3): void;
  /** 俯瞰时点了一下。 */
  visit(x: number, y: number): void;
  /** 镜头速度的倍数，1 是标准。转动、滚轮缩放和升降都按它算；拖着平移跟手，不受影响。 */
  pace(): number;
  /** 按住右键时是不是在飞：是的话拖动改成站在原地转头。 */
  flying(): boolean;
  /** 松开了、或被打断了。 */
  released(): void;
  invalidate(): void;
}

type Press =
  | { readonly kind: "look"; readonly tap: (() => void) | null }
  /** `lift`：按着 Shift，上下拖动改高度。 */
  | { readonly kind: "pan"; readonly lift: boolean }
  /** 按住拖动，一路放置或擦除。 */
  | { readonly kind: "stroke"; readonly axis: Axis; readonly level: number; readonly fixed: number }
  | { readonly kind: "area"; readonly level: number }
  | { readonly kind: "piece"; readonly from: Vec3 }
  /** 拖着整栋落位的建筑。`dx`、`dz` 是按下的那一格离占地最小角多远。 */
  | { readonly kind: "building"; readonly level: number; readonly dx: number; readonly dz: number };
interface Held {
  readonly id: number;
  readonly startX: number;
  readonly startY: number;
  x: number;
  y: number;
  dragged: boolean;
  /** 已经开始搬动物件。中途取消以后，这次按着不再重新开始。 */
  moving: boolean;
  readonly press: Press;
}

const DRAG_PX = 5;
/** 每个像素转过的弧度。 */
const TURN = 0.0052;

/**
 * 指针操作。左键按工具做事，右键转动（按住时再按移动键就飞），中键平移（加 Shift 升降），滚轮缩放；
 * 触屏单指转动、点一下放置，双指平移和缩放。
 */
export class Gestures {
  readonly #canvas: HTMLCanvasElement;
  readonly #session: EditorSession;
  readonly #rig: CameraRig;
  readonly #sight: Sight;
  readonly #stage: Stagehand;
  readonly #cleanup: (() => void)[] = [];
  readonly #touches = new Map<number, { x: number; y: number }>();
  #held: Held | null = null;
  #rightHeld = false;

  constructor(
    canvas: HTMLCanvasElement,
    session: EditorSession,
    rig: CameraRig,
    sight: Sight,
    stage: Stagehand,
  ) {
    this.#canvas = canvas;
    this.#session = session;
    this.#rig = rig;
    this.#sight = sight;
    this.#stage = stage;
    const on = <K extends keyof HTMLElementEventMap>(
      type: K,
      handler: (e: HTMLElementEventMap[K]) => void,
    ) => {
      canvas.addEventListener(type, handler, { passive: false });
      this.#cleanup.push(() => canvas.removeEventListener(type, handler));
    };
    on("pointerdown", this.#onDown);
    on("pointermove", this.#onMove);
    on("pointerup", this.#onUp);
    on("pointercancel", this.#onCancel);
    on("lostpointercapture", this.#onCancel);
    on("pointerleave", () => {
      if (!this.#held) stage.hover(null);
    });
    on("wheel", this.#onWheel);
    on("contextmenu", (e) => e.preventDefault());
  }

  get #turn(): number {
    return TURN * this.#stage.pace();
  }
  /** 正按着鼠标右键（不算触屏）。 */
  get rightHeld(): boolean {
    return this.#rightHeld;
  }
  /** 正在按住拖动。 */
  get busy(): boolean {
    return this.#held !== null || this.#touches.size > 1;
  }
  /** 正在拖的到此为止，和系统收走指针时一样。按着的键还没松开，之后怎么动都不理会。 */
  cancel(): void {
    const held = this.#held;
    this.#touches.clear();
    if (!held) return;
    this.#abort();
    if (this.#canvas.hasPointerCapture(held.id)) this.#canvas.releasePointerCapture(held.id);
  }
  dispose(): void {
    for (const undo of this.#cleanup) undo();
  }

  #at(e: MouseEvent): { x: number; y: number } {
    const r = this.#canvas.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  }

  readonly #onDown = (e: PointerEvent): void => {
    const at = this.#at(e);
    // 中键默认会触发浏览器的自动滚动。
    if (e.button === 1) e.preventDefault();
    if (e.pointerType === "touch") this.#touches.set(e.pointerId, at);
    if (this.#held) {
      // 第二根手指按下：放弃编辑，改为控制视角。
      if (e.pointerType === "touch") this.#abort();
      return;
    }
    if (this.#touches.size > 1) return;
    const press = this.#begin(e, at);
    this.#rightHeld = e.button === 2 && e.pointerType === "mouse";
    this.#held = {
      id: e.pointerId,
      startX: at.x,
      startY: at.y,
      ...at,
      dragged: false,
      moving: false,
      press,
    };
    this.#canvas.setPointerCapture(e.pointerId);
    this.#canvas.dataset.press = press.kind;
  };

  #begin(e: PointerEvent, { x, y }: { x: number; y: number }): Press {
    const session = this.#session;
    const { plot, tool } = session.state;
    if (e.button === 1) return { kind: "pan", lift: e.shiftKey && plot !== null };
    if (e.button !== 0 || e.altKey) return { kind: "look", tap: null };
    if (!plot) return { kind: "look", tap: () => this.#stage.visit(x, y) };

    const placing = session.state.building;
    if (placing) {
      // 整栋落位时左键只管那栋建筑：按在它身上拖着走，点别处就挪到那里。拖空地仍是转动镜头。
      const { min, size } = placing.shape.footprint;
      const onGround = () => this.#sight.onPlane(x, y, "y", min.y, min.y);
      const cell = onGround();
      const [dx, dz] = cell ? [cell.x - min.x, cell.z - min.z] : [-1, -1];
      if (e.pointerType !== "touch" && dx >= 0 && dx < size.x && dz >= 0 && dz < size.z) {
        return { kind: "building", level: min.y, dx, dz };
      }
      const tap = () => {
        const at = onGround();
        if (at) session.dragBuilding(at.x - (size.x >> 1), at.z - (size.z >> 1));
      };
      return { kind: "look", tap };
    }

    if (tool === "place" || tool === "erase") {
      const spot = this.#sight.spot(x, y);
      if (e.pointerType === "touch" || !spot) {
        const tap = () => {
          const at = this.#sight.spot(x, y);
          if (!at) return;
          session.hover(at.cell, at.face);
          session.apply();
        };
        return { kind: "look", tap };
      }
      session.hover(spot.cell, spot.face);
      session.beginStroke();
      const axis: Axis = spot.face.x ? "x" : spot.face.z ? "z" : "y";
      const outward = spot.face[axis] > 0;
      const fixed = spot.cell[axis];
      // 放置时沿着靠着的那个面拖，擦除时沿着被指的那个面拖。
      const level = fixed + (outward === (tool === "erase") ? 1 : 0);
      return { kind: "stroke", axis, level, fixed };
    }

    const hit = this.#sight.aim(x, y);
    if (tool === "area" || (e.shiftKey && !hit?.piece)) {
      const spot = this.#sight.spot(x, y);
      if (!spot) return { kind: "look", tap: null };
      session.startArea(spot.cell);
      return session.state.corner
        ? { kind: "area", level: spot.cell.y }
        : { kind: "look", tap: null };
    }
    if (!hit?.piece) return { kind: "look", tap: () => session.select([]) };
    const { piece, solid } = hit;
    if (e.shiftKey) session.select([piece.id], true);
    else if (!session.state.selection.has(piece.id)) session.select([piece.id]);
    return { kind: "piece", from: vec(solid.x, piece.at.y, solid.z) };
  }

  readonly #onMove = (e: PointerEvent): void => {
    const at = this.#at(e);
    if (this.#touches.has(e.pointerId)) {
      const before = this.#spread();
      this.#touches.set(e.pointerId, at);
      const after = this.#spread();
      if (before && after) {
        this.#rig.pan(after.x - before.x, after.y - before.y);
        this.#zoom(before.span / Math.max(1, after.span), after.x, after.y);
        return;
      }
    }
    const held = this.#held;
    if (!held) {
      if (e.pointerType !== "touch") this.#stage.hover(at);
      return;
    }
    if (held.id !== e.pointerId) return;
    const [dx, dy] = [at.x - held.x, at.y - held.y];
    held.x = at.x;
    held.y = at.y;
    held.dragged ||= Math.hypot(at.x - held.startX, at.y - held.startY) > DRAG_PX;
    this.#drag(held, dx, dy);
    this.#stage.invalidate();
  };

  #drag(held: Held, dx: number, dy: number): void {
    const { press, x, y, dragged } = held;
    const session = this.#session;
    switch (press.kind) {
      case "look":
        if (this.#rightHeld && this.#stage.flying()) this.#rig.turnHead(-dx * this.#turn, -dy * this.#turn);
        else if (dragged) this.#rig.rotate(-dx * this.#turn, -dy * this.#turn);
        return;
      case "pan":
        if (press.lift) return this.#rig.lift(dy);
        return this.#rig.pan(dx, dy);
      case "stroke": {
        const cell = this.#sight.onPlane(x, y, press.axis, press.level, press.fixed);
        if (cell) session.strokeTo(cell);
        return;
      }
      case "area": {
        const cell = this.#sight.onPlane(x, y, "y", press.level, press.level);
        if (cell) session.hover(cell);
        return;
      }
      case "building": {
        if (!dragged) return;
        const cell = this.#sight.onPlane(x, y, "y", press.level, press.level);
        if (cell) session.dragBuilding(cell.x - press.dx, cell.z - press.dz);
        return;
      }
      case "piece": {
        if (!dragged) return;
        if (!held.moving) session.startMove(press.from);
        held.moving = true;
        const { grab, selection, snap } = session.state;
        if (!grab) return;
        const level = press.from.y;
        const cell =
          snap === "layer"
            ? this.#sight.onPlane(x, y, "y", level, level)
            : this.#sight.aim(x, y, selection)?.free;
        if (cell) session.hover(cell);
      }
    }
  }

  readonly #onUp = (e: PointerEvent): void => {
    this.#touches.delete(e.pointerId);
    const held = this.#held;
    if (!held || held.id !== e.pointerId) return;
    this.#release();
    const { press, dragged } = held;
    const { corner, grab } = this.#session.state;
    if (press.kind === "stroke") this.#session.endStroke();
    // 拖动途中按过 Esc 的话，松手时已经没有要落下的东西。
    else if (press.kind === "area" ? corner : press.kind === "piece" && grab) this.#session.apply();
    else if (press.kind === "look" && !dragged) press.tap?.();
    if (e.pointerType !== "touch") this.#stage.hover(this.#at(e));
  };
  readonly #onCancel = (e: PointerEvent): void => {
    this.#touches.delete(e.pointerId);
    if (this.#held?.id === e.pointerId) this.#abort();
  };
  #abort(): void {
    this.#release();
    this.#session.endStroke();
    const { corner, grab } = this.#session.state;
    if (corner || grab) this.#session.cancel();
  }
  #release(): void {
    this.#held = null;
    this.#rightHeld = false;
    this.#stage.released();
    delete this.#canvas.dataset.press;
  }

  /** 双指的中点与间距。 */
  #spread(): { x: number; y: number; span: number } | null {
    const [a, b] = [...this.#touches.values()];
    if (!a || !b) return null;
    return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, span: Math.hypot(a.x - b.x, a.y - b.y) };
  }

  readonly #onWheel = (e: WheelEvent): void => {
    e.preventDefault();
    // 飞行途中的滚动多半是上一次的余势。
    if (this.#rig.flying) return;
    const unit = e.deltaMode === 1 ? 32 : e.deltaMode === 2 ? 400 : 1;
    // 按着 Shift 时，有的浏览器把滚动报成横向的。
    const delta = Math.min(240, Math.max(-240, (e.deltaY || (e.shiftKey ? e.deltaX : 0)) * unit));
    // 建造时 Shift+滚轮：升降环绕的中心，往上滚升高。远近不变。
    if (e.shiftKey && !e.ctrlKey && this.#session.state.plot) {
      this.#rig.lift(delta * 0.5 * this.#stage.pace());
      return this.#stage.invalidate();
    }
    const { x, y } = this.#at(e);
    this.#zoom(Math.exp(delta * (e.ctrlKey ? 0.01 : 0.0014) * this.#stage.pace()), x, y);
  };
  #zoom(factor: number, x: number, y: number): void {
    const anchor = this.#sight.anchor(x, y);
    this.#rig.zoom(factor, anchor);
    this.#stage.zoomed(factor, anchor);
    this.#stage.invalidate();
  }
}
