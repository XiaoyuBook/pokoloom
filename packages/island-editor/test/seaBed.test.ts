import { describe, expect, it } from "vitest";
import { type Color, DataArrayTexture, MeshBasicMaterial, Vector3 } from "three";
import { IslandMapError, Plan, SURFACE, aimAt, layIsland, readDefaultIsland, readPersonalIsland, vec } from "../src/core";
import { Bubbles, bubbleVents } from "../src/render/world/Bubbles";
import { underGeometry } from "../src/render/world/Water";
import { World } from "../src/render/world/World";
import { Daylight } from "../src/render/world/light";
import { WATER_DROP, createStage, seaLook, throughWater } from "../src/render/world/stage";
import { paintTerrain } from "../src/ui/mapImage";
import { sampleCatalog } from "./helpers";

const N = 32;
const grid = <T>(fill: T, spots: Record<string, T> = {}) =>
  Array.from({ length: N }, (_, z) => Array.from({ length: N }, (_, x) => spots[`${x},${z}`] ?? fill));
const text = (rows: string[][]) => rows.map((r) => r.join(""));

interface Sample {
  /** 露天层：水面的格和水面高度。 */
  readonly water: Record<string, number>;
  /** 水底层：水底的高度和地表。 */
  readonly beds?: Record<string, readonly [number, string]>;
  readonly land?: Record<string, number>;
  readonly edit?: (file: any) => void;
}
/** 一块高度 0 的草地，上面有几格水。可以带水底层、方块层和物件层。 */
function preset({ water, beds, land = {}, edit = () => {} }: Sample): string {
  const wet = (of: (level: number) => unknown) => Object.fromEntries(Object.entries(water).map(([k, v]) => [k, of(v)]));
  const file = {
    format: "pokoloom-default-island",
    format_version: "0.1",
    name: "样本",
    chunk_size: N,
    layers: [
      {
        id: "open-air",
        chunks: [
          {
            east: 0,
            south: 0,
            state: text(grid("c")),
            surface: text(grid("g", wet(() => "w") as Record<string, string>)),
            height: grid(0, { ...land, ...(wet((level) => level) as Record<string, number>) }),
          },
        ],
      },
      ...(beds
        ? [
            {
              id: "open-air-beds",
              chunks: [
                {
                  east: 0,
                  south: 0,
                  surface: text(grid("?", Object.fromEntries(Object.entries(beds).map(([k, [, s]]) => [k, s])))),
                  height: grid<number | null>(null, Object.fromEntries(Object.entries(beds).map(([k, [h]]) => [k, h]))),
                },
              ],
            },
          ]
        : []),
    ] as any[],
  };
  edit(file);
  return JSON.stringify(file);
}
const open = (sample: Sample) => layIsland(readDefaultIsland(preset(sample)), null);

describe("默认岛的水底层", () => {
  /** 一条水沟：水面比岸低一层，中间一格深三层。 */
  const ditch: Sample = {
    water: { "4,4": -1, "5,4": -1, "6,4": -1 },
    beds: { "4,4": [-2, "s"], "5,4": [-4, "r"], "6,4": [-2, "s"] },
  };

  it("水底按记下的高度和地表画，不再一律垫在水面下一格", () => {
    const { terrain, lift } = open(ditch);
    const at = (x: number) => [terrain.height(x, 4) - lift, terrain.waterAt(x, 4) - lift, terrain.surface[4 * N + x]];
    expect(at(4)).toEqual([-2, -1, SURFACE.sand]);
    expect(at(5)).toEqual([-4, -1, SURFACE.rock]);
    // 岸上不受影响。
    expect(at(3)).toEqual([0, -lift, SURFACE.turf]);
    // 最深的水底也不会低于第 0 层。
    expect(Math.min(...terrain.ground)).toBeGreaterThanOrEqual(0);
    expect(readDefaultIsland(preset(ditch)).unreadLayers).toEqual([]);
  });

  it("没有水底层的文件照旧：垫在水面下一格", () => {
    const { terrain, lift } = open({ water: ditch.water });
    expect([4, 5, 6].map((x) => terrain.height(x, 4) - lift)).toEqual([-2, -2, -2]);
  });

  it("没记水底的水面格照着旁边知道的画", () => {
    const { terrain, lift } = open({ ...ditch, beds: { "4,4": [-3, "r"] } });
    expect([4, 5, 6].map((x) => terrain.height(x, 4) - lift)).toEqual([-3, -3, -3]);
    expect([4, 5, 6].map((x) => terrain.surface[4 * N + x])).toEqual([SURFACE.rock, SURFACE.rock, SURFACE.rock]);
  });

  it("水底的方块和立在水底的物件都画得出来", () => {
    const { terrain, lift } = open({
      ...ditch,
      edit: (file) =>
        file.layers.push(
          {
            id: "open-air-blocks",
            keys: ["sample:sand", "sample:rock"],
            chunks: [{ east: 0, south: 0, block: grid<number[] | null>(null, { "4,4": [0, 2], "5,4": [1, 1] }) }],
          },
          {
            id: "open-air-objects",
            kinds: [{ asset_key: "sample:coral", look: "coral" }],
            objects: [
              [0, 5, 4, -4, 0],
              [0, 4, 4, -3, 0],
            ],
          },
        ),
    });
    const { blocks, objects } = terrain;
    const column = (x: number) => [...blocks!.cells.slice(blocks!.start[4 * N + x], blocks!.start[4 * N + x + 1])];
    expect(column(4)).toEqual([1, 1]);
    expect(column(5)).toEqual([2]);
    // 埋在水底以下的那件不画。
    expect(objects.map((o) => [o.at.x, o.at.y - lift, o.at.z])).toEqual([[5, -4, 4]]);
  });

  it("自己扫到那里已经是陆地，就不用水底", () => {
    const mine = readPersonalIsland(
      JSON.stringify({
        format: "pokoloom-island",
        format_version: "0.1",
        name: "我的",
        chunk_size: N,
        dates: ["2026-12-30"],
        chunks: [
          {
            east: 0,
            south: 0,
            state: text(grid("?", { "5,4": "c" })),
            surface: text(grid("?", { "5,4": "g" })),
            occupied: text(grid("?", { "5,4": "." })),
            height: grid<number | null>(null, { "5,4": 0 }),
            date: grid<number | null>(null, { "5,4": 0 }),
            conflicts: [],
          },
        ],
        sites: [],
        objects: [],
      }),
    );
    const { terrain, lift } = layIsland(readDefaultIsland(preset(ditch)), mine);
    expect([terrain.height(5, 4) - lift, terrain.waterAt(5, 4)]).toEqual([0, 0]);
  });

  it("拒绝对不上的水底层", () => {
    const broken: Sample[] = [
      // 水底不低于水面。
      { ...ditch, beds: { "4,4": [-1, "s"] } },
      // 那一格不是水。
      { ...ditch, beds: { "9,9": [-3, "s"] } },
      // 地表认不出，或写成了水。
      { ...ditch, beds: { "4,4": [-3, "z"] } },
      { ...ditch, beds: { "4,4": [-3, "w"] } },
      { ...ditch, edit: (file) => void (file.layers[1].chunks[0].height[4][4] = 1.5) },
      { ...ditch, edit: (file) => void (file.layers[1].chunks[0].height[4][4] = null) },
      { ...ditch, edit: (file) => void file.layers[1].chunks[0].height.pop() },
      { ...ditch, edit: (file) => void delete file.layers[1].chunks },
      { ...ditch, edit: (file) => void file.layers[1].chunks.push(file.layers[1].chunks[0]) },
    ];
    for (const sample of broken) {
      expect(() => readDefaultIsland(preset(sample)), JSON.stringify(sample.beds)).toThrow(IslandMapError);
    }
  });
});

describe("整座在海里的岛", () => {
  /** 整块都是水，水深 deep 层，有一列再深 3 层；宝可梦中心门前那一格在小山底下，露天看到的是山顶。 */
  const basin = (level: number, deep = 6): Sample => {
    const water: Record<string, number> = {};
    const beds: Record<string, readonly [number, string]> = {};
    for (let z = 0; z < N; z++) {
      for (let x = 0; x < N; x++) {
        if (x === 0 && z === 0) continue;
        water[`${x},${z}`] = level;
        beds[`${x},${z}`] = [level - (x === 8 ? deep + 3 : deep), "s"];
      }
    }
    return { water, beds, land: { "0,0": 3 } };
  };

  it("海面高过宝可梦中心门前的地面，就在水底规划", () => {
    const { terrain, lift } = open(basin(6));
    expect(terrain.undersea).toBe(true);
    expect(terrain.sea - lift).toBe(6);
    // 能放东西的是水底，不是水面。
    expect(terrain.standing(5, 5) - lift).toBe(0);
    expect(terrain.standing(8, 5) - lift).toBe(-3);
    const plan = new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(N, 40, N) }, [], undefined, undefined, terrain);
    const hit = aimAt(plan, new Vector3(5.5, 30, 5.5), new Vector3(0, -1, 0));
    expect(hit?.solid.y).toBe(lift - 1);
    expect(hit?.free.y).toBe(lift);
  });

  it("平常的岛，水面仍然可以放东西", () => {
    const { terrain, lift } = open(basin(-1));
    expect(terrain.undersea).toBe(false);
    expect(terrain.standing(8, 5) - lift).toBe(-2);
    const plan = new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(N, 40, N) }, [], undefined, undefined, terrain);
    const hit = aimAt(plan, new Vector3(8.5, 30, 5.5), new Vector3(0, -1, 0));
    expect([hit?.solid.y, hit?.free.y]).toEqual([lift - 2, lift - 2]);
  });

  // 反例：城镇在水面下 14 层。水色盖得太快时，那里只透出两三成原来的颜色，一片发白，看不清水底。
  it("城镇那么深的水底，隔着水每种颜色仍透出一半以上", () => {
    const { terrain } = open(basin(14, 14));
    expect(terrain.undersea).toBe(true);
    const depth = terrain.sea - terrain.origin!.y;
    expect(depth).toBe(14);
    for (const share of throughWater(depth, seaLook(terrain))) expect(share).toBeGreaterThanOrEqual(0.5);
    // 再往下越来越暗，但最深处也不是一片水色。
    const deeper = throughWater(depth + 25, seaLook(terrain));
    deeper.forEach((share, i) => expect(share).toBeLessThan(throughWater(depth, seaLook(terrain))[i]!));
    expect(Math.max(...deeper)).toBeGreaterThan(0.3);
    expect(throughWater(0, seaLook(terrain))).toEqual([1, 1, 1]);
    // 在水下看不了太远：地块以外渐渐隐进水色里，但不会整个隐没。
    const [, most] = seaLook(terrain).veil!;
    expect(most).toBeGreaterThan(0);
    expect(most).toBeLessThan(1);
  });

  it("平常的海照旧是浓浓的水色，深处看不到水底的花纹", () => {
    const { terrain } = open(basin(-1));
    expect(terrain.undersea).toBe(false);
    expect(Math.max(...throughWater(8, seaLook(terrain)))).toBeLessThan(0.05);
    // 岸边一格深的地方还看得清。
    expect(throughWater(1, seaLook(terrain))[1]).toBeGreaterThan(0.55);
    // 地块以外也不往水色里隐，水底的光网照旧是浅滩那么密。
    expect(seaLook(terrain).veil).toBeNull();
    expect(seaLook(terrain).net).toBe(1);
  });

  // 反例：水深超过 12 层。地图外垫的那片底停在 12 层深，比它深的水底全被它盖住。
  it("地图外垫在水下的底比地图里最深的地方还低，盖不住深处的水底", () => {
    for (const sample of [basin(20, 20), basin(6), basin(-1)]) {
      const { terrain } = open(sample);
      const under = underGeometry(terrain);
      const heights = [...under.getAttribute("position").array].filter((_, i) => i % 3 === 1);
      expect(Math.max(...heights)).toBeLessThan(Math.min(...terrain.ground));
      // 也不高于地图外的海底，四周的水底才接得上。
      expect(Math.max(...heights)).toBeLessThan(terrain.floor);
      under.dispose();
    }
  });

  it("水底一串串往上冒泡，只从够深的水底冒，平常的岛不冒", () => {
    // 一半水深 8 层，一半只有 2 层；左上角是山。
    const sample = basin(8, 8);
    const beds = Object.fromEntries(
      Object.entries(sample.beds!).map(([k, bed]) => [k, Number(k.split(",")[1]) < N / 2 ? bed : ([6, "s"] as const)]),
    );
    const { terrain } = open({ ...sample, beds });
    const vents = bubbleVents(terrain);
    expect(vents.length).toBeGreaterThan(0);
    for (const v of vents) {
      const [x, z] = [Math.floor(v.x), Math.floor(v.z)];
      expect(z).toBeLessThan(N / 2);
      expect(v.y).toBe(terrain.height(x, z));
      // 升到水面为止。
      expect(v.y + v.rise).toBeCloseTo(terrain.waterAt(x, z) - WATER_DROP);
      expect(v.rise).toBeGreaterThanOrEqual(2.5);
    }
    // 位置是固定的。
    expect(bubbleVents(terrain)).toEqual(vents);
    const bubbles = new Bubbles(terrain, createStage());
    expect(bubbles.mesh.geometry.instanceCount).toBe(vents.length * 6);
    expect(bubbles.mesh.geometry.getAttribute("vent").count).toBe(vents.length * 6);
    bubbles.dispose();
    expect(bubbleVents(open(basin(-1)).terrain)).toEqual([]);
  });

  // 反例：水的颜色写死成白天的，天黑以后岸上暗下来，海和水底还是一片亮蓝。
  it("天黑以后，海水和远处隐进去的颜色跟着变暗，整座在海里的岛也一样", () => {
    for (const level of [-1, 6]) {
      const light = new Daylight();
      const stage = createStage(light);
      const world = new World(open(basin(level)).terrain, stage, light, new DataArrayTexture(), new MeshBasicMaterial());
      const read = () =>
        [stage.haze, stage.veil, stage.seaShallow, stage.seaDeep].map(({ value }: { value: Color }) => value.r + value.g + value.b);
      const day = read();
      light.blend(1);
      read().forEach((dark, i) => expect(dark).toBeLessThan(day[i]! * 0.6));
      world.dispose();
    }
  });

  it("小地图上看得出水底的地形", () => {
    const { terrain } = open(basin(6));
    const { data } = paintTerrain(terrain);
    const pixel = (x: number, z: number) => [0, 1, 2].map((k) => data[(z * N + x) * 4 + k]);
    // 深三层的那一列比旁边暗，不是一片同样的水色。
    expect(pixel(8, 5)).not.toEqual(pixel(5, 5));
  });
});
