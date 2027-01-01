// @vitest-environment jsdom
import HOUSE from "../../../examples/blueprint_house_5x5x5.json?raw";
import MINE from "../../../examples/island_field_test_site.json?raw";
import PLACED from "../../../examples/placement_house_on_test_site.json?raw";
import STEP from "./fixtures/placement-island-step.json?raw";
import * as fc from "fast-check";
import { afterEach, describe, expect, it } from "vitest";
import { BuildingError, EditorSession, FIT_CELLS, FIT_TRIES, type Vec3, readIslandMap, vec } from "../src/core";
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
/** 施工规划对示例落位的答复。 */
const QUOTE = {
  build: { steps: 49, blocks: 87, seconds: 60, energy: 13 },
  demolish: { steps: 121, blocks: 87, seconds: 154, energy: 52 },
};
/** 施工规划说这里能搭。 */
const approve = (session: EditorSession) => {
  const asked = session.askBuilding();
  return asked !== null && session.answerBuilding(asked.ask, { state: "ok", quote: QUOTE });
};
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

/**
 * 一块 `side`×`side` 的新格式场地（东 0 起、南 0 起，看清 5 层），地面由 `height` 给；
 * 数着占地检查一共查了多少格的地面，超过 `limit` 就抛出，不等它跑完。
 */
const counted = (side: number, height: (east: number, south: number) => number, limit: number) => {
  const site = {
    name: "大场地",
    anchorEast: side - 1,
    anchorSouth: 0,
    originX: 0,
    originZ: 0,
    width: side,
    depth: side,
    clearLayers: 5,
    measured: "2026-12-27",
    ground: null as readonly string[] | null,
  };
  const inside = (east: number, south: number) => east >= 0 && east < side && south >= 0 && south < side;
  const work = { looked: 0 };
  const ground = {
    sites: [site],
    at(east: number, south: number) {
      if (++work.looked > limit) throw new Error(`占地检查查了超过 ${limit} 格`);
      return inside(east, south) ? { height: height(east, south), occupied: false } : null;
    },
    above: (east: number, south: number) =>
      inside(east, south) ? { state: "clear" as const, layers: 5, doubt: false } : { state: "unmeasured" as const },
    clearance: () => ({ state: "clear" as const, layers: 5, doubt: null }),
    legacyOver: () => null,
  };
  return { land: { ...land, ground }, work };
};
const checkerboard = (east: number, south: number) => 4 + ((east + south) & 1);

describe("整栋落位", () => {
  it("第四轮评审必改 3：宿主答复了没有代选位置，编辑器不再自己满场地找", () => {
    const slab = solid(128, 1, 128);
    // 一次占地检查最多看 128×128 列，外加出发格和近侧左角。
    const once = 128 * 128 + 2;
    const { land: big, work } = counted(200, checkerboard, 2 * once);
    const session = EditorSession.field(sampleCatalog, big);
    session.startBuilding(slab, null);
    // 只给停下的那一处做了一次占地检查。
    expect(work.looked).toBeLessThanOrEqual(once);
    expect(placed(session).verdict).toEqual({ state: "unasked" });
  });

  it("第四轮评审必改 3：宿主没有代选这回事时编辑器自己找，找的工作量有上限", () => {
    const slab = solid(128, 1, 128);
    const once = 128 * 128 + 2;
    // 场地中间立着一格高出来的地：每一处占地都压着它，而且要看过几千列才碰到。
    // 不设上限的话要看三千多万格；上限以内找不到就停在眼前。
    const post = (east: number, south: number) => (east === 100 && south === 100 ? 5 : 4);
    const { land: big, work } = counted(200, post, FIT_CELLS + 2 * once);
    const session = EditorSession.field(sampleCatalog, big);
    session.startBuilding(slab);
    expect(work.looked).toBeGreaterThan(FIT_CELLS);
    expect(work.looked).toBeLessThanOrEqual(FIT_CELLS + 2 * once);
    // 没找到：停在眼前，那里的占地检查照常给出问题。
    expect(placed(session).check.issues).not.toEqual([]);
    // 高低交错：每一处看两三格就知道不行，试满次数也只看了几万格。
    const rough = counted(200, checkerboard, FIT_CELLS);
    EditorSession.field(sampleCatalog, rough.land).startBuilding(slab);
    // 这块场地上占地装得下的位置有 73×72 = 5256 处，只试前 FIT_TRIES 处。
    // 每一处看三格（出发格两次、头一列就不一样高），最后停在眼前再看一格。
    expect(rough.work.looked).toBe(FIT_TRIES * 3 + 1);
    // 平地：第一处就放得下，从最北一排的最东头找起。
    const flat = counted(200, () => 4, FIT_CELLS + 2 * once);
    const easy = EditorSession.field(sampleCatalog, flat.land);
    easy.startBuilding(slab);
    expect(placed(easy)).toMatchObject({ east: 199 - 127, south: 1, check: { issues: [] } });
    // 比看清的层数还高的建筑：一格地面都不必看就知道哪里都放不下。
    const tall = counted(200, () => 4, FIT_CELLS + 2 * once);
    const never = EditorSession.field(sampleCatalog, tall.land);
    never.startBuilding(solid(1, 6, 1));
    expect(tall.work.looked).toBeLessThanOrEqual(8);
    expect(placed(never).check.issues).not.toEqual([]);
  });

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
    expect(approve(session)).toBe(true);
    expect(session.confirmBuilding()).toBe(true);
    expect(placed(session).confirmed).toBe(true);
    expect(session.exportPlacement()).toBe(PLACED);
    // 蓝图没有变，计划里也没有多出东西。
    expect(placed(session).building.source).toBe(HOUSE);
    expect(session.state.plan.pieces.size).toBe(0);
    session.nudge(vec(-1, 0, 0));
    expect(placed(session)).toMatchObject({ east: -12, confirmed: false, verdict: { state: "unasked" } });
    expect(() => session.exportPlacement()).toThrow(/还没有确认/);
  });

  it("必改 1：占地没问题也要施工规划说能搭，才算可以放、才能确认", () => {
    const session = start();
    // 评审的反例：东 -10 南 44 占地都量过、空着、一样高，飘浮施工却够不到。
    session.moveBuilding(-10, 44);
    expect(placed(session)).toMatchObject({ check: { issues: [] }, verdict: { state: "unasked" } });
    // 还没问、正在问，都不能确认。
    expect(session.confirmBuilding()).toBe(false);
    expect(session.state.notice!.text).toMatch(/施工规划还没有核对/);
    const first = session.askBuilding()!;
    expect(JSON.parse(first.placement).at).toEqual({ east: -10, south: 44, ground: 4 });
    expect(placed(session).verdict).toEqual({ state: "asking", ask: first.ask });
    expect(session.confirmBuilding()).toBe(false);
    // 正在问的时候不再发第二次。
    expect(session.askBuilding()).toBeNull();
    // 规划不肯：说出它的原因。
    expect(session.answerBuilding(first.ask, { state: "refused", reason: "没有找到飘浮可行的搭建顺序" })).toBe(true);
    expect(session.confirmBuilding()).toBe(false);
    expect(session.state.notice).toEqual({ tone: "error", text: "这里不能落位：没有找到飘浮可行的搭建顺序" });
    expect(placed(session).confirmed).toBe(false);
    expect(() => session.exportPlacement()).toThrow(/还没有确认/);
    // 同一次请求答过一次就结束了，再来的不认。
    expect(session.answerBuilding(first.ask, { state: "ok", quote: QUOTE })).toBe(false);
    expect(placed(session).verdict.state).toBe("refused");

    // 挪到规划说行的地方才能确认。
    session.moveBuilding(-11, 46);
    expect(placed(session).verdict).toEqual({ state: "unasked" });
    expect(session.confirmBuilding()).toBe(false);
    expect(approve(session)).toBe(true);
    expect(session.confirmBuilding()).toBe(true);
    // 占地有问题的位置没有草稿，也不去问。
    session.moveBuilding(-15, 46);
    expect(session.draftPlacement()).toBeNull();
    expect(session.askBuilding()).toBeNull();
    expect(session.confirmBuilding()).toBe(false);
    expect(session.state.notice!.text).toMatch(/有东西占着|没有量过/);
    // 没有施工规划可问的宿主：确认不了。
    session.moveBuilding(-11, 46);
    session.withoutPlanner();
    expect(placed(session).verdict).toEqual({ state: "none" });
    expect(session.confirmBuilding()).toBe(false);
    expect(session.state.notice!.text).toMatch(/没有施工规划/);
    // 没问到（后端出错）也确认不了，说法与规划拒绝不同。
    session.moveBuilding(-12, 46);
    const failed = session.askBuilding()!;
    session.answerBuilding(failed.ask, { state: "failed", reason: "读不出岛数据" });
    expect(session.confirmBuilding()).toBe(false);
    expect(session.state.notice!.text).toBe("这里不能落位：没能问到施工规划（读不出岛数据）");
  });

  it("复审必改 1：答复只认发出它的那一次请求，折返回原处、重新放、换岛数据以后都不认旧的", () => {
    const session = start();
    session.moveBuilding(-11, 46);
    const first = session.askBuilding()!;
    // 挪开又挪回同一格：位置一样，却已经不是那一次请求了。
    session.moveBuilding(-12, 46);
    session.moveBuilding(-11, 46);
    expect(placed(session)).toMatchObject({ east: -11, south: 46, verdict: { state: "unasked" } });
    // 旧答复落在还没重问的时候：不认，也不妨碍重问。
    expect(session.answerBuilding(first.ask, { state: "ok", quote: QUOTE })).toBe(false);
    expect(placed(session).verdict).toEqual({ state: "unasked" });
    const second = session.askBuilding()!;
    expect(second.ask).toBeGreaterThan(first.ask);
    // 旧答复落在重问以后、新答复之前：不认。
    expect(session.answerBuilding(first.ask, { state: "ok", quote: QUOTE })).toBe(false);
    expect(placed(session).verdict).toEqual({ state: "asking", ask: second.ask });
    // 新答复是拒绝；旧的 ok 再晚到也盖不掉。
    expect(session.answerBuilding(second.ask, { state: "refused", reason: "岛模型变了" })).toBe(true);
    expect(session.answerBuilding(first.ask, { state: "ok", quote: QUOTE })).toBe(false);
    expect(placed(session).verdict).toEqual({ state: "refused", reason: "岛模型变了" });
    expect(session.confirmBuilding()).toBe(false);

    // 收起再放同一张蓝图到同一格、换了岛数据再放：之前的编号都对不上。
    session.moveBuilding(-12, 46);
    const third = session.askBuilding()!;
    session.cancelBuilding();
    session.startBuilding(HOUSE, { east: -12, south: 46 });
    expect(session.answerBuilding(third.ask, { state: "ok", quote: QUOTE })).toBe(false);
    const fourth = session.askBuilding()!;
    session.setLand(readIslandMap(MINE));
    expect(session.state.building).toBeNull();
    session.startBuilding(HOUSE, { east: -12, south: 46 });
    expect(session.answerBuilding(fourth.ask, { state: "ok", quote: QUOTE })).toBe(false);
    expect(session.askBuilding()!.ask).toBeGreaterThan(fourth.ask);
    expect(session.confirmBuilding()).toBe(false);
  });

  it("复审建议 1：落位时撤销和重做不动底下的规划，并说明为什么", () => {
    const session = EditorSession.field(sampleCatalog, land);
    const at = land.toEditor(-9, 52);
    session.state.plan.commit([], [{ placeableId: "blk_brick", at: vec(at.x, 4 + land.lift, at.z), rotation: 0 }]);
    session.startBuilding(HOUSE);
    const before = placed(session);
    session.undo();
    expect(session.state.plan.pieces.size).toBe(1);
    expect(session.state.notice!.text).toMatch(/整栋落位时不能撤销或重做/);
    session.redo();
    expect(session.state.plan.pieces.size).toBe(1);
    expect(placed(session)).toBe(before);
    session.cancelBuilding();
    session.undo();
    expect(session.state.plan.pieces.size).toBe(0);
    // 收起以后重做照常。落位期间没有动过撤销记录。
    session.redo();
    expect(session.state.plan.pieces.size).toBe(1);
  });

  it("必改 1：初始位置可以由施工规划给；没给时先停在占地没问题的第一处，仍要规划核对", () => {
    const session = EditorSession.field(sampleCatalog, land);
    session.startBuilding(HOUSE, { east: -11, south: 45 });
    expect(placed(session)).toMatchObject({ east: -11, south: 45, verdict: { state: "unasked" }, confirmed: false });
    session.startBuilding(HOUSE);
    expect(placed(session)).toMatchObject({ east: -10, south: 44, check: { issues: [] }, verdict: { state: "unasked" } });
    expect(session.confirmBuilding()).toBe(false);
  });

  it("建议 4：换了岛数据，正在落位的建筑收起，不带着旧的检查和确认", () => {
    const session = start();
    session.moveBuilding(-11, 46);
    approve(session);
    session.confirmBuilding();
    session.setLand(readIslandMap(MINE));
    expect(session.state.building).toBeNull();
    expect(session.land).not.toBeNull();
    // 同一份再设一次不算换。
    session.startBuilding(HOUSE);
    session.setLand(session.land);
    expect(session.state.building).not.toBeNull();
  });

  it("建议 2：东西不对称的蓝图画出来是翻过来的，施工的 x = 0 在最东边", () => {
    const small = readIslandMap(STEP);
    const session = EditorSession.field(sampleCatalog, small);
    // 3 宽 2 深，第二层只在施工 (0, 0) 有一块；蓝图的外框不从零开始。
    const lopsided = JSON.parse(solid(3, 2, 2));
    const cube = (x: number, y: number, z: number, w: number, h: number, d: number) => ({
      min: { width_x: x, height_y: y, depth_z: z },
      size: { width_x: w, height_y: h, depth_z: d },
    });
    lopsided.bounds = cube(10, 2, 7, 3, 2, 2);
    lopsided.fills = [
      { ...lopsided.fills[0], bounds: cube(10, 2, 7, 3, 1, 2) },
      { ...lopsided.fills[0], bounds: cube(10, 3, 8, 1, 1, 1) },
    ];
    session.startBuilding(JSON.stringify(lopsided), { east: 15, south: 9 });
    const { shape, check } = placed(session);
    expect(check).toEqual({ start: { east: 17, south: 8 }, ground: 4, issues: [] });
    const level = 4 + small.lift;
    const at = (east: number, south: number, up: number) => {
      const { x, z } = small.toEditor(east, south);
      return vec(x, level + up, z);
    };
    // 第一层铺满东 15 到 17、南 9 到 10；第二层那一块在最东、最北的东 17 南 9。
    expect(shape.boxes).toEqual([
      { min: at(15, 9, 0), size: vec(3, 1, 2) },
      { min: at(17, 9, 1), size: vec(1, 1, 1) },
    ]);
    expect(shape.footprint).toEqual({ min: at(15, 9, 0), size: vec(3, 2, 2) });
    expect(shape.start.min).toEqual(at(17, 8, 0));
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
