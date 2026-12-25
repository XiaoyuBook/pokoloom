import {
  BufferAttribute,
  type BufferGeometry,
  ExtrudeGeometry,
  Shape as Contour,
  Vector2,
} from "three";
import type { Pixels, Point2, Vec3 } from "../core";
import type { Mount } from "./shapes";
import { SKIN_SIDE } from "./Skins";
import { CARD } from "./world/propMaterial";
import { combine, finish, roundBox } from "./world/sculpt";

/** 白边的宽度，单位为图标边长的比例。 */
export const STANDEE_MARGIN = 0.045;
/** 图标四周留的空，白边因此不会超出贴图。 */
const PAD = 0.06;

/** 图标衬在白底上，作为立牌正反面的贴图。 */
export function standeeSkin({ width, height, data }: Pixels): Uint8ClampedArray {
  const out = new Uint8ClampedArray(SKIN_SIDE * SKIN_SIDE * 4).fill(255);
  const span = (1 + PAD * 2) * Math.max(width, height);
  const at = (v: number, length: number) => ((v + 0.5) / SKIN_SIDE) * span - (span - length) / 2;
  for (let y = 0; y < SKIN_SIDE; y++) {
    for (let x = 0; x < SKIN_SIDE; x++) {
      const [px, py] = [at(x, width) - 0.5, at(y, height) - 0.5];
      const [x0, y0] = [Math.floor(px), Math.floor(py)];
      const sum = [0, 0, 0];
      for (let j = 0; j < 2; j++) {
        for (let i = 0; i < 2; i++) {
          const [sx, sy] = [x0 + i, y0 + j];
          const weight = (i ? px - x0 : 1 - px + x0) * (j ? py - y0 : 1 - py + y0);
          const from = (sy * width + sx) * 4;
          const alpha =
            sx < 0 || sy < 0 || sx >= width || sy >= height ? 0 : data[from + 3]! / 255;
          for (let k = 0; k < 3; k++) {
            sum[k]! += weight * (alpha > 0 ? data[from + k]! * alpha + 255 * (1 - alpha) : 255);
          }
        }
      }
      out.set(sum, (y * SKIN_SIDE + x) * 4);
    }
  }
  return out;
}

/**
 * 按图标轮廓切出来的立牌：白边、带厚度。立着的有圆角底座，贴墙的薄而靠后，
 * 垂下来的用一根细绳吊在顶上。原点在占地的底面中心，正面朝 +z，不超出 `size`。
 */
export function standee(
  outline: readonly (readonly Point2[])[],
  icon: { readonly width: number; readonly height: number },
  size: Vec3,
  mount: Mount,
): BufferGeometry {
  const points = outline.flat();
  const [left, right] = extent(points.map((p) => p.x));
  const [top, bottom] = extent(points.map((p) => p.y));
  const bevel = 0.02;
  // 底座和吊绳占去的高度。
  const [base, cord] = [mount === "floor" ? 0.07 : 0, mount === "ceiling" ? 0.14 : 0];
  const room = { x: size.x - 0.06 - bevel * 2, y: size.y - base - cord - 0.04 - bevel * 2 };
  const scale = Math.min(room.x / (right - left), room.y / (bottom - top));
  const center = (left + right) / 2;
  const tall = (bottom - top) * scale;
  const floor = {
    floor: base + bevel - 0.01,
    wall: (size.y - tall) / 2,
    ceiling: size.y - cord - bevel - tall,
  }[mount];
  const contours = outline.map(
    (loop) =>
      new Contour(
        loop.map((p) => new Vector2((p.x - center) * scale, floor + (bottom - p.y) * scale)),
      ),
  );
  const depth = mount === "wall" ? 0.05 : 0.09;
  const board = new ExtrudeGeometry(contours, {
    depth,
    bevelEnabled: true,
    bevelThickness: 0.025,
    bevelSize: bevel,
    bevelSegments: 2,
  });
  board.translate(0, 0, mount === "wall" ? -size.z / 2 + 0.04 : -depth / 2);
  board.deleteAttribute("uv");
  board.clearGroups();

  // 正反面取图标的颜色，侧边是白的。
  const [position, normal] = [board.getAttribute("position"), board.getAttribute("normal")];
  const [color, paint] = [new Float32Array(position.count * 3), new Float32Array(position.count * 3)];
  const span = (1 + PAD * 2) * Math.max(icon.width, icon.height);
  for (let i = 0; i < position.count; i++) {
    if (Math.abs(normal.getZ(i)) > 0.99) {
      const px = position.getX(i) / scale + center;
      const py = bottom - (position.getY(i) - floor) / scale;
      color[i * 3] = (px + (span - icon.width) / 2) / span;
      color[i * 3 + 1] = (py + (span - icon.height) / 2) / span;
      paint[i * 3 + 2] = CARD;
    } else {
      color.fill(1, i * 3, i * 3 + 3);
    }
  }
  board.setAttribute("color", new BufferAttribute(color, 3));
  board.setAttribute("paint", new BufferAttribute(paint, 3));
  board.setIndex(Array.from({ length: position.count }, (_, i) => i));
  if (mount === "wall") return board;

  // 图案可能分成几块，每块都要接到底座或顶上，接在它正中那一列的边上。
  const blocks = outline.map((loop) => {
    const [from, to] = extent(loop.map((p) => p.x));
    const [high, low] = crossing(loop, (from + to) / 2);
    return {
      x: ((from + to) / 2 - center) * scale,
      wide: (to - from) * scale,
      top: (bottom - high) * scale + floor,
      foot: (bottom - low) * scale + floor,
    };
  });
  const bar = (x: number, wide: number, from: number, to: number, deep: number) =>
    roundBox([wide, to - from, deep], [x, (from + to) / 2, 0], 0.02);
  if (mount === "ceiling") {
    const plate = (x: number) => Math.min(0.26, size.x - 0.02 - Math.abs(x) * 2);
    return combine([
      board,
      ...blocks.flatMap(({ x, top: high }) => [
        finish(bar(x, 0.035, high - 0.04, size.y - 0.01, 0.035), { color: "#8a7f86" }),
        finish(bar(x, plate(x), size.y - 0.05, size.y, 0.26), { color: "#ffffff", tint: 0.55 }),
      ]),
    ]);
  }
  const width = Math.min(size.x - 0.1, Math.max(0.5, (right - left) * scale * 0.72));
  const plinth = roundBox([width, base, Math.min(size.z - 0.1, 0.44)], [0, base / 2, 0], 0.03);
  return combine([
    board,
    finish(plinth, { color: "#ffffff", tint: 0.55 }),
    ...blocks.map(({ x, wide, foot }) =>
      finish(bar(x, Math.min(0.3, wide * 0.4), 0, foot + 0.04, depth * 0.8), { color: "#ffffff" }),
    ),
  ]);
}

/** 一圈轮廓在 `x` 这一列的最高处和最低处，图标的 y 朝下。 */
function crossing(loop: readonly Point2[], x: number): [number, number] {
  return extent(
    loop.flatMap((a, i) => {
      const b = loop[(i + 1) % loop.length]!;
      return a.x <= x !== b.x <= x ? [a.y + ((x - a.x) / (b.x - a.x)) * (b.y - a.y)] : [];
    }),
  );
}

const extent = (values: readonly number[]): [number, number] =>
  values.reduce(([lo, hi], v) => [Math.min(lo, v), Math.max(hi, v)], [Infinity, -Infinity]);
