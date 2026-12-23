import { MAX_LOCK_MS, type ControllerButton, type StickSide } from "./client.ts";
import type { StickDirection } from "./input-hub.ts";
import { DEFAULT_LOCK_MS } from "./session.ts";

export type StickAction = `${StickSide}Stick.${StickDirection}`;
export type KeyAction = ControllerButton | StickAction;
/** 值为 `KeyboardEvent.code`，null 表示未设置。 */
export type KeyBindings = Readonly<Record<KeyAction, string | null>>;

export interface GamepadSettings {
  readonly keyboardEnabled: boolean;
  readonly bindings: KeyBindings;
  readonly lockDurationMs: number;
  /** 屏幕上拖动一个像素对应的位移。 */
  readonly pointerGain: number;
}

const DIRECTIONS: readonly StickDirection[] = ["up", "down", "left", "right"];
const stickActions = (side: StickSide) =>
  DIRECTIONS.map((direction): StickAction => `${side}Stick.${direction}`);

export const LEFT_ACTIONS: readonly KeyAction[] = [
  ...stickActions("left"), "ls", "up", "down", "left", "right",
  "l", "zl", "minus", "capture", "leftSl", "leftSr",
];
export const RIGHT_ACTIONS: readonly KeyAction[] = [
  ...stickActions("right"), "rs", "a", "b", "x", "y",
  "r", "zr", "plus", "home", "c", "rightSl", "rightSr",
];
const KEY_ACTIONS = [...LEFT_ACTIONS, ...RIGHT_ACTIONS];

const DIRECTION_LABELS: Record<StickDirection, string> = {
  up: "上", down: "下", left: "左", right: "右",
};
const BUTTON_LABELS: Record<ControllerButton, string> = {
  up: "方向键上", down: "方向键下", left: "方向键左", right: "方向键右",
  a: "A", b: "B", x: "X", y: "Y",
  l: "L", r: "R", zl: "ZL", zr: "ZR",
  minus: "减号", plus: "加号", home: "HOME", capture: "截图", c: "C",
  ls: "左摇杆按下", rs: "右摇杆按下",
  leftSl: "左 SL", leftSr: "左 SR", rightSl: "右 SL", rightSr: "右 SR",
};

export function actionLabel(action: KeyAction): string {
  const stick = parseStickAction(action);
  if (!stick) return BUTTON_LABELS[action as ControllerButton];
  return `${stick.side === "left" ? "左" : "右"}摇杆${DIRECTION_LABELS[stick.direction]}`;
}

export function parseStickAction(
  action: KeyAction,
): { side: StickSide; direction: StickDirection } | null {
  const match = /^(left|right)Stick\.(up|down|left|right)$/.exec(action);
  return match && { side: match[1] as StickSide, direction: match[2] as StickDirection };
}

export const DEFAULT_SETTINGS: GamepadSettings = {
  keyboardEnabled: true,
  bindings: {
    "leftStick.up": "KeyW", "leftStick.down": "KeyS",
    "leftStick.left": "KeyA", "leftStick.right": "KeyD",
    "rightStick.up": "KeyI", "rightStick.down": "KeyK",
    "rightStick.left": "KeyJ", "rightStick.right": "KeyL",
    up: "KeyT", down: "KeyG", left: "KeyF", right: "KeyH",
    x: "ArrowUp", b: "ArrowDown", y: "ArrowLeft", a: "ArrowRight",
    l: "KeyQ", zl: "KeyE", r: "KeyO", zr: "KeyU",
    ls: "KeyV", rs: "KeyM", minus: "Minus", plus: "Equal",
    home: "Home", capture: "End", c: "KeyC",
    leftSl: "Digit1", leftSr: "Digit2", rightSl: "Digit9", rightSr: "Digit0",
  },
  lockDurationMs: DEFAULT_LOCK_MS,
  pointerGain: 2,
};

/** 留给界面自身操作的键，不能绑定。 */
const RESERVED = /^(Tab|Enter|NumpadEnter|Space|Escape|Meta.*|Control.*|Alt.*|F\d+)$/;

export function canBind(code: string): boolean {
  return code !== "" && !RESERVED.test(code);
}

export function findAction(bindings: KeyBindings, code: string): KeyAction | undefined {
  return KEY_ACTIONS.find((action) => bindings[action] === code);
}

/** 绑定按键。该键原本属于其他动作时，从那个动作上移走，保证一键只对应一个动作。 */
export function bindKey(bindings: KeyBindings, action: KeyAction, code: string | null): KeyBindings {
  const next = { ...bindings };
  if (code !== null) {
    if (!canBind(code)) return bindings;
    for (const other of KEY_ACTIONS) if (next[other] === code) next[other] = null;
  }
  next[action] = code;
  return next;
}

/** 读取保存过的设置。缺失、无效或重复的部分不采用。 */
export function parseSettings(value: unknown): GamepadSettings {
  const raw = isRecord(value) ? value : {};
  const number = (key: "lockDurationMs" | "pointerGain", min: number, max: number) => {
    const candidate = raw[key];
    return typeof candidate === "number" && candidate >= min && candidate <= max
      ? candidate
      : DEFAULT_SETTINGS[key];
  };
  let bindings = DEFAULT_SETTINGS.bindings;
  if (isRecord(raw.bindings)) {
    const saved = raw.bindings;
    bindings = Object.fromEntries(KEY_ACTIONS.map((action) => [action, null])) as KeyBindings;
    for (const action of KEY_ACTIONS) {
      const code = saved[action];
      if (typeof code === "string") bindings = bindKey(bindings, action, code);
    }
  }
  return {
    keyboardEnabled: raw.keyboardEnabled !== false,
    bindings,
    lockDurationMs: number("lockDurationMs", 1000, MAX_LOCK_MS),
    pointerGain: number("pointerGain", 0.5, 8),
  };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

const KEY_LABELS: Record<string, string> = {
  ArrowUp: "↑", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→",
  Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]", Backslash: "\\",
  Semicolon: ";", Quote: "'", Comma: ",", Period: ".", Slash: "/", Backquote: "`",
  ShiftLeft: "左⇧", ShiftRight: "右⇧", Backspace: "退格", Delete: "Del", Insert: "Ins",
  PageUp: "PgUp", PageDown: "PgDn", CapsLock: "Caps",
};

export function keyLabel(code: string): string {
  return KEY_LABELS[code] ?? code.replace(/^(Key|Digit)/, "").replace(/^Numpad/, "小键盘");
}

