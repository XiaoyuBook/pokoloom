import * as fc from "fast-check";
import { describe, expect, it } from "vitest";
import {
  type Box,
  ISLAND_SIZE,
  Plan,
  SURFACE,
  Terrain,
  type Vec3,
  cellsOf,
  demoIsland,
  overlaps,
  parseBlueprint,
  plotAround,
  terrainFits,
  vec,
  writeBlueprint,
} from "../src/core";
import { sampleCatalog, smallTerrain } from "./helpers";

const boxNear = ({ width, depth }: Terrain, height = 7): fc.Arbitrary<Box> =>
  fc
    .record({
      x: fc.integer({ min: 0, max: width - 1 }),
      y: fc.integer({ min: 0, max: height - 1 }),
      z: fc.integer({ min: 0, max: depth - 1 }),
      w: fc.integer({ min: 1, max: 4 }),
      h: fc.integer({ min: 1, max: 4 }),
      d: fc.integer({ min: 1, max: 4 }),
    })
    .map(({ x, y, z, w, h, d }) => ({ min: vec(x, y, z), size: vec(w, h, d) }));
const text = (cells: Iterable<Vec3>) => [...cells].map((c) => `${c.x},${c.y},${c.z}`).sort();

describe("地形", () => {
  it("重叠的格子就是盒子里低于地面的那些，数量按上限截断", async () => {
    await fc.assert(
      fc.property(
        smallTerrain().chain((t) => fc.tuple(fc.constant(t), boxNear(t), fc.integer({ min: 1, max: 80 }))),
        ([terrain, box, max]) => {
          const buried = [...cellsOf(box)].filter((c) => c.y < terrain.height(c.x, c.z));
          const found = terrain.overlap(box, max);
          expect(found).toHaveLength(Math.min(max, buried.length));
          expect(text(terrain.overlap(box, 1e6))).toEqual(text(buried));
        },
      ),
    );
  });

  it("落脚的高度以下是地面或水面，以上什么都没有", async () => {
    await fc.assert(
      fc.property(smallTerrain(), (terrain) => {
        for (let z = 0; z < terrain.depth; z++) {
          for (let x = 0; x < terrain.width; x++) {
            const y = terrain.standing(x, z);
            const water = terrain.waterAt(x, z);
            expect(terrain.solid(x, y, z)).toBe(false);
            // 有水时占掉水面那一格，上方不留水。
            expect(y).toBeGreaterThanOrEqual(water - 1);
            const supported = y === 0 || terrain.solid(x, y - 1, z) || y === water - 1;
            expect(supported).toBe(true);
          }
        }
      }),
    );
  });

  it("只有铺满范围、装得下、又没有物件埋在地里时才能套用", async () => {
    await fc.assert(
      fc.property(
        smallTerrain().chain((t) =>
          fc.tuple(
            fc.constant(t),
            fc.array(boxNear(t), { maxLength: 4 }),
            fc.integer({ min: 1, max: 9 }),
            fc.constantFrom(0, 0, 0, 1),
          ),
        ),
        ([terrain, boxes, height, extra]) => {
          const origin = vec(3, 1, 5);
          const bounds = {
            min: origin,
            size: vec(terrain.width + extra, height, terrain.depth),
          };
          const placed = boxes.map((b) => ({
            min: vec(b.min.x + origin.x, b.min.y + origin.y, b.min.z + origin.z),
            size: b.size,
          }));
          const fits =
            extra === 0 &&
            [...terrain.ground].every((g) => g < height) &&
            boxes.every((b) =>
              [...cellsOf(b)].every(
                (c) => c.y < height && terrain.inside(c.x, c.z) && !terrain.solid(c.x, c.y, c.z),
              ),
            );
          expect(terrainFits(terrain, bounds, placed)).toBe(fits);
        },
      ),
      { numRuns: 300 },
    );
  });

  it("埋进地里的物件报“与地形重叠”并指出格子，恰好贴着地面的不报", async () => {
    await fc.assert(
      fc.property(
        smallTerrain(6, 5).chain((t) =>
          fc.tuple(
            fc.constant(t),
            fc.integer({ min: 0, max: t.width - 1 }),
            fc.integer({ min: 0, max: 6 }),
            fc.integer({ min: 0, max: t.depth - 1 }),
          ),
        ),
        ([terrain, x, y, z]) => {
          const min = vec(2, 3, 1);
          const bounds = { min, size: vec(terrain.width, 7, terrain.depth) };
          const plan = new Plan(sampleCatalog, bounds, [], undefined, undefined, terrain);
          const at = vec(x + min.x, y + min.y, z + min.z);
          const { problems, change } = plan.commit([], [{ placeableId: "blk_brick", at, rotation: 0 }]);
          const buried = y < terrain.height(x, z);
          expect(problems.map((p) => p.code)).toEqual(buried ? ["terrain"] : []);
          expect(problems.flatMap((p) => p.cells)).toEqual(buried ? [at] : []);
          expect(change === null).toBe(buried);
        },
      ),
    );
  });
});

describe("示意小岛", () => {
  const island = demoIsland();
  const { width, depth, ground, water, surface, sea } = island;
  const columns = [...Array(width * depth).keys()];

  // 保存过的规划靠大小认出这座岛，地形变了会让已有的物件埋进地里或悬空。
  it("地形固定不变", () => {
    const hash = (bytes: Uint8Array) =>
      bytes.reduce((h, b) => Math.imul(h ^ b, 16777619) >>> 0, 2166136261);
    expect([hash(ground), hash(water), hash(surface)]).toEqual([
      863083197, 4082787915, 1609761563,
    ]);
  });

  it("四面环海，装得进规划范围", () => {
    const rim = columns.filter((i) => {
      const [x, z] = [i % width, Math.floor(i / width)];
      return x === 0 || z === 0 || x === width - 1 || z === depth - 1;
    });
    expect(rim.every((i) => water[i] === sea)).toBe(true);
    expect(terrainFits(island, { min: vec(0, 0, 0), size: ISLAND_SIZE }, [])).toBe(true);
  });

  it("水总在地面以上，也不会从旁边更低的干地漏掉", () => {
    const leaks = columns.filter((i) => {
      if (water[i] === 0) return false;
      if (water[i]! <= ground[i]!) return true;
      const [x, z] = [i % width, Math.floor(i / width)];
      return [[1, 0], [-1, 0], [0, 1], [0, -1]].some(
        ([dx, dz]) =>
          island.inside(x + dx!, z + dz!) &&
          island.waterAt(x + dx!, z + dz!) === 0 &&
          island.height(x + dx!, z + dz!) < water[i]!,
      );
    });
    expect(leaks).toEqual([]);
  });

  it("地点都在干地上，中央草地的地块不用先平整", () => {
    for (const { at } of island.places) {
      expect(island.waterAt(at.x, at.z)).toBe(0);
      expect(at.y).toBe(island.height(at.x, at.z));
    }
    const meadow = island.places.find((p) => p.name === "中央草地")!.at;
    const plot = plotAround({ min: vec(0, 0, 0), size: ISLAND_SIZE }, meadow.x, meadow.z);
    const heights = new Set<number>();
    for (let z = plot.z; z < plot.z + plot.depth; z++) {
      for (let x = plot.x; x < plot.x + plot.width; x++) heights.add(island.standing(x, z));
    }
    expect([...heights]).toEqual([meadow.y]);
  });

  it("草木长在地面或水面上，不长在路上", () => {
    for (const { kind, at } of island.decor) {
      const [x, z] = [Math.floor(at.x), Math.floor(at.z)];
      const afloat = kind === "lily" || kind === "reed";
      expect(at.y).toBe(afloat ? island.waterAt(x, z) : island.height(x, z));
      expect(surface[z * width + x]).not.toBe(SURFACE.path);
    }
  });

  it("岛上的规划写成蓝图后不带地形，再打开仍在原处", async () => {
    await fc.assert(
      fc.property(
        fc.array(
          fc.record({
            placeableId: fc.constantFrom(...sampleCatalog.placeables.keys()),
            x: fc.integer({ min: 0, max: width - 1 }),
            z: fc.integer({ min: 0, max: depth - 1 }),
            lift: fc.integer({ min: 0, max: 3 }),
          }),
          { maxLength: 12 },
        ),
        (wishes) => {
          const plan = Plan.island(sampleCatalog);
          for (const { placeableId, x, z, lift } of wishes) {
            const at = vec(x, island.standing(x, z) + lift, z);
            plan.commit([], [{ placeableId, at, rotation: 0 }]);
          }
          const file = writeBlueprint(plan.toBlueprint());
          expect(file).not.toContain("terrain");
          const again = Plan.fromBlueprint(parseBlueprint(file), sampleCatalog);
          expect(again.terrain).toBe(island);
          expect(writeBlueprint(again.toBlueprint())).toBe(file);
        },
      ),
      { numRuns: 25 },
    );
  });

  it("同样大小但有物件埋在地里的蓝图照常打开，当作空白平台", () => {
    const flat = new Plan(sampleCatalog, { min: vec(0, 0, 0), size: ISLAND_SIZE });
    const buried = { min: vec(98, 0, 86), size: vec(1, 1, 1) };
    flat.commit([], [{ placeableId: "blk_brick", at: buried.min, rotation: 0 }]);
    const again = Plan.fromBlueprint(flat.toBlueprint(), sampleCatalog);
    expect(again.terrain.name).toBeNull();
    expect([...again.pieces.values()].map((p) => again.boxOf(p))).toEqual([buried]);
    expect(overlaps(again.boxOf([...again.pieces.values()][0]!), buried)).toBe(true);
  });
});
