import { type BufferGeometry, type Color, SRGBColorSpace } from "three";
import type { Vec3 } from "../../core";
import { BUILD, type Shape } from "./kinds";
import { type Builder, type Plain, withSimpleBoxes } from "./model";

export { BUILD, LEAFY, LUMINOUS, type Mount, OVERHANGING, type Shape, type ShapeKind, VIVID } from "./kinds";
export { defaultAccent, defaultColor, shapeOf } from "./names";

/** 确定了纹理的形体。相同的物件共用一份几何体。 */
export interface Solid extends Shape {
  readonly tile: NonNullable<Shape["tile"]>;
}
/** 名称里没写材质的，颜色像木头就画木纹，否则不画纹理。 */
export function solid(shape: Shape, color: Color): Solid {
  const { h, s, l } = color.getHSL({ h: 0, s: 0, l: 0 }, SRGBColorSpace);
  const wooden = h > 0.045 && h < 0.13 && s > 0.2 && l < 0.72;
  return { ...shape, tile: shape.tile ?? (wooden ? "plank" : "plain") };
}
export const shapeKey = ({ kind, tile, roofing }: Solid, { x, y, z }: Vec3, simple = false): string =>
  `${kind}:${tile}:${roofing ?? ""}:${x}x${y}x${z}${simple ? ":s" : ""}`;

/** 细节随尺寸增加到这么多格为止，再大就整体放大。目录里的尺寸没有上限，面数得有。 */
const DETAILED = 16;

export function buildShape(
  { kind, tile, roofing }: Solid,
  { x, y, z }: Vec3,
  simple: Plain = false,
): BufferGeometry {
  const build: Builder = BUILD[kind];
  const [w, h, d] = [Math.min(x, DETAILED), Math.min(y, DETAILED), Math.min(z, DETAILED)];
  const g = withSimpleBoxes(simple, () => build({ w, h, d }, tile, roofing)).scale(x / w, y / h, z / d);
  // 根和石头底部埋进地里的一截压平到地面，放在半空中时下面不会露出来。
  const position = g.getAttribute("position");
  for (let i = 0; i < position.count; i++) {
    if (position.getY(i) < 0) position.setY(i, 0);
  }
  return g;
}
