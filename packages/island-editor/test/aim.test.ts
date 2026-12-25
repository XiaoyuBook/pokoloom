import * as fc from "fast-check";
import { describe, expect, it } from "vitest";
import {
  type Box,
  PLOT_SIDE,
  Plan,
  type Vec3,
  aimAt,
  add,
  cellsOf,
  contains,
  overlaps,
  plotAround,
  plotHolds,
  seat,
  standingOn,
  sub,
  supportBelow,
  vec,
  wholePlot,
} from "../src/core";
import { sampleCatalog, smallTerrain } from "./helpers";

const HEIGHT = 8;
const MIN = vec(4, 2, 1);
/** 一小块地形，上面随意摆着几件东西。 */
const smallPlan: fc.Arbitrary<Plan> = smallTerrain(6, 4).chain((terrain) =>
  fc
    .array(
      fc.record({
        placeableId: fc.constantFrom("blk_brick", "furn_bench_2x1x1", "decor_stone_dup"),
        x: fc.integer({ min: 0, max: terrain.width - 1 }),
        y: fc.integer({ min: 0, max: HEIGHT - 1 }),
        z: fc.integer({ min: 0, max: terrain.depth - 1 }),
      }),
      { maxLength: 10 },
    )
    .map((wishes) => {
      const bounds = { min: MIN, size: vec(terrain.width, HEIGHT, terrain.depth) };
      const plan = new Plan(sampleCatalog, bounds, [], undefined, undefined, terrain);
      for (const { placeableId, x, y, z } of wishes) {
        plan.commit([], [{ placeableId, at: add(vec(x, y, z), MIN), rotation: 0 }]);
      }
      return plan;
    }),
);
/** 0 到 1 之间均匀分布。 */
const unit = fc.noBias(fc.integer({ min: 0, max: 999_999 })).map((v) => (v + 0.5) / 1e6);
const local = (plan: Plan) => cellsOf({ min: vec(0, 0, 0), size: plan.bounds.size });

/**
 * 射线进入单格 `c` 的距离与穿过的面，没有穿过时为 null。
 * 正好擦过棱边时两种算法的取舍可以不同，这样的射线不拿来比较。
 */
function enter(origin: Vec3, dir: Vec3, c: Vec3): { t: number; face: Vec3 } | null {
  const spans = (["x", "y", "z"] as const).map((k) => {
    const [a, b] = [(c[k] - origin[k]) / dir[k], (c[k] + 1 - origin[k]) / dir[k]];
    return { k, near: Math.min(a, b), far: Math.max(a, b) };
  });
  const [last, before] = spans.toSorted((a, b) => b.near - a.near);
  const far = Math.min(...spans.map((s) => s.far));
  if (last!.near < 0 || far < last!.near - GRAZE) return null;
  fc.pre(far > last!.near + GRAZE && last!.near > before!.near + GRAZE);
  return { t: last!.near, face: { ...vec(0, 0, 0), [last!.k]: dir[last!.k] > 0 ? -1 : 1 } };
}
const GRAZE = 1e-5;

describe("指针指着哪里", () => {
  it("与逐格求交的结果一致：物件、地面、水面和底面谁在前面就是谁", async () => {
    let hits = 0;
    await fc.assert(
      fc.property(
        smallPlan,
        fc.tuple(unit, unit, unit),
        fc.tuple(unit, unit, unit),
        fc.constantFrom(Infinity, 2, 4),
        fc.constantFrom(0, 1),
        (plan, from, to, ceiling, odd) => {
          const { size } = plan.bounds;
          const { terrain } = plan;
          // 从上方和四周往格子里看。
          const target = vec(to[0] * size.x, to[1] * size.y, to[2] * size.z);
          const origin = vec(
            from[0] * 40 - 20 + size.x / 2,
            size.y + 0.5 + from[1] * 12,
            from[2] * 40 - 20 + size.z / 2,
          );
          const dir = sub(target, origin);
          fc.pre(Math.min(Math.abs(dir.x), Math.abs(dir.y), Math.abs(dir.z)) > 1e-3);
          const visible = (piece: { id: number }) => piece.id % 2 === odd;

          const seen = [...local(plan)].flatMap((c) => {
            const piece = plan.pieceAt(add(c, MIN));
            const shown = piece && visible(piece) ? piece : null;
            const open = !shown && c.y < ceiling;
            const land = open && terrain.solid(c.x, c.y, c.z);
            const water = open && !land && c.y === terrain.waterAt(c.x, c.z) - 1;
            const hit = shown || land || water ? enter(origin, dir, c) : null;
            return hit ? [{ ...hit, c, piece: shown, water }] : [];
          });
          // 底面朝上，正好在第 0 层下面。
          const t = -origin.y / dir.y;
          const [fx, fz] = [origin.x + dir.x * t, origin.z + dir.z * t];
          for (const at of [fx, fz]) fc.pre(Math.abs(at - Math.round(at)) > GRAZE);
          if (fx >= 0 && fz >= 0 && fx < size.x && fz < size.z) {
            const c = vec(Math.floor(fx), -1, Math.floor(fz));
            seen.push({ t, face: vec(0, 1, 0), c, piece: null, water: false });
          }
          seen.sort((a, b) => a.t - b.t);
          const [first] = seen;

          const aim = aimAt(plan, origin, dir, visible, ceiling);
          if (!first) {
            expect(aim).toBeNull();
            return;
          }
          hits++;
          const solid = add(first.c, MIN);
          const face = first.water ? vec(0, 1, 0) : first.face;
          expect(aim).toEqual({
            piece: first.piece,
            solid,
            free: first.water ? solid : add(solid, face),
            face,
          });
        },
      ),
      { numRuns: 1500 },
    );
    expect(hits).toBeGreaterThan(500);
  });

  it("贴着哪个面放，就紧挨着哪个面，另外两个方向居中", async () => {
    const faces = [vec(1, 0, 0), vec(-1, 0, 0), vec(0, 1, 0), vec(0, -1, 0), vec(0, 0, 1), vec(0, 0, -1)];
    const side = fc.integer({ min: 1, max: 6 });
    await fc.assert(
      fc.property(fc.constantFrom(...faces), side, side, side, (face, w, h, d) => {
        const solid = vec(10, 10, 10);
        const cell = add(solid, face);
        const box: Box = { min: seat(cell, face, vec(w, h, d)), size: vec(w, h, d) };
        const one = vec(1, 1, 1);
        expect(contains(box, { min: cell, size: one })).toBe(true);
        expect(overlaps(box, { min: solid, size: one })).toBe(false);
        for (const k of ["x", "z"] as const) {
          const [before, after] = [cell[k] - box.min[k], box.min[k] + box.size[k] - 1 - cell[k]];
          if (face[k] === 0) expect(after - before === 0 || after - before === 1).toBe(true);
        }
        // 贴着侧面时从指着的高度往上长。
        if (face.y === 0) expect(box.min.y).toBe(cell.y);
      }),
    );
  });

  it("往下找得到落脚处：悬空物件下方最高的地面或屋顶", async () => {
    await fc.assert(
      fc.property(smallPlan, fc.tuple(unit, unit, unit), fc.integer({ min: 1, max: 3 }), (plan, at, wide) => {
        const { size } = plan.bounds;
        const { terrain } = plan;
        const cell = vec(
          Math.floor(at[0] * size.x * 0.999),
          Math.floor(at[1] * size.y * 0.999),
          Math.floor(at[2] * size.z * 0.999),
        );
        const box = {
          min: add(cell, MIN),
          size: vec(Math.min(wide, size.x - cell.x), 1, Math.min(wide, size.z - cell.z)),
        };
        let expected = 0;
        for (let z = cell.z; z < cell.z + box.size.z; z++) {
          for (let x = cell.x; x < cell.x + box.size.x; x++) {
            for (let y = 1; y <= cell.y; y++) {
              const filled = plan.pieceAt(add(vec(x, y - 1, z), MIN));
              if (filled || y <= terrain.standing(x, z)) expected = Math.max(expected, y);
            }
          }
        }
        expect(supportBelow(plan, box)).toBe(expected + MIN.y);
      }),
    );
  });

  it("一列里能放东西的高度：再往上全空，再往下就碰到东西", async () => {
    await fc.assert(
      fc.property(smallPlan, (plan) => {
        const { size } = plan.bounds;
        for (let z = 0; z < size.z; z++) {
          for (let x = 0; x < size.x; x++) {
            const filled = (y: number) => !!plan.pieceAt(add(vec(x, y, z), MIN));
            const ground = plan.terrain.standing(x, z);
            let y = size.y;
            while (y > ground && !filled(y - 1)) y--;
            expect(standingOn(plan, x + MIN.x, z + MIN.z)).toBe(y < size.y ? y + MIN.y : null);
          }
        }
        expect(standingOn(plan, MIN.x - 1, MIN.z)).toBeNull();
      }),
    );
  });
});

describe("地块", () => {
  const bounds = { min: vec(5, 0, -20), size: vec(160, 64, 120) };

  it("不管点在哪里，地块都完整地落在范围内，并且包含点到的位置", async () => {
    const wide = fc.double({ min: -100, max: 300, noNaN: true });
    await fc.assert(
      fc.property(wide, wide, (x, z) => {
        const plot = plotAround(bounds, x, z);
        expect([plot.width, plot.depth]).toEqual([PLOT_SIDE, PLOT_SIDE]);
        const box = { min: vec(plot.x, 0, plot.z), size: vec(PLOT_SIDE, 64, PLOT_SIDE) };
        expect(contains(bounds, box)).toBe(true);
        expect(plotHolds(plot, box)).toBe(true);
        const inside = x >= 5 && z >= -20 && x < 165 && z < 100;
        if (!inside) return;
        expect(x >= plot.x && x <= plot.x + PLOT_SIDE).toBe(true);
        expect(z >= plot.z && z <= plot.z + PLOT_SIDE).toBe(true);
      }),
    );
  });

  it("小规划整个就是一块地，大规划要先选地块", () => {
    const of = (x: number, z: number) => wholePlot({ min: vec(1, 0, 2), size: vec(x, 4, z) });
    expect(of(24, 48)).toEqual({ x: 1, z: 2, width: 24, depth: 48 });
    expect(of(49, 10)).toBeNull();
    expect(of(10, 49)).toBeNull();
  });
});

