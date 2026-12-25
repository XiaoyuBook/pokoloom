import * as fc from "fast-check";
import { Box3, type BufferGeometry } from "three";
import { describe, expect, it } from "vitest";
import {
  type Pixels,
  type Point2,
  cubeFaces,
  distanceTransform,
  iconOutline,
  signedArea,
  vec,
} from "../src/core";
import { STANDEE_MARGIN, standee, standeeSkin } from "../src/render/standee";

type Corner = readonly [number, number];
type Rgb = readonly [number, number, number];

/** 点在不在多边形里，边上的点算哪边都行。 */
function within(loop: readonly Corner[], x: number, y: number): boolean {
  let inside = false;
  loop.forEach(([ax, ay], i) => {
    const [bx, by] = loop[(i + 1) % loop.length]!;
    if (ay > y !== by > y && x < ax + ((y - ay) / (by - ay)) * (bx - ax)) inside = !inside;
  });
  return inside;
}
const corners = (loop: readonly Point2[]) => loop.map((p): Corner => [p.x, p.y]);

/** 边长为 `side` 的图标，`paint` 给出每个像素的颜色，透明时为 null。坐标按 0 到 72 算。 */
function draw(side: number, paint: (x: number, y: number) => Rgb | null): Pixels {
  const data = new Uint8Array(side * side * 4);
  for (let y = 0; y < side; y++) {
    for (let x = 0; x < side; x++) {
      const color = paint(((x + 0.5) / side) * 72, ((y + 0.5) / side) * 72);
      if (color) data.set([...color, 255], (y * side + x) * 4);
    }
  }
  return { width: side, height: side, data };
}

// 一个从左前上方看过去的方块，每个面的四角各用一种颜色。
const FRONT: readonly Corner[] = [[24, 26], [63, 22], [62.7, 58], [25, 65]];
const TOP: readonly Corner[] = [[13, 13], [47, 9.5], [63, 22], [24, 26]];
const SILHOUETTE: readonly Corner[] = [
  [14, 11.7], [46.7, 8.7], [63.3, 22], [62.7, 56.7], [57.5, 60.3], [25, 65], [9.5, 49.5], [9.5, 16.3],
];
const QUARTERS: readonly Rgb[] = [[230, 40, 40], [40, 200, 60], [60, 80, 230], [240, 220, 40]];
/** 点在四边形的左上、右上、右下、左下哪一块。 */
function quarter(quad: readonly Corner[], x: number, y: number): number {
  const mid = ([ax, ay]: Corner, [bx, by]: Corner): Corner => [(ax + bx) / 2, (ay + by) / 2];
  const center = mid(mid(quad[0]!, quad[1]!), mid(quad[2]!, quad[3]!));
  return [0, 1, 2, 3].findIndex((i) => {
    const [before, after] = [quad[(i + 3) % 4]!, quad[(i + 1) % 4]!];
    return within([quad[i]!, mid(quad[i]!, after), center, mid(quad[i]!, before)], x, y);
  });
}
const cube = (side: number) =>
  draw(side, (x, y) => {
    if (!within(SILHOUETTE, x, y)) return null;
    if (within(FRONT, x, y)) return QUARTERS[Math.max(0, quarter(FRONT, x, y))]!;
    if (within(TOP, x, y)) return QUARTERS[Math.max(0, quarter(TOP, x, y))]!;
    return [90, 90, 90];
  });

describe("距离变换", () => {
  it("与逐点比较的结果相同", async () => {
    const side = fc.integer({ min: 1, max: 12 });
    await fc.assert(
      fc.property(
        fc.tuple(side, side).chain(([w, h]) =>
          fc.tuple(fc.constant(w), fc.array(fc.boolean(), { minLength: w * h, maxLength: w * h })),
        ),
        ([w, marks]) => {
          const h = marks.length / w;
          const far = 1e12;
          const grid = Float64Array.from(marks, (m) => (m ? 0 : far));
          distanceTransform(grid, w, h);
          const expected = marks.map((_, i) =>
            marks.reduce((best, m, j) => {
              const [dx, dy] = [(i % w) - (j % w), Math.floor(i / w) - Math.floor(j / w)];
              return m ? Math.min(best, dx * dx + dy * dy) : best;
            }, far),
          );
          if (marks.some(Boolean)) expect([...grid]).toEqual(expected);
          else expect(Math.min(...grid)).toBe(far);
        },
      ),
    );
  });
});

describe("从图标取方块的面", () => {
  it.each([48, 72, 128, 200])("边长 %i：正面和顶面展开后四角各在原位，没有透明的地方", (side) => {
    const faces = cubeFaces(cube(side), 32)!;
    for (const face of [faces.side, faces.top]) {
      const at = (x: number, y: number) => [...face.slice((y * 32 + x) * 4, (y * 32 + x) * 4 + 4)];
      // 从左上角起顺时针。
      const found = [at(6, 6), at(25, 6), at(25, 25), at(6, 25)];
      expect(found).toEqual(QUARTERS.map((c) => [...c, 255]));
      expect(face.every((v, i) => i % 4 !== 3 || v === 255)).toBe(true);
    }
  });

  it("画的不是一整个方块时不取", () => {
    const shapes: Record<string, (x: number, y: number) => boolean> = {
      圆球: (x, y) => Math.hypot(x - 36, y - 36) < 28,
      扁板: (x, y) => within(SILHOUETTE, x, y) && y > 40,
      缺角的方块: (x, y) => within(SILHOUETTE, x, y) && !(x > 44 && y < 34),
      带把手的方块: (x, y) => within(SILHOUETTE, x, y) || (x > 62 && x < 71 && y > 26 && y < 46),
      空图: () => false,
    };
    for (const [name, covers] of Object.entries(shapes)) {
      expect(cubeFaces(draw(72, (x, y) => (covers(x, y) ? [200, 80, 40] : null)), 16), name).toBeNull();
    }
    expect(cubeFaces({ width: 72, height: 70, data: new Uint8Array(72 * 70 * 4).fill(255) }, 16)).toBeNull();
  });
});

const SIDE = 40;
/** 几个方框拼成的图案，可能相连、分开或带孔。 */
const blots = fc
  .array(
    fc.record({
      x: fc.integer({ min: 0, max: SIDE - 6 }),
      y: fc.integer({ min: 0, max: SIDE - 6 }),
      w: fc.integer({ min: 4, max: 24 }),
      h: fc.integer({ min: 4, max: 24 }),
      hollow: fc.boolean(),
    }),
    { minLength: 1, maxLength: 5 },
  )
  .map((rects) => {
    const data = new Uint8Array(SIDE * SIDE * 4);
    for (const { x, y, w, h, hollow } of rects) {
      for (let j = y; j < Math.min(SIDE, y + h); j++) {
        for (let i = x; i < Math.min(SIDE, x + w); i++) {
          const rim = Math.min(i - x, j - y, x + w - 1 - i, y + h - 1 - j) < 2;
          if (!hollow || rim) data.set([200, 120, 60, 255], (j * SIDE + i) * 4);
        }
      }
    }
    return { width: SIDE, height: SIDE, data };
  });

describe("图标轮廓", () => {
  it("图案全在轮廓里，轮廓只向外扩出规定的宽度，圈内的孔填平", async () => {
    await fc.assert(
      fc.property(blots, fc.constantFrom(1, 2, 3.5), (icon, margin) => {
        const loops = iconOutline(icon, margin);
        expect(loops.length).toBeGreaterThan(0);
        for (const loop of loops) {
          expect(loop.length).toBeGreaterThan(2);
          expect(signedArea(loop)).toBeGreaterThan(0);
        }
        const covered = (x: number, y: number) => loops.some((l) => within(corners(l), x, y));

        const pad = 6;
        const w = SIDE + pad * 2;
        const away = new Float64Array(w * w).fill(1e12);
        for (let y = 0; y < SIDE; y++) {
          for (let x = 0; x < SIDE; x++) {
            if (icon.data[(y * SIDE + x) * 4 + 3]) away[(y + pad) * w + x + pad] = 0;
          }
        }
        distanceTransform(away, w, w);
        // 从图外走得到、又离图案够远的地方，才应当在轮廓外。
        const outside = new Set([0]);
        const queue = [0];
        for (let at = queue.pop(); at !== undefined; at = queue.pop()) {
          const [x, y] = [at % w, Math.floor(at / w)];
          for (const [nx, ny] of [[x + 1, y], [x - 1, y], [x, y + 1], [x, y - 1]] as const) {
            const to = ny * w + nx;
            if (nx < 0 || ny < 0 || nx >= w || ny >= w || outside.has(to)) continue;
            if (Math.sqrt(away[to]!) <= margin + 0.8) continue;
            outside.add(to);
            queue.push(to);
          }
        }
        for (let y = 0; y < w; y++) {
          for (let x = 0; x < w; x++) {
            const [px, py] = [x - pad + 0.5, y - pad + 0.5];
            const distance = Math.sqrt(away[y * w + x]!);
            if (distance === 0) expect(covered(px, py)).toBe(true);
            if (outside.has(y * w + x)) expect(covered(px, py)).toBe(false);
          }
        }
      }),
      { numRuns: 60 },
    );
  });

  it("零星的杂点不描，空图没有轮廓", () => {
    const icon = draw(72, (x, y) => (Math.hypot(x - 40, y - 40) < 16 ? [90, 160, 90] : null));
    (icon.data as Uint8Array).set([90, 160, 90, 255], (3 * 72 + 3) * 4);
    expect(iconOutline(icon, 0.6)).toHaveLength(1);
    expect(iconOutline(draw(16, () => null), 1)).toEqual([]);
  });
});

describe("立牌", () => {
  const side = fc.integer({ min: 1, max: 4 });
  const bounds = (g: BufferGeometry) => new Box3().setFromBufferAttribute(g.getAttribute("position") as never);
  /** 左右分开的两块，正中是空的。底座的柱子曾经在这里算出 NaN。 */
  const pair = draw(SIDE, (x) => (Math.abs(x - 36) > 12 && Math.abs(x - 36) < 30 ? [90, 120, 200] : null));
  const icons = fc.oneof({ weight: 1, arbitrary: fc.constant(pair) }, { weight: 5, arbitrary: blots });

  it("不管立着、贴墙还是吊着，都不超出占地", async () => {
    await fc.assert(
      fc.property(icons, side, side, side, fc.constantFrom("floor", "wall", "ceiling" as const), (icon, w, h, d, mount) => {
        const outline = iconOutline(icon, STANDEE_MARGIN * SIDE);
        const geometry = standee(outline, icon, vec(w, h, d), mount);
        const { min, max } = bounds(geometry);
        const e = 1e-5;
        expect(min.x).toBeGreaterThanOrEqual(-w / 2 - e);
        expect(max.x).toBeLessThanOrEqual(w / 2 + e);
        expect(min.y).toBeGreaterThanOrEqual(-e);
        expect(max.y).toBeLessThanOrEqual(h + e);
        expect(min.z).toBeGreaterThanOrEqual(-d / 2 - e);
        expect(max.z).toBeLessThanOrEqual(d / 2 + e);
        // 立着的踩在地上，吊着的挂到顶，贴墙的靠着背面。
        if (mount === "floor") expect(min.y).toBeCloseTo(0, 5);
        if (mount === "ceiling") expect(max.y).toBeCloseTo(h, 5);
        if (mount === "wall") expect(min.z).toBeLessThan(-d / 2 + 0.05);
        for (const name of ["position", "normal", "color", "paint"]) {
          expect([...geometry.getAttribute(name).array].every(Number.isFinite), name).toBe(true);
        }
        geometry.dispose();
      }),
      { numRuns: 80 },
    );
  });

  it("贴图里图案居中，四周和透明处是白的", () => {
    const skin = standeeSkin(draw(64, (x, y) => (Math.abs(x - 36) < 18 && Math.abs(y - 36) < 18 ? [200, 30, 40] : null)));
    const across = Math.sqrt(skin.length / 4);
    const at = (u: number, v: number) => {
      const i = (Math.floor(v * across) * across + Math.floor(u * across)) * 4;
      return [...skin.slice(i, i + 3)];
    };
    expect(at(0.5, 0.5)).toEqual([200, 30, 40]);
    for (const [u, v] of [[0.02, 0.5], [0.98, 0.5], [0.5, 0.02], [0.5, 0.98], [0.15, 0.15]] as const) {
      expect(at(u, v)).toEqual([255, 255, 255]);
    }
  });
});
