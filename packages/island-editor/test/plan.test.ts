import * as fc from "fast-check";
import { describe, expect, it } from "vitest";
import {
  type BlueprintJson,
  type Draft,
  Plan,
  ROTATIONS,
  add,
  boxBetween,
  cellsOf,
  parseBlueprint,
  sub,
  tile,
  vec,
  writeBlueprint,
} from "../src/core";
import { sampleCatalog, syntheticCatalog as catalog } from "./helpers";

const bounds = { min: vec(2, 1, 3), size: vec(7, 4, 6) };
const cell = fc
  .record({
    x: fc.integer({ min: 0, max: 9 }),
    y: fc.integer({ min: 0, max: 5 }),
    z: fc.integer({ min: 2, max: 10 }),
  })
  .map((c) => vec(c.x, c.y, c.z));
const draft: fc.Arbitrary<Draft> = fc.record({
  placeableId: fc.constantFrom(...catalog.placeables.keys()),
  at: cell,
  rotation: fc.constantFrom(...ROTATIONS),
});
const action = fc.oneof(
  { weight: 5, arbitrary: fc.record({ kind: fc.constant("place" as const), draft }) },
  { weight: 2, arbitrary: fc.record({ kind: fc.constant("remove" as const), pick: fc.nat(50) }) },
  {
    weight: 3,
    arbitrary: fc.record({ kind: fc.constant("move" as const), pick: fc.nat(50), to: cell }),
  },
  { weight: 2, arbitrary: fc.record({ kind: fc.constant("undo" as const) }) },
  { weight: 2, arbitrary: fc.record({ kind: fc.constant("redo" as const) }) },
);

/** 从物件列表重新推导占格，核对越界、重叠和内部索引。 */
function checkInvariants(plan: Plan): void {
  const seen = new Map<string, number>();
  const layers = new Array<number>(plan.bounds.size.y).fill(0);
  for (const piece of plan.pieces.values()) {
    for (const c of cellsOf(plan.boxOf(piece))) {
      const key = `${c.x},${c.y},${c.z}`;
      expect(seen.has(key)).toBe(false);
      seen.set(key, piece.id);
      expect(plan.pieceAt(c)?.id).toBe(piece.id);
      layers[c.y - plan.bounds.min.y]!++;
    }
  }
  expect(plan.cellCount).toBe(seen.size);
  expect(plan.layerCounts).toEqual(layers);
}

describe("计划", () => {
  it("任意操作序列后不越界、不重叠，非法操作不改变计划，撤销重做可逆", async () => {
    await fc.assert(
      fc.property(fc.array(action, { maxLength: 40, size: "max" }), (actions) => {
        const plan = new Plan(catalog, bounds);
        const history = [writeBlueprint(plan.toBlueprint())];
        let at = 0;
        for (const a of actions) {
          if (a.kind === "undo") {
            expect(plan.undo() !== null).toBe(at > 0);
            at = Math.max(0, at - 1);
          } else if (a.kind === "redo") {
            expect(plan.redo() !== null).toBe(at < history.length - 1);
            at = Math.min(history.length - 1, at + 1);
          } else {
            const pieces = [...plan.pieces.values()];
            const target = a.kind === "place" ? undefined : pieces[a.pick % pieces.length];
            if (a.kind !== "place" && !target) continue;
            const { change, problems } =
              a.kind === "place"
                ? plan.commit([], [a.draft])
                : a.kind === "remove"
                  ? plan.commit([target!.id], [])
                  : plan.commit([target!.id], [{ ...target!, at: a.to }]);
            expect(change === null).toBe(problems.length > 0);
            if (change) {
              history.length = ++at;
              history.push(writeBlueprint(plan.toBlueprint()));
            }
          }
          checkInvariants(plan);
          expect(writeBlueprint(plan.toBlueprint())).toBe(history[at]);
        }
      }),
      { numRuns: 300 },
    );
  });

  it("导出再导入，占格、素材、朝向不变，再次导出逐字节相同", async () => {
    await fc.assert(
      fc.property(fc.array(draft, { maxLength: 40, size: "max" }), (drafts) => {
        const plan = new Plan(catalog, bounds);
        for (const d of drafts) plan.commit([], [d]);
        const file = writeBlueprint(plan.toBlueprint());
        const again = Plan.fromBlueprint(parseBlueprint(file), catalog);
        for (const c of cellsOf(bounds)) {
          const [a, b] = [plan.pieceAt(c), again.pieceAt(c)];
          expect(b && [b.placeableId, b.rotation, b.at]).toEqual(
            a && [a.placeableId, a.rotation, a.at],
          );
        }
        expect(writeBlueprint(again.toBlueprint())).toBe(file);
      }),
    );
  });

  it("贴面不算重叠，同一批内互相重叠会被拒绝", () => {
    const plan = new Plan(catalog, { min: vec(0, 0, 0), size: vec(4, 1, 4) });
    const at = (x: number, z: number): Draft => ({
      placeableId: "4_way_2x1x1",
      at: vec(x, 0, z),
      rotation: 90,
    });
    expect(plan.commit([], [at(0, 0), at(1, 0), at(0, 2)]).problems).toEqual([]);
    const { problems, change } = plan.commit([], [at(3, 0), at(3, 1)]);
    expect(change).toBeNull();
    expect(problems.map((p) => p.code)).toEqual(["overlap"]);
    expect(problems[0]!.cells).toEqual([vec(3, 0, 1)]);
  });

  it("移动时可以占用自己让出的格", () => {
    const plan = new Plan(catalog, { min: vec(0, 0, 0), size: vec(4, 1, 1) });
    plan.commit([], [{ placeableId: "4_way_2x1x1", at: vec(0, 0, 0), rotation: 0 }]);
    const piece = [...plan.pieces.values()][0]!;
    expect(plan.commit([piece.id], [{ ...piece, at: vec(1, 0, 0) }]).problems).toEqual([]);
    expect(plan.pieceAt(vec(0, 0, 0))).toBeUndefined();
    expect(plan.pieceAt(vec(2, 0, 0))?.id).toBe(piece.id);
  });

  it("保留区和留空区不能放东西", () => {
    for (const kind of ["keep", "must_be_empty"] as const) {
      const zone = { kind, bounds: { min: xyz(1, 0, 0), size: xyz(1, 1, 1) } };
      const plan = new Plan(catalog, { min: vec(0, 0, 0), size: vec(3, 1, 1) }, [zone]);
      const place = (x: number) =>
        plan.commit([], [{ placeableId: "4_way_1x1x1", at: vec(x, 0, 0), rotation: 0 }]).problems;
      expect(place(1).map((p) => p.code)).toEqual(["zone"]);
      expect(place(0)).toEqual([]);
    }
  });

  it("超出承载上限时拒绝，不展开超大填充", () => {
    const file = JSON.stringify({
      ...emptyFile,
      bounds: { min: xyz(0, 0, 0), size: xyz(1000, 200, 1000) },
      fills: [
        {
          placeable_id: "blk_brick",
          bounds: { min: xyz(0, 0, 0), size: xyz(1000, 200, 1000) },
        },
      ],
    });
    expect(() => Plan.fromBlueprint(parseBlueprint(file), sampleCatalog)).toThrow("上限");
  });

  it("不能单独删除仍被依附的实体", () => {
    const entity = { placeable_id: "furn_bench_2x1x1", rotation_deg: 0 };
    const file = JSON.stringify({
      ...emptyFile,
      entities: [
        { ...entity, uid: "a", at: xyz(0, 0, 0) },
        { ...entity, uid: "b", at: xyz(0, 1, 0), support_entity_uid: "a" },
      ],
    });
    const plan = Plan.fromBlueprint(parseBlueprint(file), sampleCatalog);
    const [a, b] = [...plan.pieces.keys()];
    expect(plan.commit([a!], []).problems.map((p) => p.code)).toEqual(["referenced"]);
    expect(plan.commit([a!, b!], []).problems).toEqual([]);
  });
});

describe("区域铺设", () => {
  it("只放完整物件，互不重叠且不超出区域", async () => {
    await fc.assert(
      fc.property(cell, cell, fc.constantFrom(...ROTATIONS), (a, b, rotation) => {
        const placeable = catalog.placeables.get("4_way_3x2x1")!;
        const area = boxBetween(a, b);
        const plan = new Plan(catalog, area);
        const drafts = tile(placeable, area, rotation, 1e5)!;
        expect(plan.check(drafts)).toEqual([]);
        const s = placeable.boundsByRotation[rotation];
        const room = sub(add(area.min, area.size), area.min);
        expect(drafts.length).toBe(
          Math.floor(room.x / s.x) * Math.floor(room.y / s.y) * Math.floor(room.z / s.z),
        );
      }),
    );
  });
});

describe("蓝图文件", () => {
  it("不同位置重复 uid 报告具体实体路径", () => {
    const entity = (uid: string, at: { x: number; y: number; z: number }) => ({ uid, placeable_id: "furn_bench_2x1x1", at: xyz(at.x, at.y, at.z), rotation_deg: 0 });
    const file = JSON.stringify({ ...emptyFile, entities: [entity("same", vec(0, 0, 0)), entity("same", vec(3, 0, 0))] });
    expect(() => Plan.fromBlueprint(parseBlueprint(file), sampleCatalog)).toThrow(/uid/);
  });

  it("attach.socket 含无效 Unicode 时指出具体字段", () => {
    const file = JSON.stringify({ ...emptyFile, entities: [{ uid: "a", placeable_id: "furn_bench_2x1x1", at: xyz(0, 0, 0), rotation_deg: 0, attach: { entity_uid: "missing", socket: "\uD800" } }] });
    expect(() => parseBlueprint(file)).toThrow(/包含无效的 Unicode 字符.*attach\.socket/);
  });

  it("固化导入规则的最小反例", () => {
    const entity = (uid: string, links: object = {}) => ({
      uid,
      placeable_id: "furn_bench_2x1x1",
      at: xyz(0, 0, 0),
      rotation_deg: 0,
      ...links,
    });
    const cases = [
      { entities: [entity("a", { attach: { entity_uid: "missing", socket: "top" } })] },
      { entities: [entity("a", { attach: { entity_uid: "a", socket: "top" } })] },
      { entities: [entity("a", { support_entity_uid: "missing" })] },
      { entities: [entity("a", { support_entity_uid: "a" })] },
      { entities: [entity("a"), entity("a")] },
      {
        fills: [
          {
            placeable_id: "blk_paint_tile",
            bounds: { min: xyz(0, 0, 0), size: xyz(1, 1, 1) },
            paint: [{ part: 1, color: "#112233" }, { part: 1, color: "#445566" }],
          },
        ],
      },
      {
        fills: [
          {
            placeable_id: "blk_paint_tile",
            bounds: { min: xyz(0, 0, 0), size: xyz(1, 1, 1) },
            paint: [{ part: 1 }],
          },
        ],
      },
      {
        bounds: { min: xyz(0xffff_ffff, 0, 0), size: xyz(1, 1, 1) },
      },
      { fills: [{ placeable_id: "\uD800", bounds: { min: xyz(0, 0, 0), size: xyz(1, 1, 1) } }] },
    ];
    for (const patch of cases) {
      expect(() => Plan.fromBlueprint(parseBlueprint(JSON.stringify({ ...emptyFile, ...patch })), sampleCatalog)).toThrow();
    }
  });

  it("完整保留区域、定位点、涂装和扩展字段", () => {
    const file: BlueprintJson = {
      ...emptyFile,
      anchor: xyz(1, 1, 1),
      fills: [
        {
          placeable_id: "blk_paint_tile",
          bounds: { min: xyz(4, 0, 4), size: xyz(2, 1, 2) },
          rotation_deg: 90,
          paint: [{ part: 1, color: "#12ABcd", pattern: "条纹" }],
        },
      ],
      entities: [
        {
          uid: "a",
          placeable_id: "furn_bench_2x1x1",
          at: xyz(0, 0, 0),
          rotation_deg: 270,
          paint: [],
          attach: { entity_uid: "b", socket: "top" },
          fine_offset: xyz(-1, 0, 2),
          support_entity_uid: "b",
        },
        { uid: "b", placeable_id: "blk_brick", at: xyz(3, 0, 0), rotation_deg: 0, paint: [] },
      ],
      zones: [{ kind: "keep", bounds: { min: xyz(7, 0, 7), size: xyz(1, 1, 1) } }],
    };
    const plan = Plan.fromBlueprint(parseBlueprint(JSON.stringify(file)), sampleCatalog);
    expect(plan.toBlueprint()).toEqual(file);
  });

  it.each([
    ["不是 JSON", "{", "JSON"],
    ["多余字段", JSON.stringify({ ...emptyFile, extra: 1 }), "extra"],
    ["显式 null", JSON.stringify({ ...emptyFile, anchor: null }), "anchor"],
    ["版本不符", JSON.stringify({ ...emptyFile, schema_version: "2.0.0" }), "1.0.0"],
    [
      "目录不符",
      JSON.stringify({ ...emptyFile, catalog_ref: { catalog_id: "other", catalog_version: "1" } }),
      "素材目录",
    ],
    [
      "媒体引用",
      JSON.stringify({
        ...emptyFile,
        catalog_ref: { catalog_id: "a", catalog_version: "x.PNG?" },
      }),
      "媒体",
    ],
    [
      "负坐标",
      JSON.stringify({ ...emptyFile, bounds: { min: xyz(-1, 0, 0), size: xyz(1, 1, 1) } }),
      "整数",
    ],
  ])("拒绝：%s", (_name, file, message) => {
    expect(() => Plan.fromBlueprint(parseBlueprint(file), sampleCatalog)).toThrow(message);
  });
});

describe("合并撤销步（squash）", () => {
  it("前后完全抵消的步骤合并后不留下空撤销项", () => {
    const plan = new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(4, 2, 4) });
    const added = plan.commit([], [{ placeableId: "blk_brick", at: vec(1, 0, 1), rotation: 0 }]);
    const id = added.change!.added[0]!.id;
    plan.commit([id], []);
    plan.squash(2);
    expect(plan.canUndo).toBe(false);
    expect(plan.undo()).toBeNull();
  });

  it("属性：任意放下后全部移走的序列经 squash 合并，撤销栈深度保持原状", async () => {
    await fc.assert(
      fc.property(
        fc.uniqueArray(fc.integer({ min: 0, max: 15 }), { minLength: 1, maxLength: 6 }),
        (cells) => {
          const plan = new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(4, 2, 4) });
          const ids: number[] = [];
          for (const c of cells) {
            const at = vec(c % 4, 0, Math.floor(c / 4));
            const res = plan.commit([], [{ placeableId: "blk_brick", at, rotation: 0 }]);
            ids.push(res.change!.added[0]!.id);
          }
          for (const id of ids) plan.commit([id], []);
          plan.squash(cells.length * 2);
          expect(plan.pieces.size).toBe(0);
          expect(plan.canUndo).toBe(false);
          expect(plan.undo()).toBeNull();
        },
      ),
      { numRuns: 40 },
    );
  });
});

function xyz(x: number, y: number, z: number) {
  return { width_x: x, height_y: y, depth_z: z };
}
const emptyFile = {
  schema_version: "1.0.0" as const,
  catalog_ref: { catalog_id: sampleCatalog.id, catalog_version: sampleCatalog.version },
  bounds: { min: xyz(0, 0, 0), size: xyz(8, 4, 8) },
  fills: [],
  entities: [],
  zones: [],
};
