import { describe, expect, it } from "vitest";
import { MAX_LOCK_MS, type ControllerButton, type StickSide } from "../src/client.ts";
import { CENTER, InputHub, isNeutral, type StickDirection } from "../src/input-hub.ts";
import { fc } from "./replay.ts";

const SUPPORTED: ControllerButton[] = ["a", "b", "zl", "up", "down", "left", "right"];
const button = fc.constantFrom<ControllerButton>(...SUPPORTED, "c");
const source = fc.constantFrom("pointer:1", "pointer:2", "key:KeyA", "key:KeyB", "focus:a");
const side = fc.constantFrom<StickSide>("left", "right");
const direction = fc.constantFrom<StickDirection>("up", "down", "left", "right");
const axis = fc.double({ min: -3, max: 3 });

type Op =
  | { op: "press"; source: string; button: ControllerButton }
  | { op: "stick" | "moveStick"; source: string; side: StickSide; x: number; y: number }
  | { op: "stickKey"; source: string; side: StickSide; direction: StickDirection }
  | { op: "startPointer" | "movePointer" | "release"; source: string }
  | { op: "lock"; button: ControllerButton; ms: number }
  | { op: "unlock"; button: ControllerButton }
  | { op: "wait"; ms: number }
  | { op: "releaseMomentary" | "clear" };

const operation = fc.oneof(
  { weight: 5, arbitrary: fc.record({ op: fc.constant("press"), source, button }) },
  { weight: 4, arbitrary: fc.record({ op: fc.constant("release"), source }) },
  fc.record({ op: fc.constantFrom("stick", "moveStick"), source, side, x: axis, y: axis }),
  fc.record({ op: fc.constant("stickKey"), source, side, direction }),
  fc.record({ op: fc.constantFrom("startPointer", "movePointer"), source }),
  fc.record({ op: fc.constant("lock"), button, ms: fc.integer({ min: 0, max: 2 * MAX_LOCK_MS }) }),
  fc.record({ op: fc.constant("unlock"), button }),
  fc.record({ op: fc.constant("wait"), ms: fc.integer({ min: 0, max: MAX_LOCK_MS }) }),
  fc.record({ op: fc.constantFrom("releaseMomentary", "clear") }),
) as fc.Arbitrary<Op>;

/** 对照模型：只记录每个来源最后按着什么，以及每个锁定何时到期。 */
class Model {
  now = 0;
  held = new Map<string, string>();
  locks = new Map<ControllerButton, number>();
  pointer = 0;

  apply(op: Op): void {
    switch (op.op) {
      case "press":
        if (op.button !== "c") this.held.set(op.source, op.button);
        break;
      case "stick":
        for (const [id, what] of this.held) if (what === `drag:${op.side}`) this.held.delete(id);
        this.held.set(op.source, `drag:${op.side}`);
        break;
      case "stickKey":
        this.held.set(op.source, `key:${op.side}:${op.direction}`);
        break;
      case "startPointer":
        this.held.set(op.source, "pointer");
        break;
      case "movePointer":
        if (this.held.get(op.source) === "pointer") this.pointer += 7;
        break;
      case "release":
        this.held.delete(op.source);
        break;
      case "lock":
        if (op.button === "c" || op.ms === 0) break;
        this.locks.set(op.button, this.now + Math.min(op.ms, 600_000));
        for (const [id, what] of this.held) if (what === op.button) this.held.delete(id);
        break;
      case "unlock":
        this.locks.delete(op.button);
        break;
      case "wait":
        this.now += op.ms;
        break;
      case "clear":
        this.locks.clear();
        this.held.clear();
        break;
      case "releaseMomentary":
        this.held.clear();
    }
  }

  buttons(): string[] {
    const down = new Set([...this.held.values()].filter((what) => !/:|^pointer$/.test(what)));
    for (const [locked, until] of this.locks) if (this.now < until) down.add(locked);
    for (const pair of [["up", "down"], ["left", "right"]]) {
      if (pair.every((name) => down.has(name))) pair.forEach((name) => down.delete(name));
    }
    return [...down].sort();
  }

  stickIdle(which: StickSide): boolean {
    return ![...this.held.values()].some((what) => what.split(":")[1] === which);
  }
}

function run(hub: InputHub, model: Model, op: Op): void {
  model.apply(op);
  switch (op.op) {
    case "press": return hub.press(op.source, op.button);
    case "stick": return hub.startStick(op.source, op.side, op.x, op.y);
    case "moveStick": return hub.moveStick(op.source, op.x, op.y);
    case "stickKey": return hub.pressStick(op.source, op.side, op.direction);
    case "startPointer": return hub.startPointer(op.source);
    case "movePointer": return hub.movePointer(op.source, 7, 0);
    case "release": return hub.release(op.source);
    case "lock": return hub.lock(op.button, op.ms, model.now);
    case "unlock": return hub.unlock(op.button);
    case "releaseMomentary": return hub.releaseMomentary();
    case "clear": return hub.clear();
  }
}

describe("InputHub", () => {
  it("属性：任意交错操作后，输出恰好是仍被按住或锁定的键", async () => {
    await fc.assert(
      fc.property(fc.array(operation, { maxLength: 60 }), (ops) => {
        const hub = new InputHub();
        const model = new Model();
        hub.reset(SUPPORTED);
        for (const op of ops) {
          run(hub, model, op);
          const { buttons, locks, sticks, pointer } = hub.snapshot(model.now);
          expect([...buttons, ...locks.map((lock) => lock.button)].sort()).toEqual(model.buttons());
          expect(pointer).toEqual({ x: model.pointer, y: 0 });
          for (const which of ["left", "right"] as const) {
            if (model.stickIdle(which)) expect(sticks[which]).toEqual(CENTER);
            expect(Math.hypot(sticks[which].x, sticks[which].y)).toBeLessThanOrEqual(1.001);
          }
          for (const lock of locks) {
            expect(lock.remainingMs).toBeGreaterThan(0);
            expect(lock.remainingMs).toBeLessThanOrEqual(MAX_LOCK_MS);
          }
        }
        // 所有来源松开、锁定到期后必然回到中立。
        for (const id of [...model.held.keys()]) hub.release(id);
        expect(isNeutral(hub.snapshot(model.now + MAX_LOCK_MS))).toBe(true);
      }),
    );
  });

  it("统一松开后，迟到的移动不会让摇杆或位移重新生效", () => {
    const hub = new InputHub();
    hub.reset(SUPPORTED);
    hub.startStick("pointer:1", "left", 1, 0);
    hub.startPointer("pointer:2");
    hub.releaseMomentary();
    hub.moveStick("pointer:1", 1, 0);
    hub.movePointer("pointer:2", 50, 50);
    expect(hub.snapshot(0).sticks.left).toEqual(CENTER);
    expect(hub.snapshot(0).pointer).toEqual({ x: 0, y: 0 });
  });

  it("两个来源按住同一个键时，松开其中一个不会松键", () => {
    const hub = new InputHub();
    hub.reset(SUPPORTED);
    hub.press("key:KeyA", "a");
    hub.press("pointer:1", "a");
    hub.release("pointer:1");
    expect(hub.snapshot(0).buttons).toEqual(["a"]);
    hub.release("key:KeyA");
    expect(hub.snapshot(0).buttons).toEqual([]);
  });

  it("键盘斜推的幅度不超过 1，拖动优先于键盘", () => {
    const hub = new InputHub();
    hub.reset(SUPPORTED);
    hub.pressStick("key:KeyW", "left", "up");
    hub.pressStick("key:KeyD", "left", "right");
    expect(hub.snapshot(0).sticks.left).toEqual({ x: 0.707, y: 0.707 });
    hub.startStick("pointer:1", "left", -0.5, 0);
    expect(hub.snapshot(0).sticks.left).toEqual({ x: -0.5, y: 0 });
  });

  it("无效数值按归中处理", () => {
    const hub = new InputHub();
    hub.reset(SUPPORTED);
    hub.startStick("pointer:1", "left", Number.NaN, 1);
    expect(hub.snapshot(0).sticks.left).toEqual(CENTER);
  });
});
