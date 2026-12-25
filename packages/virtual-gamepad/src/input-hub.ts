import {
  MAX_LOCK_MS,
  type ControllerButton,
  type InputAttachment,
  type InputSnapshot,
  type StickPosition,
  type StickSide,
} from "./client.ts";

/** 一个物理输入来源，如某根手指、某个键盘键。一个来源同一时刻只控制一个目标。 */
export type SourceId = string;
export type StickDirection = "up" | "down" | "left" | "right";

type Held =
  | { kind: "button"; button: ControllerButton }
  | { kind: "stick"; side: StickSide; position: StickPosition }
  | { kind: "stickKey"; side: StickSide; direction: StickDirection }
  | { kind: "pointer" };

export interface Lock {
  readonly id: number;
  readonly button: ControllerButton;
  /** 与传入的 `now` 同一时钟。 */
  readonly expiresAt: number;
}

export type InputBody = Omit<InputSnapshot, "generation" | "attachment" | "seq" | "hidden">;

export const CENTER: StickPosition = { x: 0, y: 0 };
const OPPOSITES = [["up", "down"], ["left", "right"]] as const;
const VECTORS: Record<StickDirection, StickPosition> = {
  up: { x: 0, y: 1 },
  down: { x: 0, y: -1 },
  left: { x: -1, y: 0 },
  right: { x: 1, y: 0 },
};

function clampStick(x: number, y: number): StickPosition {
  if (!Number.isFinite(x) || !Number.isFinite(y)) return CENTER;
  const scale = 1 / Math.max(1, Math.hypot(x, y));
  // 加 0 把 -0 变成 0。
  const round = (value: number) => Math.round(value * scale * 1000) / 1000 + 0;
  return { x: round(x), y: round(y) };
}

/**
 * 合并多个输入来源。不依赖 React、计时器或系统时钟，时间一律由调用方传入。
 *
 * 移动类调用只对已开始的来源生效，所以被统一松开的来源不会因为迟到的移动事件重新生效。
 */
export class InputHub {
  #held = new Map<SourceId, Held>();
  #locks = new Map<ControllerButton, Lock>();
  #supported: ReadonlySet<ControllerButton> = new Set();
  #pointer = { x: 0, y: 0 };
  #nextLockId = 1;

  /** 重新接管：清空一切，从续接点开始编号和累计，并按设备能力限定可用按键。 */
  reset(
    supported: Iterable<ControllerButton> = this.#supported,
    from: Pick<InputAttachment, "lockId" | "pointer"> = { lockId: 0, pointer: { x: 0, y: 0 } },
    keepLockFloor = false,
  ): void {
    this.clear();
    this.#supported = new Set(supported);
    this.setPointer(from.pointer);
    this.#nextLockId = keepLockFloor ? Math.max(this.#nextLockId, from.lockId + 1) : from.lockId + 1;
  }

  setPointer(pointer: InputBody["pointer"]): void {
    this.#pointer = { ...pointer };
  }

  /** 松开全部按键并清除锁定。 */
  clear(): void {
    this.#held.clear();
    this.#locks.clear();
  }

  /** 松开全部未锁定的按键。 */
  releaseMomentary(): void {
    this.#held.clear();
  }

  press(source: SourceId, button: ControllerButton): void {
    if (this.#supported.has(button)) this.#held.set(source, { kind: "button", button });
  }

  startStick(source: SourceId, side: StickSide, x: number, y: number): void {
    // 一个摇杆只跟随一根手指，后来的接管。
    for (const [id, held] of this.#held) {
      if (held.kind === "stick" && held.side === side) this.#held.delete(id);
    }
    this.#held.set(source, { kind: "stick", side, position: clampStick(x, y) });
  }

  moveStick(source: SourceId, x: number, y: number): void {
    const held = this.#held.get(source);
    if (held?.kind === "stick") held.position = clampStick(x, y);
  }

  pressStick(source: SourceId, side: StickSide, direction: StickDirection): void {
    this.#held.set(source, { kind: "stickKey", side, direction });
  }

  startPointer(source: SourceId): void {
    this.#held.set(source, { kind: "pointer" });
  }

  movePointer(source: SourceId, dx: number, dy: number): void {
    if (this.#held.get(source)?.kind !== "pointer") return;
    if (!Number.isFinite(dx) || !Number.isFinite(dy)) return;
    this.#pointer.x += dx;
    this.#pointer.y += dy;
  }

  release(source: SourceId): void {
    this.#held.delete(source);
  }

  lock(button: ControllerButton, durationMs: number, now: number): void {
    if (!this.#supported.has(button) || !(durationMs > 0)) return;
    this.#locks.set(button, {
      id: this.#nextLockId++,
      button,
      expiresAt: now + Math.min(durationMs, MAX_LOCK_MS),
    });
    // 锁定接管这个键，之后只由锁定决定何时松开。
    for (const [id, held] of this.#held) {
      if (held.kind === "button" && held.button === button) this.#held.delete(id);
    }
  }

  unlock(button: ControllerButton): void {
    this.#locks.delete(button);
  }

  locks(now: number): Lock[] {
    for (const lock of this.#locks.values()) {
      if (now >= lock.expiresAt) this.#locks.delete(lock.button);
    }
    return [...this.#locks.values()];
  }

  /** 合并后的完整输入。方向键上下或左右同时按住时互相抵消。 */
  snapshot(now: number): InputBody {
    const locks = this.locks(now);
    const locked = new Set(locks.map((lock) => lock.button));
    const momentary = new Set<ControllerButton>();
    for (const held of this.#held.values()) {
      if (held.kind === "button" && !locked.has(held.button)) momentary.add(held.button);
    }
    const cancelled = new Set<ControllerButton>();
    const isDown = (button: ControllerButton) => momentary.has(button) || locked.has(button);
    for (const pair of OPPOSITES) {
      if (pair.every(isDown)) pair.forEach((button) => cancelled.add(button));
    }
    return {
      buttons: [...momentary].filter((button) => !cancelled.has(button)).sort(),
      locks: locks
        .filter((lock) => !cancelled.has(lock.button))
        .map(({ id, button, expiresAt }) => ({ id, button, remainingMs: Math.ceil(expiresAt - now) })),
      sticks: { left: this.#stick("left"), right: this.#stick("right") },
      pointer: { x: Math.round(this.#pointer.x), y: Math.round(this.#pointer.y) },
    };
  }

  /** 拖动优先于键盘方向。 */
  #stick(side: StickSide): StickPosition {
    const directions = new Set<StickDirection>();
    for (const held of this.#held.values()) {
      if (held.kind === "stick" && held.side === side) return held.position;
      if (held.kind === "stickKey" && held.side === side) directions.add(held.direction);
    }
    let x = 0;
    let y = 0;
    for (const direction of directions) {
      x += VECTORS[direction].x;
      y += VECTORS[direction].y;
    }
    return clampStick(x, y);
  }
}

export function isNeutral(input: Pick<InputBody, "buttons" | "locks" | "sticks">): boolean {
  const { left, right } = input.sticks;
  return (
    input.buttons.length === 0 &&
    input.locks.length === 0 &&
    [left.x, left.y, right.x, right.y].every((axis) => axis === 0)
  );
}
