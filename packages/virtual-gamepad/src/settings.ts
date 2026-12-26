import { CONTROLLER_BUTTONS, type ControllerButton, type ControlMode, type StickSide } from "./client.ts";

const DIRECTIONS = ["Up", "Down", "Left", "Right"] as const;
export type StickAction = `${StickSide}Stick${(typeof DIRECTIONS)[number]}`;
/** 一个键能做的事，名称与后端相同。 */
export type Action = ControllerButton | StickAction;
const STICK_ACTIONS = (["left", "right"] as const).flatMap((side) =>
  DIRECTIONS.map((direction): StickAction => `${side}Stick${direction}`),
);
export const ACTIONS: readonly Action[] = [...CONTROLLER_BUTTONS, ...STICK_ACTIONS];

export const MOUSE_INPUTS = ["left", "right", "middle", "back", "forward", "wheelUp", "wheelDown"] as const;
export type MouseInput = (typeof MOUSE_INPUTS)[number];

/** 值为 `KeyboardEvent.code`，按物理位置，不受键盘布局影响。null 表示未设置。 */
export type KeyBindings = Readonly<Record<Action, string | null>>;
export type MouseBindings = Readonly<Record<MouseInput, Action | null>>;

/** 悬浮窗的大小，单位为缩放前的像素。 */
export const PAD_SIZES = { s: [172, 148], m: [232, 200], l: [310, 266] } as const;
export type PadSize = keyof typeof PAD_SIZES;

export interface PadSettings {
  /** 用鼠标时右手不在键盘上，所以两种模式各有一套键位。 */
  readonly keys: Readonly<Record<ControlMode, KeyBindings>>;
  readonly mouse: MouseBindings;
  /** 按住中键拖动时推右摇杆，不拖动才算按下中键。 */
  readonly middleDrag: boolean;
  /** 电脑的指针移动一格，主机的指针移动多少。 */
  readonly gain: number;
  readonly size: PadSize;
}

/** 可以设成键位的键。Esc 和 Tab 用来取回键盘和鼠标，Ctrl、Alt、Win 和 F1–F12 留给电脑。 */
export const KEY_CODES: readonly string[] = [
  ..."ABCDEFGHIJKLMNOPQRSTUVWXYZ".split("").map((letter) => `Key${letter}`),
  ..."0123456789".split("").flatMap((digit) => [`Digit${digit}`, `Numpad${digit}`]),
  "Backquote", "Minus", "Equal", "Backspace", "BracketLeft", "BracketRight", "Backslash",
  "CapsLock", "Semicolon", "Quote", "Enter", "ShiftLeft", "IntlBackslash", "Comma", "Period",
  "Slash", "ShiftRight", "Space",
  "Insert", "Delete", "Home", "End", "PageUp", "PageDown",
  "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight",
  "NumpadDivide", "NumpadMultiply", "NumpadSubtract", "NumpadAdd", "NumpadEnter", "NumpadDecimal",
];
export const canBind = (code: string): boolean => KEY_CODES.includes(code);

const KEYS_IN_BOTH = {
  leftStickUp: "KeyW", leftStickDown: "KeyS", leftStickLeft: "KeyA", leftStickRight: "KeyD",
  rightStickUp: "ArrowUp", rightStickDown: "ArrowDown", rightStickLeft: "ArrowLeft", rightStickRight: "ArrowRight",
  left: "Digit1", right: "Digit2", up: "Digit3", down: "Digit4",
  home: "KeyH", capture: "KeyP", c: "KeyC",
} as const;

export const DEFAULT_SETTINGS: PadSettings = {
  keys: {
    gamepad: {
      ...KEYS_IN_BOTH,
      a: "KeyL", b: "KeyK", x: "KeyI", y: "KeyJ",
      l: "KeyG", r: "KeyT", zl: "KeyF", zr: "KeyR",
      ls: "KeyQ", rs: "KeyE", minus: "Minus", plus: "Equal",
      leftSl: "KeyV", leftSr: "KeyB", rightSl: "KeyZ", rightSr: "KeyX",
    },
    // 常用的都在左手边，R 和 ZR 由鼠标按。
    pointer: {
      ...KEYS_IN_BOTH,
      a: "KeyE", b: "KeyQ", x: "KeyR", y: "KeyF",
      l: "KeyZ", r: "Space", zl: "ShiftLeft", zr: null,
      ls: "KeyX", rs: "KeyV", minus: "KeyG", plus: "KeyT",
      leftSl: null, leftSr: null, rightSl: null, rightSr: null,
    },
  },
  mouse: { left: "r", right: "zr", middle: "rs", back: "b", forward: "a", wheelUp: "left", wheelDown: "right" },
  middleDrag: true,
  gain: 1,
  size: "m",
};
export const GAIN_RANGE = [0.25, 4] as const;

/** 交给后端的键位，名称和写法见 `src-tauri/src/pad.rs`。 */
export interface PadConfig {
  readonly keyboard: readonly (readonly [code: string, action: Action])[];
  readonly withMouse: readonly (readonly [code: string, action: Action])[];
  readonly mouse: readonly (readonly [input: MouseInput, action: Action])[];
  readonly middleDrag: boolean;
  readonly gain: number;
}

export function toConfig({ keys, mouse, middleDrag, gain }: PadSettings): PadConfig {
  const list = (bindings: KeyBindings) =>
    ACTIONS.flatMap((action) => {
      const code = bindings[action];
      return code === null ? [] : [[code, action] as const];
    });
  return {
    keyboard: list(keys.gamepad),
    withMouse: list(keys.pointer),
    mouse: MOUSE_INPUTS.flatMap((input) => {
      const action = mouse[input];
      return action === null ? [] : [[input, action] as const];
    }),
    middleDrag,
    gain,
  };
}

export function findAction(bindings: KeyBindings, code: string): Action | undefined {
  return ACTIONS.find((action) => bindings[action] === code);
}

/** 设置键位。这个键原本属于别的动作时，从那个动作上移走，保证一键只对应一个动作。 */
export function bindKey(bindings: KeyBindings, action: Action, code: string | null): KeyBindings {
  if (code !== null && !canBind(code)) return bindings;
  const next = { ...bindings };
  for (const other of ACTIONS) if (code !== null && next[other] === code) next[other] = null;
  next[action] = code;
  return next;
}

/** 读取保存过的设置。缺失、无效或重复的部分不采用。 */
export function parseSettings(value: unknown): PadSettings {
  const raw = record(value);
  const keys = (mode: ControlMode): KeyBindings => {
    const saved = record(raw.keys)[mode];
    if (typeof saved !== "object" || saved === null) return DEFAULT_SETTINGS.keys[mode];
    const codes = record(saved);
    let bindings = Object.fromEntries(ACTIONS.map((action) => [action, null])) as unknown as KeyBindings;
    for (const action of ACTIONS) {
      const code = codes[action];
      if (typeof code === "string" && !findAction(bindings, code)) bindings = bindKey(bindings, action, code);
    }
    return bindings;
  };
  const mouse = record(raw.mouse);
  const { gain, size } = raw;
  const [least, most] = GAIN_RANGE;
  return {
    keys: { gamepad: keys("gamepad"), pointer: keys("pointer") },
    mouse: Object.fromEntries(
      MOUSE_INPUTS.map((input) => {
        const action = mouse[input];
        const known = action === null || ACTIONS.includes(action as Action);
        return [input, known ? action : DEFAULT_SETTINGS.mouse[input]];
      }),
    ) as unknown as MouseBindings,
    middleDrag: raw.middleDrag !== false,
    gain: typeof gain === "number" && gain >= least && gain <= most ? gain : DEFAULT_SETTINGS.gain,
    size: typeof size === "string" && Object.hasOwn(PAD_SIZES, size) ? (size as PadSize) : DEFAULT_SETTINGS.size,
  };
}

function record(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null ? (value as Record<string, unknown>) : {};
}

// ---- 名称 ----

const BUTTON_LABELS: Record<ControllerButton, string> = {
  up: "方向键上", down: "方向键下", left: "方向键左", right: "方向键右",
  a: "A", b: "B", x: "X", y: "Y",
  l: "L", r: "R", zl: "ZL", zr: "ZR",
  minus: "减号键", plus: "加号键", home: "HOME", capture: "截图键", c: "C",
  ls: "按下左摇杆", rs: "按下右摇杆",
  leftSl: "左 SL", leftSr: "左 SR", rightSl: "右 SL", rightSr: "右 SR",
};
const DIRECTION_LABELS = { Up: "上", Down: "下", Left: "左", Right: "右" } as const;

export function actionLabel(action: Action): string {
  const [, side, direction] = /^(left|right)Stick(\w+)$/.exec(action) ?? [];
  if (!direction) return BUTTON_LABELS[action as ControllerButton];
  return `${side === "left" ? "左" : "右"}摇杆向${DIRECTION_LABELS[direction as keyof typeof DIRECTION_LABELS]}`;
}

export const MOUSE_LABELS: Record<MouseInput, string> = {
  left: "鼠标左键", right: "鼠标右键", middle: "鼠标中键",
  back: "后退侧键", forward: "前进侧键",
  wheelUp: "滚轮向上", wheelDown: "滚轮向下",
};

const KEY_LABELS: Record<string, string> = {
  ArrowUp: "↑", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→",
  Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]", Backslash: "\\", IntlBackslash: "\\",
  Semicolon: ";", Quote: "'", Comma: ",", Period: ".", Slash: "/", Backquote: "`",
  ShiftLeft: "左 Shift", ShiftRight: "右 Shift", Backspace: "退格", Enter: "回车", Space: "空格",
  Delete: "Del", Insert: "Ins", PageUp: "PgUp", PageDown: "PgDn", CapsLock: "Caps",
  NumpadDivide: "Num/", NumpadMultiply: "Num*", NumpadSubtract: "Num-", NumpadAdd: "Num+",
  NumpadDecimal: "Num.", NumpadEnter: "Num 回车",
};

export function keyLabel(code: string): string {
  return KEY_LABELS[code] ?? code.replace(/^(Key|Digit)/, "").replace(/^Numpad/, "Num");
}
