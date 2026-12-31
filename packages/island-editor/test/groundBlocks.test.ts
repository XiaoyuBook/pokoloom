import { type InstancedMesh, Matrix4, MeshBasicMaterial, type Object3D, Vector3 } from "three";
import { describe, expect, it } from "vitest";
import { type IconStore, IslandMapError, layIsland, readDefaultIsland, readPersonalIsland, Terrain, type TerrainObject } from "../src/core";
import { Fixtures, rails } from "../src/render/world/Fixtures";
import { GroundSkins } from "../src/render/world/groundSkins";

const N = 32;
const grid = <T>(fill: T, spots: Record<string, T> = {}) =>
  Array.from({ length: N }, (_, z) => Array.from({ length: N }, (_, x) => spots[`${x},${z}`] ?? fill));
const text = (rows: string[][]) => rows.map((r) => r.join(""));

/** 一块平地，(3,2) 高 4，(5,5) 是水。外观层只写了几格。 */
const preset = (edit: (look: any) => void = () => {}) => {
  const look = {
    id: "open-air-blocks",
    keys: ["sample:grass", "sample:brick"],
    chunks: [
      {
        east: 0,
        south: 0,
        block: grid<number[] | null>(null, { "0,0": [0, 1], "3,2": [1, 1, 0, 2, -1, 1], "5,5": [0, 1], "1,0": [1, 1] }),
      },
    ],
  };
  edit(look);
  return JSON.stringify({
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
            surface: text(grid("g", { "5,5": "w" })),
            height: grid(0, { "3,2": 4 }),
          },
        ],
      },
      look,
    ],
  });
};
/** 本人的岛：给定的格看清了，其余没扫到。 */
const mine = (spots: Record<string, { height: number; occupied?: boolean }>) => {
  const pick = <T>(fill: T, of: (s: { height: number; occupied?: boolean }) => T) =>
    grid(fill, Object.fromEntries(Object.entries(spots).map(([k, s]) => [k, of(s)])));
  return readPersonalIsland(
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
          state: text(pick("?", () => "c")),
          surface: text(pick("?", () => "g")),
          occupied: text(pick("?", (s) => (s.occupied ? "#" : "."))),
          height: pick<number | null>(null, (s) => s.height),
          date: pick<number | null>(null, () => 0),
          conflicts: [],
        },
      ],
      sites: [],
      objects: [],
    }),
  );
};
const column = (land: ReturnType<typeof layIsland>, x: number, z: number) => {
  const { blocks, width } = land.terrain;
  const i = z * width + x;
  return [...blocks!.cells.slice(blocks!.start[i], blocks!.start[i + 1])];
};

describe("默认岛的方块外观层", () => {
  it("每列从上往下展开，没写的列、水面都没有", () => {
    const land = layIsland(readDefaultIsland(preset()), null);
    expect(column(land, 0, 0)).toEqual([1]);
    expect(column(land, 3, 2)).toEqual([2, 1, 1, 0]);
    expect(column(land, 4, 4)).toEqual([]);
    expect(column(land, 5, 5)).toEqual([]);
  });

  it("扫描后没变的格照用，改过或被占的格不用", () => {
    const own = mine({ "0,0": { height: 0 }, "3,2": { height: 5 }, "1,0": { height: 0, occupied: true } });
    const land = layIsland(readDefaultIsland(preset()), own);
    expect(column(land, 0, 0)).toEqual([1]);
    expect(column(land, 3, 2)).toEqual([]);
    expect(column(land, 1, 0)).toEqual([]);
  });

  it("没有这一层的默认岛照常打开", () => {
    const json = JSON.parse(preset());
    json.layers.pop();
    expect(layIsland(readDefaultIsland(JSON.stringify(json)), null).terrain.blocks).toBeNull();
  });

  it("拒绝坏掉的外观层", () => {
    for (const edit of [
      (l) => void (l.keys = ["坏标识"]),
      (l) => void (l.keys = ["a:b", "a:b"]),
      (l) => void (l.keys = Array.from({ length: 129 }, (_, i) => `a:b${i}`)),
      (l) => void (l.chunks[0].block[0][0] = [2, 1]),
      (l) => void (l.chunks[0].block[0][0] = [0]),
      (l) => void (l.chunks[0].block[0][0] = [0, 0]),
      (l) => void (l.chunks[0].block[0][0] = [0, 9999]),
      (l) => void l.chunks[0].block.pop(),
      (l) => void delete l.chunks,
    ] as ((l: any) => void)[]) {
      expect(() => readDefaultIsland(preset(edit))).toThrow(IslandMapError);
    }
  });
});

describe("地面贴图", () => {
  const terrain = layIsland(readDefaultIsland(preset()), null).terrain;
  const red = { width: 2, height: 2, data: new Uint8ClampedArray([200, 0, 0, 255, 200, 0, 0, 255, 200, 0, 0, 255, 200, 0, 0, 255]) };
  const store = (pixels: (key: string) => Promise<unknown>) => ({ pixels }) as unknown as IconStore;

  it("读到图标后换上，缺图标的方块留空，拿掉素材包就退回默认", async () => {
    const skins = new GroundSkins(terrain);
    let ready = 0;
    await skins.use(store(async (key) => (key === "sample:brick" ? red : null)), () => ready++);
    expect([ready, skins.uniforms.skinned.value]).toEqual([1, 1]);
    const { data, depth } = skins.uniforms.groundSkins.value.image;
    expect(depth).toBe(4);
    const layer = data!.length / 4;
    expect(data![3]).toBe(0);
    expect(data![layer * 2 + 3]).toBe(255);
    await skins.use(null, () => ready++);
    expect([ready, skins.uniforms.skinned.value]).toEqual([1, 0]);
  });

  it("换包后，上一包晚到的图标不生效", async () => {
    const skins = new GroundSkins(terrain);
    let release = () => {};
    const late = new Promise<unknown>((done) => (release = () => done(red)));
    let ready = 0;
    const old = skins.use(store(() => late), () => ready++);
    await skins.use(null, () => ready++);
    release();
    await old;
    expect([ready, skins.uniforms.skinned.value]).toEqual([0, 0]);
  });
});

const meshes = (group: Object3D) => {
  const found: InstancedMesh[] = [];
  group.traverse((o) => "isInstancedMesh" in o && found.push(o as InstancedMesh));
  return found;
};

describe("原有的树和栅栏", () => {
  const layer = (objects: unknown[], kinds: unknown[] = [{ asset_key: "sample:fence", look: "fence" }, { asset_key: "sample:x", look: "castle" }]) => ({
    id: "open-air-objects",
    kinds,
    objects,
  });
  const island = (stand: object) => {
    const json = JSON.parse(preset());
    json.layers.push(stand);
    return readDefaultIsland(JSON.stringify(json));
  };
  const standing = (terrain: Terrain) => {
    const { x, z } = terrain.origin!;
    return terrain.objects.map(({ at }) => `${at.x - x},${at.z - z}`);
  };

  it("立在地面上；扫描后改过、被占的格不再画，一样的照旧，不认识的样子不画", () => {
    const base = island(layer([[0, 1, 1, 0, 0], [0, 2, 1, 0, 1], [0, 3, 2, 4, 0], [0, 6, 6, 0, 0], [1, 7, 7, 0, 0]]));
    expect(base.unreadLayers).toEqual([]);
    const { terrain } = layIsland(base, null);
    expect(standing(terrain)).toEqual(["1,1", "2,1", "3,2", "6,6", "7,7"]);
    expect(meshes(new Fixtures(terrain, new MeshBasicMaterial()).group).map((m) => m.count)).toEqual([4, 1]);
    for (const { at } of terrain.objects) expect(at.y).toBe(terrain.height(at.x, at.z));
    const after = layIsland(base, mine({ "1,1": { height: 0 }, "2,1": { height: 1 }, "6,6": { height: 0, occupied: true } }));
    expect(standing(after.terrain)).toEqual(["1,1", "3,2", "7,7"]);
  });

  it("贴墙架高的看背后那格，多格的看占的每一格", () => {
    const kinds = [{ asset_key: "sample:vine", look: "dry-vine" }, { asset_key: "sample:rock", look: "boulder", size: [2, 1, 3] }];
    // 藤在 (4,2) 半空，背靠西边高 4 的 (3,2)。石头面朝东，占 (8..10, 9..10)。
    const base = island(layer([[0, 4, 2, 2, 1], [0, 4, 2, 3, 1], [1, 10, 10, 0, 1]], kinds));
    const left = (spots: Parameters<typeof mine>[0]) => standing(layIsland(base, mine(spots)).terrain);
    expect(left({})).toEqual(["4,2", "4,2", "10,10"]);
    expect(left({ "3,2": { height: 0 } })).toEqual(["10,10"]);
    expect(left({ "5,2": { height: 3 } })).toEqual(["4,2", "4,2", "10,10"]);
    for (const spot of ["8,9", "10,9", "8,10"]) expect(left({ [spot]: { height: 1 } }), spot).toEqual(["4,2", "4,2"]);
    for (const spot of ["11,10", "10,11", "7,9", "9,8"]) expect(left({ [spot]: { height: 1 } }), spot).toHaveLength(3);
    // 画出来的也落在同样的格里。
    const { terrain } = layIsland(base, null);
    const { group } = new Fixtures(terrain, new MeshBasicMaterial());
    const rock = meshes(group)[1]!;
    const middle = new Vector3().setFromMatrixPosition(rock.instanceMatrix && new Matrix4().fromArray(rock.instanceMatrix.array));
    expect([middle.x - terrain.origin!.x, middle.z - terrain.origin!.z]).toEqual([expect.closeTo(9.5), expect.closeTo(10)]);
  });

  it("埋在地面以下的不画；坏文件整份拒绝", () => {
    expect(layIsland(island(layer([[0, 1, 1, -1, 0], [0, 3, 2, 3, 0]])), null).terrain.objects).toEqual([]);
    for (const bad of [[[5, 1, 1, 0, 0]], [[0, 1, 1, 0, 4]], [[0, 1, 1, 0]], [[0, 1.5, 1, 0, 0]], [[0, 1, 1, 0, 0], [0, 1, 1, 0, 0]]]) {
      expect(() => island(layer(bad))).toThrow(IslandMapError);
    }
    for (const bad of [{ asset_key: undefined }, { size: [1, 0, 1] }, { size: [1, 1] }, { size: [17, 1, 1] }, { color: "red" }]) {
      expect(() => island(layer([], [{ asset_key: "sample:fence", look: "fence", ...bad }]))).toThrow(IslandMapError);
    }
  });

  it("楼梯低的一侧对着朝向，高的一侧与背后高一级的地面齐平", () => {
    for (const look of ["wood-stairs", "stone-stairs"] as const) {
      for (const [turn, dx, dz] of [[0, 0, 1], [1, 1, 0], [2, 0, -1], [3, -1, 0]] as const) {
        const objects: TerrainObject[] = [{ look, key: "sample:stairs", size: { x: 1, y: 1, z: 1 }, color: null, at: { x: 1, y: 0, z: 2 }, turn }];
        const { group } = new Fixtures({ objects } as unknown as Terrain, new MeshBasicMaterial());
        const mesh = meshes(group)[0]!;
        const [place, p] = [new Matrix4(), new Vector3()];
        mesh.getMatrixAt(0, place);
        const spots = mesh.geometry.getAttribute("position");
        const [front, back] = [[0], [0]];
        for (let i = 0; i < spots.count; i++) {
          p.fromBufferAttribute(spots, i).applyMatrix4(place);
          expect(Math.max(Math.abs(p.x - 1.5), Math.abs(p.z - 2.5))).toBeLessThan(0.52);
          const ahead = (p.x - 1.5) * dx + (p.z - 2.5) * dz;
          if (Math.abs(ahead) > 0.4) (ahead > 0 ? front : back).push(p.y);
        }
        expect(Math.max(...front)).toBeLessThan(0.3);
        expect(Math.max(...back)).toBeCloseTo(1, 1);
      }
    }
  });

  it("分区画的合起来一件不少，每一区的范围盖得住里面的物件", () => {
    const objects = Array.from({ length: 600 }, (_, i): TerrainObject => ({
      look: i % 2 ? "dry-grass" : "boulder",
      key: "sample:x",
      size: { x: 1, y: 1, z: 1 },
      color: null,
      at: { x: (i * 37) % 200, y: i % 9, z: (i * 53) % 170 },
      turn: i % 4,
    }));
    const fixtures = new Fixtures({ objects } as unknown as Terrain, new MeshBasicMaterial());
    const all = meshes(fixtures.group);
    expect(all.length).toBeGreaterThan(6);
    const seen: string[] = [];
    for (const mesh of all) {
      const [place, p] = [new Matrix4(), new Vector3()];
      for (let i = 0; i < mesh.count; i++) {
        mesh.getMatrixAt(i, place);
        p.setFromMatrixPosition(place);
        expect(mesh.boundingSphere!.containsPoint(p)).toBe(true);
        seen.push(`${p.x - 0.5},${p.y},${p.z - 0.5}`);
      }
    }
    // 草只画镜头附近的，石头一直画。
    const shown = () => all.filter((m) => m.visible && m.parent!.visible);
    fixtures.look(null);
    expect(new Set(shown()).size).toBe(all.filter((m) => m.castShadow).length);
    fixtures.look({ x: 10, z: 10 });
    const grass = shown().filter((m) => !m.castShadow);
    expect(grass.length).toBeGreaterThan(0);
    expect(grass.length).toBeLessThan(all.filter((m) => !m.castShadow).length);
    expect(seen.sort()).toEqual(objects.map(({ at }) => `${at.x},${at.y},${at.z}`).sort());
  });

  it("横杆只连相邻、同高、同种的立柱，每对一根", () => {
    const at = (x: number, y: number, z: number, look: TerrainObject["look"] = "fence"): TerrainObject => ({
      look,
      key: "sample:fence",
      size: { x: 1, y: 1, z: 1 },
      color: null,
      at: { x, y, z },
      turn: 0,
    });
    const found = rails([at(0, 0, 0), at(1, 0, 0), at(1, 0, 1), at(2, 1, 0), at(0, 0, 1, "stone-fence"), at(5, 0, 5)]);
    expect(found.map(({ from, south }) => [from.at.x, from.at.z, south])).toEqual([
      [0, 0, false],
      [1, 0, true],
    ]);
    // 东边的横杆落在 +x 一侧，南边的落在 +z 一侧。
    const terrain = new Terrain({ ...Terrain.flat(4, 4), survey: undefined, origin: undefined, blocks: undefined, objects: [at(1, 0, 1), at(1, 0, 2)] } as never);
    const { group } = new Fixtures(terrain, new MeshBasicMaterial());
    const rail = meshes(group)[1]!;
    rail.geometry.computeBoundingBox();
    const turn = new Matrix4();
    rail.getMatrixAt(0, turn);
    const { min, max } = rail.geometry.boundingBox!.clone().applyMatrix4(turn);
    expect([min.z, max.z]).toEqual([expect.closeTo(1.5), expect.closeTo(2.5)]);
    expect((min.x + max.x) / 2).toBeCloseTo(1.5);
  });
});
