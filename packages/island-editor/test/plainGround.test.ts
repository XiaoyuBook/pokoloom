import * as fc from "fast-check";
import { describe, expect, it } from "vitest";
import { Terrain } from "../src/core";
import { even } from "../src/render/world/groundSkins";
import { terrainGeometries } from "../src/render/world/terrainGeometry";

/** 网格里每个单位面盖住的格子。朝上的面记 `x,y,z`，侧面另带朝向。 */
function covered(terrain: Terrain): { faces: Map<string, number>; triangles: number } {
  const faces = new Map<string, number>();
  let triangles = 0;
  for (const g of terrainGeometries(terrain, true)) {
    const [p, n, index] = [g.getAttribute("position"), g.getAttribute("normal"), g.index!];
    triangles += index.count / 3;
    for (let q = 0; q < index.count; q += 6) {
      const ids = Array.from({ length: 6 }, (_, k) => index.getX(q + k));
      const span = (get: (i: number) => number) => {
        const all = ids.map(get);
        return [Math.round(Math.min(...all)), Math.round(Math.max(...all))] as const;
      };
      const [x, y, z] = [span((i) => p.getX(i)), span((i) => p.getY(i)), span((i) => p.getZ(i))];
      const facing = [n.getX(ids[0]!), n.getY(ids[0]!), n.getZ(ids[0]!)].map(Math.round).join();
      // 三角形的绕行方向要与法线一致，否则从外面看不到。
      const [a, b, c] = ids.map((i) => [p.getX(i), p.getY(i), p.getZ(i)] as const) as never as number[][];
      const [u, v] = [b!.map((k, i) => k - a![i]!), c!.map((k, i) => k - a![i]!)];
      const cross = [u[1]! * v[2]! - u[2]! * v[1]!, u[2]! * v[0]! - u[0]! * v[2]!, u[0]! * v[1]! - u[1]! * v[0]!];
      expect(cross.map((k) => Math.sign(Math.round(k * 10))).join()).toBe(
        facing.split(",").map((k) => Math.sign(Number(k))).join(),
      );
      const each = ([from, to]: readonly [number, number]) =>
        from === to ? [from] : Array.from({ length: to - from }, (_, i) => from + i);
      for (const cx of each(x)) for (const cy of each(y)) for (const cz of each(z)) {
        const key = `${facing}|${cx},${cy},${cz}`;
        faces.set(key, (faces.get(key) ?? 0) + 1);
      }
    }
  }
  return { faces, triangles };
}

describe("合并后的地面网格", () => {
  it("每个外露的面恰好盖一次，不多不少", () => {
    fc.assert(
      fc.property(
        fc.integer({ min: 1, max: 9 }),
        fc.integer({ min: 1, max: 9 }),
        fc.array(fc.record({ h: fc.integer({ min: 1, max: 3 }), s: fc.integer({ min: 0, max: 1 }) }), { minLength: 81, maxLength: 81 }),
        (width, depth, cells) => {
          const list = cells.slice(0, width * depth);
          const terrain = new Terrain({
            name: "",
            water: new Uint8Array(width * depth),
            sea: 0,
            floor: 0,
            places: [],
            decor: [],
            width,
            depth,
            ground: Uint8Array.from(list, (c) => c.h),
            surface: Uint8Array.from(list, (c) => c.s),
          });
          const want = new Set<string>();
          for (let z = 0; z < depth; z++) {
            for (let x = 0; x < width; x++) {
              const y = terrain.height(x, z);
              want.add(`0,1,0|${x},${y},${z}`);
              for (const [dx, dz] of [[1, 0], [-1, 0], [0, 1], [0, -1]] as const) {
                for (let l = terrain.height(x + dx, z + dz); l < y; l++) {
                  want.add(`${dx},0,${dz}|${x + Math.max(dx, 0)},${l},${z + Math.max(dz, 0)}`);
                }
              }
            }
          }
          const { faces } = covered(terrain);
          expect([...faces.keys()].sort()).toEqual([...want].sort());
          expect([...faces.values()].every((n) => n === 1)).toBe(true);
        },
      ),
    );
  });
});

describe("图标铺成地面", () => {
  it("抹平一边到另一边的明暗，砖缝和平均色保留", () => {
    const side = 32;
    const face = new Uint8ClampedArray(side * side * 4);
    for (let i = 0; i < side * side; i++) {
      const [x, y] = [i % side, Math.floor(i / side)];
      face.set([90 + x * 2 + (x % 8 === 0 ? -30 : 0), 100 + y, 80, 255], i * 4);
    }
    const flat = even(face, true);
    const mean = (d: Uint8ClampedArray, k: number, keep: (x: number, y: number) => boolean) => {
      let [sum, n] = [0, 0];
      for (let i = 0; i < side * side; i++) {
        if (keep(i % side, Math.floor(i / side))) [sum, n] = [sum + d[i * 4 + k]!, n + 1];
      }
      return sum / n;
    };
    const ends = (d: Uint8ClampedArray) => Math.abs(mean(d, 0, (x) => x < 8) - mean(d, 0, (x) => x > 23));
    expect(ends(face)).toBeGreaterThan(40);
    expect(ends(flat)).toBeLessThan(4);
    expect(mean(flat, 0, (x) => x % 8 !== 0) - mean(flat, 0, (x) => x % 8 === 0)).toBeGreaterThan(20);
    expect(Math.abs(mean(flat, 0, () => true) - mean(face, 0, () => true))).toBeLessThan(4);
    // 侧面上下的差别（草皮垂边）不动。
    const wall = even(face, false);
    expect(mean(wall, 1, (_, y) => y > 23) - mean(wall, 1, (_, y) => y < 8)).toBeGreaterThan(20);
  });
});
