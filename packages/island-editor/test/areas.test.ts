import * as fc from "fast-check";
import { describe, expect, it } from "vitest";
import { Plan, builtAreas, demoIsland, landmarks, placeNear, plotAround, vec } from "../src/core";
import { sampleCatalog } from "./helpers";

type Column = readonly [x: number, z: number];
/** 在岛上每个位置的地面上放一块砖。 */
function build(columns: Iterable<Column>): Plan {
  const plan = Plan.island(sampleCatalog);
  for (const [x, z] of columns) {
    const at = vec(x, plan.terrain.standing(x, z), z);
    plan.commit([], [{ placeableId: "blk_brick", at, rotation: 0 }]);
  }
  return plan;
}
const total = (marks: readonly { count: number }[]) => marks.reduce((n, m) => n + m.count, 0);
const near = (x: number, z: number, reach: number) =>
  fc.tuple(
    fc.integer({ min: x - reach, max: x + reach }),
    fc.integer({ min: z - reach, max: z + reach }),
  );

describe("俯瞰时的标签", () => {
  it("每个物件只算进一处，每个地名只出现一次", async () => {
    const anywhere = fc.tuple(fc.integer({ min: 0, max: 159 }), fc.integer({ min: 0, max: 159 }));
    await fc.assert(
      fc.property(fc.array(anywhere, { maxLength: 60, size: "max" }), (columns) => {
        const plan = build(columns);
        const areas = builtAreas(plan, Infinity);
        expect(total(areas)).toBe(plan.pieces.size);
        const marks = landmarks(plan);
        const names = marks.flatMap((m) => m.name ?? []);
        expect(names.sort()).toEqual(demoIsland().places.map((p) => p.name).sort());
        expect(marks.every((m) => m.name !== null || m.count > 0)).toBe(true);
      }),
      { numRuns: 60 },
    );
  });

  it("一个村子只有一个标签，用的是旁边的地名", async () => {
    await fc.assert(
      fc.property(fc.array(near(98, 86, 8), { minLength: 1, maxLength: 60, size: "max" }), (columns) => {
        const plan = build(columns);
        const built = landmarks(plan).filter((m) => m.count > 0);
        expect(built).toMatchObject([{ name: "中央草地", count: plan.pieces.size }]);
      }),
      { numRuns: 60 },
    );
  });

  // 村子旁边一棵单独的树曾经自己占一个“1”。
  it("大片建筑旁边零星的几件算进那一片，远处的另算", () => {
    const village = [...Array(100).keys()].map((i): Column => [90 + (i % 10), 78 + Math.floor(i / 10)]);
    const beside = build([...village, [118, 100]]);
    expect(landmarks(beside).filter((m) => m.count > 0)).toMatchObject([
      { name: "中央草地", count: 101 },
    ]);
    const apart = build([...village, [40, 74], [41, 74]]);
    expect(landmarks(apart).filter((m) => m.count > 0)).toMatchObject([
      { name: "中央草地", count: 100 },
      { name: "西树林", count: 2 },
    ]);
  });

  it("地块用离它中心最近的地名", () => {
    const plan = build([]);
    for (const { name, at } of plan.terrain.places) {
      expect(placeNear(plan, plotAround(plan.bounds, at.x, at.z))?.name).toBe(name);
    }
    const flat = new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(20, 4, 20) });
    expect(placeNear(flat, plotAround(flat.bounds, 4, 4))).toBeNull();
    expect(landmarks(flat)).toEqual([]);
  });
});
