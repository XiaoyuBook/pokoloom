import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  BuildingError,
  type PlacementIssueKind,
  checkPlacement,
  groundOf,
  layIsland,
  readBuilding,
  readDefaultIsland,
  readPersonalIsland,
  writePlacement,
} from "../src/core";
import table from "./fixtures/placement-cases.json";

const example = (name: string) => readFileSync(new URL(`../../../examples/${name}`, import.meta.url), "utf8");
const HOUSE = example("blueprint_house_5x5x5.json");
const mine = readPersonalIsland(example("island_field_test_site.json"));
const ground = groundOf(mine);

/** 宽、高、深的实心砖块；`edit` 再改。 */
function solid(w: number, h: number, d: number, edit: (json: any) => void = () => {}): string {
  const p = (x: number, y: number, z: number) => ({ width_x: x, height_y: y, depth_z: z });
  const bounds = { min: p(0, 0, 0), size: p(w, h, d) };
  const json = {
    schema_version: "1.0.0",
    catalog_ref: { catalog_id: "pokopia-original-sample", catalog_version: "1.0.0-sample" },
    bounds,
    fills: [{ placeable_id: "blk_brick", bounds: structuredClone(bounds), rotation_deg: 0, paint: [] }],
    entities: [],
    zones: [],
  };
  edit(json);
  return JSON.stringify(json);
}
const kinds = (source: string, east: number, south: number): PlacementIssueKind[] =>
  checkPlacement(readBuilding(source), ground, east, south).issues.map((i) => i.kind);

describe("要整栋落位的蓝图", () => {
  it("示例房子：外框 5×5×5，87 块，门开在近侧", () => {
    const house = readBuilding(HOUSE);
    expect(house).toMatchObject({ width: 5, height: 5, depth: 5, blocks: 87, tall: 5 });
    expect(house.columns).toHaveLength(25);
    const filled = (x: number, y: number, z: number) =>
      house.boxes.some(
        ({ min, size }) =>
          x >= min.x && x < min.x + size.x && y >= min.y && y < min.y + size.y && z >= min.z && z < min.z + size.z,
      );
    // 蓝图的 z 朝近处，施工的 z 朝远处：门在 z = 0 这一面，对面是整面墙。
    expect([filled(2, 0, 0), filled(2, 0, 4), filled(2, 2, 0)]).toEqual([false, true, true]);
    expect(house.source).toBe(HOUSE);
  });

  it("超过施工上限的，落位前就拒绝", () => {
    for (const [w, h, d] of [[129, 1, 1], [1, 65, 1], [1, 1, 129], [32, 32, 17]] as const) {
      expect(() => readBuilding(solid(w, h, d)), `${w}×${h}×${d}`).toThrow(/超出施工上限/);
    }
    // 正好在上限上的收下。
    expect(readBuilding(solid(128, 1, 128)).blocks).toBe(16384);
    expect(readBuilding(solid(16, 64, 16)).tall).toBe(64);
  });

  it("含有规划器不收的内容或形状的，落位前就拒绝", () => {
    const refuse = (edit: (json: any) => void, why: RegExp, size: [number, number, number] = [2, 2, 2]) => {
      expect(() => readBuilding(solid(...size, edit))).toThrow(BuildingError);
      expect(() => readBuilding(solid(...size, edit))).toThrow(why);
    };
    refuse((j) => j.fills.push({ ...j.fills[0], placeable_id: "blk_stone" }), /多种材料/);
    refuse((j) => (j.fills[0].paint = [{ part: 1, color: "#ff0000" }]), /涂装/);
    refuse((j) => (j.zones = [{ kind: "keep", bounds: j.bounds }]), /区域/);
    refuse(
      (j) => (j.entities = [{ uid: "a", placeable_id: "blk_brick", at: j.bounds.min, rotation_deg: 0 }]),
      /实体/,
    );
    refuse((j) => (j.fills = []), /没有要施工的方块/);
    // 只有第二层有方块。
    refuse((j) => {
      j.fills[0].bounds.min.height_y = 1;
      j.fills[0].bounds.size.height_y = 1;
    }, /第 1 层没有方块/);
    refuse((j) => (j.fills[0].bounds.size.width_x = 3), /超出蓝图外框/);
  });
});

describe("占地检查", () => {
  it("未知格、障碍、不同高的地面、超出看清的层数，各自标出并说明原因", () => {
    const check = (source: string, east: number, south: number) =>
      checkPlacement(readBuilding(source), ground, east, south);
    // 占地两格，西边一格没量过。
    const unknown = check(solid(2, 1, 1), -17, 54);
    expect(unknown.issues).toEqual([
      { kind: "unknown", message: "1 格在自己的岛数据里没有量过", cells: [{ east: -17, south: 54 }] },
    ]);
    // 房子往西四格，压到栅栏、灌木和草（最西一列还伸到了没量过的地方）。
    const occupied = check(HOUSE, -15, 46);
    const taken = occupied.issues.find((i) => i.kind === "occupied")!;
    expect(taken.cells).toContainEqual({ east: -14, south: 46 });
    expect(taken.message).toMatch(/有东西占着/);
    // 出发格高 4，这一格高 5。
    const uneven = check(solid(1, 1, 1), -16, 55);
    expect(uneven).toMatchObject({ ground: 4, start: { east: -16, south: 54 } });
    expect(uneven.issues).toEqual([
      { kind: "uneven", message: "1 格的地面与出发格（高 4）不一样高", cells: [{ east: -16, south: 55 }] },
    ]);
    const tall = check(solid(1, 6, 1), -10, 50);
    expect(tall.issues).toEqual([
      { kind: "clearance", message: "建筑高 6 层，「施工场地」只看清了地面以上 5 层", cells: [] },
    ]);
    // 五层正好。
    expect(check(solid(1, 5, 1), -10, 50).issues).toEqual([]);
  });

  it("不在量过的场地里的地方，一层都没看清", () => {
    for (const [east, south] of [[40, 40], [-20, 50], [-10, 41]] as const) {
      expect(kinds(solid(3, 1, 1), east, south), `${east},${south}`).toEqual(["no_site"]);
    }
  });

  it("出发格是占地最东、最北一格再往北一格，它也要量过、空着", () => {
    const ok = checkPlacement(readBuilding(HOUSE), ground, -11, 46);
    expect(ok).toEqual({ start: { east: -7, south: 45 }, ground: 4, issues: [] });
    // 草苗在场地 (2, -3)，也就是东 -9 南 43。
    const blocked = checkPlacement(readBuilding(solid(1, 1, 1)), ground, -9, 44);
    expect(blocked.issues).toEqual([
      { kind: "occupied", message: "1 格有东西占着", cells: [{ east: -9, south: 43 }] },
    ]);
  });

  it("只认自己核实过的格：默认岛的数据、前后矛盾的格都不算", () => {
    const row = (c: string) => Array.from({ length: 32 }, () => c.repeat(32));
    const preset = readDefaultIsland(
      JSON.stringify({
        format: "pokoloom-default-island",
        format_version: "0.1",
        name: "示例",
        chunk_size: 32,
        layers: [
          {
            id: "open-air",
            chunks: [
              {
                east: -32,
                south: 32,
                state: row("c"),
                surface: row("g"),
                height: Array.from({ length: 32 }, () => Array.from({ length: 32 }, () => 4)),
              },
            ],
          },
        ],
      }),
    );
    const house = readBuilding(HOUSE);
    // 只有默认岛：哪里都不能落位。
    const bare = layIsland(preset, null);
    expect(bare.ground.at(-9, 48)).toBeNull();
    expect(checkPlacement(house, bare.ground, -11, 46).issues.map((i) => i.kind)).toEqual(["no_site"]);
    // 自己的数据盖在上面：量过的地方能放，默认岛补上的地方仍然不算。
    const land = layIsland(preset, mine);
    expect(land.ground.at(-9, 48)).toEqual({ height: 4, occupied: false });
    expect(land.terrain.height(land.toEditor(-30, 40).x, land.toEditor(-30, 40).z)).toBeGreaterThan(0);
    expect(land.ground.at(-30, 40)).toBeNull();
    expect(checkPlacement(house, land.ground, -11, 46).issues).toEqual([]);

    // 把占地里的一格改成前后矛盾。
    const json = JSON.parse(example("island_field_test_site.json"));
    const chunk = json.chunks[0];
    const [r, i] = [48 - chunk.south, -9 - chunk.east];
    const put = (row: string, c: string) => row.slice(0, i) + c + row.slice(i + 1);
    chunk.state[r] = put(chunk.state[r], "x");
    chunk.conflicts.push({ east: -9, south: 48, height: 3, surface: "g", occupied: ".", date: 0 });
    const torn = groundOf(readPersonalIsland(JSON.stringify(json)));
    expect(torn.at(-9, 48)).toBeNull();
    const issues = checkPlacement(house, torn, -11, 46).issues;
    expect(issues).toEqual([
      { kind: "unknown", message: "1 格在自己的岛数据里没有量过", cells: [{ east: -9, south: 48 }] },
    ]);
  });

  it("与施工规划共用的一张表，每一条结论都对得上", () => {
    expect(table.cases.length).toBeGreaterThanOrEqual(10);
    for (const c of table.cases) {
      const source = c.blueprint === "house" ? HOUSE : solid(...(c.blueprint as [number, number, number]));
      const found = kinds(source, c.east, c.south);
      if (c.expect === "ok") expect(found, c.name).toEqual([]);
      else expect(found, c.name).toContain(c.expect);
    }
  });
});

describe("落位文件", () => {
  it("蓝图原样放进去，另记岛坐标、地面高和朝向；仓库里的示例就是这样导出的", () => {
    const text = writePlacement(readBuilding(HOUSE), { east: -11, south: 46, ground: 4 });
    const json = JSON.parse(text);
    expect(json.blueprint).toEqual(JSON.parse(HOUSE));
    expect({ ...json, blueprint: null }).toEqual({
      format: "pokoloom-placement",
      format_version: "0.1",
      island: { format: "pokoloom-island", format_version: "0.1" },
      at: { east: -11, south: 46, ground: 4 },
      facing: "south",
      blueprint: null,
    });
    expect(text).toBe(example("placement_house_on_test_site.json"));
  });

  it("岛模型里的场地记录写坏了就整份拒绝", () => {
    const json = JSON.parse(example("island_field_test_site.json"));
    expect(mine.sites).toEqual([
      { name: "施工场地", anchorEast: -7, anchorSouth: 46, originX: -5, originZ: -4, width: 18, depth: 16, clearLayers: 5 },
    ]);
    json.sites[0].clear_layers = -1;
    expect(() => readPersonalIsland(JSON.stringify(json))).toThrow(/看清的层数/);
    json.sites[0].clear_layers = "5";
    expect(() => readPersonalIsland(JSON.stringify(json))).toThrow(/场地记录/);
  });
});
