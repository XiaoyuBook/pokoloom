// @vitest-environment jsdom
import HOUSE from "../../../examples/blueprint_house_5x5x5.json?raw";
import MINE from "../../../examples/island_field_test_site.json?raw";
import PLACED from "../../../examples/placement_house_on_test_site.json?raw";
import * as fc from "fast-check";
import { afterEach, describe, expect, it } from "vitest";
import { BuildingError, EditorSession, type Vec3, readIslandMap, vec } from "../src/core";
import { closeAll, drawn, open } from "./openIsland";
import { sampleCatalog } from "./helpers";

afterEach(closeAll);

const land = readIslandMap(MINE);
const start = () => {
  const session = EditorSession.field(sampleCatalog, land);
  session.startBuilding(HOUSE);
  return session;
};
const placed = (session: EditorSession) => session.state.building!;
const cover = (boxes: readonly { min: Vec3; size: Vec3 }[], { x, y, z }: Vec3) =>
  boxes.some(
    ({ min, size }) =>
      x >= min.x && x < min.x + size.x && y >= min.y && y < min.y + size.y && z >= min.z && z < min.z + size.z,
  );
/** 实心砖块的蓝图。 */
const solid = (w: number, h: number, d: number) => {
  const p = (x: number, y: number, z: number) => ({ width_x: x, height_y: y, depth_z: z });
  const bounds = { min: p(0, 0, 0), size: p(w, h, d) };
  return JSON.stringify({
    schema_version: "1.0.0",
    catalog_ref: { catalog_id: "pokopia-original-sample", catalog_version: "1.0.0-sample" },
    bounds,
    fills: [{ placeable_id: "blk_brick", bounds, rotation_deg: 0, paint: [] }],
    entities: [],
    zones: [],
  });
};

describe("整栋落位", () => {
  it("导入的蓝图是计划之外的一个整体：计划、蓝图和撤销记录都不变", () => {
    const session = EditorSession.field(sampleCatalog, land);
    const before = session.exportBlueprint();
    session.startBuilding(HOUSE);
    const { building, check, confirmed } = placed(session);
    expect(building.source).toBe(HOUSE);
    expect(session.state.plan.pieces.size).toBe(0);
    expect(session.exportBlueprint()).toBe(before);
    expect([session.state.dirty, session.canUndo, confirmed]).toEqual([false, false, false]);
    // 一上来就停在量过的场地里第一处放得下的地方。
    expect(check.issues).toEqual([]);
    expect(session.state.plot).not.toBeNull();
  });

  it("怎么拖都停在整格上，占地跟着走", async () => {
    const session = start();
    const { min } = session.state.plan.bounds;
    const place = fc.double({ min: -40, max: 80, noNaN: true });
    await fc.assert(
      fc.property(place, place, (x, z) => {
        session.dragBuilding(x, z);
        const { east, south, shape } = placed(session);
        const [cx, cz] = [Math.floor(x) + 0, Math.floor(z) + 0];
        expect(Number.isInteger(east) && Number.isInteger(south)).toBe(true);
        expect(shape.footprint.min).toMatchObject({ x: cx, z: cz });
        expect(land.toEditor(east, south)).toEqual({ x: cx - min.x, z: cz - min.z });
        expect(shape.footprint.size).toEqual(vec(5, 5, 5));
      }),
    );
    session.moveBuilding(-11.4, 46.4);
    expect(placed(session)).toMatchObject({ east: -11, south: 46 });
    session.moveBuilding(Number.NaN, 3);
    expect(placed(session)).toMatchObject({ east: -11, south: 46 });
    // 方向键一格一格挪：东是 x，南是 z。
    session.nudge(vec(1, 0, 0));
    session.nudge(vec(0, 0, -1));
    expect(placed(session)).toMatchObject({ east: -10, south: 45 });
  });

  it("镜头朝南：画出来的房子门朝北，东西方向是翻过来的", () => {
    const session = start();
    session.moveBuilding(-11, 46);
    const { shape } = placed(session);
    const at = land.toEditor(-11, 46);
    const level = 4 + land.lift;
    expect(shape.footprint.min).toEqual(vec(at.x, level, at.z));
    // 门在施工坐标 (2, 0)，也就是东 -9 南 46；出发格在东 -7 南 45。
    const door = land.toEditor(-9, 46);
    expect(cover(shape.boxes, vec(door.x, level, door.z))).toBe(false);
    expect(cover(shape.boxes, vec(door.x, level + 2, door.z))).toBe(true);
    expect(cover(shape.boxes, vec(door.x, level, door.z + 4))).toBe(true);
    const from = land.toEditor(-7, 45);
    expect(shape.start.min).toEqual(vec(from.x, level, from.z));
    // 一条 3×1×1 的砖占最西到最东三格。
    session.startBuilding(solid(3, 1, 1));
    session.moveBuilding(-12, 50);
    const west = land.toEditor(-12, 50);
    expect(placed(session).shape.boxes).toEqual([{ min: vec(west.x, level, west.z), size: vec(3, 1, 1) }]);
  });

  it("占地有问题的四种情形都不能确认，并说出原因、标出格子", () => {
    const refuse = (blueprint: string, east: number, south: number, why: RegExp) => {
      const session = EditorSession.field(sampleCatalog, land);
      session.startBuilding(blueprint);
      session.moveBuilding(east, south);
      expect(session.confirmBuilding(), `${east},${south}`).toBe(false);
      expect(placed(session).confirmed).toBe(false);
      expect(session.state.notice).toMatchObject({ tone: "error" });
      expect(session.state.notice!.text).toMatch(why);
      expect(() => session.exportPlacement()).toThrow(/还没有确认/);
      return placed(session).shape;
    };
    const level = 4 + land.lift;
    const column = (east: number, south: number, tall: number) => {
      const at = land.toEditor(east, south);
      return { min: vec(at.x, level, at.z), size: vec(1, tall, 1) };
    };
    // 没量过的格。
    expect(refuse(solid(2, 1, 1), -17, 54, /没有量过/).blocked).toEqual([column(-17, 54, 1)]);
    // 栅栏。
    expect(refuse(HOUSE, -10, 46, /有东西占着/).blocked).toContainEqual(column(-6, 49, 5));
    // 高一层的地面。
    expect(refuse(solid(1, 1, 1), -16, 55, /不一样高/).blocked).toEqual([column(-16, 55, 1)]);
    // 六层高，只看清了五层：说的是整栋。
    expect(refuse(solid(1, 6, 1), -10, 50, /只看清了地面以上 5 层/)).toMatchObject({ blocked: [], whole: true });
    // 场地以外。
    expect(refuse(solid(1, 1, 1), 40, 40, /不在量过的场地里/)).toMatchObject({ whole: true });
  });

  it("超限或规划器不收的蓝图，落位前就拒绝，什么都不变", () => {
    const session = EditorSession.field(sampleCatalog, land);
    expect(() => session.startBuilding(solid(129, 1, 1))).toThrow(BuildingError);
    expect(() => session.startBuilding(solid(32, 32, 17))).toThrow(/超出施工上限/);
    const mixed = JSON.parse(solid(2, 1, 1));
    mixed.fills.push({ ...mixed.fills[0], placeable_id: "blk_stone" });
    expect(() => session.startBuilding(JSON.stringify(mixed))).toThrow(/多种材料/);
    expect(session.state.building).toBeNull();
    // 已经在落位的那一栋也不受影响。
    session.startBuilding(HOUSE);
    const before = placed(session);
    expect(() => session.startBuilding(solid(1, 65, 1))).toThrow(/超出施工上限/);
    expect(placed(session)).toBe(before);
  });

  it("确认以后导出的落位就是仓库里的示例；挪动以后要重新确认", () => {
    const session = start();
    session.moveBuilding(-11, 46);
    expect(() => session.exportPlacement()).toThrow(/还没有确认/);
    expect(session.confirmBuilding()).toBe(true);
    expect(placed(session).confirmed).toBe(true);
    expect(session.exportPlacement()).toBe(PLACED);
    // 蓝图没有变，计划里也没有多出东西。
    expect(placed(session).building.source).toBe(HOUSE);
    expect(session.state.plan.pieces.size).toBe(0);
    session.nudge(vec(-1, 0, 0));
    expect(placed(session)).toMatchObject({ east: -12, confirmed: false });
    expect(() => session.exportPlacement()).toThrow(/还没有确认/);
  });

  it("只有带着自己核实过的岛数据的地才能整栋落位", () => {
    for (const session of [EditorSession.island(sampleCatalog), EditorSession.empty(sampleCatalog, vec(8, 8, 8))]) {
      expect(session.land).toBeNull();
      expect(() => session.startBuilding(HOUSE)).toThrow(/自己的岛数据/);
      expect(session.state.building).toBeNull();
    }
  });

  it("Esc 先收起正在落位的建筑；换了计划也收起", () => {
    const session = start();
    session.cancel();
    expect(session.state.building).toBeNull();
    expect(session.state.plot).not.toBeNull();
    session.startBuilding(HOUSE);
    session.replace(EditorSession.empty(sampleCatalog, vec(8, 8, 8)).state.plan);
    expect(session.state.building).toBeNull();
    expect(session.land).toBeNull();
    session.undo();
    expect(session.land).not.toBeNull();
  });
});

describe("在画面上拖着整栋走", () => {
  /** 从正上方看着场地，房子停在示例的位置。 */
  function openSite() {
    const island = open(EditorSession.field(sampleCatalog, land));
    const { session, view, run } = island;
    session.startBuilding(HOUSE);
    session.moveBuilding(-11, 46);
    view.topView();
    run(1.5);
    const level = placed(session).shape.footprint.min.y;
    const at = (east: number, south: number) => {
      const { x, z } = land.toEditor(east, south);
      return island.over(vec(x, level, z))!;
    };
    return { ...island, at };
  }

  it("按住建筑拖动，松手后停在整格上，按着的那一格一直在手下", () => {
    const { session, send, at, run } = openSite();
    // 按在东 -9 南 48（占地里往东 2、往南 2 的那格），拖到东 -10 南 50。
    const [from, to] = [at(-9, 48), at(-10, 50)];
    send("pointermove", from);
    send("pointerdown", from, { button: 0 });
    for (let i = 1; i <= 8; i++) {
      send("pointermove", { x: from.x + ((to.x - from.x) * i) / 8, y: from.y + ((to.y - from.y) * i) / 8 });
      const { east, south } = placed(session);
      expect(Number.isInteger(east) && Number.isInteger(south)).toBe(true);
    }
    // 差半格松手。
    const short = { x: to.x + (at(-9, 50).x - to.x) * 0.4, y: to.y };
    send("pointermove", short);
    send("pointerup", short, { button: 0 });
    run(0.1);
    expect(placed(session)).toMatchObject({ east: -12, south: 48, confirmed: false });
    // 规划里什么都没有放下。
    expect(session.state.plan.pieces.size).toBe(0);
    expect(session.state.preview).toBeNull();
  });

  it("点一下空地，整栋挪到那里；出问题的格用红色斜线标出", () => {
    const island = openSite();
    const { session, click, at, run } = island;
    expect(drawn(island).refused).toEqual([]);
    // 点栅栏旁边：东 -13 南 48 成了占地的正中。
    click(at(-13, 48));
    run(0.1);
    expect(placed(session)).toMatchObject({ east: -15, south: 46 });
    const { blocked } = placed(session).shape;
    expect(blocked.length).toBeGreaterThan(0);
    const refused = drawn(island).refused;
    for (const box of blocked) expect(refused).toContainEqual(box);
  });
});
