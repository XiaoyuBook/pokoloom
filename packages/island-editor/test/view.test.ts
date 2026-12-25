// @vitest-environment jsdom
import * as fc from "fast-check";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EditorSession, PLOT_SIDE, type Plan, type Vec3, vec } from "../src/core";
import type { Insets } from "../src/render/CameraRig";
import { IslandView } from "../src/render/IslandView";
import { type FakeBrowser, fakeBrowser } from "./fakeBrowser";
import { sampleCatalog } from "./helpers";

// 用真实的画面代码，只有 WebGL 和时钟是假的。

let browser: FakeBrowser;
let opened: IslandView[] = [];
afterEach(() => {
  for (const view of opened) view.dispose();
  opened = [];
  document.body.replaceChildren();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const NONE: Insets = { left: 0, right: 0, top: 0, bottom: 0 };

function open(session = EditorSession.island(sampleCatalog), calm = false) {
  browser = fakeBrowser({ calm });
  const size = { width: 1200, height: 700 };
  const host = document.body.appendChild(document.createElement("div"));
  Object.defineProperty(host, "clientWidth", { get: () => size.width });
  Object.defineProperty(host, "clientHeight", { get: () => size.height });
  const view = new IslandView(host, session);
  opened.push(view);
  browser.run(0.1);
  const canvas = host.querySelector("canvas")!;
  const send = (type: string, x: number, y: number, init: PointerEventInit = {}) =>
    canvas.dispatchEvent(
      new PointerEvent(type, { clientX: x, clientY: y, pointerId: 1, pointerType: "mouse", ...init }),
    );
  return {
    session,
    view,
    canvas,
    size,
    resize(width: number, height: number, insets = NONE) {
      Object.assign(size, { width, height });
      view.setInsets(insets);
      browser.resized();
    },
    move: (x: number, y: number) => send("pointermove", x, y),
    click(x: number, y: number) {
      send("pointermove", x, y);
      send("pointerdown", x, y, { button: 0 });
      send("pointerup", x, y, { button: 0 });
    },
    drag(from: { x: number; y: number }, to: { x: number; y: number }) {
      send("pointermove", from.x, from.y);
      send("pointerdown", from.x, from.y, { button: 0 });
      for (let i = 1; i <= 4; i++) {
        send("pointermove", from.x + ((to.x - from.x) * i) / 4, from.y + ((to.y - from.y) * i) / 4);
      }
      send("pointerup", to.x, to.y, { button: 0 });
    },
    /** 规划里的一个点此刻在画面上的哪个像素。看不到时为 null。 */
    pixel({ x, y, z }: Vec3): { x: number; y: number } | null {
      const mark = document.createElement("i");
      const unpin = view.pin(mark, vec(x, y, z));
      browser.run(0.02);
      unpin();
      const at = /translate\((.+)px, (.+)px\)/.exec(mark.style.transform);
      return mark.style.visibility === "visible" && at ? { x: Number(at[1]), y: Number(at[2]) } : null;
    },
  };
}

/** 陆地上的格，周围一圈同样高，指着它的中心时不会被旁边挡住。 */
function flatCells({ terrain, bounds: { min } }: Plan): Vec3[] {
  const cells: Vec3[] = [];
  for (let z = 4; z < terrain.depth - 4; z++) {
    for (let x = 4; x < terrain.width - 4; x++) {
      const y = terrain.standing(x, z);
      let flat = terrain.height(x, z) === y && y > terrain.sea;
      for (let dz = -3; flat && dz <= 3; dz++)
        for (let dx = -3; flat && dx <= 3; dx++) flat = terrain.standing(x + dx, z + dz) === y;
      if (flat) cells.push(vec(x + min.x, y + min.y, z + min.z));
    }
  }
  return cells;
}

describe("取景", () => {
  it("点岛上哪里就飞到哪里，整块地都在面板以外的空白处，也不会离得太远", async () => {
    const island = open();
    const { session, view } = island;
    const cells = flatCells(session.state.plan);
    expect(cells.length).toBeGreaterThan(500);
    await fc.assert(
      fc.property(
        fc.constantFrom(...cells),
        fc.integer({ min: 480, max: 1920 }),
        fc.integer({ min: 420, max: 1080 }),
        fc.record({
          left: fc.integer({ min: 0, max: 160 }),
          right: fc.integer({ min: 0, max: 120 }),
          top: fc.integer({ min: 0, max: 70 }),
          bottom: fc.integer({ min: 0, max: 130 }),
        }),
        fc.integer({ min: -31, max: 31 }).map((a) => a / 10),
        (cell, width, height, insets, turn) => {
          session.leavePlot();
          island.resize(width, height, insets);
          view.resetCamera();
          browser.run(1.2);
          view.orbit(turn, 0);
          browser.run(1);
          const from = island.pixel(vec(cell.x + 0.5, cell.y, cell.z + 0.5));
          fc.pre(from !== null);
          island.click(from!.x, from!.y);
          const { plot } = session.state;
          expect(plot).not.toBeNull();
          fc.pre(cell.x >= plot!.x && cell.x < plot!.x + PLOT_SIDE);
          browser.run(2.5);
          const y = view.surfaceAt(plot!.x + 16, plot!.z + 16);
          const corners = [0, plot!.width].flatMap((dx) =>
            [0, plot!.depth].map((dz) => island.pixel(vec(plot!.x + dx, y, plot!.z + dz))),
          );
          const [xs, ys] = [corners.map((c) => c?.x ?? NaN), corners.map((c) => c?.y ?? NaN)];
          const free = {
            x0: insets.left,
            x1: width - insets.right,
            y0: insets.top,
            y1: height - insets.bottom,
          };
          expect(Math.min(...xs)).toBeGreaterThanOrEqual(free.x0 - 1);
          expect(Math.max(...xs)).toBeLessThanOrEqual(free.x1 + 1);
          expect(Math.min(...ys)).toBeGreaterThanOrEqual(free.y0 - 1);
          expect(Math.max(...ys)).toBeLessThanOrEqual(free.y1 + 1);
          const across = (Math.max(...xs) - Math.min(...xs)) / (free.x1 - free.x0);
          const down = (Math.max(...ys) - Math.min(...ys)) / (free.y1 - free.y0);
          expect(Math.max(across, down)).toBeGreaterThan(0.6);
        },
      ),
      { numRuns: 60 },
    );
  });
});

describe("指着的位置", () => {
  it("镜头转到哪个角度，指着地面上一格的中心，光标都落在那一格", async () => {
    const island = open();
    const { session, view } = island;
    const cells = flatCells(session.state.plan);
    await fc.assert(
      fc.property(
        fc.constantFrom(...cells),
        fc.integer({ min: -31, max: 31 }).map((a) => a / 10),
        fc.integer({ min: 0, max: 100 }).map((a) => a / 100),
        fc.integer({ min: 40, max: 160 }).map((a) => a / 100),
        (cell, turn, tilt, zoom) => {
          session.leavePlot();
          session.enterPlot(cell.x + 0.5, cell.z + 0.5);
          view.topView();
          browser.run(1.2);
          view.orbit(turn, tilt);
          view.zoom(zoom);
          // 缩得太小就回到俯瞰了，那时没有光标。
          fc.pre(session.state.plot !== null);
          browser.run(1);
          const at = island.pixel(vec(cell.x + 0.5, cell.y, cell.z + 0.5));
          fc.pre(at !== null);
          island.move(at!.x, at!.y);
          browser.run(0.02);
          expect(session.state.cursor).toEqual(cell);
        },
      ),
      { numRuns: 80 },
    );
  });
});

describe("拖着连放", () => {
  it("放下一排再松手，光标停在原处时不会说和刚放下的重叠；挪开以后照常预览", async () => {
    const island = open();
    const { session, view } = island;
    session.enterPlot(98, 86);
    session.choose("blk_brick");
    view.topView();
    browser.run(1.5);
    const cell = fc.record({ x: fc.integer({ min: 84, max: 110 }), z: fc.integer({ min: 72, max: 99 }) });
    await fc.assert(
      fc.property(cell, cell, fc.option(fc.integer({ min: 6, max: 14 })), (from, to, layer) => {
        while (session.canUndo) session.undo();
        const y = layer ?? 6;
        fc.pre(view.surfaceAt(from.x, from.z) === 6 && view.surfaceAt(to.x, to.z) === 6);
        if (layer === null) session.setSnap("surface");
        else session.setLayer(layer);
        const [a, b] = [from, to].map(({ x, z }) => island.pixel(vec(x + 0.5, y, z + 0.5))!);
        island.drag(a!, b!);
        browser.run(0.1);
        const { plan, preview } = session.state;
        expect(plan.pieceAt(vec(from.x, y, from.z))).toBeDefined();
        expect(plan.pieceAt(vec(to.x, y, to.z))).toBeDefined();
        expect(preview?.problems ?? []).toEqual([]);
        if (layer !== null) {
          // 不挪开就再点一次，要说明为什么放不下。
          const { revision } = session.state;
          island.click(b!.x, b!.y);
          expect(session.state).toMatchObject({ revision, notice: { tone: "error" } });
        }

        const aside = vec(to.x === 84 ? 85 : to.x - 1, y, to.z === 72 ? 73 : to.z - 1);
        fc.pre(!plan.pieceAt(aside) && view.surfaceAt(aside.x, aside.z) === 6);
        const c = island.pixel(vec(aside.x + 0.5, y, aside.z + 0.5))!;
        island.move(c.x, c.y);
        browser.run(0.05);
        expect(session.state.preview?.box.min).toEqual(aside);
        // 再指回去，就该说明那里已经有东西了。
        if (layer !== null) {
          island.move(b!.x, b!.y);
          browser.run(0.05);
          expect(session.state.preview?.problems.map((p) => p.code)).toEqual(["overlap"]);
        }
      }),
      { numRuns: 60 },
    );
  });
});

describe("动画", () => {
  it("没有操作时先停在缓慢的环境动画，再完全停下；一动又醒过来", () => {
    const island = open();
    browser.run(5);
    expect(browser.pending()).toBeGreaterThan(0);
    browser.run(60);
    expect(browser.pending()).toBe(0);
    island.move(300, 300);
    expect(browser.pending()).toBeGreaterThan(0);
  });

  it("系统要求减少动态效果时不做环境动画，进出地块直接到位", () => {
    const island = open(undefined, true);
    browser.run(0.5);
    expect(browser.pending()).toBe(0);
    const { session } = island;
    session.enterPlot(80, 80);
    browser.run(0.05);
    const near = island.pixel(vec(80, 6, 80));
    browser.run(1.5);
    expect(island.pixel(vec(80, 6, 80))).toEqual(near);
  });

  it("画面关掉以后，迟到的调用不会让它重新跑起来", async () => {
    const late: Record<string, (island: ReturnType<typeof open>) => () => void> = {
      取消对地名的指向: ({ view }) => view.hint(80, 80),
      取下地名: ({ view }) => view.pin(document.createElement("i"), vec(80, 8, 80)),
      停用素材包: ({ view }) => () => view.setPack(null),
      松开方向键: ({ view }) => () => view.drive("left", false),
      不再显示缩略图: ({ view, session }) => {
        const { catalog } = session.state.plan;
        return view.portraits.acquire([...catalog.placeables.values()][0]!, () => {});
      },
      换一件物件的外观: ({ view }) => () => view.portraits.refresh(),
      面板变了大小: ({ view }) => () => view.setInsets(NONE),
      改动计划: ({ session }) => () => session.enterPlot(40, 60),
      重新绘制: ({ view }) => () => view.invalidate(),
    };
    await fc.assert(
      fc.property(
        fc.shuffledSubarray(Object.keys(late), { minLength: 1 }),
        fc.integer({ min: 0, max: 60 }),
        (names, seconds) => {
          const island = open();
          const calls = names.map((name) => late[name]!(island));
          browser.run(seconds);
          island.view.dispose();
          expect(browser.pending()).toBe(0);
          for (const call of calls) call();
          expect(browser.pending()).toBe(0);
          vi.useRealTimers();
        },
      ),
      { numRuns: 12 },
    );
  });
});
