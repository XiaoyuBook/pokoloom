// @vitest-environment jsdom
import * as fc from "fast-check";
import { afterEach, describe, expect, it } from "vitest";
import { PLOT_SIDE, type Plan, type Plot, type Vec3, same, vec } from "../src/core";
import { type Island, NONE, closeAll, flatCells, open } from "./openIsland";

afterEach(closeAll);

/** 规划坐标里这一列的地面或水面高度。 */
const groundOf = ({ terrain, bounds: { min } }: Plan) => (x: number, z: number) =>
  terrain.standing(x - min.x, z - min.z) + min.y;

/** 地块地面上最靠外的点：各格的中心，加上四个角。 */
function rimOf(plan: Plan, plot: Plot): Vec3[] {
  const y = groundOf(plan);
  const points: Vec3[] = [];
  const [x1, z1] = [plot.x + plot.width - 1, plot.z + plot.depth - 1];
  for (let z = plot.z; z <= z1; z++) {
    for (let x = plot.x; x <= x1; x++) {
      const h = y(x, z);
      // 正好在左右或前后两格的正中间，从哪边看都不会是最靠外的，不必量。
      if (x > plot.x && x < x1 && y(x - 1, z) + y(x + 1, z) === 2 * h) continue;
      if (z > plot.z && z < z1 && y(x, z - 1) + y(x, z + 1) === 2 * h) continue;
      points.push(vec(x + 0.5, h, z + 0.5));
    }
  }
  for (const [x, cx] of [[plot.x, plot.x], [x1, x1 + 1]] as const) {
    for (const [z, cz] of [[plot.z, plot.z], [z1, z1 + 1]] as const) points.push(vec(cx, y(x, z), cz));
  }
  return points;
}
/** 整块地都在面板以外的空白处，并且占满了大半。 */
function expectFramed(island: Island, insets = NONE) {
  const { session, size } = island;
  const pixels = island.pixels(rimOf(session.state.plan, session.state.plot!));
  const [xs, ys] = [pixels.map((p) => p?.x ?? NaN), pixels.map((p) => p?.y ?? NaN)];
  const [left, right] = [Math.min(...xs), Math.max(...xs)];
  const [top, bottom] = [Math.min(...ys), Math.max(...ys)];
  expect(left).toBeGreaterThanOrEqual(insets.left - 1);
  expect(right).toBeLessThanOrEqual(size.width - insets.right + 1);
  expect(top).toBeGreaterThanOrEqual(insets.top - 1);
  expect(bottom).toBeLessThanOrEqual(size.height - insets.bottom + 1);
  const across = (right - left) / (size.width - insets.left - insets.right);
  const down = (bottom - top) / (size.height - insets.top - insets.bottom);
  expect(Math.max(across, down)).toBeGreaterThan(0.6);
}
/** 地块中央在画面上的位置，高度取地面的平均值。 */
function middleOf(island: Island) {
  const { plan, plot } = island.session.state;
  const y = groundOf(plan);
  let total = 0;
  for (let i = 0; i < PLOT_SIDE ** 2; i++) total += y(plot!.x + (i % PLOT_SIDE), plot!.z + Math.floor(i / PLOT_SIDE));
  const half = PLOT_SIDE / 2;
  return island.pixel(vec(plot!.x + half, total / PLOT_SIDE ** 2, plot!.z + half))!;
}
/** 在地块里均匀取 36 格，其中的陆地有几成指得到，没被山挡住。陆地太少的地块不看。 */
function clearShare(island: Island): number {
  const { session, run } = island;
  const { plan, plot } = session.state;
  const { min } = plan.bounds;
  const y = groundOf(plan);
  const along = (i: number) => Math.floor(((i + 0.5) * PLOT_SIDE) / 6);
  const land = Array.from({ length: 36 }, (_, i) => {
    const [x, z] = [plot!.x + along(i % 6), plot!.z + along(Math.floor(i / 6))];
    return vec(x, y(x, z), z);
  }).filter(({ x, z }) => plan.terrain.height(x - min.x, z - min.z) > plan.terrain.waterAt(x - min.x, z - min.z));
  fc.pre(land.length >= 12);
  const pixels = island.pixels(land.map((c) => vec(c.x + 0.5, c.y, c.z + 0.5)));
  const clear = land.filter((cell, i) => {
    if (!pixels[i]) return false;
    island.move(pixels[i]);
    run(0.02);
    const { cursor } = session.state;
    return cursor !== null && same(cursor, cell);
  });
  return clear.length / land.length;
}

const turns = fc.integer({ min: -31, max: 31 }).map((a) => a / 10);
const spot = fc.record({ x: fc.integer({ min: 0, max: 159 }), z: fc.integer({ min: 0, max: 159 }) });
const hop = fc.constantFrom([16, 0], [-16, 0], [0, 16], [0, -16]);

describe("取景", () => {
  it("点岛上哪里就飞到哪里，整块地都在面板以外的空白处，也不会离得太远", async () => {
    const island = open();
    const { session, view, run } = island;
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
        turns,
        (cell, width, height, insets, turn) => {
          session.leavePlot();
          island.resize(width, height, insets);
          view.resetCamera();
          run(1.1);
          view.orbit(turn, 0);
          run(0.8);
          const from = island.over(cell);
          fc.pre(from !== null);
          island.click(from!);
          const { plot } = session.state;
          expect(plot).not.toBeNull();
          fc.pre(cell.x >= plot!.x && cell.x < plot!.x + PLOT_SIDE);
          run(1.1);
          expectFramed(island, insets);
        },
      ),
      // 这块地从海边一直到山顶，高低差 23 格。
      { numRuns: 60, examples: [[vec(66, 22, 30), 480, 420, NONE, 0]] },
    );
  });

  it("在小地图上跳到别处，或用箭头挪过去，新的地块也整块看得到", async () => {
    const island = open();
    const { session, run } = island;
    await fc.assert(
      fc.property(spot, fc.array(fc.oneof(spot, hop), { minLength: 1, maxLength: 4 }), (from, moves) => {
        session.leavePlot();
        session.enterPlot(from.x, from.z);
        run(0.3);
        for (const to of moves) {
          if ("x" in to) session.enterPlot(to.x, to.z);
          else session.shiftPlot(to[0], to[1]);
        }
        run(1.1);
        expectFramed(island);
      }),
      { numRuns: 40, examples: [[{ x: 98, z: 86 }, [{ x: 48, z: 32 }]]] },
    );
  });

  it("手动调过镜头再用箭头挪，角度和地块在画面上的位置都不变；跳到远处则重新取景", async () => {
    const island = open();
    const { session, view, run } = island;
    let azimuth = NaN;
    view.watchAzimuth((a) => (azimuth = a));
    const hops = fc.array(hop, { minLength: 1, maxLength: 3 });
    await fc.assert(
      fc.property(spot, turns, fc.integer({ min: 80, max: 130 }), hops, spot, (from, turn, zoom, moves, far) => {
        session.leavePlot();
        session.enterPlot(from.x, from.z);
        run(1.1);
        view.orbit(turn, 0);
        view.zoom(zoom / 100);
        run(0.8);
        const [facing, before] = [azimuth, middleOf(island)];
        for (const [dx, dz] of moves) session.shiftPlot(dx, dz);
        run(1.1);
        const after = middleOf(island);
        expect(Math.abs(azimuth - facing)).toBeLessThan(1e-3);
        expect(Math.hypot(after.x - before.x, after.y - before.y)).toBeLessThan(2);

        const { plot } = session.state;
        session.enterPlot(far.x, far.z);
        const next = session.state.plot!;
        fc.pre(Math.max(Math.abs(next.x - plot!.x), Math.abs(next.z - plot!.z)) >= PLOT_SIDE);
        run(1.1);
        expectFramed(island);
      }),
      // 从草地一路往北挪上山，地面升高了 16 格。
      {
        numRuns: 40,
        examples: [[{ x: 56, z: 88 }, 0, 100, [[0, -16], [0, -16], [0, -16]], { x: 140, z: 140 }]],
      },
    );
  });

  it("不管从哪边进哪块地，要缩小一倍多才回到全岛", async () => {
    const { session, view, run } = open();
    await fc.assert(
      fc.property(spot, turns, fc.boolean(), fc.integer({ min: 101, max: 200 }), (at, turn, above, out) => {
        session.leavePlot();
        view.resetCamera();
        view.orbit(turn, 0);
        session.enterPlot(at.x, at.z);
        if (above) view.topView();
        run(1.1);
        view.zoom(out / 100);
        expect(session.state.plot).not.toBeNull();
        view.zoom(220 / out);
        expect(session.state.plot).toBeNull();
      }),
      // 北边的海滩，背后是山。转过来看的话，刚好看全的距离差出七成。
      { numRuns: 60, examples: [[{ x: 39, z: 0 }, 0, false, 130], [{ x: 68, z: 0 }, 0, false, 130]] },
    );
  });

  it("山挡在前面就换个方位进去；从别的地块跳过来时，看得清就不转", async () => {
    const island = open();
    const { session, view, run } = island;
    let azimuth = NaN;
    view.watchAzimuth((a) => (azimuth = a));
    await fc.assert(
      fc.property(spot, turns, fc.boolean(), ({ x, z }, turn, jumped) => {
        const far = { x: x < 80 ? 140 : 20, z: z < 80 ? 140 : 20 };
        session.leavePlot();
        view.resetCamera();
        if (jumped) session.enterPlot(far.x, far.z);
        run(1.1);
        view.orbit(turn, 0);
        run(0.8);
        session.enterPlot(x, z);
        run(1.1);
        const after = clearShare(island);
        expect(after).toBeGreaterThan(jumped ? 0.25 : 0.45);

        // 从别的地块跳过来时，若某方位在本块地真实取景下已看清八成以上，保持该方位跳回来不应再转。
        // 不在换方位后直接 orbit(-turned)：CameraRig.fit 会随方位改变环绕中心与距离，回转看到的是另一套姿态。
        if (jumped) return;
        const reset = turn < 0;
        if (reset) {
          view.resetCamera();
          run(1.1);
        }
        const stay = azimuth;
        const seen = reset ? clearShare(island) : after;
        if (seen < 0.8) return;
        session.enterPlot(far.x, far.z);
        run(1.1);
        view.orbit(stay - azimuth, 0);
        run(0.8);
        session.enterPlot(x, z);
        run(1.1);
        expect(Math.abs(Math.atan2(Math.sin(azimuth - stay), Math.cos(azimuth - stay)))).toBeLessThan(0.01);
      }),
      {
        numRuns: 40,
        examples: [
          // 不换方位的话，山后面的地只看得到两成。
          [{ x: 76, z: 16 }, -1.9, false],
          // 北边的海滩。海面全看得见，陆地却几乎都在山后面。
          [{ x: 64, z: 16 }, -0.8, true],
          // 东海角北侧陆地较少且紧贴山坡：从南边跳过来会被崖壁挡住约一半陆地，需要换到海侧方位。
          [{ x: 141, z: 42 }, -0.6, true],
          [{ x: 144, z: 41 }, -0.2, true],
          [{ x: 141, z: 42 }, -0.8, true],
          // 东海角崖壁前被挡住约四成陆地：换方位后应明显更清楚，且不因回转姿态偏移误报。
          [{ x: 140, z: 50 }, -1.5, true],
          [{ x: 144, z: 42 }, 0, true],
          // 默认方位已看清且存在更优方位：从别的地块保持该方位跳过来时不该为了更优而转走。
          [{ x: 122, z: 22 }, -1, false],
        ],
      },
    );
  });
});

/** 镜头放得再低，也不会被旁边更高的地方挡住的格。 */
function openCells(plan: Plan): Vec3[] {
  const y = groundOf(plan);
  const around = Array.from({ length: 41 * 41 }, (_, i) => [(i % 41) - 20, Math.floor(i / 41) - 20] as const);
  return flatCells(plan).filter((c) =>
    around.every(([dx, dz]) => y(c.x + dx, c.z + dz) - c.y <= Math.hypot(dx, dz) * 0.2),
  );
}

describe("指着的位置", () => {
  it("镜头转到哪个角度，指着地面上一格的中心，光标都落在那一格", async () => {
    const island = open();
    const { session, view, run } = island;
    const cells = openCells(session.state.plan);
    expect(cells.length).toBeGreaterThan(500);
    await fc.assert(
      fc.property(
        fc.constantFrom(...cells),
        turns,
        fc.integer({ min: 0, max: 100 }).map((a) => a / 100),
        fc.integer({ min: 40, max: 160 }).map((a) => a / 100),
        (cell, turn, tilt, zoom) => {
          session.leavePlot();
          session.enterPlot(cell.x + 0.5, cell.z + 0.5);
          view.topView();
          run(1.1);
          view.orbit(turn, tilt);
          view.zoom(zoom);
          // 缩得太小就回到俯瞰了，那时没有光标。
          fc.pre(session.state.plot !== null);
          run(0.8);
          const at = island.over(cell);
          fc.pre(at !== null);
          island.move(at!);
          run(0.02);
          expect(session.state.cursor).toEqual(cell);
        },
      ),
      { numRuns: 80 },
    );
  });
});
