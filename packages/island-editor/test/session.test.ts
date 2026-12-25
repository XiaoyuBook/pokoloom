import { beforeEach, describe, expect, it } from "vitest";
import { EditorSession, SiteIndex, vec } from "../src/core";
import { sampleCatalog } from "./helpers";
import * as fc from "fast-check";
import { markExportedIfCurrent } from "../src/ui/IslandEditor";

let session: EditorSession;
const pieces = () => [...session.state.plan.pieces.values()];
function place(id: string, x: number, z: number, rotations = 0) {
  session.choose(id);
  for (let i = 0; i < rotations; i++) session.rotate();
  session.hover(vec(x, session.state.layer, z));
  return session.apply();
}

beforeEach(() => {
  session = EditorSession.empty(sampleCatalog, vec(10, 4, 10));
});

describe("编辑会话", () => {
  it("非法放置有提示，计划和撤销记录不变", () => {
    place("blk_brick", 1, 1);
    const before = session.exportBlueprint();
    session.choose("furn_bench_2x1x1");
    session.hover(vec(0, 0, 1));
    expect(session.state.preview?.problems.map((p) => p.code)).toEqual(["overlap"]);
    expect(session.apply()).toBe(false);
    expect(session.state.notice).toMatchObject({ tone: "error" });
    expect(session.state.notice?.text).toContain("红砖方块");

    session.hover(vec(9, 0, 5));
    expect(session.apply()).toBe(false);
    expect(session.state.notice?.text).toContain("超出规划范围");
    expect(session.exportBlueprint()).toBe(before);
    session.undo();
    expect(pieces()).toEqual([]);
    expect(session.canUndo).toBe(false);
  });

  it("刚放下后不把自己当成冲突，光标离开再回来才提示", () => {
    place("blk_brick", 1, 1);
    expect(session.state.preview).toBeNull();
    session.hover(vec(2, 0, 1));
    session.hover(vec(1, 0, 1));
    expect(session.state.preview?.problems).toHaveLength(1);
  });

  it("区域放置整体成功或整体失败", () => {
    session.choose("blk_brick");
    session.setTool("area");
    session.setRepeat(2);
    session.startArea(vec(4, 0, 4));
    session.hover(vec(2, 0, 2));
    expect(session.apply()).toBe(true);
    expect(pieces()).toHaveLength(18);

    session.startArea(vec(0, 0, 0));
    session.hover(vec(2, 0, 2));
    expect(session.apply()).toBe(false);
    expect(pieces()).toHaveLength(18);
    session.undo();
    expect(pieces()).toHaveLength(0);
  });

  it("区域放不下一个完整物件时说明原因", () => {
    session.choose("set_gazebo_01");
    session.setTool("area");
    session.startArea(vec(0, 0, 0));
    session.hover(vec(1, 0, 5));
    expect(session.apply()).toBe(false);
    expect(session.state.notice?.text).toContain("区域太小");
  });

  it("移动到非法位置时留在原处，合法移动保持选中", () => {
    place("furn_bench_2x1x1", 2, 2, 1);
    session.setTool("select");
    session.select([pieces()[0]!.id]);
    session.startMove(vec(2, 0, 3));
    session.hover(vec(2, 0, 10));
    expect(session.apply()).toBe(false);
    expect(pieces()[0]!.at).toEqual(vec(2, 0, 2));

    session.startMove(vec(2, 0, 3));
    session.hover(vec(5, 0, 4));
    expect(session.apply()).toBe(true);
    expect(pieces()[0]!.at).toEqual(vec(5, 0, 3));
    session.nudge(vec(0, 1, 0));
    expect(pieces()[0]!.at).toEqual(vec(5, 1, 3));
    expect(session.state.selection.size).toBe(1);
  });

  it("移动中取消后再提交不改变计划", () => {
    place("furn_bench_2x1x1", 2, 2);
    const piece = pieces()[0]!;
    const before = session.exportBlueprint();
    session.setTool("select");
    session.select([piece.id]);
    session.startMove(piece.at);
    session.hover(vec(5, 0, 5));
    session.cancel();
    expect(session.apply()).toBe(false);
    expect(session.exportBlueprint()).toBe(before);
  });

  it("成组旋转四次回到原样，中间占格不重叠", () => {
    place("furn_bench_2x1x1", 2, 2);
    place("furn_bench_2x1x1", 4, 2, 1);
    place("blk_paint_tile", 2, 3, 3);
    session.selectVisible();
    const before = session.exportBlueprint();
    const seen = new Set([before]);
    for (let i = 0; i < 4; i++) {
      session.rotate();
      expect(session.state.notice).toBeNull();
      seen.add(session.exportBlueprint());
    }
    expect(session.exportBlueprint()).toBe(before);
    expect(seen.size).toBe(4);
    session.rotate();
    session.rotate(-1);
    expect(session.exportBlueprint()).toBe(before);
  });

  it("单向砖块和四向物件混合成组旋转不会误拒绝", () => {
    place("blk_brick", 1, 1);
    place("furn_bench_2x1x1", 4, 1);
    session.selectVisible();
    const before = session.exportBlueprint();
    for (let i = 0; i < 4; i++) {
      session.rotate();
      expect(session.state.notice).toBeNull();
      expect([...session.state.plan.pieces.values()].find((p) => p.placeableId === "blk_brick")?.rotation).toBe(0);
    }
    expect(session.exportBlueprint()).toBe(before);
  });

  it("成组旋转遇占格不同且目标角度不允许时拒绝并保持计划不变", () => {
    const catalog = { ...sampleCatalog, placeables: new Map(sampleCatalog.placeables) };
    const bench = catalog.placeables.get("furn_bench_2x1x1")!;
    catalog.placeables.set("furn_bench_2x1x1", { ...bench, allowedRotations: [0] });
    const current = EditorSession.empty(catalog, vec(10, 4, 10));
    const put = (id: string, x: number, z: number) => {
      current.choose(id);
      current.hover(vec(x, 0, z));
      expect(current.apply()).toBe(true);
    };
    put("furn_table_2x1x2", 1, 1);
    put("furn_bench_2x1x1", 5, 1);
    current.selectVisible();
    const before = current.exportBlueprint();
    current.rotate();
    expect(current.state.notice?.tone).toBe("error");
    expect(current.exportBlueprint()).toBe(before);
  });

  it("旋转会改变物件朝向，现场未确认的物件不标为已确认", () => {
    place("furn_bench_2x1x1", 1, 1);
    const piece = pieces()[0]!;
    const before = piece.rotation;
    session.setSite({ confirmed: [], empty: [] });
    expect(session.state.site?.confirmed({ min: piece.at, size: session.state.plan.boxOf(piece).size })).toBe(false);
    session.setTool("select");
    session.select([piece.id]);
    session.rotate();
    expect(pieces()[0]!.rotation).not.toBe(before);
  });

  it("属性：混合单向与四向物件连续四次成组旋转恒等复原", async () => {
    await fc.assert(
      fc.property(fc.integer({ min: 0, max: 5 }), (offset) => {
        const current = EditorSession.empty(sampleCatalog, vec(20, 2, 20));
        const put = (id: string, x: number, z: number) => {
          current.choose(id);
          current.hover(vec(x, 0, z));
          expect(current.apply()).toBe(true);
        };
        put("blk_brick", 1 + offset, 1);
        put("furn_bench_2x1x1", 6 + offset, 1);
        current.selectVisible();
        const before = current.exportBlueprint();
        for (let i = 0; i < 4; i++) current.rotate();
        expect(current.exportBlueprint()).toBe(before);
      }),
    );
  });

  it("只有一个朝向的物件不能旋转，两向物件只在两个朝向间切换", () => {
    session.choose("blk_brick");
    session.rotate();
    expect(session.state.rotation).toBe(0);
    expect(session.state.notice?.text).toContain("只有一个朝向");
    session.choose("furn_table_2x1x2");
    session.rotate();
    session.rotate();
    expect(session.state.rotation).toBe(0);
  });

  it("导入失败保留当前计划，导入成功可以撤销", () => {
    place("blk_brick", 1, 1);
    const before = session.exportBlueprint();
    expect(() => session.importBlueprint("{}")).toThrow();
    expect(session.exportBlueprint()).toBe(before);

    const other = EditorSession.empty(sampleCatalog, vec(3, 1, 3)).exportBlueprint();
    session.importBlueprint(other);
    expect(session.exportBlueprint()).toBe(other);
    session.undo();
    expect(session.exportBlueprint()).toBe(before);
    expect(session.state.dirty).toBe(true);
    session.redo();
    expect(session.exportBlueprint()).toBe(other);
  });

  it("重复键导入失败且计划、历史和脏标记均不变", () => {
    place("blk_brick", 1, 1);
    const before = session.exportBlueprint();
    const duplicate = before.replace('"zones": []', '"zones": [],"f\\u0069lls": []');
    expect(() => session.importBlueprint(duplicate)).toThrow("对象键重复");
    expect(session.exportBlueprint()).toBe(before);
    expect(session.state.dirty).toBe(true);
    expect(session.canUndo).toBe(true);
  });

  it("非规范整数导入失败且不改变 revision、历史和 dirty", () => {
    place("blk_brick", 1, 1);
    const before = session.exportBlueprint();
    const revision = session.state.revision;
    const canUndo = session.canUndo;
    const canRedo = session.canRedo;
    const dirty = session.state.dirty;
    for (const number of ["3.0", "3e0", "-0"]) {
      const invalid = before.replace('"width_x": 10', `"width_x": ${number}`);
      expect(() => session.importBlueprint(invalid)).toThrow("规范整数");
      expect(session.exportBlueprint()).toBe(before);
      expect(session.state.revision).toBe(revision);
      expect(session.canUndo).toBe(canUndo);
      expect(session.canRedo).toBe(canRedo);
      expect(session.state.dirty).toBe(dirty);
    }
  });

  it("属性：保存完成只会清除仍对应当前 revision 的脏标记", async () => {
    await fc.assert(
      fc.asyncProperty(
        fc.array(fc.constantFrom("edit", "undo", "redo", "save", "complete-true", "complete-false"), {
          minLength: 1,
          maxLength: 80,
        }),
        async (actions) => {
          const current = EditorSession.empty(sampleCatalog, vec(100, 2, 100));
          const pending: { revision: number; saved: boolean }[] = [];
          let next = 0;
          let expected = current.state.dirty;
          const edit = () => {
            const x = next % 10;
            const z = Math.floor(next / 10);
            next++;
            current.choose("blk_brick");
            current.hover(vec(x, 0, z));
            current.apply();
          };
          for (const action of actions) {
            if (action === "edit") edit();
            else if (action === "undo") current.undo();
            else if (action === "redo") current.redo();
            else if (action === "save") pending.push({ revision: current.state.revision, saved: false });
            else {
              const request = pending.shift();
              if (!request) continue;
              request.saved = action === "complete-true";
              if (request.saved && request.revision === current.state.revision) expected = false;
              markExportedIfCurrent(current, request.revision, request.saved);
            }
            if (action === "edit" || action === "undo" || action === "redo") {
              expected = current.state.dirty;
            }
            expect(current.state.dirty).toBe(expected);
          }
        },
      ),
    );
  });

  it("双保存乱序完成时，旧保存不能覆盖新 revision 的结论", () => {
    const first = session.state.revision;
    const firstSave = { revision: first, saved: true };
    place("blk_brick", 1, 1);
    const second = session.state.revision;
    const secondSave = { revision: second, saved: true };
    markExportedIfCurrent(session, secondSave.revision, secondSave.saved);
    expect(session.state.dirty).toBe(false);
    markExportedIfCurrent(session, firstSave.revision, firstSave.saved);
    expect(session.state.dirty).toBe(false);
  });

  it("按层查看只影响显示和框选，不改计划", () => {
    place("decor_stone_dup", 1, 1);
    session.setLayer(2);
    place("blk_brick", 1, 1);
    const [lantern, brick] = pieces();
    const shown = () => [session.visible(lantern!), session.visible(brick!)];
    expect(shown()).toEqual([true, true]);
    session.setView("only");
    expect(shown()).toEqual([false, true]);
    session.setLayer(1);
    expect(shown()).toEqual([true, false]);
    session.setView("below");
    session.setLayer(3);
    expect(shown()).toEqual([true, true]);
    session.setLayer(99);
    expect(session.state.layer).toBe(3);
  });
});

describe("现场状态", () => {
  const box = (x: number, w = 1) => ({ min: vec(x, 0, 0), size: vec(w, 1, 1) });
  const site = new SiteIndex({ confirmed: [box(0, 3)], empty: [box(2, 2), box(-5, 6)] }, box(0, 6));

  it("没有记录、互相矛盾或在范围外的格一律未知", () => {
    const at = (x: number) => site.at(vec(x, 0, 0));
    expect([-1, 0, 1, 2, 3, 4, 6].map(at)).toEqual([
      "unknown",
      "unknown",
      "confirmed",
      "unknown",
      "empty",
      "unknown",
      "unknown",
    ]);
  });
  it("物件的每一格都确认后才算已确认", () => {
    expect(site.confirmed(box(1))).toBe(true);
    expect(site.confirmed(box(1, 2))).toBe(false);
  });
});
