import * as fc from "fast-check";
import { describe, expect, it } from "vitest";
import {
  type CatalogJson,
  EditorSession,
  Plan,
  SLOT_COUNT,
  type Vec3,
  add,
  cellsOf,
  contains,
  demoIsland,
  groundLevel,
  inPlot,
  readCatalog,
  starterItems,
  sub,
  vec,
} from "../src/core";
import { sampleCatalog, smallTerrain } from "./helpers";

const island = demoIsland();
const MEADOW = 6;
const pieces = (s: EditorSession) => [...s.state.plan.pieces.values()];
/** 整个规划范围。 */
const whole = ({ min, size }: { min: Vec3; size: Vec3 }) => ({ x: min.x, z: min.z, width: size.x, depth: size.z });
/** 中央草地上的编辑会话，地块是 x 82 到 113、z 70 到 101。 */
function onMeadow(): EditorSession {
  const session = EditorSession.island(sampleCatalog);
  session.enterPlot(98, 86);
  return session;
}

/** 名字和尺寸都给定的目录。 */
function catalogOf(names: readonly string[]) {
  const dims = { width: 1, height: 1, depth: 1 };
  return readCatalog({
    schema_version: "1.0.0",
    catalog_id: "names",
    catalog_version: "1",
    coordinate_system: { rotation_axis: "y_cw" },
    placeables: names.map((zh, i) => ({
      id: `n${i}`,
      asset_key: `test:n${i}`,
      names: { zh },
      category: null,
      disambiguation: null,
      dimensions: dims,
      rotation: { allowed_rotations: [0], bounds_by_deg: { 0: dims, 90: dims, 180: dims, 270: dims } },
      paint_parts: [],
      pattern_parts: [],
    })),
  } satisfies CatalogJson);
}

describe("俯瞰与地块", () => {
  it("俯瞰时不能放置，进入地块后从地面开始放", () => {
    const session = EditorSession.island(sampleCatalog);
    expect(session.hasOverview).toBe(true);
    session.choose("blk_brick");
    session.hover(vec(98, MEADOW, 86));
    session.nudge(vec(1, 0, 0));
    session.startArea(vec(98, MEADOW, 86));
    expect(session.state).toMatchObject({ plot: null, cursor: null, corner: null, preview: null });
    expect(session.apply()).toBe(false);

    session.enterPlot(98, 86);
    expect(session.state.layer).toBe(MEADOW);
    session.hover(vec(98, MEADOW, 86));
    expect(session.apply()).toBe(true);
    expect(pieces(session).map((p) => p.at)).toEqual([vec(98, MEADOW, 86)]);
  });

  it("退出键先停下手上的操作，再清空选择，最后才回到俯瞰", () => {
    const session = onMeadow();
    session.choose("blk_brick");
    session.hover(vec(90, MEADOW, 80));
    session.apply();
    session.setTool("select");
    session.select(pieces(session).map((p) => p.id));
    session.startMove(vec(90, MEADOW, 80));
    const seen = () => {
      const { grab, selection, plot } = session.state;
      return [grab !== null, selection.size, plot !== null];
    };
    expect(seen()).toEqual([true, 1, true]);
    session.cancel();
    expect(seen()).toEqual([false, 1, true]);
    session.cancel();
    expect(seen()).toEqual([false, 0, true]);
    session.cancel();
    expect(seen()).toEqual([false, 0, false]);
    session.cancel();
    expect(seen()).toEqual([false, 0, false]);
    expect(pieces(session)).toHaveLength(1);
  });

  it("小规划没有俯瞰，退出键不会把它关掉", () => {
    const session = EditorSession.empty(sampleCatalog, vec(24, 8, 24));
    expect(session.hasOverview).toBe(false);
    session.cancel();
    session.leavePlot();
    expect(session.state.plot).toEqual({ x: 0, z: 0, width: 24, depth: 24 });
  });

  it("只看一层时改为按层放，回到贴面或俯瞰就恢复完整画面", () => {
    const session = onMeadow();
    session.setView("only");
    expect(session.state.snap).toBe("layer");
    session.setSnap("surface");
    expect(session.state.view).toBe("all");
    session.setView("below");
    session.leavePlot();
    expect(session.state).toMatchObject({ view: "all", snap: "surface" });
  });

  it("工作层从地块里最常见的地面高度开始", async () => {
    await fc.assert(
      fc.property(smallTerrain(6, 4), (terrain) => {
        const bounds = { min: vec(3, 2, 1), size: vec(terrain.width, 9, terrain.depth) };
        const plan = new Plan(sampleCatalog, bounds, [], undefined, undefined, terrain);
        const plot = { x: 3, z: 1, width: terrain.width, depth: terrain.depth };
        const times = new Map<number, number>();
        for (const { x, z } of cellsOf({ min: vec(0, 0, 0), size: vec(terrain.width, 1, terrain.depth) })) {
          const y = terrain.standing(x, z);
          times.set(y, (times.get(y) ?? 0) + 1);
        }
        const level = groundLevel(plan, plot) - 2;
        expect(times.get(level)).toBe(Math.max(...times.values()));
      }),
    );
  });

  const spot = fc.record({ x: fc.integer({ min: 0, max: 40 }), z: fc.integer({ min: 0, max: 40 }) });
  const command = fc.oneof(
    { weight: 6, arbitrary: fc.record({ do: fc.constant("hover" as const), spot, lift: fc.integer({ min: 0, max: 2 }) }) },
    { weight: 5, arbitrary: fc.record({ do: fc.constant("apply" as const) }) },
    { weight: 3, arbitrary: fc.record({ do: fc.constant("stroke" as const), path: fc.array(spot, { minLength: 1, maxLength: 4 }) }) },
    { weight: 3, arbitrary: fc.record({ do: fc.constant("choose" as const), id: fc.constantFrom(...sampleCatalog.placeables.keys()) }) },
    { weight: 2, arbitrary: fc.record({ do: fc.constant("tool" as const), tool: fc.constantFrom("select", "place", "area", "erase" as const) }) },
    { weight: 2, arbitrary: fc.record({ do: fc.constant("corner" as const) }) },
    { weight: 2, arbitrary: fc.record({ do: fc.constantFrom("rotate", "undo", "redo", "cancel", "leave", "grab", "all" as const) }) },
    { weight: 2, arbitrary: fc.record({ do: fc.constant("enter" as const), spot }) },
    { weight: 1, arbitrary: fc.record({ do: fc.constant("shift" as const), spot }) },
    { weight: 1, arbitrary: fc.record({ do: fc.constant("nudge" as const), step: fc.constantFrom(vec(1, 0, 0), vec(0, 0, -1), vec(0, 1, 0)) }) },
  );

  it("任意操作之后：新放的东西都在规划范围里，不埋进地里，光标不出规划范围，快捷栏不重复", async () => {
    let placed = 0;
    await fc.assert(
      fc.property(fc.array(command, { maxLength: 40, size: "max" }), (commands) => {
        const session = onMeadow();
        const { plan } = session.state;
        // 从西边石阶到东边草地，既有坡地也有平地。
        const cell = ({ x, z }: { x: number; z: number }, lift = 0): Vec3 => {
          const at = vec(74 + x, 0, 50 + z);
          return { ...at, y: island.standing(at.x, at.z) + lift };
        };
        for (const c of commands) {
          const before = new Map(plan.pieces);
          const { preview, tool } = session.state;
          let adds = false;
          switch (c.do) {
            case "hover":
              session.hover(cell(c.spot, c.lift));
              break;
            case "apply": {
              adds = tool === "place" || tool === "area";
              const kind = preview?.kind;
              const ready = preview?.problems.length === 0;
              const changed = session.apply();
              // 预览说能放，就一定放得下；说不能，就一定不动。
              if (kind === "place" || kind === "area") expect(changed).toBe(ready);
              break;
            }
            case "stroke":
              adds = tool === "place";
              session.beginStroke();
              for (const at of c.path) session.strokeTo(cell(at));
              session.endStroke();
              break;
            case "choose":
              session.choose(c.id);
              break;
            case "tool":
              session.setTool(c.tool);
              break;
            case "corner":
              if (session.state.cursor) session.startArea(session.state.cursor);
              break;
            case "rotate":
              session.rotate();
              break;
            case "undo":
              session.undo();
              break;
            case "redo":
              session.redo();
              break;
            case "cancel":
              session.cancel();
              break;
            case "leave":
              session.leavePlot();
              break;
            case "grab":
              if (session.state.cursor) session.startMove(session.state.cursor);
              break;
            case "all":
              session.selectVisible();
              break;
            case "enter":
              session.enterPlot(74 + c.spot.x, 50 + c.spot.z);
              break;
            case "shift":
              session.shiftPlot(c.spot.x - 20, c.spot.z - 20);
              break;
            case "nudge":
              session.nudge(c.step);
          }

          const now = session.state;
          for (const piece of plan.pieces.values()) {
            const box = plan.boxOf(piece);
            if (before.has(piece.id)) continue;
            expect(contains(plan.bounds, box)).toBe(true);
            expect(island.overlap(box, 1)).toEqual([]);
            if (!adds) continue;
            placed++;
          }
          if (now.plot) {
            const box = { min: vec(now.plot.x, 0, now.plot.z), size: vec(now.plot.width, 1, now.plot.depth) };
            expect(contains(plan.bounds, box)).toBe(true);
          } else {
            expect(now).toMatchObject({ cursor: null, preview: null, corner: null, grab: null });
          }
          if (now.cursor && !now.grab) {
            expect(inPlot(whole(plan.bounds), now.cursor.x, now.cursor.z)).toBe(true);
          }
          const held = now.slots.filter((id) => id !== null);
          expect(now.slots).toHaveLength(SLOT_COUNT);
          expect(new Set(held).size).toBe(held.length);
          expect(held).toContain(now.placeableId);
        }
      }),
      { numRuns: 250 },
    );
    expect(placed).toBeGreaterThan(200);
  });

  it("镜头附近那一块以外照样能放，“这附近”跟着镜头换时手上的东西不动", () => {
    const session = onMeadow();
    session.choose("blk_brick");
    const plot = session.state.plot!;
    // 反例：以前出了当前地块就不让放，提示“超出当前地块”。
    const far = vec(plot.x + plot.width + 6, MEADOW, plot.z + plot.depth + 6);
    session.hover(far);
    expect(session.state.cursor).toEqual(far);
    expect(session.state.preview?.problems).toEqual([]);
    expect(session.apply()).toBe(true);
    // 连着放也一样。
    session.hover(vec(far.x + 2, MEADOW, far.z));
    session.beginStroke();
    session.strokeTo(vec(far.x + 5, MEADOW, far.z));
    session.endStroke();
    expect(pieces(session).length).toBe(5);

    session.hover(far);
    session.follow(far.x, far.z);
    const moved = session.state.plot!;
    expect([moved.x, moved.z]).not.toEqual([plot.x, plot.z]);
    expect(inPlot(moved, far.x, far.z)).toBe(true);
    expect(session.state.cursor).toEqual(far);
    // 俯瞰时不跟。
    session.leavePlot();
    session.follow(far.x, far.z);
    expect(session.state.plot).toBeNull();
  });

  it("吸管：照着指着的或单选的那件拿同一种、同一个朝向，换到放置；没指着东西时不变", () => {
    const session = onMeadow();
    session.choose("furn_bench_2x1x1");
    session.rotate();
    const turned = session.state.rotation;
    expect(turned).not.toBe(0);
    session.hover(vec(90, MEADOW, 80));
    expect(session.apply()).toBe(true);
    session.choose("blk_brick");
    session.hover(vec(96, MEADOW, 80));
    expect(session.apply()).toBe(true);
    expect(session.state.rotation).toBe(0);

    // 指着长椅。
    session.setTool("erase");
    session.hover(vec(90, MEADOW, 80));
    expect(session.pick()).toBe(true);
    expect(session.state).toMatchObject({ placeableId: "furn_bench_2x1x1", rotation: turned, tool: "place" });
    // 单选了砖块时，以选中的为准，不看光标。
    session.setTool("select");
    session.select([pieces(session).find((p) => p.placeableId === "blk_brick")!.id]);
    session.hover(vec(90, MEADOW, 80));
    expect(session.pick()).toBe(true);
    expect(session.state).toMatchObject({ placeableId: "blk_brick", rotation: 0, tool: "place" });
    // 指着空地：什么都不变。
    session.setTool("erase");
    session.hover(vec(100, MEADOW, 90));
    expect(session.pick()).toBe(false);
    expect(session.state).toMatchObject({ placeableId: "blk_brick", tool: "erase" });
    expect(pieces(session).length).toBe(2);
  });

  it("拖动搬运移到规划范围外后松手或取消，光标不再停在范围外", () => {
    const session = onMeadow();
    session.choose("blk_brick");
    session.hover(vec(90, MEADOW, 80));
    expect(session.apply()).toBe(true);
    const plot = whole(session.state.plan.bounds);

    // 最小反例：选中后开始搬动，把光标移出范围再 apply 或 cancel，结束后光标必须留在 null 或范围内。
    for (const end of ["apply", "cancel"] as const) {
      session.selectVisible();
      session.hover(vec(90, MEADOW, 80));
      session.startMove(vec(90, MEADOW, 80));
      session.hover(vec(plot.x + plot.width + 2, MEADOW, plot.z + plot.depth + 2));
      if (end === "apply") session.apply();
      else session.cancel();
      const { cursor, grab } = session.state;
      expect(grab).toBeNull();
      if (cursor) expect(inPlot(plot, cursor.x, cursor.z)).toBe(true);
    }
  });
});

describe("按住拖动", () => {
  const along = fc.array(
    fc.record({ x: fc.integer({ min: 82, max: 113 }), z: fc.integer({ min: 70, max: 101 }) }),
    { minLength: 1, maxLength: 6 },
  );

  it("沿路不漏格，整笔算一步撤销", async () => {
    await fc.assert(
      fc.property(along, along, ([start, ...rest], more) => {
        const session = onMeadow();
        session.choose("blk_brick");
        const at = (p: { x: number; z: number }) => vec(p.x, MEADOW, p.z);
        const empty = session.exportBlueprint();
        session.hover(at(start!));
        session.beginStroke();
        const path = [...rest, ...more];
        for (const p of path) session.strokeTo(at(p));
        session.endStroke();
        const drawn = session.exportBlueprint();

        // 每一段相邻两格之间最多差一步，经过的端点都有。
        const filled = (p: Vec3) => !!session.state.plan.pieceAt(p);
        for (const p of [start!, ...path]) expect(filled(at(p))).toBe(true);
        let from = at(start!);
        for (const p of path) {
          const span = sub(at(p), from);
          const steps = Math.max(Math.abs(span.x), Math.abs(span.z));
          for (let i = 1; i <= steps; i++) {
            const near = (k: "x" | "z") => from[k] + (span[k] * i) / steps;
            const [x, z] = [near("x"), near("z")];
            const touched = [Math.floor(x), Math.ceil(x)].some((cx) =>
              [Math.floor(z), Math.ceil(z)].some((cz) => filled(vec(cx, MEADOW, cz))),
            );
            expect(touched).toBe(true);
          }
          from = at(p);
        }

        session.undo();
        expect(session.exportBlueprint()).toBe(empty);
        expect(session.canUndo).toBe(false);
        session.redo();
        expect(session.exportBlueprint()).toBe(drawn);
      }),
      { numRuns: 60 },
    );
  });

  it("大件按自己的尺寸一件接一件排开", () => {
    const session = onMeadow();
    session.choose("furn_bench_2x1x1");
    session.hover(vec(90, MEADOW, 80));
    session.beginStroke();
    session.strokeTo(vec(97, MEADOW, 80));
    session.endStroke();
    expect(pieces(session).map((p) => p.at.x)).toEqual([90, 92, 94, 96]);
  });

  it("大件拖过镜头附近那一块的边照样放，只以规划范围为界", async () => {
    const big = fc.constantFrom("furn_bench_2x1x1", "furn_table_2x1x2", "set_gazebo_01");
    let near = 0;
    await fc.assert(
      fc.property(big, fc.nat(3), along, fc.constantFrom("east", "south"), (id, turns, path, side) => {
        const session = onMeadow();
        session.choose(id);
        for (let i = 0; i < turns; i++) session.rotate();
        const [start, ...rest] = path.map((p) => vec(p.x, MEADOW, p.z));
        session.hover(start!);
        session.beginStroke();
        for (const at of rest) session.strokeTo(at);
        // 最后总是拖到进来时那一块的东边或南边。
        const last = rest.at(-1) ?? start!;
        session.strokeTo(side === "east" ? { ...last, x: 113 } : { ...last, z: 101 });
        session.endStroke();
        const { plan } = session.state;
        for (const piece of pieces(session)) {
          const box = plan.boxOf(piece);
          expect(contains(plan.bounds, box)).toBe(true);
          if (box.min.x + box.size.x > 114 || box.min.z + box.size.z > 102) near++;
        }
      }),
    );
    expect(near).toBeGreaterThan(20);
  });

  it("拖到一半先撤销，不会把这一笔和之前的操作混在一起", () => {
    const session = onMeadow();
    session.choose("blk_brick");
    session.hover(vec(85, MEADOW, 75));
    session.apply();
    session.hover(vec(90, MEADOW, 80));
    session.beginStroke();
    session.strokeTo(vec(94, MEADOW, 80));
    session.undo();
    expect(pieces(session)).toHaveLength(1);
    session.strokeTo(vec(99, MEADOW, 80));
    session.endStroke();
    expect(pieces(session)).toHaveLength(1);
    session.undo();
    expect(pieces(session)).toHaveLength(0);
  });

  it("擦除同样沿路进行，一次撤销全部找回", () => {
    const session = onMeadow();
    session.choose("blk_brick");
    session.setTool("area");
    session.startArea(vec(88, MEADOW, 80));
    session.hover(vec(97, MEADOW, 81));
    session.apply();
    const full = session.exportBlueprint();
    session.setTool("erase");
    session.hover(vec(88, MEADOW, 80));
    session.beginStroke();
    session.strokeTo(vec(97, MEADOW, 80));
    session.endStroke();
    expect(pieces(session)).toHaveLength(10);
    expect(pieces(session).every((p) => p.at.z === 81)).toBe(true);
    session.undo();
    expect(session.exportBlueprint()).toBe(full);
  });

  it("按住连放中途切换工具、换物件或换层会先收口当前笔画，不再串态", () => {
    // 最小反例 1：连放中途切到擦除，继续 strokeTo 不得把刚放的方块擦掉。
    const s1 = onMeadow();
    s1.choose("blk_brick");
    s1.hover(vec(90, MEADOW, 80));
    s1.beginStroke();
    s1.strokeTo(vec(91, MEADOW, 80));
    expect(pieces(s1)).toHaveLength(2);
    s1.setTool("erase");
    s1.strokeTo(vec(90, MEADOW, 80));
    expect(pieces(s1)).toHaveLength(2);
    s1.undo();
    expect(pieces(s1)).toHaveLength(0);

    // 最小反例 2：连放中途换物件或换层，旧笔画立即收口，后续 strokeTo 不再继续放置。
    const s2 = onMeadow();
    s2.choose("blk_brick");
    s2.hover(vec(90, MEADOW, 80));
    s2.beginStroke();
    s2.choose("blk_paint_tile");
    s2.strokeTo(vec(93, MEADOW, 80));
    expect(pieces(s2)).toHaveLength(1);
    expect(pieces(s2)[0]!.placeableId).toBe("blk_brick");

    const s3 = onMeadow();
    s3.choose("blk_brick");
    s3.hover(vec(90, MEADOW, 80));
    s3.beginStroke();
    s3.setLayer(MEADOW + 1);
    s3.strokeTo(vec(93, MEADOW + 1, 80));
    expect(pieces(s3)).toHaveLength(1);
  });

  it("取消连放后不留重做记录，未改动的规划不残留脏标记", () => {
    const clean = onMeadow();
    expect(clean.state.dirty).toBe(false);
    clean.choose("blk_brick");
    clean.hover(vec(90, MEADOW, 80));
    clean.beginStroke();
    clean.strokeTo(vec(93, MEADOW, 80));
    expect(pieces(clean)).toHaveLength(4);
    clean.cancel();
    expect(pieces(clean)).toHaveLength(0);
    expect(clean.canRedo).toBe(false);
    expect(clean.state.dirty).toBe(false);

    // 原本已有未保存改动时，取消连放保留脏标记，但仍不留重做记录。
    const dirty = onMeadow();
    dirty.choose("blk_brick");
    dirty.hover(vec(86, MEADOW, 80));
    dirty.apply();
    expect(dirty.state.dirty).toBe(true);
    dirty.hover(vec(90, MEADOW, 80));
    dirty.beginStroke();
    dirty.strokeTo(vec(92, MEADOW, 80));
    dirty.cancel();
    expect(pieces(dirty)).toHaveLength(1);
    expect(dirty.canRedo).toBe(false);
    expect(dirty.state.dirty).toBe(true);
  });

  it("按住连放时按方向键、回车再按 Esc，不会剩下方块却清除未保存标记", () => {
    const session = onMeadow();
    session.choose("blk_brick");
    session.hover(vec(90, MEADOW, 80));
    session.beginStroke();
    session.nudge(vec(1, 0, 0));
    expect(session.apply()).toBe(true);
    session.cancel();
    expect(pieces(session)).toHaveLength(2);
    expect(session.state.dirty).toBe(true);

    // 不按方向键，直接改悬停再回车与 Esc 也同理。
    const direct = onMeadow();
    direct.choose("blk_brick");
    direct.hover(vec(90, MEADOW, 80));
    direct.beginStroke();
    direct.hover(vec(91, MEADOW, 80));
    expect(direct.apply()).toBe(true);
    direct.cancel();
    expect(pieces(direct)).toHaveLength(2);
    expect(direct.state.dirty).toBe(true);
  });

  it("属性：连放途中被任意状态切换打断后，后续 strokeTo 不再改计划；取消连放不残留 redo 与脏标记", async () => {
    const interrupts = [
      "tool-erase",
      "tool-select",
      "choose",
      "layer",
      "snap",
      "view",
      "rotate",
      "startArea",
      "select",
      "selectVisible",
      "startMove",
      "removeSelected",
      "replace",
      "nudge",
      "apply",
      "cancel",
      "end",
    ] as const;
    const runInterrupt = (
      startX: number,
      len: number,
      kind: (typeof interrupts)[number],
      initiallyDirty: boolean,
    ) => {
      const session = onMeadow();
      session.choose("blk_brick");
      if (initiallyDirty) {
        session.hover(vec(82, MEADOW, 72));
        session.apply();
      }
      const beforeDirty = session.state.dirty;
      const beforeBp = session.exportBlueprint();
      session.hover(vec(startX, MEADOW, 80));
      session.beginStroke();
      for (let i = 1; i <= len; i++) session.strokeTo(vec(startX + i, MEADOW, 80));

      if (kind === "tool-erase") session.setTool("erase");
      else if (kind === "tool-select") session.setTool("select");
      else if (kind === "choose") session.choose("blk_paint_tile");
      else if (kind === "layer") session.setLayer(MEADOW + 1);
      else if (kind === "snap") session.setSnap("layer");
      else if (kind === "view") session.setView("only");
      else if (kind === "rotate") session.rotate();
      else if (kind === "startArea") session.startArea(vec(startX, MEADOW, 80));
      else if (kind === "select") session.select([...session.state.plan.pieces.keys()].slice(0, 1));
      else if (kind === "selectVisible") session.selectVisible();
      else if (kind === "startMove") session.startMove(vec(startX, MEADOW, 80));
      else if (kind === "removeSelected") session.removeSelected();
      else if (kind === "replace") session.replace(Plan.island(sampleCatalog));
      else if (kind === "nudge") session.nudge(vec(1, 0, 0));
      else if (kind === "apply") {
        session.hover(vec(startX, MEADOW, 82));
        session.apply();
      } else if (kind === "cancel") session.cancel();
      else session.endStroke();

      if (kind === "cancel") {
        expect(session.exportBlueprint()).toBe(beforeBp);
        expect(session.canRedo).toBe(false);
        expect(session.state.dirty).toBe(beforeDirty);
      }
      const afterInterrupt = session.exportBlueprint();
      // 收口后继续发 strokeTo 不得再修改计划。
      session.strokeTo(vec(startX, MEADOW, 80));
      session.strokeTo(vec(startX + len + 1, MEADOW, 80));
      expect(session.exportBlueprint()).toBe(afterInterrupt);
      if (kind === "replace") {
        // 旧计划在替换前必须已将连放合并为一步撤销。
        session.undo();
        session.undo();
        expect(session.exportBlueprint()).toBe(beforeBp);
      }
    };

    // 确定性覆盖全部打断入口，确保删掉任一处的 endStroke() 都会稳定失败。
    for (const kind of interrupts) runInterrupt(90, 2, kind, false);
    await fc.assert(
      fc.property(
        fc.integer({ min: 85, max: 105 }),
        fc.integer({ min: 1, max: 4 }),
        fc.constantFrom(...interrupts),
        fc.boolean(),
        runInterrupt,
      ),
      { numRuns: 80 },
    );
  });
});

describe("在坡地上", () => {
  it("铺一片时跳过埋在地里的位置，露在外面的一格不少", () => {
    const session = EditorSession.island(sampleCatalog);
    // 北石山南坡，地面有高有低。
    session.enterPlot(58, 56);
    const { plan } = session.state;
    const [from, to] = [vec(52, 9, 50), vec(63, 9, 61)];
    session.choose("blk_brick");
    session.setTool("area");
    session.startArea(from);
    session.hover(to);
    const cells = [...cellsOf({ min: from, size: add(sub(to, from), vec(1, 1, 1)) })];
    const open = cells.filter((c) => !island.solid(c.x, c.y, c.z));
    expect(open.length).toBeGreaterThan(10);
    expect(open.length).toBeLessThan(cells.length - 10);
    expect(session.apply()).toBe(true);
    expect(cells.filter((c) => plan.pieceAt(c))).toEqual(open);
  });

  it("框选贴着地面拖一圈，这一片上高高低低的物件都选中", () => {
    const session = onMeadow();
    session.choose("blk_brick");
    const stack = [vec(90, 6, 80), vec(90, 7, 80), vec(90, 8, 80), vec(92, 6, 82)];
    for (const at of [...stack, vec(100, 6, 90)]) {
      session.hover(at);
      session.apply();
    }
    session.setTool("select");
    session.startArea(vec(89, MEADOW, 79));
    session.hover(vec(93, MEADOW, 83));
    session.apply();
    const chosen = pieces(session).filter((p) => session.state.selection.has(p.id));
    expect(chosen.map((p) => p.at)).toEqual(stack);
  });
});

describe("快捷栏", () => {
  const catalog = catalogOf(Array.from({ length: 24 }, (_, i) => `物件${i}`));

  it("选过的一定在栏里，没有空位时换掉最久没用的，其余位置不动", async () => {
    await fc.assert(
      fc.property(fc.array(fc.integer({ min: 0, max: 23 }), { maxLength: 60 }), (picks) => {
        const session = new EditorSession(new Plan(catalog, { min: vec(0, 0, 0), size: vec(4, 4, 4) }));
        const last = new Map<string, number>();
        picks.forEach((n, time) => {
          const before = session.state.slots;
          session.choose(`n${n}`);
          const after = session.state.slots;
          expect(after).toContain(`n${n}`);
          expect(new Set(after).size).toBe(SLOT_COUNT);
          const moved = after.flatMap((id, i) => (id === before[i] ? [] : [before[i]!]));
          expect(moved.length).toBe(before.includes(`n${n}`) ? 0 : 1);
          for (const gone of moved) {
            const age = (id: string | null) => last.get(id!) ?? -1;
            expect(age(gone)).toBe(Math.min(...before.map(age)));
          }
          last.set(`n${n}`, time);
        });
      }),
    );
  });

  it("一开始先放建材和摆设，挑不满时按目录补齐，不重复", async () => {
    const chosen = starterItems(catalogOf(["石头", "木地板", "砖块墙", "水桶", "圆木桌", "玻璃窗"]), 4);
    expect(chosen).toEqual(["n1", "n2", "n5", "n4"]);
    const words = fc.constantFrom("草", "木", "砖", "门", "窗", "桌", "灯", "树", "石", "板");
    const name = fc.array(words, { minLength: 1, maxLength: 3 }).map((w) => w.join(""));
    await fc.assert(
      fc.property(fc.array(name, { maxLength: 30 }), fc.integer({ min: 0, max: 12 }), (names, count) => {
        const items = starterItems(catalogOf(names), count);
        expect(items).toHaveLength(Math.min(count, names.length));
        expect(new Set(items).size).toBe(items.length);
      }),
    );
  });
});
