// @vitest-environment jsdom
import * as fc from "fast-check";
import { afterEach, describe, expect, it } from "vitest";
import { type Vec3, inPlot, vec } from "../src/core";
import { type Island, closeAll, flatCells, open } from "./openIsland";

afterEach(closeAll);

/** 中央草地，地面在第 6 层，除了水塘边都是平的。 */
const MEADOW = { x: 98, z: 86 };
const cell = fc
  .record({ x: fc.integer({ min: 84, max: 110 }), z: fc.integer({ min: 72, max: 99 }) })
  .map(({ x, z }) => vec(x, 6, z));
const path = fc.array(cell, { minLength: 2, maxLength: 6 });
const down = { button: 0 };
const touch = (pointerId: number): PointerEventInit => ({ pointerId, pointerType: "touch", ...down });

/** 从正上方看着草地。 */
function openMeadow() {
  const island = open();
  const { session, view, run } = island;
  session.enterPlot(MEADOW.x, MEADOW.z);
  view.topView();
  run(1.5);
  const flat = new Set(flatCells(session.state.plan).map(({ x, z }) => `${x},${z}`));
  return {
    ...island,
    /** 清空规划，在 `cells` 各放一块砖。 */
    reset(cells: readonly Vec3[]) {
      fc.pre(cells.every(({ x, z }) => flat.has(`${x},${z}`)));
      while (session.canUndo) session.undo();
      session.setTool("select");
      const { plan } = session.state;
      plan.commit([], cells.map((at) => ({ placeableId: "blk_brick", at, rotation: 0 as const })));
      session.choose("blk_brick");
    },
    /** 物件的位置。 */
    placed: () => [...session.state.plan.pieces.values()].map((p) => p.at),
    contents: () => session.exportBlueprint(),
  };
}
/** 从物件正上方按下去，指着的是它的顶面。 */
const top = ({ over }: Island, at: Vec3) => over(vec(at.x, at.y + 1, at.z))!;

describe("拖着连放", () => {
  it("放下一排再松手，光标停在原处时不会说和刚放下的重叠；挪开以后照常预览", async () => {
    const { session, view, run, over, send, click, move } = openMeadow();
    await fc.assert(
      fc.property(cell, cell, fc.option(fc.integer({ min: 6, max: 14 })), (from, to, layer) => {
        while (session.canUndo) session.undo();
        session.choose("blk_brick");
        const y = layer ?? 6;
        fc.pre(view.surfaceAt(from.x, from.z) === 6 && view.surfaceAt(to.x, to.z) === 6);
        if (layer === null) session.setSnap("surface");
        else session.setLayer(layer);
        // 按层放时换层，镜头会跟到那一层：等它停稳再量像素。
        run(1);
        const [a, b] = [from, to].map(({ x, z }) => over(vec(x, y, z))!);
        send("pointermove", a!);
        send("pointerdown", a!, down);
        for (let i = 1; i <= 4; i++) {
          send("pointermove", { x: a!.x + ((b!.x - a!.x) * i) / 4, y: a!.y + ((b!.y - a!.y) * i) / 4 });
        }
        send("pointerup", b!, down);
        run(0.1);
        const { plan, preview } = session.state;
        expect(plan.pieceAt(vec(from.x, y, from.z))).toBeDefined();
        expect(plan.pieceAt(vec(to.x, y, to.z))).toBeDefined();
        expect(preview?.problems ?? []).toEqual([]);
        if (layer !== null) {
          // 不挪开就再点一次，要说明为什么放不下。
          const { revision } = session.state;
          click(b!);
          expect(session.state).toMatchObject({ revision, notice: { tone: "error" } });
        }

        const aside = vec(to.x === 84 ? 85 : to.x - 1, y, to.z === 72 ? 73 : to.z - 1);
        fc.pre(!plan.pieceAt(aside) && view.surfaceAt(aside.x, aside.z) === 6);
        move(over(aside)!);
        run(0.05);
        expect(session.state.preview?.box.min).toEqual(aside);
        // 再指回去，就该说明那里已经有东西了。
        if (layer !== null) {
          move(b!);
          run(0.05);
          expect(session.state.preview?.problems.map((p) => p.code)).toEqual(["overlap"]);
        }
      }),
      { numRuns: 60 },
    );
  });
});

describe("搬动物件", () => {
  it("按住物件拖到哪里就搬到哪里，拖到别的物件上就叠上去，一步撤销", async () => {
    const meadow = openMeadow();
    const { session, run, send, over, reset, placed, contents } = meadow;
    await fc.assert(
      fc.property(cell, path, (from, cells) => {
        const to = cells.at(-1)!;
        fc.pre(to.x !== from.x || to.z !== from.z);
        const others = new Map([from, ...cells.slice(0, -1)].map((c) => [`${c.x},${c.z}`, c]));
        reset([...others.values()]);
        const taken = placed().some((at) => at.x === to.x && at.z === to.z);
        const before = contents();
        session.setTool("select");
        const start = top(meadow, from);
        const end = over(vec(to.x, 6, to.z))!;
        send("pointermove", start);
        send("pointerdown", start, down);
        for (const t of [0.3, 0.7, 1]) {
          send("pointermove", { x: start.x + (end.x - start.x) * t, y: start.y + (end.y - start.y) * t });
        }
        send("pointerup", end, down);
        run(0.05);
        const id = [...session.state.selection];
        expect(id).toHaveLength(1);
        const { at } = session.state.plan.pieces.get(id[0]!)!;
        // 那里已经有一块，就叠在它上面。
        expect(at).toEqual(vec(to.x, taken ? 7 : 6, to.z));
        session.undo();
        expect(contents()).toBe(before);
      }),
      { numRuns: 40 },
    );
  });
});

describe("框选", () => {
  it("按住 Shift 从空地拖出一块，选中的正是里面的物件；再点一件只改动那一件", async () => {
    const meadow = openMeadow();
    const { session, send, over, reset, placed } = meadow;
    const key = ({ x, y, z }: Vec3) => `${x},${y},${z}`;
    const shift = { ...down, shiftKey: true };
    const chosen = () => [...session.state.selection].map((id) => key(session.state.plan.pieces.get(id)!.at)).sort();
    await fc.assert(
      fc.property(fc.uniqueArray(cell, { minLength: 1, maxLength: 12, selector: key }), cell, cell, (bricks, a, b) => {
        fc.pre(!bricks.some((c) => key(c) === key(a)));
        reset(bricks);
        session.setTool("select");
        send("pointermove", over(a)!);
        send("pointerdown", over(a)!, shift);
        send("pointermove", over(b)!);
        send("pointerup", over(b)!, shift);
        const between = (v: number, p: number, q: number) => v >= Math.min(p, q) && v <= Math.max(p, q);
        const inside = bricks.filter((c) => between(c.x, a.x, b.x) && between(c.z, a.z, b.z)).map(key);
        expect(chosen()).toEqual(inside.sort());
        expect(session.state.corner).toBeNull();
        expect(placed()).toHaveLength(bricks.length);

        const one = top(meadow, bricks[0]!);
        send("pointerdown", one, shift);
        send("pointerup", one, shift);
        const [first] = bricks.map(key);
        expect(chosen()).toEqual(
          (inside.includes(first!) ? inside.filter((k) => k !== first) : [...inside, first!]).sort(),
        );
      }),
      { numRuns: 40 },
    );
  });
});

describe("中途放弃", () => {
  it("拖动途中按 Esc，这次拖动不算数，仍在原来的地块；松手也不再放下什么", async () => {
    const meadow = openMeadow();
    const { session, run, send, over, click, reset, placed, contents } = meadow;
    const tools = fc.constantFrom("place", "area", "erase", "select" as const);
    await fc.assert(
      fc.property(tools, cell, path, fc.nat(), fc.boolean(), (tool, from, cells, when, framed) => {
        reset(tool === "place" || tool === "area" ? [] : [from]);
        session.setTool(tool);
        // 选择工具按着 Shift 从空地拖是框选。
        const boxing = tool === "select" && framed;
        fc.pre(cells[0]!.x !== from.x || cells[0]!.z !== from.z);
        const [before, { plot }] = [contents(), session.state];
        const start = boxing ? over(cells[0]!)! : tool === "erase" || tool === "select" ? top(meadow, from) : over(from)!;
        const stops = cells.slice(boxing ? 1 : 0).map((c) => over(c)!);
        const cancelAt = when % stops.length;
        send("pointermove", start);
        send("pointerdown", start, { ...down, shiftKey: boxing });
        stops.forEach((at, i) => {
          send("pointermove", at);
          if (i !== cancelAt) return;
          session.cancel();
          expect(contents()).toBe(before);
        });
        // 先回到起点再去别处松手，哪一步都不该又开始。
        send("pointermove", start);
        send("pointermove", stops[0]!);
        send("pointerup", stops[0]!, down);
        run(0.05);
        expect(contents()).toBe(before);
        expect(session.state.plot).toEqual(plot);
        expect(session.state).toMatchObject({ corner: null, grab: null });

        // 之后照常能放。
        session.choose("blk_brick");
        const count = placed().length;
        click(over(cells[0]!)!);
        expect(placed().length).toBe(count + 1);
      }),
      {
        numRuns: 80,
        examples: (["place", "area", "erase", "select"] as const).map((tool) => [
          tool,
          vec(94, 6, 84),
          [vec(99, 6, 88), vec(97, 6, 88)],
          0,
          false,
        ]),
      },
    );
  });

  it("系统收走指针，或者画面忽然缩小时，没落下的放弃，已经放下的留着并且一次就能撤销", async () => {
    const meadow = openMeadow();
    const { session, view, send, over, reset, placed, contents } = meadow;
    const lost = fc.constantFrom("pointercancel", "lostpointercapture", "缩小");
    await fc.assert(
      fc.property(fc.constantFrom("place", "area", "select" as const), cell, cell, lost, (tool, from, to, how) => {
        fc.pre(from.x !== to.x || from.z !== to.z);
        reset(tool === "select" ? [from] : []);
        session.setTool(tool);
        const before = contents();
        const start = tool === "select" ? top(meadow, from) : over(from)!;
        send("pointermove", start);
        send("pointerdown", start, down);
        send("pointermove", over(to)!);
        const so = contents();
        if (how === "缩小") {
          // 按着的键没松开，画布还会收到移动，坐标已经对不上了。
          view.setScale(0.25);
          send("pointermove", { x: over(to)!.x / 4, y: over(to)!.y / 4 });
        } else send(how, over(to)!, down);
        send("pointerup", over(to)!, down);
        view.setScale(1);
        expect(session.state).toMatchObject({ corner: null, grab: null });
        expect(contents()).toBe(tool === "select" ? before : so);
        if (tool === "place") {
          expect(placed()).toContainEqual(from);
          expect(placed()).toContainEqual(to);
          session.undo();
        }
        expect(contents()).toBe(before);
      }),
      { numRuns: 40 },
    );
  });
});

describe("触屏", () => {
  it("点一下放一个，单指拖动只转视角", async () => {
    const { session, view, run, send, over, reset, placed } = openMeadow();
    let azimuth = 0;
    view.watchAzimuth((a) => (azimuth = a));
    await fc.assert(
      fc.property(cell, fc.integer({ min: 30, max: 300 }), (at, slide) => {
        reset([]);
        const p = over(at)!;
        send("pointerdown", p, touch(7));
        send("pointerup", p, touch(7));
        expect(placed()).toEqual([at]);
        session.undo();

        const before = azimuth;
        send("pointerdown", p, touch(7));
        send("pointermove", { x: p.x + slide, y: p.y }, touch(7));
        send("pointerup", { x: p.x + slide, y: p.y }, touch(7));
        run(1);
        expect(placed()).toEqual([]);
        expect(azimuth).not.toBe(before);
      }),
      { numRuns: 20 },
    );
  });

  it("第二根手指按下就改成控制视角，手上的操作放弃，抬起后也不落下", async () => {
    const meadow = openMeadow();
    const { session, run, send, over, pixels, reset, contents } = meadow;
    await fc.assert(
      fc.property(fc.constantFrom("area", "select" as const), cell, cell, (tool, from, to) => {
        fc.pre(from.x !== to.x || from.z !== to.z);
        reset([from]);
        session.setTool(tool);
        const before = contents();
        const start = tool === "select" ? top(meadow, from) : over(vec(from.x, 7, from.z))!;
        const end = over(to)!;
        send("pointerdown", start, touch(1));
        send("pointermove", end, touch(1));
        const { corner, grab } = session.state;
        expect(corner ?? grab).not.toBeNull();

        const [apart] = pixels([vec(98, 6, 86)]);
        send("pointerdown", { x: end.x + 100, y: end.y }, touch(2));
        expect(session.state).toMatchObject({ corner: null, grab: null });
        for (let i = 1; i <= 5; i++) send("pointermove", { x: end.x + 100 + i * 8, y: end.y + i * 6 }, touch(2));
        run(1);
        expect(pixels([vec(98, 6, 86)])[0]).not.toEqual(apart);
        send("pointerup", end, touch(1));
        send("pointerup", { x: end.x + 140, y: end.y + 30 }, touch(2));
        expect(contents()).toBe(before);
        session.leavePlot();
        session.enterPlot(MEADOW.x, MEADOW.z);
        meadow.view.topView();
        run(1.5);
      }),
      { numRuns: 25 },
    );
  });
});

describe("滚轮", () => {
  it("对着一处放大就进到那里的地块，一直缩小就回到全岛", async () => {
    const { session, view, run, over, wheel } = open();
    const cells = flatCells(session.state.plan);
    await fc.assert(
      fc.property(fc.constantFrom(...cells), fc.integer({ min: 30, max: 240 }), (at, notch) => {
        session.leavePlot();
        view.resetCamera();
        run(1.5);
        const pointer = over(at);
        fc.pre(pointer !== null);
        const scroll = (delta: number, until: () => boolean) => {
          for (let i = 0; i < 120 && !until(); i++) {
            wheel(pointer!, delta);
            run(0.1);
          }
        };
        scroll(-notch, () => session.state.plot !== null);
        const { plot } = session.state;
        expect(plot).not.toBeNull();
        // 先指着的地方被山挡住时，进的是挡在前面的那一处。
        run(1.5);
        scroll(notch, () => session.state.plot === null);
        expect(session.state.plot).toBeNull();
        return inPlot(plot!, at.x, at.z);
      }),
      { numRuns: 25 },
    );
  });
});
