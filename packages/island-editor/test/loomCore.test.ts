import { describe, expect, it } from "vitest";
import {
  BlueprintError,
  Plan,
  type Rotation,
  add,
  cellsOf,
  parseBlueprint,
  rotateCell,
  vec,
} from "../src/core";
import loomCore from "./fixtures/loom-core.json";
import { syntheticCatalog as catalog } from "./helpers";

// 固定数据由 loom_core 实际运行得出：占格是在每个格子上放一个 1×1×1 填充，
// 逐格询问 validate() 是否报 geometry_conflict 得到的，不是读取尺寸换算的。

const text = (cells: Iterable<{ x: number; y: number; z: number }>) =>
  [...cells].map((c) => `${c.x},${c.y},${c.z}`).sort();

describe("与 loom_core 对照", () => {
  it("拒绝重复键、Unicode 转义重复键和空键", () => {
    const prefix = String.raw`{"schema_version":"1.0.0","catalog_ref":{"catalog_id":"synthetic-sizes","catalog_version":"1"},"bounds":{"min":{"width_x":0,"height_y":0,"depth_z":0},"size":{"width_x":1,"height_y":1,"depth_z":1}},"fills":[],"entities":[]`;
    expect(() => parseBlueprint(prefix + String.raw`,"zones":[],"f\u0069lls":[]}`)).toThrow(/对象键重复/);
    expect(() => parseBlueprint(prefix + String.raw`,"zones":[],"":1}`)).toThrow(/对象键不能为空/);
  });

  it.each([
    ['3.0', "浮点写法"],
    ['3e0', "指数写法"],
    ['-0', "负零写法"],
  ])("拒绝蓝图数值的非规范整数：%s（%s）", (number, _label) => {
    const source = String.raw`{"schema_version":"1.0.0","catalog_ref":{"catalog_id":"synthetic-sizes","catalog_version":"1"},"bounds":{"min":{"width_x":0,"height_y":0,"depth_z":0},"size":{"width_x":${number},"height_y":1,"depth_z":1}},"fills":[],"entities":[],"zones":[]}`;
    expect(() => parseBlueprint(source)).toThrow("规范整数");
  });

  it("拒绝 rotation_deg 的浮点写法", () => {
    const source = String.raw`{"schema_version":"1.0.0","catalog_ref":{"catalog_id":"synthetic-sizes","catalog_version":"1"},"bounds":{"min":{"width_x":0,"height_y":0,"depth_z":0},"size":{"width_x":1,"height_y":1,"depth_z":1}},"fills":[{"placeable_id":"none_1x1x1","bounds":{"min":{"width_x":0,"height_y":0,"depth_z":0},"size":{"width_x":1,"height_y":1,"depth_z":1}},"rotation_deg":0.0}],"entities":[],"zones":[]}`;
    expect(() => parseBlueprint(source)).toThrow("规范整数");
  });

  it("实体 uid 严格执行 128 字节上限且不回显超长内容", () => {
    const withUid = (uid: string) =>
      JSON.stringify({
        schema_version: "1.0.0",
        catalog_ref: { catalog_id: "synthetic-sizes", catalog_version: "1" },
        bounds: { min: { width_x: 0, height_y: 0, depth_z: 0 }, size: { width_x: 2, height_y: 1, depth_z: 2 } },
        fills: [],
        entities: [{ uid, placeable_id: "none_1x1x1", at: { width_x: 0, height_y: 0, depth_z: 0 }, rotation_deg: 0 }],
        zones: [],
      });
    const ok = "a".repeat(128);
    const over = "a".repeat(129);
    expect(() => parseBlueprint(withUid(ok))).not.toThrow();
    try {
      parseBlueprint(withUid(over));
      expect.unreachable("129 字节 uid 必须被拒绝");
    } catch (error) {
      expect(error).toBeInstanceOf(BlueprintError);
      expect((error as Error).message).toMatch(/128/);
      expect((error as Error).message).not.toContain(over);
    }
  });

  it.each(loomCore.occupancy)("$id 转到 $rotation° 时占格一致", ({ id, rotation, at, cells }) => {
    const placeable = catalog.placeables.get(id)!;
    const origin = vec(at[0]!, at[1]!, at[2]!);
    const plan = new Plan(catalog, { min: vec(0, 0, 0), size: vec(9, 5, 9) });
    const draft = { placeableId: id, at: origin, rotation: rotation as Rotation };
    const expected = cells.map(([x, y, z]) => vec(x!, y!, z!));

    expect(plan.commit([], [draft]).problems).toEqual([]);
    const occupied = [...cellsOf(plan.bounds)].filter((c) => plan.pieceAt(c) !== undefined);
    expect(text(occupied)).toEqual(text(expected));

    // 渲染用的逐格旋转必须落在同一批格子上。
    const local = [...cellsOf({ min: vec(0, 0, 0), size: placeable.size })];
    const rotated = local.map((c) =>
      add(origin, rotateCell(c, placeable.size, rotation as Rotation)),
    );
    expect(text(rotated)).toEqual(text(expected));
  });

  it("对合法与非法蓝图的判定一致", () => {
    // 非法样例各只违反一条规则，漏掉任何一条都会失败。
    for (const { codes, blueprint } of loomCore.verdicts) {
      const load = () => Plan.fromBlueprint(parseBlueprint(JSON.stringify(blueprint)), catalog);
      if (codes.length === 0) expect(load).not.toThrow();
      else expect(load, codes.join()).toThrow(BlueprintError);
    }
  });
});
