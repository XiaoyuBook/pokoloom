import * as fc from "fast-check";
import { Vector3 } from "three";
import { describe, expect, it } from "vitest";
import { type Decor, Terrain, type TerrainObject, vec } from "../src/core";
import { SUN } from "../src/render/world/World";
import {
  type Caster,
  SOFT,
  SunShade,
  castersOf,
  decorCasters,
  packMargin,
  unpackMargin,
} from "../src/render/world/groundMap";
import { smallTerrain } from "./helpers";

/** 一片平地，高 `level`。 */
const plain = (width: number, depth: number, level = 2, raise: (x: number, z: number) => number = () => 0) =>
  new Terrain({
    name: "测试",
    width,
    depth,
    ground: Uint8Array.from({ length: width * depth }, (_, i) => level + raise(i % width, Math.floor(i / width))),
    water: new Uint8Array(width * depth),
    surface: new Uint8Array(width * depth),
    sea: 0,
    floor: 0,
    places: [],
    decor: [],
  });

/**
 * 笨办法：从 (px, pz) 的地面朝太阳一小步一小步走，别的列最多比光线高出多少。
 * 正的在影子里。没有东西挡着时是负的。
 */
function excess(terrain: Terrain, sun: Vector3, px: number, pz: number): number {
  const flat = Math.hypot(sun.x, sun.z);
  const [dx, dz, slope] = [sun.x / flat, sun.z / flat, sun.y / flat];
  const [cx, cz] = [Math.floor(px), Math.floor(pz)];
  const ground = terrain.height(cx, cz);
  let most = -Infinity;
  for (let t = 0.002; t < 40; t += 0.002) {
    const [x, z] = [Math.floor(px + dx * t), Math.floor(pz + dz * t)];
    if (!terrain.inside(x, z)) break;
    // 不比这里高的地面挡不住这里。
    if ((x === cx && z === cz) || terrain.height(x, z) <= ground) continue;
    most = Math.max(most, terrain.height(x, z) - (slope * t + ground));
  }
  return most;
}

describe("影子图里的一个字节", () => {
  it("靠近 0 的余量分得细，来回一趟差不了多少，大小次序不乱", () => {
    for (let m = -4; m <= 8; m += 0.01) {
      const back = unpackMargin(packMargin(m));
      // 每一级差 2|e|/256 + 1/256，靠近 0 时不到 0.05 格。
      expect(Math.abs(back - m)).toBeLessThan(Math.abs(m) < 1 ? 0.07 : 0.4);
      expect(packMargin(m + 0.01)).toBeGreaterThanOrEqual(packMargin(m));
    }
    expect(unpackMargin(packMargin(0))).toBe(0);
    expect(packMargin(-1e9)).toBe(0);
    expect(packMargin(1e9)).toBe(255);
  });
});

describe("按列算好的影子", () => {
  it("和一小步一小步走出来的一致：明显被挡住的地方是暗的，明显没被挡住的地方是亮的", async () => {
    const direction = fc
      .record({ turn: fc.double({ min: 0, max: Math.PI * 2, noNaN: true }), rise: fc.double({ min: 0.5, max: 2.5, noNaN: true }) })
      .map(({ turn, rise }) => new Vector3(Math.cos(turn), rise, Math.sin(turn)).normalize());
    await fc.assert(
      fc.property(smallTerrain(9, 9), direction, (terrain, sun) => {
        const shade = new SunShade(terrain, sun);
        const across = [-sun.z, sun.x].map((k) => (k / Math.hypot(sun.x, sun.z)) * 0.25) as [number, number];
        for (let z = 0; z < terrain.depth; z++) {
          for (let x = 0; x < terrain.width; x++) {
            // 图里记的是一列中间偏左、偏右各一条光线的平均。
            const left = excess(terrain, sun, x + 0.5 - across[0], z + 0.5 - across[1]);
            const right = excess(terrain, sun, x + 0.5 + across[0], z + 0.5 + across[1]);
            const lit = shade.lit(x + 0.5, z + 0.5);
            expect(lit).toBeGreaterThanOrEqual(0);
            expect(lit).toBeLessThanOrEqual(1);
            if (Math.min(left, right) > SOFT[1] + 0.3) expect(lit, `${x},${z} 该在影子里`).toBeLessThan(0.02);
            if (Math.max(left, right) < -SOFT[0] - 0.3) expect(lit, `${x},${z} 该照得到`).toBeGreaterThan(0.98);
            // 记下的地面高度就是这一列的。
            expect(shade.data[(z * terrain.width + x) * 4 + 3]).toBe(terrain.height(x, z));
          }
        }
        // 地图外面没有影子。
        expect(shade.lit(-3, -3)).toBe(1);
      }),
      { numRuns: 60 },
    );
  });

  it("没有东西挡着的平地，一格里处处照得到：格子朝太阳的边角不会暗一道", () => {
    const suns = [SUN, new Vector3(1, 0.6, 0.2).normalize(), new Vector3(-0.3, 1, -1).normalize()];
    for (const sun of suns) {
      const flat = new SunShade(plain(8, 8), sun);
      for (let z = 0.05; z < 8; z += 0.1) {
        for (let x = 0.05; x < 8; x += 0.1) expect(flat.lit(x, z), `${x},${z}`).toBe(1);
      }
    }
    // 朝太阳一级一级往下的台阶也一样：比自己矮的邻居挡不住自己。
    const steps = new SunShade(plain(8, 3, 2, (x) => 7 - x), new Vector3(1, 1, 0).normalize());
    for (let x = 0.05; x < 8; x += 0.1) expect(steps.lit(x, 1.5), `${x}`).toBe(1);
  });

  it("山上的东西，影子一直落到山脚：一小块重算的范围要够到那里", () => {
    // 西边一片高台，东边低十格；太阳在西边，高台边上放一件东西。
    const sun = new Vector3(-1, 1, 0).normalize();
    const terrain = plain(40, 3, 2, (x) => (x < 10 ? 10 : 0));
    const piece = (x: number, z: number) => (x === 9 && z === 1 ? 4 : 0);
    const part = new SunShade(terrain, sun);
    expect(part.recast(9, 1, 10, 2, piece)).toBe(true);
    const whole = new SunShade(terrain, sun);
    whole.recast(0, 0, 40, 3, piece);
    whole.restamp([]);
    expect([...part.data]).toEqual([...whole.data]);
    // 高台的影子到 x = 20 为止，再往东两三格是那件东西多出来的影子。
    expect(new SunShade(terrain, sun).lit(21.5, 1.5)).toBe(1);
    expect(part.lit(21.5, 1.5)).toBe(0);
    expect(part.lit(26.5, 1.5)).toBe(1);
    // 拿走以后和原来一样。
    part.recast(9, 1, 10, 2, () => 0);
    expect([...part.data]).toEqual([...new SunShade(terrain, sun).data]);
  });

  it("墙面越往上越亮：同一列里，比影子高的地方照得到", () => {
    // 一堵高墙在朝太阳的一边，背后的平地在影子里。
    const sun = new Vector3(1, 1, 0).normalize();
    const terrain = plain(12, 3, 2, (x) => (x === 8 ? 5 : 0));
    const shade = new SunShade(terrain, sun);
    // 紧挨着墙：墙顶比这里的地面高 5，光线每格升 1。
    expect(shade.lit(7.5, 1.5)).toBe(0);
    expect(shade.lit(7.5, 1.5, 2 + 3)).toBe(0);
    expect(shade.lit(7.5, 1.5, 2 + 5.5)).toBe(1);
    // 影子伸出去五格左右，再远就照得到了；影子的边是渐变的。
    expect(shade.lit(4.5, 1.5)).toBeLessThan(0.02);
    expect(shade.lit(1.5, 1.5)).toBe(1);
    const edge = [3.2, 3.4, 3.6, 3.8].map((x) => shade.lit(x, 1.5));
    for (let i = 1; i < edge.length; i++) expect(edge[i]).toBeLessThanOrEqual(edge[i - 1]!);
    expect(edge[0]).toBeGreaterThan(edge[3]!);
    // 墙的另一边和墙顶都晒着太阳。
    expect(shade.lit(8.5, 1.5)).toBe(1);
    expect(shade.lit(10.5, 1.5)).toBe(1);
  });

  it("立着的东西投影子，自己不被别的立着的东西挡；压着的那一格是暗的", () => {
    const sun = new Vector3(1, 1, 0).normalize();
    const terrain = plain(14, 5);
    const crate: Caster = { x: 9.5, z: 2.5, radius: 0, base: 0, height: 3, cover: true };
    const open = new SunShade(terrain, sun);
    const shade = new SunShade(terrain, sun, [crate]);
    for (let x = 0; x < 14; x++) expect(open.lit(x + 0.5, 2.5)).toBe(1);
    // 箱子底下、背着太阳的两格在影子里，再远的和朝太阳一边的不受影响。
    expect(shade.lit(9.5, 2.5)).toBe(0);
    expect(shade.lit(8.5, 2.5)).toBe(0);
    expect(shade.lit(7.5, 2.5)).toBeLessThan(0.05);
    expect(shade.lit(4.5, 2.5)).toBe(1);
    expect(shade.lit(10.5, 2.5)).toBe(1);
    // 旁边一行不受影响。
    expect(shade.lit(8.5, 0.5)).toBe(1);
    // 立着的东西按地形算：箱子后面的另一件东西不会被它涂黑。
    expect(shade.lit(8.5, 2.5, undefined, true)).toBe(1);
    expect(shade.lit(9.5, 2.5, undefined, true)).toBe(1);
  });

  it("树冠悬在半空：影子落在远一些的地方，树脚下照得到", () => {
    const sun = new Vector3(1, 1, 0).normalize();
    const terrain = plain(16, 5);
    const crown: Caster = { x: 12.5, z: 2.5, radius: 0, base: 3, height: 5, cover: false };
    const shade = new SunShade(terrain, sun, [crown]);
    // 光线每格升一格：紧挨着树的地方，光从树冠底下照进来。
    expect(shade.lit(11.5, 2.5)).toBe(1);
    expect(shade.lit(10.5, 2.5)).toBe(1);
    // 离树三四格，光线正好穿过树冠。
    expect(shade.lit(8.5, 2.5)).toBe(0);
    // 再远，光线从树顶上面过去。
    expect(shade.lit(5.5, 2.5)).toBe(1);
  });

  it("规划里的物件放下再拿走，影子图一个字节都不差；只动影子够得着的地方", async () => {
    const pieces = fc.array(
      fc.record({ x: fc.nat({ max: 11 }), z: fc.nat({ max: 11 }), tall: fc.integer({ min: 1, max: 6 }) }),
      { minLength: 1, maxLength: 6 },
    );
    await fc.assert(
      fc.property(pieces, fc.boolean(), (list, trees) => {
        const terrain = plain(12, 12, 2, (x, z) => ((x * 7 + z * 3) % 5 === 0 ? 2 : 0));
        const fixed: Caster[] = trees ? [{ x: 6.5, z: 6.5, radius: 1.5, base: 2, height: 4, cover: false }] : [];
        const shade = new SunShade(terrain, SUN, fixed);
        const before = shade.data.slice();
        // 一件一件放下，每次只重算影子够得着的地方。
        const tops = new Map<string, number>();
        const heightAt = (x: number, z: number) => tops.get(`${x},${z}`) ?? 0;
        for (const { x, z, tall } of list) {
          const taller = tall > heightAt(x, z);
          tops.set(`${x},${z}`, Math.max(tall, heightAt(x, z)));
          expect(shade.recast(x, z, x + 1, z + 1, heightAt)).toBe(taller);
        }
        // 放下以后，每一件压着的那格都是暗的。
        for (const { x, z } of list) expect(shade.lit(x + 0.5, z + 0.5)).toBe(0);
        // 与全部放好后整张重算的一样。
        const whole = new SunShade(terrain, SUN, fixed);
        whole.recast(0, 0, 12, 12, heightAt);
        whole.restamp(fixed);
        expect([...shade.data]).toEqual([...whole.data]);
        // 没有变化时不重算。
        expect(shade.recast(0, 0, 12, 12, heightAt)).toBe(false);
        // 一件一件拿走，最后和原来一样。
        for (const { x, z } of list) {
          tops.delete(`${x},${z}`);
          shade.recast(x, z, x + 1, z + 1, heightAt);
        }
        expect([...shade.data]).toEqual([...before]);
      }),
      { numRuns: 40 },
    );
  });

  it("一小块一小块地重算，和整张一起重算的结果一样", () => {
    const terrain = plain(40, 40, 2, (x, z) => ((x * 5 + z * 11) % 9 === 0 ? 3 : 0));
    const piece = (x: number, z: number) => (x >= 20 && x < 22 && z >= 18 && z < 21 ? 7 : 0);
    const part = new SunShade(terrain, SUN);
    const before = part.data.slice();
    expect(part.recast(20, 18, 22, 21, piece)).toBe(true);
    const whole = new SunShade(terrain, SUN);
    whole.recast(0, 0, 40, 40, piece);
    whole.restamp([]);
    expect([...part.data]).toEqual([...whole.data]);
    // 影子只往背着太阳的一边伸，朝太阳那边远处的列没有动过。
    const changed = [...part.data].flatMap((v, i) => (v === before[i] ? [] : [Math.floor(i / 4)]));
    expect(changed.length).toBeGreaterThan(6);
    for (const i of changed) {
      const [x, z] = [i % 40, Math.floor(i / 40)];
      expect(Math.hypot(x - 21, z - 19.5)).toBeLessThan((7 + 4) / (SUN.y / Math.hypot(SUN.x, SUN.z)) + 4);
    }
    // 换一批原有的东西时，规划里的物件还在。
    part.restamp([{ x: 5.5, z: 5.5, radius: 0, base: 0, height: 2, cover: true }]);
    expect(part.lit(20.5, 19.5)).toBe(0);
    expect(part.lit(5.5, 5.5)).toBe(0);
    part.restamp([]);
    expect([...part.data]).toEqual([...whole.data]);
  });
});

describe("岛上原有的东西投什么样的影子", () => {
  const object = (look: string, size: [number, number, number], turn = 0): TerrainObject => ({
    look,
    key: look,
    size: vec(...size),
    color: "#888888",
    at: vec(10, 4, 20),
    turn,
  });
  const cells = (casters: readonly Caster[]) =>
    casters.map((c) => `${Math.floor(c.x)},${Math.floor(c.z)}`).sort();

  it("树是一团悬着的树冠，房屋、箱子是实心的一格一格，栏杆、草丛不投", () => {
    const [tree] = castersOf(object("fruitTree", [2, 5, 2]));
    expect(tree).toMatchObject({ cover: false });
    expect(tree!.radius).toBeGreaterThan(1);
    expect(tree!.base).toBeGreaterThan(1);
    expect(tree!.height).toBeGreaterThan(tree!.base);
    expect(tree!.height).toBeLessThanOrEqual(5);
    const crate = castersOf(object("crate", [1, 1, 1]));
    expect(crate).toEqual([{ x: 10.5, z: 20.5, radius: 0, base: 0, height: 1, cover: true }]);
    for (const look of ["fence", "dry-grass", "flower", "lamp", "sign"]) {
      expect(castersOf(object(look, [1, 1, 1])), look).toEqual([]);
    }
    // 枯树只算一截树干，石头矮一些，都不把脚下涂黑。
    expect(castersOf(object("bare-tree", [1, 4, 1]))).toMatchObject([{ height: 1.3, cover: false }]);
    expect(castersOf(object("boulder", [1, 2, 1]))).toMatchObject([{ height: 1.1, cover: false }]);
  });

  it("占几格就盖几格，朝向不同盖的格子不同；树冠的中心在占地的中心", () => {
    // 记下的是正面靠左的一格：朝南时往东、往北排。
    expect(cells(castersOf(object("house", [3, 3, 2], 0)))).toEqual(
      ["10,19", "10,20", "11,19", "11,20", "12,19", "12,20"].sort(),
    );
    expect(cells(castersOf(object("house", [3, 3, 2], 1)))).toEqual(
      ["10,20", "10,19", "10,18", "9,20", "9,19", "9,18"].sort(),
    );
    expect(cells(castersOf(object("house", [3, 3, 2], 2)))).toEqual(
      ["10,20", "9,20", "8,20", "10,21", "9,21", "8,21"].sort(),
    );
    expect(cells(castersOf(object("house", [3, 3, 2], 3)))).toEqual(
      ["10,20", "10,21", "10,22", "11,20", "11,21", "11,22"].sort(),
    );
    const [crown] = castersOf(object("tree", [2, 4, 2], 0));
    expect([crown!.x, crown!.z]).toEqual([11, 20]);
  });

  it("示意岛上的树和灌木投影子，花草不投", () => {
    const decor = (kind: Decor["kind"], scale = 1): Decor => ({ kind, at: vec(4.5, 3, 6.5), scale, turn: 0, variant: 0 });
    expect(decorCasters(decor("tree"))).toMatchObject([{ x: 4.5, z: 6.5, cover: false }]);
    expect(decorCasters(decor("tree", 2))[0]!.height).toBe(decorCasters(decor("tree"))[0]!.height * 2);
    expect(decorCasters(decor("bush"))).toMatchObject([{ cover: true }]);
    for (const kind of ["flower", "tuft", "lily", "reed"] as const) expect(decorCasters(decor(kind))).toEqual([]);
  });
});
