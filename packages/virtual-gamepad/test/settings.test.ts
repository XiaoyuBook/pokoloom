import { describe, expect, it } from "vitest";
import {
  ACTIONS,
  DEFAULT_SETTINGS,
  GAIN_RANGE,
  KEY_CODES,
  MOUSE_INPUTS,
  actionLabel,
  bindKey,
  canBind,
  findAction,
  keyLabel,
  parseSettings,
  toConfig,
  type PadSettings,
} from "../src/settings.ts";
import { fc } from "./replay.ts";

const code = fc.constantFrom("KeyA", "KeyW", "ArrowUp", "ShiftLeft", "Tab", "F1", "Escape", null);
const used = (bindings: PadSettings["keys"]["gamepad"]) => Object.values(bindings).filter((value) => value !== null);

/** 不论怎么得到的设置，交给后端之前都要满足。 */
function expectUsable(settings: PadSettings): void {
  for (const mode of ["gamepad", "pointer"] as const) {
    const bindings = settings.keys[mode];
    expect(Object.keys(bindings).toSorted()).toEqual(ACTIONS.toSorted());
    expect(new Set(used(bindings)).size).toBe(used(bindings).length);
    expect(used(bindings).every(canBind)).toBe(true);
  }
  expect(Object.keys(settings.mouse).toSorted()).toEqual(MOUSE_INPUTS.toSorted());
  for (const action of Object.values(settings.mouse)) {
    if (action !== null) expect(ACTIONS).toContain(action);
  }
  expect(settings.gain).toBeGreaterThanOrEqual(GAIN_RANGE[0]);
  expect(settings.gain).toBeLessThanOrEqual(GAIN_RANGE[1]);
}

describe("键位", () => {
  it("默认键位可用；手柄上的每个键，用键盘或鼠标都按得到", () => {
    expectUsable(DEFAULT_SETTINGS);
    expect(used(DEFAULT_SETTINGS.keys.gamepad)).toHaveLength(ACTIONS.length);
    const { keys, mouse } = DEFAULT_SETTINGS;
    const reachable = ACTIONS.filter(
      (action) => keys.pointer[action] !== null || Object.values(mouse).includes(action),
    );
    // SL 和 SR 只在单独使用半边手柄时有用。
    expect(ACTIONS.filter((action) => !reachable.includes(action))).toEqual(["leftSl", "leftSr", "rightSl", "rightSr"]);
  });

  it("名称各不相同，键位图上分得清", () => {
    expect(new Set(ACTIONS.map(actionLabel)).size).toBe(ACTIONS.length);
    // 两种反斜杠在不同的键盘上，同一个键盘不会都有。
    const labels = KEY_CODES.filter((key) => key !== "IntlBackslash").map(keyLabel);
    expect(new Set(labels).size).toBe(labels.length);
    expect(new Set(KEY_CODES).size).toBe(KEY_CODES.length);
  });

  it("属性：任意次改键后，一个键最多对应一个动作，留给电脑的键从不被占用", async () => {
    await fc.assert(
      fc.property(fc.array(fc.tuple(fc.constantFrom(...ACTIONS), code)), (changes) => {
        let bindings = DEFAULT_SETTINGS.keys.gamepad;
        for (const [action, next] of changes) {
          const before = bindings;
          bindings = bindKey(bindings, action, next);
          if (next === null || canBind(next)) expect(bindings[action]).toBe(next);
          else expect(bindings).toBe(before);
        }
        expectUsable({ ...DEFAULT_SETTINGS, keys: { ...DEFAULT_SETTINGS.keys, gamepad: bindings } });
        for (const action of ACTIONS) {
          const value = bindings[action];
          if (value) expect(findAction(bindings, value)).toBe(action);
        }
      }),
    );
  });
});

describe("保存的设置", () => {
  const savedKeys = fc.dictionary(fc.constantFrom<string>(...ACTIONS, "未知"), fc.oneof(code, fc.integer()));
  const saved = fc.record(
    {
      keys: fc.oneof(fc.record({ gamepad: savedKeys, pointer: savedKeys }, { requiredKeys: [] }), fc.anything()),
      mouse: fc.dictionary(fc.constantFrom<string>(...MOUSE_INPUTS), fc.constantFrom("a", "leftStickUp", "gl", 3, null)),
      middleDrag: fc.anything(),
      gain: fc.oneof(fc.double(), fc.string()),
      size: fc.constantFrom("s", "xl", "toString", 3),
    },
    { requiredKeys: [] },
  );

  it("属性：读取任意内容都得到可用的设置，存下后原样再读", async () => {
    await fc.assert(
      fc.property(fc.oneof(saved, fc.anything()), (value) => {
        const settings = parseSettings(value);
        expectUsable(settings);
        expect(["s", "m", "l"]).toContain(settings.size);
        expect(parseSettings(JSON.parse(JSON.stringify(settings)))).toEqual(settings);
      }),
    );
  });

  it("重复的键、留给电脑的键和超限的数值不采用，其余照用", () => {
    const settings = parseSettings({
      keys: { gamepad: { ...DEFAULT_SETTINGS.keys.gamepad, a: "KeyM", b: "KeyM", x: "Tab" } },
      mouse: { left: null, right: "gl" },
      middleDrag: false,
      gain: 1e12,
      size: "l",
    });
    expect(settings.keys.gamepad).toMatchObject({ a: "KeyM", b: null, x: null, y: "KeyJ" });
    expect(settings.keys.pointer).toEqual(DEFAULT_SETTINGS.keys.pointer);
    expect(settings.mouse).toEqual({ ...DEFAULT_SETTINGS.mouse, left: null });
    expect(settings).toMatchObject({ middleDrag: false, gain: 1, size: "l" });
  });

  it("交给后端的只有设了的键", () => {
    const { keys, mouse } = DEFAULT_SETTINGS;
    const config = toConfig({
      ...DEFAULT_SETTINGS,
      keys: { ...keys, gamepad: bindKey(keys.gamepad, "a", null) },
      mouse: { ...mouse, wheelUp: null },
      gain: 2,
    });
    expect(Object.keys(config).toSorted()).toEqual(["gain", "keyboard", "middleDrag", "mouse", "withMouse"]);
    expect(config.keyboard).toContainEqual(["KeyK", "b"]);
    expect(config.keyboard.some(([, action]) => action === "a")).toBe(false);
    expect(config.withMouse).toContainEqual(["KeyE", "a"]);
    expect(config.mouse).toContainEqual(["left", "r"]);
    expect(config.mouse.some(([input]) => input === "wheelUp")).toBe(false);
    expect(config).toMatchObject({ middleDrag: true, gain: 2 });
  });
});
