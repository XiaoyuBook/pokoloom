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
import blueprints from "./fixtures/placement-blueprints.json";
import clearance from "./fixtures/placement-clearance.json";
import table from "./fixtures/placement-cases.json";
import sweep from "./fixtures/placement-sweep.json";
import stepSweep from "./fixtures/placement-sweep-step.json";

const example = (name: string) => readFileSync(new URL(`../../../examples/${name}`, import.meta.url), "utf8");
const HOUSE = example("blueprint_house_5x5x5.json");
const mine = readPersonalIsland(example("island_field_test_site.json"));
const ground = groundOf(mine);
/** 原创的小场地，见 fixtures/placement-field-step.json：场地 (2, 1) 高一层，(6, -1) 没量过，(5, 2) 有木桩。 */
const STEP = readFileSync(new URL("./fixtures/placement-island-step.json", import.meta.url), "utf8");
const step = groundOf(readPersonalIsland(STEP));
/** 外框与各块填充都自己给的砖块蓝图。 */
function bricks(size: [number, number, number], fills: [[number, number, number], [number, number, number]][]): string {
  return solid(...size, (json) => {
    json.fills = fills.map(([[x, y, z], [w, h, d]]) => ({
      ...json.fills[0],
      bounds: { min: { width_x: x, height_y: y, depth_z: z }, size: { width_x: w, height_y: h, depth_z: d } },
    }));
  });
}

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

describe("与施工规划说法一致的细节", () => {
  it("第四轮评审建议 2：地面量过、只有旧格式的记录盖着净空的格，只说是旧格式，不再算成没有量过", () => {
    // 示例场地的记录里把东 -10 南 44 改成当时没看清，再加一条同范围的旧格式记录。
    const json = JSON.parse(example("island_field_test_site.json"));
    const site = json.sites[0];
    const [east, south] = [-10, 44];
    const row = site.depth - 1 - (south - (site.anchor_south + site.origin_z));
    const column = site.anchor_east - site.origin_x - east;
    expect(site.ground[row][column]).toBe("4");
    site.ground[row] = `${site.ground[row].slice(0, column)}?${site.ground[row].slice(column + 1)}`;
    const { measured: _, ground: __, ...old } = site;
    json.sites.push({ ...old, name: "旧记录" });
    const changed = groundOf(readPersonalIsland(JSON.stringify(json)));
    expect(changed.at(east, south)).toEqual({ height: 4, occupied: false });
    expect(changed.above(east, south)).toEqual({ state: "unmeasured" });
    const { issues } = checkPlacement(readBuilding(solid(1, 1, 1)), changed, east, south);
    expect(issues.map((i) => i.kind)).toEqual(["legacy"]);
    expect(issues[0]).toMatchObject({ cells: [{ east, south }], message: expect.stringMatching(/「旧记录」是旧格式/) });
    // 看清的层数写得比 Rust 一侧读得进来的还大：两边都不收。
    const huge = structuredClone(json);
    huge.sites[0].clear_layers = 2_147_483_648;
    expect(() => readPersonalIsland(JSON.stringify(huge))).toThrow(/看清的层数/);
    huge.sites[0].clear_layers = 2_147_483_647;
    expect(() => readPersonalIsland(JSON.stringify(huge))).not.toThrow();
    // measured、ground 写成 null 与不写一样（两边都收，Schema 也允许）。
    const nulls = structuredClone(json);
    Object.assign(nulls.sites[1], { measured: null, ground: null });
    expect(readPersonalIsland(JSON.stringify(nulls)).sites[1]).toMatchObject({ measured: null, ground: null });
    // 没有旧格式的记录盖着时，才是没有量过。
    json.sites.pop();
    const bare = groundOf(readPersonalIsland(JSON.stringify(json)));
    expect(checkPlacement(readBuilding(solid(1, 1, 1)), bare, east, south).issues.map((i) => i.kind)).toEqual(["unknown"]);
  });
});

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
      {
        name: "施工场地",
        anchorEast: -7,
        anchorSouth: 46,
        originX: -5,
        originZ: -4,
        width: 18,
        depth: 16,
        clearLayers: 5,
        measured: "2026-12-27",
        ground: JSON.parse(example("field_test_site.json")).height,
      },
    ]);
    expect(ground.clearance(mine.sites[0]!)).toEqual({ state: "clear", layers: 5, doubt: null });
    json.sites[0].clear_layers = -1;
    expect(() => readPersonalIsland(JSON.stringify(json))).toThrow(/看清的层数/);
    json.sites[0].clear_layers = "5";
    expect(() => readPersonalIsland(JSON.stringify(json))).toThrow(/场地记录/);
  });
});

describe("评审后补的反例与边界", () => {
  const on = (source: string, east: number, south: number) => checkPlacement(readBuilding(source), step, east, south);

  it("必改 3：与施工规划共用的一张蓝图表，收不收每一条都一样", () => {
    expect(blueprints.cases.length).toBeGreaterThanOrEqual(25);
    for (const c of blueprints.cases) {
      let accepted = true;
      try {
        readBuilding(JSON.stringify(c.blueprint));
      } catch (cause) {
        expect(cause, c.name).toBeInstanceOf(Error);
        accepted = false;
      }
      expect(accepted, c.name).toBe(c.accept);
    }
  });

  it("复审必改 4：物件标识是空的、定位点在外框以外、填充重叠的，与 loom_core 一样拒绝", () => {
    expect(() => readBuilding(solid(1, 1, 1, (j) => (j.fills[0].placeable_id = "")))).toThrow(/物件标识是空的/);
    expect(() => readBuilding(solid(1, 1, 1, (j) => (j.anchor = { width_x: 5, height_y: 0, depth_z: 0 })))).toThrow(
      /定位点在外框以外/,
    );
    expect(() => readBuilding(bricks([3, 1, 1], [[[0, 0, 0], [2, 1, 1]], [[1, 0, 0], [2, 1, 1]]]))).toThrow(
      /有重叠的方块/,
    );
    expect(readBuilding(solid(2, 1, 1, (j) => (j.anchor = { width_x: 1, height_y: 0, depth_z: 0 }))).blocks).toBe(2);
  });

  it("必改 3：一层分成不相连的几块、上层没有压在下层上的，说得出是哪一层", () => {
    expect(() => readBuilding(bricks([3, 1, 1], [[[0, 0, 0], [1, 1, 1]], [[2, 0, 0], [1, 1, 1]]]))).toThrow(
      /第 1 层分成了不相连的几块/,
    );
    expect(() => readBuilding(bricks([2, 2, 1], [[[0, 0, 0], [1, 1, 1]], [[1, 1, 0], [1, 1, 1]]]))).toThrow(
      /第 2 层没有方块压在下一层上/,
    );
  });

  /** 示例岛上同一块场地记了几条：各自看清的层数和哪一天量的。没写日期的仍记着当时的地面，只是比不了新旧。 */
  const recorded = (records: [number, number | null][], edit: (json: any) => void = () => {}) => {
    const json = JSON.parse(example("island_field_test_site.json"));
    json.sites = records.map(([layers, day]) => {
      const { measured: _, ...undated } = json.sites[0];
      return day === null
        ? { ...undated, clear_layers: layers }
        : { ...json.sites[0], clear_layers: layers, measured: `2026-12-${day}` };
    });
    edit(json);
    return groundOf(readPersonalIsland(JSON.stringify(json)));
  };

  it("复审必改 2：重测过的场地听最新的一条，不管层数是多了还是少了", () => {
    const house = readBuilding(HOUSE);
    // 补测把看清的层数从 3 提到了 5。
    for (const records of [[[3, 27], [5, 28]], [[5, 28], [3, 27]]] as [number, number][][]) {
      expect(checkPlacement(house, recorded(records), -11, 46).issues, `${records}`).toEqual([]);
    }
    // 后来加了顶棚，重测只剩 3 层：旧的 5 层不能再用。
    for (const records of [[[5, 27], [3, 28]], [[3, 28], [5, 27]]] as [number, number][][]) {
      expect(checkPlacement(house, recorded(records), -11, 46).issues, `${records}`).toEqual([
        { kind: "clearance", message: "建筑高 5 层，「施工场地」只看清了地面以上 3 层", cells: [] },
      ]);
    }
  });

  it("复审必改 2：没写日期的记录比不了新旧，说法不一就按最少的算，并提示重测", () => {
    const house = readBuilding(HOUSE);
    for (const records of [[[3, null], [5, null]], [[5, null], [3, null]], [[5, null], [3, 28]]] as [number, number | null][][]) {
      const [issue, ...rest] = checkPlacement(house, recorded(records), -11, 46).issues;
      expect(rest).toEqual([]);
      expect(issue).toMatchObject({ kind: "clearance", cells: [] });
      expect(issue!.message, `${records}`).toMatch(/只看清了地面以上 3 层。.*分不出新旧.*只能按最少的 3 层算；请重新量一次/);
    }
    // 说法一样、或者只有一条旧记录，照常用。
    expect(checkPlacement(house, recorded([[5, null], [5, null]]), -11, 46).issues).toEqual([]);
    expect(checkPlacement(house, recorded([[5, null]]), -11, 46).issues).toEqual([]);
  });

  it("复审必改 2：量过净空以后地面变了的格不再作数，压到它的落位要重测；别的格照常", () => {
    const house = readBuilding(HOUSE);
    // 场地里东 -13 南 52 后来被改高了一层，场地没有重测。
    const raised = recorded([[5, 27]], (json) => {
      const chunk = json.chunks[0];
      chunk.height[52 - chunk.south][-13 - chunk.east] = 5;
    });
    expect(raised.at(-13, 52)).toEqual({ height: 5, occupied: false });
    expect(raised.above(-13, 52)).toEqual({ state: "stale", then: 4, now: 5 });
    // 离它很远的房子不受影响。
    expect(checkPlacement(house, raised, -11, 46).issues).toEqual([]);
    // 压到它、或者拿它当出发格的，说出是哪一格、怎么办。
    const brick = readBuilding(solid(1, 1, 1));
    for (const south of [52, 53]) {
      expect(checkPlacement(brick, raised, -13, south).issues, `南 ${south}`).toEqual([
        {
          kind: "stale",
          message: "「施工场地」里 1 格的地面在量净空之后变了（东 -13 南 52 量的时候高 4，现在高 5），上面看清了几层不再作数，请重新量这块场地",
          cells: [{ east: -13, south: 52 }],
        },
      ]);
    }
  });

  it("复审必改 2：岛模型里场地记录的新字段写坏了就整份拒绝", () => {
    const broken = (edit: (site: any) => void) => () => recorded([[5, 27]], (json) => edit(json.sites[0]));
    expect(broken((site) => (site.measured = "27 日"))).toThrow(/测量日期/);
    expect(broken((site) => (site.ground = site.ground.slice(1)))).toThrow(/ground/);
    expect(broken((site) => (site.ground[0] = site.ground[0].replace("4", "x")))).toThrow(/ground/);
    expect(recorded([[5, 27]]).sites[0]).toMatchObject({ measured: "2026-12-27", clearLayers: 5 });
  });

  it("复审建议 2：台阶小场地上两张蓝图的每一个整格落点，占地检查与施工规划对得上", () => {
    const kindOf = { s: "no_site", u: "unknown", t: "occupied", h: "uneven", c: "clearance" } as const;
    const seen = new Set<string>();
    for (const [name, { blueprint, rows }] of Object.entries(stepSweep.sweeps)) {
      const building = readBuilding(JSON.stringify(blueprint));
      rows.forEach((row, r) => {
        [...row].forEach((verdict, i) => {
          const [east, south] = [stepSweep.west + i, stepSweep.north + r];
          const found = checkPlacement(building, step, east, south).issues.map((issue) => issue.kind);
          seen.add(verdict);
          if (verdict === "o" || verdict === "p") expect(found, `${name} 东 ${east} 南 ${south}`).toEqual([]);
          else expect(found, `${name} 东 ${east} 南 ${south}`).toContain(kindOf[verdict as keyof typeof kindOf]);
        });
      });
    }
    // 这两张表里有示例房那张没有的“地面不一样高”和“超出看清的层数”。
    expect([...seen].sort().join("")).toBe("chopstu");
    expect(readBuilding(JSON.stringify(stepSweep.sweeps.lopsided.blueprint))).toMatchObject({
      width: 3,
      tall: 2,
      columns: expect.not.arrayContaining([{ x: 0, z: 0 }]),
    });
  });

  it("必改 4：近侧左角那一列没有方块时，只要求它量过、空着，不要求一样高", () => {
    // 外框 2×1×2，只有西边一列有砖。近侧左角落在高一层的东 18 南 11 上。
    const strip = bricks([2, 1, 2], [[[1, 0, 0], [1, 1, 2]]]);
    expect(on(strip, 17, 11)).toEqual({ start: { east: 18, south: 10 }, ground: 4, issues: [] });
    // 有砖的一列压到那一格，仍然不行。
    expect(on(strip, 18, 11).issues).toEqual([
      { kind: "uneven", message: "1 格的地面与出发格（高 4）不一样高", cells: [{ east: 18, south: 11 }] },
    ]);
    // 一列两格深、只有远处一格有砖：近侧左角落在没量过的东 14 南 9、木桩所在的东 15 南 12。
    const far = bricks([1, 1, 2], [[[0, 0, 0], [1, 1, 1]]]);
    expect(on(far, 14, 9).issues).toEqual([
      { kind: "unknown", message: "1 格在自己的岛数据里没有量过", cells: [{ east: 14, south: 9 }] },
    ]);
    expect(on(far, 15, 12).issues).toEqual([
      { kind: "occupied", message: "1 格有东西占着", cells: [{ east: 15, south: 12 }] },
    ]);
  });

  it("必改 1：每一个整格落点，占地检查与施工规划的结论对得上", () => {
    const house = readBuilding(HOUSE);
    const kindOf = { s: "no_site", u: "unknown", t: "occupied", h: "uneven", c: "clearance" } as const;
    const clean: string[] = [];
    let spots = 0;
    sweep.rows.forEach((row, r) => {
      [...row].forEach((verdict, i) => {
        const [east, south] = [sweep.west + i, sweep.north + r];
        const found = checkPlacement(house, ground, east, south).issues.map((issue) => issue.kind);
        spots++;
        // 规划能出计划的地方，占地检查不能拦；规划因为占地拒绝的，占地检查要说出同一个原因。
        if (verdict === "o" || verdict === "p") expect(found, `东 ${east} 南 ${south}`).toEqual([]);
        else expect(found, `东 ${east} 南 ${south}`).toContain(kindOf[verdict as keyof typeof kindOf]);
        if (found.length === 0) clean.push(`${east},${south}:${verdict}`);
      });
    });
    expect(spots).toBe(26 * 20);
    // 占地没问题的九处里，有四处飘浮施工够不到：这只有规划判得出，所以界面不能凭占地检查就说可以放。
    expect(clean).toEqual([
      "-12,44:p",
      "-11,44:p",
      "-10,44:p",
      "-12,45:o",
      "-11,45:o",
      "-12,46:o",
      "-11,46:o",
      "-14,48:p",
      "-14,49:o",
    ]);
  });

  it("建议 2：东西是翻过来的，施工的 x = 0 在最东边", () => {
    // 一排三格宽，只有施工 x = 0 的一格有砖：它在占地最东一格。
    const east = bricks([3, 1, 1], [[[0, 0, 0], [1, 1, 1]]]);
    const pair = bricks([2, 1, 1], [[[0, 0, 0], [1, 1, 1]]]);
    expect(on(pair, 14, 12).issues).toEqual([
      { kind: "occupied", message: "1 格有东西占着", cells: [{ east: 15, south: 12 }] },
    ]);
    expect(on(east, 16, 11).issues).toEqual([
      { kind: "uneven", message: "1 格的地面与出发格（高 4）不一样高", cells: [{ east: 18, south: 11 }] },
    ]);
    expect(on(east, 15, 11).issues).toEqual([]);
    // 只有施工 x = 2 的一格有砖：它在占地最西一格。
    const west = bricks([3, 1, 1], [[[2, 0, 0], [1, 1, 1]]]);
    expect(on(west, 18, 11).issues).toEqual([
      { kind: "uneven", message: "1 格的地面与出发格（高 4）不一样高", cells: [{ east: 18, south: 11 }] },
    ]);
    expect(on(west, 17, 11).issues).toEqual([]);
    expect(on(west, 16, 11).issues).toEqual([]);
    // 蓝图的 z 朝近处：只有蓝图 z = 0 有砖的两格深，砖在南边一格。
    const far = bricks([1, 1, 2], [[[0, 0, 0], [1, 1, 1]]]);
    expect(on(far, 18, 10).issues.map((issue) => issue.cells)).toEqual([[{ east: 18, south: 11 }]]);
    expect(on(far, 18, 9).issues).toEqual([]);
  });

  it("建议 2：场地四边各差一格的位置。场地东 14 到 22、南 7 到 14", () => {
    const block = (w: number, d: number) => solid(w, 1, d);
    const kindsAt = (source: string, east: number, south: number) => on(source, east, south).issues.map((i) => i.kind);
    // 北边：出发格正好在最北一排可以，再往北一格，占地还在场地里、出发格出去了。
    expect(on(block(1, 1), 18, 8)).toEqual({ start: { east: 18, south: 7 }, ground: 4, issues: [] });
    expect(kindsAt(block(1, 1), 18, 7)).toEqual(["no_site"]);
    // 南边：两排深的，南边一排正好在最南一排可以，再往南一格就出去了。
    expect(kindsAt(block(1, 2), 18, 13)).toEqual([]);
    expect(kindsAt(block(1, 2), 18, 14)).toEqual(["no_site"]);
    // 东边和西边。
    expect(kindsAt(block(1, 1), 22, 12)).toEqual([]);
    expect(kindsAt(block(1, 1), 23, 12)).toEqual(["no_site"]);
    expect(kindsAt(block(2, 1), 14, 10)).toEqual([]);
    expect(kindsAt(block(2, 1), 13, 10)).toEqual(["no_site"]);
  });

  it("自查：量场地时没看清的格，后来补了地面读数，也不当成上面看清了", () => {
    // 台阶小场地的东 14 南 9，量场地时没看清；后来岛数据里有了它的地面。
    const json = JSON.parse(STEP);
    const chunk = json.chunks[0];
    const [r, i] = [9 - chunk.south, 14 - chunk.east];
    const put = (row: string, c: string) => row.slice(0, i) + c + row.slice(i + 1);
    chunk.state[r] = put(chunk.state[r], "m");
    chunk.surface[r] = put(chunk.surface[r], "g");
    chunk.occupied[r] = put(chunk.occupied[r], ".");
    chunk.height[r][i] = 4;
    chunk.date[r][i] = 0;
    const later = groundOf(readPersonalIsland(JSON.stringify(json)));
    expect(later.at(14, 9)).toEqual({ height: 4, occupied: false });
    expect([later.above(14, 9).state, later.above(15, 9).state, later.above(40, 40).state]).toEqual([
      "unmeasured",
      "clear",
      "unmeasured",
    ]);
    const brick = readBuilding(solid(1, 1, 1));
    // 放在这一格上，或者以它为出发格，都算没量过。
    expect(checkPlacement(brick, later, 14, 9).issues).toEqual([
      { kind: "unknown", message: "1 格在自己的岛数据里没有量过", cells: [{ east: 14, south: 9 }] },
    ]);
    expect(checkPlacement(brick, later, 14, 10).issues).toEqual([
      { kind: "unknown", message: "1 格在自己的岛数据里没有量过", cells: [{ east: 14, south: 9 }] },
    ]);
    expect(checkPlacement(brick, later, 15, 9).issues).toEqual([]);
  });

  it("自查：超过 32 MB 的蓝图编辑器也不收，与施工规划相同", () => {
    const padded = `${" ".repeat(32 * 1024 * 1024)}${HOUSE}`;
    expect(() => readBuilding(padded)).toThrow(/超过 32 MB/);
    // 字数不到、字节数超了的也算。
    const wide = solid(1, 1, 1).replace("}", `,"pad":"${"字".repeat(12 * 1024 * 1024)}"}`);
    expect(wide.length).toBeLessThan(32 * 1024 * 1024);
    expect(() => readBuilding(wide)).toThrow(/超过 32 MB/);
  });
});

describe("净空的不变量（第三轮评审）", () => {
  /** 把共用表里的一个场景拼成岛模型文件：窗口里有读数的格都记成人工改正过的草地。 */
  function islandOf(scene: (typeof clearance.scenarios)[number]): string {
    const chunks = new Map<string, any>();
    scene.now.forEach((row, r) => {
      [...row].forEach((c, i) => {
        if (c === ".") return;
        const [east, south] = [scene.west + i, scene.north + r];
        const [ce, cs] = [Math.floor(east / 32) * 32, Math.floor(south / 32) * 32];
        let chunk = chunks.get(`${ce},${cs}`);
        if (!chunk) {
          const blank = (c: string) => Array.from({ length: 32 }, () => c.repeat(32));
          const none = () => Array.from({ length: 32 }, () => Array.from({ length: 32 }, () => null));
          chunk = { east: ce, south: cs, state: blank("?"), surface: blank("?"), occupied: blank("?"), height: none(), date: none(), conflicts: [] };
          chunks.set(`${ce},${cs}`, chunk);
        }
        const [y, x] = [south - cs, east - ce];
        const put = (row: string, c: string) => row.slice(0, x) + c + row.slice(x + 1);
        chunk.state[y] = put(chunk.state[y], "m");
        chunk.surface[y] = put(chunk.surface[y], "g");
        chunk.occupied[y] = put(chunk.occupied[y], ".");
        chunk.height[y][x] = Number(c);
        chunk.date[y][x] = 0;
      });
    });
    return JSON.stringify({
      format: "pokoloom-island",
      format_version: "0.1",
      name: scene.name,
      chunk_size: 32,
      dates: ["2026-12-01"],
      chunks: [...chunks.values()],
      sites: scene.sites,
      objects: [],
    });
  }

  it("与 island_map 共用的场景表：每一格上面看清几层、每条记录作数的净空，两边一样", () => {
    expect(clearance.scenarios.length).toBeGreaterThanOrEqual(30);
    for (const scene of clearance.scenarios) {
      const mine = readPersonalIsland(islandOf(scene));
      const land = groundOf(mine);
      const above = scene.above.map((row, r) =>
        [...row]
          .map((_, i) => {
            const found = land.above(scene.west + i, scene.north + r);
            if (found.state === "unmeasured") return "?";
            if (found.state === "stale") return "!";
            return found.doubt ? String.fromCharCode(97 + found.layers) : String(found.layers);
          })
          .join(""),
      );
      expect(above, scene.name).toEqual(scene.above);
      const clear = mine.sites.map((site) => {
        const found = land.clearance(site);
        return found.state === "clear" ? { layers: found.layers, doubt: found.doubt !== null } : found.state;
      });
      expect(clear, scene.name).toEqual(scene.clear);
    }
  });

  /** 示例岛上的场地记录换成旧格式。 */
  const legacyGround = () => {
    const json = JSON.parse(example("island_field_test_site.json"));
    const { measured: _, ground: __, ...old } = json.sites[0];
    json.sites = [old];
    return groundOf(readPersonalIsland(JSON.stringify(json)));
  };

  it("不变量 1：旧格式的场地记录不能证明净空，拒绝时说明是旧格式、要重新导入", () => {
    const old = legacyGround();
    expect(old.above(-9, 48)).toEqual({ state: "unmeasured" });
    expect(old.clearance(old.sites[0]!)).toEqual({ state: "legacy" });
    expect(checkPlacement(readBuilding(HOUSE), old, -11, 46).issues).toEqual([
      {
        kind: "legacy",
        message: "场地记录「施工场地」是旧格式，没有记下量净空时看清了哪些格，不能用来证明上面是空的；请重新导入这块场地的场地文件再并进来",
        cells: [],
      },
    ]);
  });

  it("不变量 5：场地记录的宽深不超过 4096，读岛模型时就查", () => {
    const sized = (width: number, depth: number) => () => {
      const json = JSON.parse(example("island_field_test_site.json"));
      const { measured: _, ground: __, ...old } = json.sites[0];
      json.sites = [{ ...old, width, depth }];
      return readPersonalIsland(JSON.stringify(json));
    };
    expect(sized(4096, 4096)().sites[0]).toMatchObject({ width: 4096, depth: 4096, ground: null });
    for (const [width, depth] of [[4097, 1], [1, 4097], [100_000, 100_000]] as const) {
      expect(sized(width, depth), `${width}×${depth}`).toThrow(/最多 4096 格/);
    }
    // 界内最大的旧格式记录：不遍历它的范围，马上有结论。
    const started = performance.now();
    const land = groundOf(sized(4096, 4096)());
    expect(checkPlacement(readBuilding(HOUSE), land, -11, 46).issues.map((i) => i.kind)).toEqual(["legacy"]);
    expect(performance.now() - started).toBeLessThan(1000);
  });

  it("建议 3：测量日期要是历法上真有的一天，与 Rust 一样", () => {
    const dated = (measured: string) => () => {
      const json = JSON.parse(example("island_field_test_site.json"));
      json.sites[0].measured = measured;
      return readPersonalIsland(JSON.stringify(json));
    };
    for (const bad of ["2026-02-29", "2026-02-31", "0000-01-01", "2026-13-01", "2026-04-31", "2026-00-10", "2026-1-01"]) {
      expect(dated(bad), bad).toThrow(/测量日期/);
    }
    for (const good of ["2024-02-29", "2026-12-31", "0001-01-01", "2000-02-29"]) {
      expect(dated(good)().sites[0]!.measured, good).toBe(good);
    }
  });

  it("必改 4：转过朝向的填充落位前就拒绝", () => {
    for (const degrees of [90, 180, 270]) {
      const turned = solid(2, 1, 1, (json) => {
        json.fills[0].placeable_id = "blk_paint_tile";
        json.fills[0].rotation_deg = degrees;
      });
      expect(() => readBuilding(turned), `${degrees}`).toThrow(/转过朝向/);
    }
  });

  it("净空要够角色用：一层高的建筑，角色站在地面上也要两层", () => {
    const shallow = (layers: number) => {
      const json = JSON.parse(STEP);
      json.sites[0].clear_layers = layers;
      return groundOf(readPersonalIsland(JSON.stringify(json)));
    };
    const brick = readBuilding(solid(1, 1, 1));
    expect(checkPlacement(brick, shallow(1), 18, 10).issues).toEqual([
      {
        kind: "clearance",
        message: "建筑高 1 层，施工时角色的身子要占地面以上 2 层，「台阶小场地」只看清了地面以上 1 层",
        cells: [],
      },
    ]);
    expect(checkPlacement(brick, shallow(2), 18, 10).issues).toEqual([]);
  });
});
