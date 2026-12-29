import type { ControllerButton, StickSide } from "./client.ts";

// ---- 键位图 ----

/** 键位图里的手柄。每侧宽 240、高 408，两侧的滑轨相接时右侧从 224 开始。 */
export const HALF = { width: 240, height: 408 } as const;
export const JOIN = 224;

/** 中心、大小和圆角，圆角依次为左上、右上、右下、左下。 */
export interface KeyShape {
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
  readonly r: readonly [number, number, number, number];
}
export interface PrintedKey extends KeyShape {
  readonly button: ControllerButton;
  /** 印的字，相对中心的位置和高度。 */
  readonly face: readonly [x: number, y: number, size: number];
  /** 写着电脑按键的小标签贴在哪里，相对中心。 */
  readonly tag: readonly [x: number, y: number];
  /** 标签往哪边长，免得压到印的字或邻居。没写的以贴的位置为中心。 */
  readonly grow?: "down" | "left" | "right";
}
export interface HalfLayout {
  readonly body: string;
  readonly rail: string;
  readonly stick: { readonly x: number; readonly y: number; readonly press: "ls" | "rs" };
  readonly keys: readonly PrintedKey[];
}

/** 圆键和方键：上半印字，标签从中间往下贴，压着一点边。 */
const round = (button: ControllerButton, x: number, y: number, d: number): PrintedKey => ({
  button, x, y, w: d, h: d, r: [d / 2, d / 2, d / 2, d / 2], face: [0, d * -0.18, d * 0.33], tag: [0, 3], grow: "down",
});
const square = (button: ControllerButton, x: number, y: number): PrintedKey => ({
  button, x, y, w: 34, h: 34, r: [0, 0, 0, 0], face: [0, -6, 12], tag: [0, 3], grow: "down",
});

export const HALVES: Record<StickSide, HalfLayout> = {
  left: {
    body: "M96 80H194V404H96A84 84 0 0 1 12 320V164A84 84 0 0 1 96 80Z",
    rail: "M194 100H232V384H194Z",
    stick: { x: 92, y: 158, press: "ls" },
    // 肩键的字印在外侧，标签贴在里侧，上下两条各排成一列。
    keys: [
      { button: "zl", x: 118, y: 19, w: 152, h: 34, r: [26, 0, 0, 0], face: [-46, 0, 15], tag: [20, 0] },
      { button: "l", x: 108, y: 58, w: 172, h: 34, r: [26, 0, 0, 0], face: [-36, 0, 15], tag: [30, 0] },
      round("minus", 168, 104, 36),
      round("up", 104, 242, 44),
      round("left", 60, 286, 44),
      round("right", 148, 286, 44),
      round("down", 104, 330, 44),
      square("capture", 164, 368),
      { button: "leftSl", x: 213, y: 166, w: 28, h: 76, r: [0, 0, 0, 0], face: [0, -17, 11], tag: [0, 11], grow: "left" },
      { button: "leftSr", x: 213, y: 318, w: 28, h: 76, r: [0, 0, 0, 0], face: [0, -17, 11], tag: [0, 11], grow: "left" },
    ],
  },
  right: {
    body: "M144 80H46V404H144A84 84 0 0 0 228 320V164A84 84 0 0 0 144 80Z",
    rail: "M46 100H8V384H46Z",
    stick: { x: 128, y: 294, press: "rs" },
    keys: [
      { button: "zr", x: 122, y: 19, w: 152, h: 34, r: [0, 26, 0, 0], face: [46, 0, 15], tag: [-20, 0] },
      { button: "r", x: 132, y: 58, w: 172, h: 34, r: [0, 26, 0, 0], face: [36, 0, 15], tag: [-30, 0] },
      round("plus", 72, 104, 36),
      round("x", 140, 116, 44),
      round("y", 96, 160, 44),
      round("a", 184, 160, 44),
      round("b", 140, 204, 44),
      round("home", 72, 368, 36),
      square("c", 156, 368),
      { button: "rightSr", x: 27, y: 166, w: 28, h: 76, r: [0, 0, 0, 0], face: [0, -17, 11], tag: [0, 11], grow: "right" },
      { button: "rightSl", x: 27, y: 318, w: 28, h: 76, r: [0, 0, 0, 0], face: [0, -17, 11], tag: [0, 11], grow: "right" },
    ],
  },
};

/** 摇杆外圈和帽子的半径。推向四边的键在两者之间，`reach` 是离中心多远，`aside` 是标签要让开时再往外多少。 */
export const STICK = { ring: 54, cap: 19, reach: 36, aside: 20 } as const;

/** 四角各自圆角的矩形，中心在原点。 */
export function outline({ w, h, r: [tl, tr, br, bl] }: Pick<KeyShape, "w" | "h" | "r">): string {
  const corner = (radius: number, dx: number, dy: number) => (radius ? `a${radius} ${radius} 0 0 1 ${dx} ${dy}` : "");
  return [
    `M${-w / 2 + tl} ${-h / 2}`,
    `h${w - tl - tr}`, corner(tr, tr, tr),
    `v${h - tr - br}`, corner(br, -br, br),
    `h${-(w - br - bl)}`, corner(bl, -bl, -bl),
    `v${-(h - bl - tl)}`, corner(tl, tl, -tl),
    "z",
  ].join("");
}

// ---- 悬浮窗 ----

/**
 * 悬浮窗的大票上印的半个手柄，画在 190 × 218 里。只看按没按，不用写键位，所以键画得大而密：
 * 大的两组占一条对角线，小键在另一条上，SL、SR 在里侧的滑轨上。肩键另有四枚小票。
 */
export const STAMP = { width: 190, height: 218 } as const;
/** 滑轨有多宽，紧贴里侧的边。 */
export const STAMP_RAIL = 14;

export interface StampKey {
  readonly button: ControllerButton;
  /** 中心，外形和字都以它为原点。 */
  readonly x: number;
  readonly y: number;
  readonly shape: string;
  /** 外形转多少度，用于方向键。 */
  readonly turn?: number;
  /** 印的字有多高。没有的只靠位置和外形分辨。 */
  readonly face?: number;
}
export interface StampLayout {
  readonly stick: { readonly x: number; readonly y: number; readonly press: "ls" | "rs" };
  /** 十字键底下的圆盘。 */
  readonly dish?: { readonly x: number; readonly y: number; readonly r: number };
  readonly keys: readonly StampKey[];
}

const disc = (r: number) => `M${-r} 0a${r} ${r} 0 1 1 ${r * 2} 0a${r} ${r} 0 1 1 ${-r * 2} 0Z`;
const plate = (w: number, h: number) => `M${-w / 2} ${-h / 2}h${w}v${h}h${-w}Z`;
/** 十字键的一条边，朝上，尖头向外。 */
const ARM = "M0-41 16-26V-9H-16V-26Z";
const cross = (x: number, y: number): readonly StampKey[] =>
  (["up", "right", "down", "left"] as const).map((button, i) => ({ button, x, y, shape: ARM, turn: i * 90 }));
const letters = (x: number, y: number): readonly StampKey[] =>
  ([["x", 0, -1], ["a", 1, 0], ["b", 0, 1], ["y", -1, 0]] as const).map(([button, dx, dy]) => ({
    button, x: x + dx * 37, y: y + dy * 37, shape: disc(24), face: 21,
  }));

/** 左边大票上空着的一处，在摇杆、减号键和十字键之间。模拟设备的标记贴在这里，不挡按键。 */
export const STAMP_BLANK = { x: 143, y: 83 } as const;
/** 摇杆底座的半径，和摇杆帽的半径。 */
export const STAMP_STICK = { well: 45, cap: 28 } as const;
export const STAMPS: Record<StickSide, StampLayout> = {
  left: {
    stick: { x: 62, y: 64, press: "ls" },
    dish: { x: 114, y: 162, r: 47 },
    keys: [
      { button: "minus", x: 148, y: 32, shape: disc(16), face: 16 },
      ...cross(114, 162),
      { button: "capture", x: 38, y: 176, shape: plate(28, 28), face: 14 },
      { button: "leftSl", x: 183, y: 72, shape: plate(8, 44) },
      { button: "leftSr", x: 183, y: 146, shape: plate(8, 44) },
    ],
  },
  right: {
    stick: { x: 67, y: 164, press: "rs" },
    keys: [
      { button: "plus", x: 42, y: 32, shape: disc(16), face: 16 },
      ...letters(118, 73),
      { button: "home", x: 150, y: 150, shape: disc(16), face: 17 },
      { button: "c", x: 150, y: 190, shape: plate(28, 28), face: 15 },
      { button: "rightSr", x: 7, y: 72, shape: plate(8, 44) },
      { button: "rightSl", x: 7, y: 146, shape: plate(8, 44) },
    ],
  },
};
