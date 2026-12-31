// @vitest-environment jsdom
import * as fc from "fast-check";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EditorSession, type Vec3, vec } from "../src/core";
import { ProblemBubble } from "../src/ui/Labels";
import { sampleCatalog } from "./helpers";
import { type Island, NONE, closeAll, drawn, open, slowDown } from "./openIsland";

afterEach(closeAll);

describe("画面与规划", () => {
  it("任意操作之后，画着的正是看得见的那些物件，外框分得清选中、已确认和计划", async () => {
    const [W, H, D] = [12, 5, 10];
    const cell = fc.record({
      x: fc.integer({ min: 0, max: W - 1 }),
      y: fc.integer({ min: 0, max: H - 1 }),
      z: fc.integer({ min: 0, max: D - 1 }),
    });
    const item = fc.constantFrom("blk_brick", "furn_bench_2x1x1", "decor_stone_dup", "set_gazebo_01");
    const op = fc.oneof(
      { weight: 6, arbitrary: fc.record({ do: fc.constant("place" as const), item, at: cell }) },
      { weight: 2, arbitrary: fc.record({ do: fc.constant("erase" as const), at: cell }) },
      { weight: 2, arbitrary: fc.record({ do: fc.constant("select" as const), few: fc.nat({ max: 3 }) }) },
      { weight: 1, arbitrary: fc.record({ do: fc.constant("nudge" as const), by: cell }) },
      { weight: 1, arbitrary: fc.record({ do: fc.constant("layer" as const), layer: fc.nat({ max: H - 1 }) }) },
      { weight: 1, arbitrary: fc.record({ do: fc.constant("site" as const), site: fc.boolean() }) },
      {
        weight: 4,
        arbitrary: fc.record({
          do: fc.constantFrom("undo", "redo", "only", "below", "all", "swap", "pack", "drop"),
        }),
      },
    );
    // 左半边已经现场确认。
    const site = { confirmed: [{ min: vec(0, 0, 0), size: vec(W / 2, H, D) }], empty: [] };
    const session = EditorSession.empty(sampleCatalog, vec(W, H, D));
    const other = session.exportBlueprint();
    const island = open(session);
    const { view, run } = island;
    const key = ({ x, y, z }: Vec3) => `${x},${y},${z}`;

    await fc.assert(
      fc.property(fc.boolean(), fc.array(op, { maxLength: 30 }), (checked, ops) => {
        session.importBlueprint(other);
        session.setSite(checked ? site : null);
        for (const o of ops) {
          const { plan, selection } = session.state;
          switch (o.do) {
            case "place":
              session.choose(o.item);
              session.hover(o.at);
              session.apply();
              break;
            case "erase":
              session.setTool("erase");
              session.hover(o.at);
              session.apply();
              break;
            case "select":
              session.setTool("select");
              session.select([...plan.pieces.keys()].slice(0, o.few));
              break;
            case "nudge":
              if (selection.size > 0) session.nudge(vec(o.by.x % 3, 0, o.by.z % 3));
              break;
            case "layer":
              session.setLayer(o.layer);
              break;
            case "only":
            case "below":
            case "all":
              session.setView(o.do);
              break;
            case "site":
              session.setSite(o.site ? site : null);
              break;
            case "swap":
              session.importBlueprint(session.exportBlueprint());
              break;
            case "pack":
              view.setPack(null);
              break;
            case "drop":
              session.removeSelected();
              break;
            default:
              session[o.do]();
          }
          check();
        }
        run(0.05);
        check();
      }),
      { numRuns: 60 },
    );

    function check() {
      const { plan, selection, site, preview } = session.state;
      const visible = [...plan.pieces.values()].filter((p) => session.visible(p));
      const { pieces, frames, refused } = drawn(island);
      expect(pieces.map(key).sort()).toEqual(
        visible
          .map((p) => plan.boxOf(p))
          .map(({ min, size }) => key(vec(min.x + size.x / 2, min.y, min.z + size.z / 2)))
          .sort(),
      );
      const framed = visible.flatMap((p) => {
        const box = plan.boxOf(p);
        const style = selection.has(p.id) ? 2 : !site ? null : site.confirmed(box) ? 1 : 0;
        return style === null ? [] : [`${key(box.min)} ${key(box.size)} ${style}`];
      });
      expect(frames.map(({ box, style }) => `${key(box.min)} ${key(box.size)} ${style}`).sort()).toEqual(
        framed.sort(),
      );
      const warned = preview !== null && (preview.kind === "erase" || preview.problems.length > 0);
      expect(refused.length > 0).toBe(warned);
    }
  });
});

describe("钉在画面上的按钮", () => {
  it("地名和印在画面上的说明重叠时不显示，说明移开就回来；焦点在上面的一直显示", () => {
    const { view, run, pixel } = open();
    const at = vec(80, 8, 80);
    const { x, y } = pixel(at);
    const name = () => {
      const mark = document.body.appendChild(document.createElement("button"));
      Object.defineProperties(mark, { offsetWidth: { value: 60 }, offsetHeight: { value: 20 } });
      view.pin(mark, at);
      return mark;
    };
    const plain = name();
    let free = () => {};
    const seen = (left: number, top: number) => {
      free();
      free = view.keepClear({ left, top, width: 200, height: 40 });
      run(0.05);
      return plain.style.visibility === "visible";
    };
    // 地名以底边中点定位，占 (x ± 30, y - 20 … y)。
    const around: [string, number, number, boolean][] = [
      ["正压着", x - 100, y - 30, false],
      ["压着左边一截", x - 220, y - 30, false],
      ["压着下边一截", x - 100, y - 10, false],
      ["在左边", x - 231, y - 30, true],
      ["在上边", x - 100, y - 61, true],
      ["在下边", x - 100, y + 1, true],
    ];
    expect(around.map(([where, left, top]) => [where, seen(left, top)])).toEqual(around.map(([where, , , shown]) => [where, shown]));
    expect(seen(x - 100, y - 30)).toBe(false);
    plain.focus();
    expect(seen(x - 100, y - 30)).toBe(true);
    plain.blur();
    expect(seen(x - 100, y - 30)).toBe(false);
    free();
    run(0.05);
    expect(plain.style.visibility).toBe("visible");
  });

  it("放不下的原因总是整句读得到：旁边有别的东西，或者到了画面边上，就挪到最近的空处", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const { session, view, run, size } = open();
    session.enterPlot(98, 86);
    run(1.5);
    const root = createRoot(document.body.appendChild(document.createElement("div")));
    act(() => root.render(createElement(ProblemBubble, { session, view })));
    // 地面以下放不了。
    session.choose("blk_brick");
    act(() => session.hover(vec(98, 0, 86)));
    const why = document.querySelector<HTMLElement>(".pl-pin:has(.pl-problem)")!;
    Object.defineProperties(why, { offsetWidth: { value: 260 }, offsetHeight: { value: 47 } });
    /** 整句话占着哪里，以底边中点定位。 */
    const at = () => {
      run(0.05);
      expect(why.style.visibility).toBe("visible");
      const [x, y] = why.style.transform.match(/-?[\d.]+/g)!.map(Number) as [number, number];
      return { x, y };
    };
    const { x, y } = at();
    // 左边、右边、上面各来一块，压住它一点。
    const around: [string, number, number, { x: number; y: number }][] = [
      ["左边", x - 330, y - 100, { x: x + 11, y }],
      ["右边", x + 119, y - 100, { x: x - 11, y }],
      ["上面", x - 100, y - 236, { x, y: y + 11 }],
    ];
    const moved = around.map(([where, left, top]) => {
      const free = view.keepClear({ left, top, width: 211, height: 200 });
      const now = at();
      free();
      return [where, Math.round(now.x - x), Math.round(now.y - y)];
    });
    expect(moved).toEqual(around.map(([where, , , to]) => [where, to.x - x, to.y - y]));
    expect(at()).toEqual({ x, y });

    // 凑近了看，这个物件的上面和左边都在画面外。
    for (const [dx, dz] of [
      [0, -16],
      [-16, 0],
      [16, 0],
      [0, 15],
    ] as const) {
      act(() => session.hover(vec(98 + dx, 0, 86 + dz)));
      view.zoom(0.2);
      run(1.5);
      const now = at();
      expect(now.x).toBeGreaterThanOrEqual(130);
      expect(now.x).toBeLessThanOrEqual(size.width - 130);
      expect(now.y).toBeGreaterThanOrEqual(47);
      expect(now.y).toBeLessThanOrEqual(size.height);
    }
    act(() => root.unmount());
  });

  it("箭头落在画面上别的东西底下时不显示，免得看得见却点不到；几处都要避开，移开一处不影响另一处", () => {
    const { session, view, run } = open();
    session.enterPlot(98, 86);
    run(1.5);
    const arrow = document.body.appendChild(document.createElement("div"));
    view.pin(arrow, vec(114, 7, 86), vec(117, 7, 86));
    const shown = () => {
      run(0.05);
      return arrow.style.visibility === "visible";
    };
    expect(shown()).toBe(true);
    const [x, y] = arrow.style.transform.match(/-?[\d.]+/g)!.map(Number) as [number, number];
    // 箭头是半径 19 的圆，以中心定位。
    const around: [string, number, number, boolean][] = [
      ["正压着", x - 100, y - 20, false],
      ["压着左边一点", x - 215, y - 20, false],
      ["压着上边一点", x - 100, y - 55, false],
      ["在左边", x - 220, y - 20, true],
      ["在上边", x - 100, y - 60, true],
      ["在下边", x - 100, y + 20, true],
    ];
    const seen = around.map(([where, left, top]) => {
      const free = view.keepClear({ left, top, width: 200, height: 40 });
      const result = [where, shown()];
      free();
      return result;
    });
    expect(seen).toEqual(around.map(([where, , , visible]) => [where, visible]));
    expect(shown()).toBe(true);

    const [here, there] = [x - 100, 0].map((left) => view.keepClear({ left, top: y - 20, width: 200, height: 40 }));
    there!();
    expect(shown()).toBe(false);
    here!();
    expect(shown()).toBe(true);
  });

  it("箭头平时在正中，那里被挡住就沿着边挪开，指的方向不变；处处都被挡住才不显示", () => {
    const { session, view, run } = open();
    session.enterPlot(98, 86);
    run(1.5);
    const arrow = document.body.appendChild(document.createElement("div"));
    const spots = [0, 4, -4].map((along) => vec(114, 7, 86 + along));
    view.pin(arrow, spots, vec(117, 7, 86));
    const at = () => {
      run(0.05);
      return arrow.style.transform.match(/-?[\d.]+/g)!.map(Number) as [number, number];
    };
    const turn = () => parseFloat(arrow.style.getPropertyValue("--pl-turn"));
    // 每次把它现在待着的地方占掉。
    const seen = spots.map((spot) => {
      const mark = document.createElement("i");
      const unpin = view.pin(mark, spot, vec(spot.x + 3, spot.y, spot.z));
      const [x, y] = at();
      const [mine, there] = [[x, y, turn()], [...mark.style.transform.match(/-?[\d.]+/g)!.map(Number), parseFloat(mark.style.getPropertyValue("--pl-turn"))]];
      unpin();
      expect(arrow.style.visibility).toBe("visible");
      return { mine, there, free: view.keepClear({ left: x - 5, top: y - 5, width: 10, height: 10 }) };
    });
    for (const { mine, there } of seen) expect(mine).toEqual(there);
    expect(new Set(seen.map(({ mine }) => mine.join())).size).toBe(3);
    at();
    expect(arrow.style.visibility).toBe("hidden");
    // 正中空出来就回到正中。
    seen[0]!.free();
    expect(at()).toEqual(seen[0]!.mine.slice(0, 2));
    expect(arrow.style.visibility).toBe("visible");
  });

  it("转到画面外就看不见，但焦点还在上面，转回来接着能用", () => {
    const { session, view, run } = open();
    session.enterPlot(98, 86);
    run(1.5);
    const pin = (focus: boolean) => {
      const mark = document.body.appendChild(document.createElement("div"));
      const button = mark.appendChild(document.createElement("button"));
      if (focus) button.focus();
      view.pin(mark, vec(114, 7, 86), vec(117, 7, 86));
      return mark;
    };
    const [held, other] = [pin(true), pin(false)];
    run(0.05);
    for (const { style } of [held, other]) {
      expect(style.visibility).toBe("visible");
      expect(style.opacity).toBe("");
    }
    session.leavePlot();
    session.enterPlot(24, 30);
    run(1.5);
    expect(held.style).toMatchObject({ visibility: "visible", opacity: "0" });
    expect(other.style).toMatchObject({ visibility: "hidden", opacity: "0" });
    session.leavePlot();
    session.enterPlot(98, 86);
    run(1.5);
    for (const { style } of [held, other]) {
      expect(style.visibility).toBe("visible");
      expect(style.opacity).toBe("");
    }
  });
});

describe("动画", () => {
  it("没有操作时先停在缓慢的环境动画，再完全停下；一动又醒过来", () => {
    const { move, run, pending } = open();
    run(5);
    expect(pending()).toBeGreaterThan(0);
    run(60);
    expect(pending()).toBe(0);
    move({ x: 300, y: 300 });
    expect(pending()).toBeGreaterThan(0);
  });

  it("画得再慢，进地块、转视角也很快到位，不会一直拖着", async () => {
    await fc.assert(
      fc.property(fc.integer({ min: 5, max: 900 }), fc.integer({ min: -30, max: 30 }), (ms, turn) => {
        // 没有显卡加速时不做环境动画，到位以后就完全停下。
        const { session, view, run, pending } = open(undefined, { renderer: "llvmpipe" });
        run(3);
        expect(pending()).toBe(0);
        slowDown(() => ms);
        const frames = (n: number) => (n * ms) / 1000;
        session.enterPlot(98, 86);
        run(1.5 + frames(10));
        expect(pending()).toBe(0);
        view.orbit(turn / 10, 0);
        run(1 + frames(8));
        expect(pending()).toBe(0);
        closeAll();
      }),
      { numRuns: 20, examples: [[16, 10], [260, 10], [900, 10], [5, 0]] },
    );
  });

  it("停了再久，再动起来也是平滑起步，不会一下跳过去", () => {
    const { view, run } = open(undefined, { renderer: "llvmpipe" });
    let azimuth = 0;
    view.watchAzimuth((a) => (azimuth = a));
    for (const rest of [2, 10, 100, 1000]) {
      run(rest);
      const before = azimuth;
      view.orbit(1, 0);
      run(0.02);
      expect(azimuth - before).toBeGreaterThan(0);
      expect(azimuth - before).toBeLessThan(0.5);
    }
  });

  it("系统要求减少动态效果时不做环境动画，进出地块直接到位", () => {
    const { session, pixel, run, pending } = open(undefined, { calm: true });
    run(0.5);
    expect(pending()).toBe(0);
    session.enterPlot(80, 80);
    run(0.05);
    const near = pixel(vec(80, 6, 80));
    run(1.5);
    expect(pixel(vec(80, 6, 80))).toEqual(near);
  });

  it("页面看不见时停下来，按着的方向键也不再推着镜头走；回来后接着动", () => {
    const { view, run, pending } = open();
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    view.drive("turnLeft", true);
    document.dispatchEvent(new Event("visibilitychange"));
    run(3);
    expect(pending()).toBe(0);
    hidden.mockReturnValue(false);
    document.dispatchEvent(new Event("visibilitychange"));
    expect(pending()).toBeGreaterThan(0);
    let turned = 0;
    view.watchAzimuth(() => turned++);
    run(1);
    expect(turned).toBe(1);

    view.drive("turnLeft", true);
    run(0.2);
    expect(turned).toBeGreaterThan(5);
    window.dispatchEvent(new Event("blur"));
    run(1);
    const stopped = turned;
    run(1);
    expect(turned).toBe(stopped);
  });
});

describe("关掉画面", () => {
  it("显存全部交还，画布和会话都不再有牵连", () => {
    const island = open();
    const { session, view, canvas, run, held, over, click } = island;
    session.enterPlot(98, 86);
    run(1.5);
    const { placeables } = session.state.plan.catalog;
    for (const [i, p] of [...placeables.values()].entries()) {
      session.choose(p.id);
      click(over(vec(86 + i * 3, 6, 86))!);
      view.portraits.acquire(p, () => {});
    }
    session.setView("only");
    run(1);
    expect(held().length).toBeGreaterThan(50);

    const { pieces } = session.state.plan;
    const count = pieces.size;
    expect(count).toBeGreaterThan(5);
    const spot = over(vec(98, 6, 80))!;
    view.dispose();
    // 剩下的是渲染器自己的占位贴图和阴影用的着色器，随画布一起释放。
    expect(held().filter((kind) => !/Framebuffer|Program/.test(kind))).toEqual(Array(4).fill("Texture"));
    expect(canvas.isConnected).toBe(false);
    session.setTool("place");
    click(spot);
    expect(pieces.size).toBe(count);
    session.hover(vec(98, 6, 80));
    expect(session.apply()).toBe(true);
    expect(drawn(island).pieces).toEqual([]);
  });

  it("反复换规划、换素材包、看不同的层，占的显存不会越来越多", () => {
    const { session, view, run, held } = open();
    const plans = [session.state.plan, EditorSession.empty(sampleCatalog, vec(24, 8, 24)).state.plan];
    const round = () => {
      for (const plan of plans) {
        session.replace(plan);
        session.enterPlot(12, 12);
        for (const id of ["blk_brick", "furn_bench_2x1x1", "set_gazebo_01"]) {
          session.choose(id);
          session.hover(vec(8, view.surfaceAt(8, 8), 8));
          run(0.1);
        }
        for (const layer of [6, 7]) {
          session.setLayer(layer);
          session.setView("below");
          run(0.1);
        }
        view.setPack(null);
        run(0.1);
      }
      return held().length;
    };
    round();
    const settled = round();
    for (let i = 0; i < 4; i++) expect(round()).toBe(settled);
  });

  it("反复悬停与移开预览不会重复删除并重建共享缓冲", () => {
    const { session, run, held } = open();
    session.enterPlot(98, 86);
    run(1.5);
    session.choose("blk_brick");
    session.hover(vec(98, 6, 86));
    run(0.1);
    const baseline = held().length;
    for (let i = 0; i < 5; i++) {
      session.hover(null);
      run(0.05);
      expect(held().length).toBe(baseline);
      session.hover(vec(98, 6, 86));
      run(0.05);
      expect(held().length).toBe(baseline);
    }
  });

  it("迟到的调用不会让它重新跑起来", async () => {
    const late: Record<string, (island: Island) => () => void> = {
      取消对地名的指向: ({ view }) => view.hint(80, 80),
      取下地名: ({ view }) => view.pin(document.createElement("i"), vec(80, 8, 80)),
      说明移开: ({ view }) => view.keepClear({ left: 0, top: 0, width: 9, height: 9 }),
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
          island.run(seconds);
          island.view.dispose();
          expect(island.pending()).toBe(0);
          for (const call of calls) call();
          expect(island.pending()).toBe(0);
          vi.useRealTimers();
        },
      ),
      { numRuns: 12 },
    );
  });
});
