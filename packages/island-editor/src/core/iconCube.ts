import type { Pixels } from "./iconColor";

// 方块图标都从同一个角度画成：左前方略高处，看得到正面、左侧面和顶面。
// 按这个角度把正面和顶面展开成正方形，就能铺到三维方块上。

type Point = readonly [number, number];
type Quad = readonly [Point, Point, Point, Point];

/** 图标边长为 72 时各面的四个角，从展开后的左上角起顺时针。 */
const DESIGN = 72;
const FRONT: Quad = [
  [24, 26.5],
  [63, 22],
  [62.5, 58.5],
  [24.5, 64.5],
];
const TOP: Quad = [
  [12.5, 15],
  [47.5, 11],
  [61.5, 21.5],
  [24.5, 26],
];
const OUTLINE: readonly Point[] = [
  [14, 11.7],
  [46.7, 8.7],
  [63.3, 22],
  [62.7, 56.7],
  [57.5, 60.3],
  [25, 65],
  [9.5, 49.5],
  [9.5, 16.3],
];
/** 四边各裁掉一点，去掉描边和圆角。 */
const INSET = 0.075;

export interface CubeFaces {
  readonly size: number;
  /** 每个像素依次为红、绿、蓝、不透明度，从左上角起逐行排列。 */
  readonly side: Uint8ClampedArray;
  readonly top: Uint8ClampedArray;
}

/** 图标画的是一整个方块时，取出它的正面和顶面，否则返回 null。 */
export function cubeFaces(icon: Pixels, size: number): CubeFaces | null {
  if (icon.width !== icon.height || !fillsCube(icon)) return null;
  return { size, side: unfold(icon, FRONT, size), top: unfold(icon, TOP, size) };
}

/** 轮廓与标准方块的轮廓一致。 */
function fillsCube(icon: Pixels): boolean {
  const { width, height, data } = icon;
  const scale = DESIGN / width;
  let [inside, filled, spilled] = [0, 0, 0];
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const margin = clearance((x + 0.5) * scale, (y + 0.5) * scale);
      const opaque = data[(y * width + x) * 4 + 3]! > 127;
      if (margin > 1.5) {
        inside++;
        if (opaque) filled++;
      } else if (margin < -2 && opaque) {
        spilled++;
      }
    }
  }
  return filled >= inside * 0.985 && spilled <= inside * 0.015;
}

/** 点到轮廓的距离，在轮廓里为正。轮廓是凸的，取离各条边最近的一侧即可。 */
function clearance(x: number, y: number): number {
  let least = Infinity;
  OUTLINE.forEach(([ax, ay], i) => {
    const [bx, by] = OUTLINE[(i + 1) % OUTLINE.length]!;
    const [ex, ey] = [bx - ax, by - ay];
    least = Math.min(least, (ex * (y - ay) - ey * (x - ax)) / Math.hypot(ex, ey));
  });
  return least;
}

function unfold(icon: Pixels, quad: Quad, size: number): Uint8ClampedArray {
  const out = new Uint8ClampedArray(size * size * 4);
  const [a, b, c, d] = quad;
  const at = (k: 0 | 1, u: number, v: number) =>
    (a[k] * (1 - u) + b[k] * u) * (1 - v) + (d[k] * (1 - u) + c[k] * u) * v;
  const span = 1 - INSET * 2;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const [u, v] = [INSET + ((x + 0.5) / size) * span, INSET + ((y + 0.5) / size) * span];
      sample(icon, (at(0, u, v) / DESIGN) * icon.width, (at(1, u, v) / DESIGN) * icon.height, out, (y * size + x) * 4);
    }
  }
  return out;
}

/** 双线性取色，透明处不参与。 */
function sample({ width, height, data }: Pixels, x: number, y: number, out: Uint8ClampedArray, to: number): void {
  const [x0, y0] = [Math.floor(x - 0.5), Math.floor(y - 0.5)];
  const [fx, fy] = [x - 0.5 - x0, y - 0.5 - y0];
  const sum = [0, 0, 0];
  let total = 0;
  for (let j = 0; j < 2; j++) {
    for (let i = 0; i < 2; i++) {
      const [px, py] = [Math.min(width - 1, Math.max(0, x0 + i)), Math.min(height - 1, Math.max(0, y0 + j))];
      const from = (py * width + px) * 4;
      const weight = (i ? fx : 1 - fx) * (j ? fy : 1 - fy) * (data[from + 3]! / 255);
      total += weight;
      for (let k = 0; k < 3; k++) sum[k]! += data[from + k]! * weight;
    }
  }
  for (let k = 0; k < 3; k++) out[to + k] = total > 0 ? sum[k]! / total : 255;
  out[to + 3] = 255;
}
