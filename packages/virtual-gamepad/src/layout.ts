import type { ControllerButton, StickSide } from "./client.ts";

/** 手柄图的版面，悬浮窗和键位图共用。每侧宽 240、高 400，两侧的滑轨相接时右侧从 224 开始。 */
export const HALF = { width: 240, height: 400 } as const;
export const JOIN = 224;

/** 中心、大小和圆角，圆角依次为左上、右上、右下、左下。 */
export interface KeyShape {
  readonly button: ControllerButton;
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
  readonly r: readonly [number, number, number, number];
}
export interface HalfLayout {
  readonly body: string;
  readonly rail: string;
  readonly stick: { readonly x: number; readonly y: number; readonly press: "ls" | "rs" };
  readonly keys: readonly KeyShape[];
}

const round = (button: ControllerButton, x: number, y: number, d: number): KeyShape => ({
  button, x, y, w: d, h: d, r: [d / 2, d / 2, d / 2, d / 2],
});
const square = (button: ControllerButton, x: number, y: number): KeyShape => ({
  button, x, y, w: 34, h: 34, r: [8, 8, 8, 8],
});
const rail = (button: ControllerButton, x: number, y: number): KeyShape => ({
  button, x, y, w: 24, h: 72, r: [6, 6, 6, 6],
});

export const STICK_RADIUS = 52;
export const HALVES: Record<StickSide, HalfLayout> = {
  left: {
    body: "M96 80H194V396H96A84 84 0 0 1 12 312V164A84 84 0 0 1 96 80Z",
    rail: "M194 100H232V376H194Z",
    stick: { x: 92, y: 158, press: "ls" },
    keys: [
      { button: "zl", x: 118, y: 19, w: 152, h: 34, r: [26, 6, 6, 6] },
      { button: "l", x: 108, y: 58, w: 172, h: 34, r: [22, 6, 6, 6] },
      round("minus", 168, 106, 36),
      round("up", 104, 238, 44),
      round("left", 60, 282, 44),
      round("right", 148, 282, 44),
      round("down", 104, 326, 44),
      square("capture", 164, 362),
      rail("leftSl", 213, 168),
      rail("leftSr", 213, 308),
    ],
  },
  right: {
    body: "M144 80H46V396H144A84 84 0 0 0 228 312V164A84 84 0 0 0 144 80Z",
    rail: "M46 100H8V376H46Z",
    stick: { x: 128, y: 294, press: "rs" },
    keys: [
      { button: "zr", x: 122, y: 19, w: 152, h: 34, r: [6, 26, 6, 6] },
      { button: "r", x: 132, y: 58, w: 172, h: 34, r: [6, 22, 6, 6] },
      round("plus", 72, 106, 36),
      round("x", 140, 124, 44),
      round("y", 96, 168, 44),
      round("a", 184, 168, 44),
      round("b", 140, 212, 44),
      round("home", 74, 364, 34),
      square("c", 126, 370),
      rail("rightSr", 27, 168),
      rail("rightSl", 27, 308),
    ],
  },
};

/** 四角各自圆角的矩形。 */
export function outline({ x, y, w, h, r: [tl, tr, br, bl] }: KeyShape): string {
  const corner = (radius: number, dx: number, dy: number) => `a${radius} ${radius} 0 0 1 ${dx} ${dy}`;
  return [
    `M${x - w / 2 + tl} ${y - h / 2}`,
    `h${w - tl - tr}`, corner(tr, tr, tr),
    `v${h - tr - br}`, corner(br, -br, br),
    `h${-(w - br - bl)}`, corner(bl, -bl, -bl),
    `v${-(h - bl - tl)}`, corner(tl, tl, -tl),
    "z",
  ].join("");
}

/** 半个手柄的外形，连同伸出去的肩键。 */
export function silhouette(side: StickSide): string {
  const { body, rail, keys } = HALVES[side];
  return [body, rail, ...keys.filter((key) => key.y < 80).map(outline)].join("");
}
