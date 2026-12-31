import { readFileSync } from "node:fs";
import { type BufferGeometry, Ray, Vector3 } from "three";
import { describe, expect, it } from "vitest";
import { mirrorTile } from "../demo/mirrorTile";
import {
  EditorSession,
  IslandMapError,
  SURVEY,
  Terrain,
  readIslandMap,
  surveyCount,
  vec,
} from "../src/core";
import { markSpots } from "../src/render/world/SurveyMarks";
import { terrainGeometries } from "../src/render/world/terrainGeometry";
import { groundData, groundTexture } from "../src/render/world/groundMap";
import { paintTerrain } from "../src/ui/mapImage";
import { sampleCatalog } from "./helpers";

// 用 island_sim 在假岛上扫出来的模型：cargo run -p island_sim -- scan --size 128 --seed 1 --out …
const source = readFileSync(new URL("../demo/data/sim-island-128.json", import.meta.url), "utf8");
const island = readIslandMap(source);
const change = (edit: (json: Record<string, any>) => void) => {
  const json = JSON.parse(source);
  edit(json);
  return () => readIslandMap(JSON.stringify(json));
};
/** 原文件里某一格的五层内容。 */
const raw = (() => {
  const json = JSON.parse(source);
  return (east: number, south: number) => {
    const c = json.chunks.find(
      (k: any) => east >= k.east && east < k.east + 32 && south >= k.south && south < k.south + 32,
    );
    if (!c) return null;
    const [i, r] = [east - c.east, south - c.south];
    return {
      state: c.state[r][i] as string,
      surface: c.surface[r][i] as string,
      occupied: c.occupied[r][i] as string,
      height: c.height[r][i] as number | null,
    };
  };
})();
const cells = function* () {
  const { width, depth } = island.terrain;
  for (let z = 0; z < depth; z++) for (let x = 0; x < width; x++) yield { x, z, ...island.toIsland(x, z) };
};

describe("整岛模型文件", () => {
  it("范围、坐标和三种状态的格数与文件一致", () => {
    const { terrain, count } = island;
    expect([terrain.width, terrain.depth]).toEqual([128, 128]);
    // 模拟扫描自己报的数：看清 14613，未知 1613，矛盾 158。
    expect(count).toEqual({ cells: 16384, clear: 14613, edited: 0, preset: 0, unknown: 1613, conflict: 158 });
    expect(surveyCount(terrain)).toEqual(count);
    expect(island.conflicts).toHaveLength(158);
    // 宝可梦中心在原点，向东是 x，向南是 z。
    const origin = island.toEditor(0, 0);
    expect(island.toEditor(3, 5)).toEqual({ x: origin.x + 3, z: origin.z + 5 });
    expect(island.toIsland(origin.x, origin.z)).toEqual({ east: 0, south: 0 });
  });

  it("每一格的状态、高度和地表都照文件来，没看清的不猜", () => {
    const { terrain, lift } = island;
    for (const { x, z, east, south } of cells()) {
      const cell = raw(east, south);
      const state = terrain.surveyAt(x, z);
      if (!cell || cell.state === "?" || cell.state === "u") {
        expect(state).toBe(SURVEY.unknown);
        // 未知的列与海面齐平，没有凭空的高度。
        expect(terrain.height(x, z)).toBe(terrain.sea);
        continue;
      }
      expect(state).toBe(cell.state === "x" ? SURVEY.conflict : SURVEY.clear);
      const level = cell.height! + lift;
      if (cell.surface === "w") {
        expect([terrain.height(x, z), terrain.waterAt(x, z)]).toEqual([level - 1, level]);
      } else {
        expect(terrain.height(x, z)).toBe(level + (cell.occupied === "#" ? 1 : 0));
      }
    }
    expect(terrain.surveyAt(-1, 0)).toBe(SURVEY.unknown);
  });

  it("只有看清并且空着的地面算空地；未知、矛盾、被占和水面一律未知", () => {
    const session = EditorSession.field(sampleCatalog, island);
    const site = session.state.site!;
    const seen = { empty: 0, unknown: 0 };
    for (const { x, z, east, south } of cells()) {
      const cell = raw(east, south);
      const open = cell?.state === "c" && cell.occupied === "." && cell.surface !== "w";
      const at = site.at(vec(x, open ? cell.height! + island.lift : island.terrain.standing(x, z), z));
      expect(at).toBe(open ? "empty" : "unknown");
      seen[open ? "empty" : "unknown"]++;
      // 空地只确认了贴地的一层。
      if (open) expect(site.at(vec(x, cell.height! + island.lift + 1, z))).toBe("unknown");
    }
    expect(seen.empty).toBeGreaterThan(1000);
    expect(seen.unknown).toBeGreaterThan(1000);
  });

  it("可以在上面选一块地规划：空地放得下，压到被占的格报重叠", () => {
    const session = EditorSession.field(sampleCatalog, island);
    expect(session.hasOverview).toBe(true);
    const { plan } = session.state;
    const put = (x: number, y: number, z: number) =>
      plan.commit([], [{ placeableId: "blk_brick", at: vec(x, y, z), rotation: 0 }]).problems;
    let [free, blocked] = [0, 0];
    for (const { x, z, east, south } of cells()) {
      const cell = raw(east, south);
      if (cell?.state !== "c" || cell.surface === "w") continue;
      const level = cell.height! + island.lift;
      if (cell.occupied === "." && free < 20) {
        session.enterPlot(x, z);
        const { plot } = session.state;
        expect(plot && x >= plot.x && x < plot.x + plot.width && z >= plot.z && z < plot.z + plot.depth).toBe(true);
        expect(put(x, level, z)).toEqual([]);
        free++;
      } else if (cell.occupied === "#" && blocked < 20) {
        expect(put(x, level, z)[0]?.code).toBe("terrain");
        blocked++;
      }
    }
    expect([free, blocked]).toEqual([20, 20]);
    session.leavePlot();
    expect(session.state.plot).toBeNull();
  });

  it("没有写出的块整块是未知", () => {
    const { terrain, count } = change((j) => void j.chunks.splice(5, 1))();
    expect([terrain.width, terrain.depth]).toEqual([128, 128]);
    expect(count.unknown).toBeGreaterThan(island.count.unknown);
    expect(count.clear + count.unknown + count.conflict).toBe(16384);
  });

  it("拒绝残缺或自相矛盾的文件", () => {
    const first = (j: Record<string, any>, state: string) => {
      for (const c of j.chunks) {
        for (let r = 0; r < 32; r++) {
          const i = c.state[r].indexOf(state);
          if (i >= 0) return { c, r, i };
        }
      }
      throw new Error(`文件里没有 ${state}`);
    };
    const edits: ((j: Record<string, any>) => void)[] = [
      (j) => void (j.format_version = "9"),
      (j) => void (j.chunk_size = 16),
      (j) => void (j.chunks = []),
      (j) => void (j.chunks[0].east += 1),
      (j) => void j.chunks.push(j.chunks[0]),
      (j) => void j.chunks[0].state.pop(),
      (j) => void (j.chunks[0].state[0] += "c"),
      (j) => void (j.chunks[0].surface[3] = "z".repeat(32)),
      // 看清的格缺高度。
      (j) => {
        const { c, r, i } = first(j, "c");
        c.height[r][i] = null;
      },
      // 没扫到的格却有读数。
      (j) => {
        const { c, r, i } = first(j, "?");
        c.height[r][i] = 3;
      },
      // 日期下标不在日期表里。
      (j) => {
        const { c, r, i } = first(j, "c");
        c.date[r][i] = 99;
      },
      // 矛盾格没有另一边。
      (j) => {
        const { c } = first(j, "x");
        c.conflicts.pop();
      },
      // 另一边指着一格不矛盾的。
      (j) => {
        const { c, r, i } = first(j, "c");
        c.conflicts.push({ ...c.conflicts[0], east: c.east + i, south: c.south + r });
      },
      (j) => {
        const { c, r, i } = first(j, "c");
        c.height[r][i] = 500;
      },
    ];
    for (const edit of edits) expect(change(edit)).toThrow(IslandMapError);
    expect(() => readIslandMap("{")).toThrow(IslandMapError);
    expect(() => readIslandMap('{"format":"pokoloom-island","format":"x"}')).toThrow(IslandMapError);
  });
});

describe("几百格见方的岛", () => {
  const wide = readIslandMap(mirrorTile(source, 3));
  const triangles = (geometries: readonly BufferGeometry[]) =>
    geometries.reduce((n, g) => n + g.index!.count / 3, 0);

  it("拼成 3×3 份后是 384×384，三种状态的格数各是九倍", () => {
    expect([wide.terrain.width, wide.terrain.depth]).toEqual([384, 384]);
    const { clear, unknown, conflict } = island.count;
    expect(wide.count).toEqual({
      cells: 384 * 384,
      clear: clear * 9,
      edited: 0,
      preset: 0,
      unknown: unknown * 9,
      conflict: conflict * 9,
    });
    const session = EditorSession.field(sampleCatalog, wide);
    session.enterPlot(300, 40);
    expect(session.state.plot).toMatchObject({ width: 32, depth: 32 });
  });

  it("大地形不做圆角，三角形少得多；从上往下看，每一列的顶面仍在地面高度", () => {
    const { terrain } = wide;
    const plain = terrainGeometries(terrain);
    expect(triangles(plain)).toBeLessThan(triangles(terrainGeometries(terrain, false)) / 2);
    expect(triangles(plain)).toBeLessThan(400_000);

    // 小一点的地形上逐列核对不带圆角的网格。
    const small = island.terrain;
    const mesh = terrainGeometries(small, true).flatMap((g) => {
      const [position, index] = [g.getAttribute("position"), g.index!];
      return Array.from({ length: index.count / 3 }, (_, i) =>
        [0, 1, 2].map((k) => new Vector3().fromBufferAttribute(position, index.getX(i * 3 + k))),
      );
    });
    // 只留朝上的面，按列分好，免得每一列都去试全部三角形。
    const tops = new Map<number, Vector3[][]>();
    for (const t of mesh) {
      const facing = t[1]!.clone().sub(t[0]!).cross(t[2]!.clone().sub(t[0]!));
      if (facing.y <= 0) continue;
      const [x0, x1] = [Math.min(...t.map((p) => p.x)), Math.max(...t.map((p) => p.x))];
      const [z0, z1] = [Math.min(...t.map((p) => p.z)), Math.max(...t.map((p) => p.z))];
      for (let z = Math.floor(z0 + 0.01); z < z1 - 0.01; z++) {
        for (let x = Math.floor(x0 + 0.01); x < x1 - 0.01; x++) {
          const key = z * small.width + x;
          if (!tops.has(key)) tops.set(key, []);
          tops.get(key)!.push(t);
        }
      }
    }
    const down = new Vector3(0, -1, 0);
    for (let z = 0; z < small.depth; z++) {
      for (let x = 0; x < small.width; x++) {
        // 水底也画，再深也有顶面：透过水看到的是真实的水底。
        const ground = small.height(x, z);
        const ray = new Ray(new Vector3(x + 0.5, 300, z + 0.5), down);
        const hits = (tops.get(z * small.width + x) ?? [])
          .map(([a, b, c]) => ray.intersectTriangle(a!, b!, c!, true, new Vector3())?.y)
          .filter((y) => y !== undefined);
        expect(Math.max(...hits)).toBeCloseTo(ground, 5);
      }
    }
  });
});

describe("三种状态的画法", () => {
  const { terrain } = island;
  const find = (state: number) => {
    const i = terrain.survey!.indexOf(state);
    return { x: i % terrain.width, z: Math.floor(i / terrain.width), i };
  };

  it("地面图每列一个像素，与地形一一对应：状态、地表、水面都记在里面；没有勘测数据的地形全是“看清”", () => {
    const texture = groundTexture(terrain);
    expect([texture.image.width, texture.image.height]).toEqual([128, 128]);
    const data = groundData(terrain);
    const every = (pick: (i: number) => number) => Array.from({ length: 128 * 128 }, (_, i) => pick(i));
    expect(every((i) => data[i * 4]! & 7)).toEqual([...terrain.survey!]);
    expect(every((i) => data[i * 4]! >> 3)).toEqual([...terrain.surface]);
    expect(every((i) => data[i * 4 + 1]!)).toEqual(
      every((i) => (terrain.water[i]! > terrain.ground[i]! ? terrain.water[i]! : 0)),
    );
    // 洼地暗一些，但不会全黑。
    expect(Math.min(...every((i) => data[i * 4 + 3]!))).toBeGreaterThan(120);
    const none = groundData(Terrain.flat(4, 4));
    expect(none).toHaveLength(64);
    expect([...none].filter((_, i) => i % 4 === 0)).toEqual(Array(16).fill(none[0]! & ~7));
    texture.dispose();
  });

  it("矛盾格上立着标记：每一小块最多一个，都立在矛盾格上", () => {
    const spots = markSpots(terrain);
    expect(spots.length).toBeGreaterThan(10);
    expect(spots.length).toBeLessThanOrEqual(island.conflicts.length);
    const blocks = new Set(spots.map((s) => `${s.x >> 3},${s.z >> 3}`));
    expect(blocks.size).toBe(spots.length);
    for (const s of spots) expect(terrain.surveyAt(s.x, s.z)).toBe(SURVEY.conflict);
    // 每一处矛盾所在的小块都有标记。
    for (const c of island.conflicts) expect(blocks.has(`${c.x >> 3},${c.z >> 3}`)).toBe(true);
    expect(markSpots(Terrain.flat(8, 8))).toEqual([]);
  });

  it("小地图上未知是两种深浅交替的条纹，矛盾是单独的深色，都与看清的地面不同", () => {
    const { data } = paintTerrain(terrain);
    const pixel = (i: number) => [data[i * 4], data[i * 4 + 1], data[i * 4 + 2]].join();
    const unknown = new Set<string>();
    const others = new Set<string>();
    terrain.survey!.forEach((state, i) => (state === SURVEY.unknown ? unknown : others).add(pixel(i)));
    expect(unknown.size).toBe(2);
    for (const tone of unknown) expect(others.has(tone)).toBe(false);
    const conflict = pixel(find(SURVEY.conflict).i);
    terrain.survey!.forEach((state, i) => expect(pixel(i) === conflict).toBe(state === SURVEY.conflict));
  });
});
