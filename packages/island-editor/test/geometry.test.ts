import * as fc from "fast-check";
import { describe, expect, it } from "vitest";
import {
  ROTATIONS,
  type Vec3,
  cellsOf,
  raycastCells,
  rotateBoxInside,
  rotateCell,
  vec,
} from "../src/core";

const size = fc.record({
  x: fc.integer({ min: 1, max: 5 }),
  y: fc.integer({ min: 1, max: 3 }),
  z: fc.integer({ min: 1, max: 5 }),
});
const text = (cells: Iterable<Vec3>) => [...cells].map((c) => `${c.x},${c.y},${c.z}`).sort();
const local = (s: Vec3) => [...cellsOf({ min: vec(0, 0, 0), size: s })];

describe("旋转", () => {
  it("顺时针：俯视时右侧的格转到近侧，近侧的格转到左侧", () => {
    // 3×1×2 的物件，+x 在右、+z 在近侧。
    expect(rotateCell(vec(2, 0, 0), vec(3, 1, 2), 90)).toEqual(vec(1, 0, 2));
    expect(rotateCell(vec(0, 0, 1), vec(3, 1, 2), 90)).toEqual(vec(0, 0, 0));
  });

  it("恰好铺满旋转后的占地，且四次 90° 回到原位", async () => {
    await fc.assert(
      fc.property(size, fc.constantFrom(...ROTATIONS), (s, rotation) => {
        const turned = rotation % 180 === 0 ? s : vec(s.z, s.y, s.x);
        expect(text(local(s).map((c) => rotateCell(c, s, rotation)))).toEqual(text(local(turned)));
        for (const cell of local(s)) {
          let at = cell;
          let box = s;
          for (let i = 0; i < rotation / 90; i++) {
            at = rotateCell(at, box, 90);
            box = vec(box.z, box.y, box.x);
          }
          expect(at).toEqual(rotateCell(cell, s, rotation));
        }
      }),
    );
  });

  it("成组旋转与逐格旋转结果相同", async () => {
    await fc.assert(
      fc.property(size, size, size, (min, inner, extra) => {
        const box = { min, size: inner };
        const outer = vec(
          min.x + inner.x + extra.x,
          min.y + inner.y + extra.y,
          min.z + inner.z + extra.z,
        );
        const cells = [...cellsOf(box)].map((c) => rotateCell(c, outer, 90));
        expect(text(cellsOf(rotateBoxInside(box, outer)))).toEqual(text(cells));
      }),
    );
  });
});

describe("射线拾取", () => {
  it("命中的格与逐格求交的最近结果相同", async () => {
    const grid = vec(5, 4, 5);
    const coord = fc.double({ min: -8, max: 12, noNaN: true });
    const target = fc.double({ min: 0.05, max: 3.95, noNaN: true });
    await fc.assert(
      fc.property(
        fc.record({ x: coord, y: coord, z: coord }),
        fc.record({ x: target, y: target, z: target }),
        fc.uniqueArray(fc.integer({ min: 0, max: 99 }), { maxLength: 30 }),
        (origin, aim, filled) => {
          const d = vec(aim.x - origin.x, aim.y - origin.y, aim.z - origin.z);
          fc.pre(Math.hypot(d.x, d.y, d.z) > 0.1);
          const solid = new Set(filled);
          const key = (x: number, y: number, z: number) => x + 5 * (z + 5 * y);
          const enter = (c: Vec3) => {
            let near = 0;
            let far = Infinity;
            for (const k of ["x", "y", "z"] as const) {
              const a = (c[k] - origin[k]) / d[k];
              const b = (c[k] + 1 - origin[k]) / d[k];
              if (d[k] === 0) {
                if (origin[k] < c[k] || origin[k] >= c[k] + 1) return null;
                continue;
              }
              near = Math.max(near, Math.min(a, b));
              far = Math.min(far, Math.max(a, b));
            }
            // 擦边的结果取决于舍入，不作要求。
            return far - near > 1e-5 ? near : null;
          };
          const expected = local(grid)
            .filter((c) => solid.has(key(c.x, c.y, c.z)))
            .map((c) => enter(c))
            .filter((t) => t !== null)
            .sort((a, b) => a - b)[0];
          const hit = raycastCells(origin, d, grid, (x, y, z) =>
            solid.has(key(x, y, z)) ? vec(x, y, z) : undefined,
          );
          if (expected === undefined) {
            if (hit) expect(enter(hit)).toBeNull();
          } else {
            expect(hit).toBeDefined();
            const t = enter(hit!);
            if (t !== null) expect(t).toBeCloseTo(expected, 4);
          }
        },
      ),
      { numRuns: 500 },
    );
  });
});
