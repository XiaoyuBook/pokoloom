import { describe, expect, it } from "vitest";
import {
  DEFAULT_SETTINGS,
  LEFT_ACTIONS,
  RIGHT_ACTIONS,
  bindKey,
  canBind,
  findAction,
  parseSettings,
} from "../src/settings.ts";
import { fc } from "./replay.ts";

const ACTIONS = [...LEFT_ACTIONS, ...RIGHT_ACTIONS];
const code = fc.constantFrom("KeyA", "KeyW", "ArrowUp", "ShiftLeft", "Tab", "Space", "Escape", null);

describe("键位", () => {
  it("默认键位齐全、不重复、都可绑定", () => {
    const codes = ACTIONS.map((action) => DEFAULT_SETTINGS.bindings[action]);
    expect(ACTIONS.toSorted()).toEqual(Object.keys(DEFAULT_SETTINGS.bindings).toSorted());
    expect(new Set(codes).size).toBe(ACTIONS.length);
    expect(codes.every((value) => value !== null && canBind(value))).toBe(true);
  });

  it("属性：任意次改键后，一个键最多对应一个动作，保留键从不被占用", async () => {
    await fc.assert(
      fc.property(fc.array(fc.tuple(fc.constantFrom(...ACTIONS), code)), (changes) => {
        let { bindings } = DEFAULT_SETTINGS;
        for (const [action, next] of changes) bindings = bindKey(bindings, action, next);
        const used = Object.values(bindings).filter((value) => value !== null);
        expect(new Set(used).size).toBe(used.length);
        expect(used.every(canBind)).toBe(true);
        for (const action of ACTIONS) {
          const value = bindings[action];
          if (value) expect(findAction(bindings, value)).toBe(action);
        }
      }),
    );
  });

  it("属性：读取任意保存内容都不抛异常，且结果可以原样再读", async () => {
    await fc.assert(
      fc.property(fc.anything(), (saved) => {
        const settings = parseSettings(saved);
        expect(parseSettings(JSON.parse(JSON.stringify(settings)))).toEqual(settings);
      }),
    );
  });

  it("保存内容里的重复键、保留键和超限数值不采用", () => {
    const settings = parseSettings({
      bindings: { ...DEFAULT_SETTINGS.bindings, a: "KeyZ", b: "KeyZ", x: "Tab" },
      lockDurationMs: 1e12,
      pointerGain: "8",
    });
    expect(Object.values(settings.bindings).filter((value) => value === "KeyZ")).toHaveLength(1);
    expect(settings.bindings.x).toBeNull();
    expect(settings.lockDurationMs).toBe(DEFAULT_SETTINGS.lockDurationMs);
    expect(settings.pointerGain).toBe(DEFAULT_SETTINGS.pointerGain);
  });
});
