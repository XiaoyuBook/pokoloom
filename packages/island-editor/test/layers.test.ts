import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { demoLayers } from "../demo/layers";
import {
  EditorSession,
  IslandMapError,
  Plan,
  SURVEY,
  Terrain,
  isVerified,
  layIsland,
  readBlueprint,
  readDefaultIsland,
  readIslandMap,
  readPersonalIsland,
  vec,
} from "../src/core";
import { changeSpots } from "../src/render/world/SurveyMarks";
import { terrainGeometries } from "../src/render/world/terrainGeometry";
import { paintTerrain } from "../src/ui/mapImage";
import { sourceText } from "../src/ui/Survey";
import { sampleCatalog } from "./helpers";

// 与 Rust 端共用的小样本，由 crates/island_map/tests/default_island.rs 生成和核对。
const file = (name: string) =>
  readFileSync(new URL(`../../../crates/island_map/tests/data/${name}`, import.meta.url), "utf8");
const [baseText, mineText] = [file("base.json"), file("mine.json")];
const base = readDefaultIsland(baseText);
const mine = readPersonalIsland(mineText);
interface Look {
  east: number;
  south: number;
  source: "default" | "scanned" | "corrected";
  outside: boolean;
  conflict: boolean;
  height: number | null;
  verified: boolean;
  changed: boolean;
}
const looks = JSON.parse(file("looks.json")) as Look[];
const edit = (text: string, change: (json: any) => void) => {
  const json = JSON.parse(text);
  change(json);
  return JSON.stringify(json);
};

describe("默认岛垫底，用户数据盖在上面", () => {
  it("每一格的来源、高度、是否核实过、是否改动过都与 Rust 端说的一致", () => {
    const island = layIsland(base, mine);
    const { terrain, lift } = island;
    const known = new Map(looks.map((l) => [`${l.east},${l.south}`, l]));
    const changes = new Set(island.changes.map(({ x, z }) => `${x},${z}`));
    let seen = 0;
    for (let z = 0; z < terrain.depth; z++) {
      for (let x = 0; x < terrain.width; x++) {
        const { east, south } = island.toIsland(x, z);
        const look = known.get(`${east},${south}`);
        const state = terrain.surveyAt(x, z);
        const want = !look
          ? SURVEY.unknown
          : look.conflict
            ? SURVEY.conflict
            : look.outside
              ? SURVEY.outside
              : { default: SURVEY.preset, scanned: SURVEY.clear, corrected: SURVEY.edited }[look.source];
        expect(state, `东 ${east} 南 ${south}`).toBe(want);
        expect(isVerified(state)).toBe(look?.verified ?? false);
        expect(changes.has(`${x},${z}`)).toBe(look?.changed ?? false);
        if (look && look.height !== null) {
          const water = terrain.waterAt(x, z);
          const top = Math.max(terrain.height(x, z), water);
          // 被占的格高一层，样本里只有 (1,-3)。
          expect(top - lift).toBe(look.height + (east === 1 && south === -3 ? 1 : 0));
        }
        if (look) seen++;
      }
    }
    expect(seen).toBe(looks.length);
    expect(island.changes).toHaveLength(4);
  });

  it("没有用户数据时全部来自默认岛，没有一格算核实过，也没有一格算现场空地", () => {
    const island = layIsland(base, null);
    expect(island.count).toMatchObject({ clear: 0, edited: 0, conflict: 0 });
    expect(island.count.preset).toBeGreaterThan(30);
    expect(island.changes).toEqual([]);
    expect(island.site).toEqual({ confirmed: [], empty: [] });
    const session = EditorSession.field(sampleCatalog, island);
    const at = island.toEditor(-1, -2);
    const y = island.terrain.height(at.x, at.z);
    expect(session.state.site!.at(vec(at.x, y, at.z))).toBe("unknown");
    expect(sourceText(island.terrain, at.x, at.z)).toBe("来源：默认，没有核实过");
  });

  it("部分覆盖时，只有本人看清并且空着的格算现场空地", () => {
    const island = layIsland(base, mine);
    const { site } = EditorSession.field(sampleCatalog, island).state;
    const state = (east: number, south: number) => {
      const { x, z } = island.toEditor(east, south);
      return site!.at(vec(x, island.terrain.height(x, z), z));
    };
    expect(state(-1, -3)).toBe("empty");
    expect(state(0, 0)).toBe("empty");
    // 只有默认、扫过没看清、矛盾、被占。
    for (const [e, s] of [[-1, -2], [2, -3], [-1, 0], [1, -3]] as const) expect(state(e, s)).toBe("unknown");
    const { x, z } = island.toEditor(0, 0);
    expect(sourceText(island.terrain, x, z)).toBe("来源：本人改过，与默认不同");
  });

  it("全部覆盖时看不到默认岛的数", () => {
    const all = edit(mineText, (j) => {
      const row = <T,>(v: T) => Array.from({ length: 32 }, () => Array<T>(32).fill(v));
      j.chunks = JSON.parse(baseText).layers[0].chunks.map((c: any) => ({
        east: c.east,
        south: c.south,
        state: row("c").map((r) => r.join("")),
        surface: row("r").map((r) => r.join("")),
        occupied: row(".").map((r) => r.join("")),
        height: row(8),
        date: row(0),
        conflicts: [],
      }));
    });
    const { count, terrain } = layIsland(base, readPersonalIsland(all));
    expect(count).toEqual({ cells: count.cells, clear: count.cells, edited: 0, preset: 0, unknown: 0, conflict: 0 });
    expect(new Set(terrain.ground).size).toBe(1);
  });

  it("清空用户数据后，与从没有过用户数据一模一样", () => {
    layIsland(base, mine);
    const cleared = layIsland(base, readPersonalIsland(edit(mineText, (j) => void (j.chunks = []))));
    expect(cleared.terrain).toEqual(layIsland(base, null).terrain);
  });

  it("没量过高度的水面画在海面，不冒充量过；岛外画成海，不计入格数", () => {
    const island = layIsland(base, null);
    const { terrain, count } = island;
    const water = island.toEditor(-4, 0);
    expect(terrain.waterAt(water.x, water.z)).toBe(terrain.sea);
    const outside = island.toEditor(-5, 0);
    expect(terrain.surveyAt(outside.x, outside.z)).toBe(SURVEY.outside);
    expect(terrain.waterAt(outside.x, outside.z)).toBe(terrain.sea);
    expect(count.cells).toBe(terrain.width * terrain.depth - 6);
    // 除了这种水面没有别的水时，海面比最低的地还低一层。
    const dry = readDefaultIsland(
      edit(baseText, (j) => {
        for (const c of j.layers[0].chunks) {
          c.state = c.state.map((r: string, i: number) =>
            [...r].map((s, k) => (c.surface[i][k] === "w" ? "?" : s)).join(""),
          );
          c.height = c.height.map((r: unknown[], i: number) => r.map((h, k) => (c.surface[i][k] === "w" ? null : h)));
          c.surface = c.surface.map((r: string) => r.replaceAll("w", "?"));
        }
      }),
    );
    const land = layIsland(dry, null);
    expect(land.terrain.sea).toBe(land.lift - 1);
    expect(land.terrain.floor).toBeGreaterThanOrEqual(0);
  });

  it("山上的小水池不是海：比它低的陆地不会画成海底", () => {
    // 一片高 0 的低地，(0,0) 是高 20 的水池；`ocean` 是水面高 -2 的海占几行。
    const build = (ocean: number) =>
      layIsland(
        readDefaultIsland(
          edit(baseText, (j) => {
            const at = (x: number, z: number) => (x + z === 0 ? "pool" : z >= 32 - ocean ? "ocean" : "land");
            const rows = <T>(pick: (kind: string) => T) =>
              Array.from({ length: 32 }, (_, z) => Array.from({ length: 32 }, (_, x) => pick(at(x, z))));
            j.layers[0].chunks = [
              {
                east: 0,
                south: 0,
                state: rows(() => "c").map((r) => r.join("")),
                surface: rows((k) => (k === "land" ? "g" : "w")).map((r) => r.join("")),
                height: rows((k) => ({ pool: 20, ocean: -2, land: 0 })[k]),
              },
            ];
          }),
        ),
        null,
      );
    for (const ocean of [0, 1, 8, 31]) {
      const { terrain, lift } = build(ocean);
      expect(terrain.height(5, 0)).toBe(lift);
      expect(terrain.sea).toBeLessThanOrEqual(lift);
      if (ocean) expect(terrain.sea).toBe(lift - 2);
      // 水池还在原来的高度。
      expect(terrain.waterAt(0, 0)).toBe(lift + 20);
      expect(terrain.floor).toBeGreaterThanOrEqual(0);
    }
  });

  it("大片未知也能打开：几百格见方、只有几格数据的岛", () => {
    const sparse = readDefaultIsland(
      edit(baseText, (j) => {
        const { chunks } = j.layers[0];
        chunks.push({ ...chunks[0], east: 480, south: 480 });
      }),
    );
    const { terrain, count, size } = layIsland(sparse, null);
    expect([terrain.width, terrain.depth]).toEqual([544, 544]);
    expect(count.unknown / count.cells).toBeGreaterThan(0.999);
    expect(size.y).toBeLessThan(30);
    const triangles = terrainGeometries(terrain).reduce((n, g) => n + g.index!.count / 3, 0);
    expect(triangles).toBeLessThan(60_000);
    expect(paintTerrain(terrain).data).toHaveLength(544 * 544 * 4);
  });
});

describe("在岛上的规划存成蓝图再打开", () => {
  const plan = () => {
    const session = EditorSession.field(sampleCatalog, layIsland(base, mine));
    const { x, y, z } = session.state.plan.terrain.origin!;
    const draft = { placeableId: "blk_brick", at: vec(x, y + 1, z), rotation: 0 as const };
    expect(session.state.plan.commit([], [draft]).problems).toEqual([]);
    return session.exportBlueprint();
  };

  it("宝可梦中心门前是定位点；还是这座岛时接着在上面规划", () => {
    const island = layIsland(base, mine);
    const json = readBlueprint(JSON.parse(plan()));
    const { x, z } = island.toEditor(0, 0);
    expect(json.anchor).toEqual({ width_x: x, height_y: island.lift, depth_z: z });
    expect(Plan.fromBlueprint(json, sampleCatalog, undefined, island.terrain).terrain).toBe(island.terrain);
    expect(Plan.fromBlueprint(json, sampleCatalog).terrain.name).toBeNull();
  });

  it("岛的大小没变、原点却挪了时，不套用地形，免得错位", () => {
    const json = readBlueprint(JSON.parse(plan()));
    const moved = layIsland(
      readDefaultIsland(edit(baseText, (j) => j.layers[0].chunks.forEach((c: any) => void (c.east -= 32)))),
      readPersonalIsland(edit(mineText, (j) => j.chunks.pop())),
    );
    const island = layIsland(base, mine);
    expect(moved.terrain.width).toBe(island.terrain.width);
    expect(moved.terrain.depth).toBe(island.terrain.depth);
    expect(Plan.fromBlueprint(json, sampleCatalog, undefined, moved.terrain).terrain).not.toBe(moved.terrain);
  });
});

describe("默认岛文件", () => {
  it("拒绝残缺或自相矛盾的文件", () => {
    const bad: ((j: any) => void)[] = [
      (j) => void (j.format = "pokoloom-island"),
      (j) => void (j.format_version = "0.2"),
      (j) => void (j.chunk_size = 16),
      (j) => void delete j.layers,
      (j) => void (j.layers = []),
      (j) => void (j.layers[0].id = "cave"),
      (j) => void (j.layers[0].chunks = null),
      (j) => void (j.layers[0].chunks[0] = null),
      (j) => void (j.layers[0].chunks[0].east = 1),
      (j) => void j.layers[0].chunks.push(j.layers[0].chunks[0]),
      (j) => void (j.layers[0].chunks[0].state[0] = "?"),
      (j) => void (j.layers[0].chunks[0].state[0] = "z".repeat(32)),
      (j) => void (j.layers[0].chunks[0].state[0] = "c".repeat(32)),
      (j) => void (j.layers[0].chunks[0].height[0][0] = 1),
      (j) => void (j.layers[0].chunks[0].surface[0] = "g".repeat(32)),
    ];
    for (const change of bad) expect(() => readDefaultIsland(edit(baseText, change))).toThrow(IslandMapError);
    for (const text of ["", "null", "[]", baseText.slice(0, 500)]) {
      expect(() => readDefaultIsland(text)).toThrow(IslandMapError);
    }
  });

  it("后面加的层读不懂也不影响露天层", () => {
    const newer = readDefaultIsland(edit(baseText, (j) => void j.layers.push({ id: "cave-1", 别的: 1 })));
    expect(newer.unreadLayers).toEqual(["cave-1"]);
    expect(newer.chunks).toEqual(base.chunks);
  });

  it("两种文件不会读混", () => {
    expect(() => readDefaultIsland(mineText)).toThrow(IslandMapError);
    expect(() => readIslandMap(baseText)).toThrow(IslandMapError);
  });

  it("还没有录入数据的空文件认得出来", () => {
    const empty = readDefaultIsland(edit(baseText, (j) => void (j.layers[0].chunks = [])));
    expect([empty.blank, base.blank]).toEqual([true, false]);
    expect(() => layIsland(empty, null)).toThrow(IslandMapError);
    expect(readDefaultIsland(readFileSync(new URL("../../../data/default-island.json", import.meta.url), "utf8"))).toBeDefined();
  });
});

describe("画面上的区分", () => {
  const scan = readFileSync(new URL("../demo/data/sim-island-128.json", import.meta.url), "utf8");
  const text = demoLayers(scan);
  const { terrain } = layIsland(readDefaultIsland(text.preset), readPersonalIsland(text.mine));

  it("小地图上，默认的列带疏点，改正过的列有自己的颜色", () => {
    const { data } = paintTerrain(terrain);
    const plain = paintTerrain(new Terrain({ ...terrain, survey: new Uint8Array(terrain.survey!.length) } as any)).data;
    const same = (i: number) => [0, 1, 2].every((k) => data[i * 4 + k] === plain[i * 4 + k]);
    const tally = { dotted: 0, bare: 0 };
    terrain.survey!.forEach((state, i) => {
      if (state === SURVEY.edited) expect(same(i)).toBe(false);
      if (state === SURVEY.preset) tally[same(i) ? "bare" : "dotted"]++;
    });
    expect(tally.dotted).toBeGreaterThan(300);
    expect(tally.bare).toBeGreaterThan(tally.dotted * 10);
  });

  it("改动过的地方每片取一处，都落在改动过的列上", () => {
    const all = new Set(terrain.changes.map(({ x, z }) => `${x},${z}`));
    const spots = changeSpots(terrain);
    expect(spots.length).toBeGreaterThan(1);
    expect(spots.length).toBeLessThan(all.size);
    for (const { x, z } of spots) expect(all.has(`${x},${z}`)).toBe(true);
  });
});
