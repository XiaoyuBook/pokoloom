import { Color } from "three";

/** 界面线程共用的颜色变量与默认值。 */
const DEFAULTS = {
  bg: "#12181b",
  surface: "#1a2226",
  "surface-2": "#222c31",
  text: "#e6ece9",
  muted: "#8fa09c",
  border: "#2e3b40",
  accent: "#4fb39a",
  plan: "#e6b450",
  danger: "#e5484d",
} as const;
export type PaletteName = keyof typeof DEFAULTS;
export type Palette = Record<PaletteName, Color>;

export function readPalette(element: Element): Palette {
  const style = getComputedStyle(element);
  // 借 canvas 解析颜色，oklch()、color-mix() 等写法也能识别。
  const context = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
  const read = (name: PaletteName): Color => {
    const value = style.getPropertyValue(`--pl-${name}`).trim() || DEFAULTS[name];
    if (!context) return new Color(DEFAULTS[name]);
    context.fillStyle = DEFAULTS[name];
    context.fillStyle = value;
    context.fillRect(0, 0, 1, 1);
    const [r, g, b] = context.getImageData(0, 0, 1, 1).data;
    return new Color().setRGB(r! / 255, g! / 255, b! / 255, "srgb");
  };
  return Object.fromEntries(
    Object.keys(DEFAULTS).map((k) => [k, read(k as PaletteName)]),
  ) as Palette;
}
