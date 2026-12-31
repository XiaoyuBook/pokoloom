// @vitest-environment jsdom
import * as fc from "fast-check";
import { afterEach, describe, expect, it } from "vitest";
import { PLOT_SIDE, type Plan, type Plot, type Vec3, same, vec } from "../src/core";
import { Vector3 } from "three";
import { CameraRig } from "../src/render/CameraRig";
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

  // 反例：以前镜头最多平移出地块 10 格，想去旁边只能点箭头或退回全岛。
  it("建造时按住平移一直走，镜头不被圈住，“这附近”跟着走，不会重新取景", () => {
    const island = open();
    const { session, view, run } = island;
    let azimuth = NaN;
    view.watchAzimuth((a) => (azimuth = a));
    session.enterPlot(60, 90);
    run(1.1);
    const [from, facing] = [session.state.plot!, azimuth];
    view.drive("right", true);
    run(2.5);
    view.drive("right", false);
    run(0.6);
    const now = session.state.plot!;
    expect(now).not.toBeNull();
    expect(Math.hypot(now.x - from.x, now.z - from.z)).toBeGreaterThan(PLOT_SIDE);
    expect(Math.abs(azimuth - facing)).toBeLessThan(1e-6);
    // 镜头看着的地方就在“这附近”里。
    const middle = island.pixel(vec(now.x + PLOT_SIDE / 2, session.state.layer, now.z + PLOT_SIDE / 2))!;
    expect(middle).not.toBeNull();
    expect(Math.abs(middle.x - island.size.width / 2)).toBeLessThan(island.size.width / 2);
  });

  it("飞的时候站在原地转头、朝哪看往哪飞、不钻地；落回环绕时镜头的位置和朝向都不变", () => {
    const rig = new CameraRig();
    rig.groundAt = () => 40;
    rig.reach = { min: new Vector3(0, 0, 0), max: new Vector3(200, 120, 200), near: 4, far: 300 };
    rig.jump({ target: new Vector3(100, 50, 100), radius: 60, polar: Math.PI / 4, azimuth: 0.3 });
    const eye = rig.eye;
    rig.turnHead(0.4, 0.2);
    expect(rig.eye.distanceTo(eye)).toBeLessThan(1e-9);
    expect(rig.pose.azimuth).toBeCloseTo(0.7);
    // 沿视线往前 10 格。
    const sight = rig.sight;
    rig.flyBy(10, 0, 0);
    expect(rig.eye.distanceTo(eye.clone().addScaledVector(sight, 10))).toBeLessThan(1e-9);
    // 横移不改高度，升降不改水平位置。
    const here = rig.eye;
    rig.flyBy(0, 5, 0);
    expect(rig.eye.y).toBeCloseTo(here.y);
    expect(rig.eye.distanceTo(here)).toBeCloseTo(5);
    rig.flyBy(0, -5, 3);
    expect(rig.eye.distanceTo(new Vector3(here.x, here.y + 3, here.z))).toBeLessThan(1e-9);
    // 一直往下飞也钻不进地里，离地至少 2 格。
    for (let i = 0; i < 30; i++) rig.flyBy(10, 0, 0);
    expect(rig.eye.y).toBeCloseTo(42);
    // 镜头真正画出来的位置就是这里，没有缓动的尾巴。
    expect(rig.camera.position.distanceTo(rig.eye)).toBeLessThan(1e-9);

    for (const hit of [17, null, 1000, 1]) {
      const [at, facing] = [rig.eye, rig.sight];
      rig.land(hit);
      expect(rig.eye.distanceTo(at)).toBeLessThan(1e-9);
      expect(rig.sight.distanceTo(facing)).toBeLessThan(1e-9);
      if (hit === 17) expect(rig.pose.radius).toBeCloseTo(17);
      const { target, radius } = rig.pose;
      expect(radius).toBeGreaterThanOrEqual(4);
      expect(radius).toBeLessThanOrEqual(300);
      // 没指到东西时，新的中心不出范围，之后转动、平移不会被拽一下。
      // （贴着范围的边往外看时，最近也要隔开 near 那么远，会探出去一点。）
      if (hit === null) expect(target.clone().clamp(rig.reach.min, rig.reach.max).distanceTo(target)).toBeLessThan(4);
      rig.turnHead(0.3, -0.1);
      rig.flyBy(-6, 2, 1);
    }
  });

  const hold = (island: Island, way: Parameters<Island["view"]["drive"]>[0], seconds: number) => {
    island.view.drive(way, true);
    island.run(seconds);
    island.view.drive(way, false);
    island.run(0.6);
  };
  const MIDDLE = { x: 600, y: 350 };

  // 反例：上一版裸按 W 沿视线往下钻，降到地面就卡住。
  it("平常按 W A S D 只在水平面上走；定过高度以后怎么走高度都不变，复位才回到地面", () => {
    const island = open();
    const { session, view, run, send } = island;
    session.enterPlot(60, 90);
    run(1.1);
    const ground = view.camera.target.y;
    hold(island, "forward", 0.2);
    hold(island, "left", 0.2);
    expect(view.camera.target.y).toBeCloseTo(ground, 6);

    // Shift+中键往上拖：中心升高，水平位置不动；不加 Shift 是平移，不改高度。
    const before = view.camera.target;
    send("pointerdown", MIDDLE, { button: 1, shiftKey: true });
    send("pointermove", { x: 600, y: 250 }, { buttons: 4, shiftKey: true });
    send("pointerup", { x: 600, y: 250 }, { button: 1 });
    run(0.6);
    const lifted = view.camera.target;
    expect(lifted.y).toBeGreaterThan(before.y + 3);
    expect([lifted.x, lifted.z]).toEqual([before.x, before.z]);
    // Shift+滚轮也是升降：往上滚升高，往下滚降低，远近和水平位置不变；有的浏览器把它报成横向滚动。
    const { radius } = view.camera;
    island.wheel(MIDDLE, -100, { shiftKey: true });
    run(0.6);
    expect(view.camera.target.y).toBeGreaterThan(lifted.y + 1);
    expect([view.camera.target.x, view.camera.target.z, view.camera.radius]).toEqual([lifted.x, lifted.z, radius]);
    island.wheel(MIDDLE, 0, { shiftKey: true, deltaX: 100 });
    run(0.6);
    expect(view.camera.target.y).toBeCloseTo(lifted.y, 6);
    expect(view.camera.radius).toBe(radius);
    send("pointerdown", MIDDLE, { button: 1 });
    send("pointermove", { x: 640, y: 300 }, { buttons: 4 });
    send("pointerup", { x: 640, y: 300 }, { button: 1 });
    run(0.6);
    expect(view.camera.target.y).toBeCloseTo(lifted.y, 6);
    expect(view.camera.target.x).not.toBeCloseTo(lifted.x, 1);

    // 一路走出好几块地，高度还是刚才定的。
    const from = session.state.plot!;
    hold(island, "right", 2.5);
    expect(Math.hypot(session.state.plot!.x - from.x, session.state.plot!.z - from.z)).toBeGreaterThan(PLOT_SIDE);
    expect(view.camera.target.y).toBeCloseTo(lifted.y, 6);

    view.resetCamera();
    run(1.2);
    expect(Math.abs(view.camera.target.y - lifted.y)).toBeGreaterThan(3);
  });

  it("镜头速度调慢一半：按键平移、转动、鼠标转动、滚轮缩放和升降都只走一半；拖着平移照旧跟手", () => {
    const measure = (pace: number) => {
      const island = open();
      const { session, view, run, send } = island;
      view.setPace(pace);
      session.enterPlot(60, 90);
      run(1.1);
      const from = view.camera;
      hold(island, "right", 0.3);
      const walked = Math.hypot(view.camera.target.x - from.target.x, view.camera.target.z - from.target.z);
      hold(island, "turnRight", 0.3);
      const turned = Math.abs(view.camera.azimuth - from.azimuth);
      const facing = view.camera.azimuth;
      send("pointerdown", MIDDLE, { button: 2 });
      send("pointermove", { x: 660, y: 350 }, { buttons: 2 });
      send("pointerup", { x: 660, y: 350 }, { button: 2 });
      run(0.6);
      const swung = Math.abs(view.camera.azimuth - facing);
      const high = view.camera.target.y;
      island.wheel(MIDDLE, -100, { shiftKey: true });
      run(0.6);
      const risen = view.camera.target.y - high;
      const far = view.camera.radius;
      island.wheel(MIDDLE, -100);
      run(0.6);
      const zoomed = Math.log(far / view.camera.radius);
      const before = view.camera.target;
      send("pointerdown", MIDDLE, { button: 1 });
      send("pointermove", { x: 640, y: 350 }, { buttons: 4 });
      send("pointerup", { x: 640, y: 350 }, { button: 1 });
      run(0.6);
      const dragged = view.camera.target.distanceTo(before);
      return { walked, turned, swung, risen, zoomed, dragged };
    };
    const [normal, half] = [measure(1), measure(0.5)];
    for (const what of ["walked", "turned", "swung", "risen", "zoomed"] as const) {
      expect(normal[what], what).toBeGreaterThan(0);
      expect(half[what] / normal[what], what).toBeCloseTo(0.5, 1);
    }
    expect(half.dragged / normal.dragged).toBeGreaterThan(0.9);
  });

  it("只按住右键拖动仍是绕着中心转；按住右键再按移动键才飞，松开右键落回环绕，画面不跳", () => {
    const island = open();
    const { session, view, run, send } = island;
    session.enterPlot(60, 90);
    run(1.1);
    const start = view.camera;
    send("pointerdown", MIDDLE, { button: 2 });
    send("pointermove", { x: 660, y: 350 }, { buttons: 2 });
    run(0.6);
    // 老习惯：中心不动，镜头绕着它转。
    expect(view.airborne).toBe(false);
    expect(view.camera.target.distanceTo(start.target)).toBeLessThan(1e-6);
    expect(view.camera.azimuth).not.toBeCloseTo(start.azimuth, 2);
    expect(view.camera.eye.distanceTo(start.eye)).toBeGreaterThan(1);

    // 按下 W：沿视线飞，朝下看着就降下去。
    const [eye, sight] = [view.camera.eye, view.camera.sight];
    view.drive("forward", true);
    run(0.3);
    view.drive("forward", false);
    expect(view.airborne).toBe(true);
    const flown = view.camera.eye;
    expect(flown.y).toBeLessThan(eye.y - 1);
    expect(flown.clone().sub(eye).normalize().distanceTo(sight)).toBeLessThan(1e-3);
    // 飞着的时候拖动鼠标是站在原地转头。
    send("pointermove", { x: 700, y: 330 }, { buttons: 2 });
    run(0.1);
    expect(view.camera.eye.distanceTo(flown)).toBeLessThan(1e-6);
    expect(view.camera.sight.distanceTo(sight)).toBeGreaterThan(0.01);
    // E 直着升，Q 直着降，方向不转。
    const facing = view.camera.azimuth;
    view.drive("turnRight", true);
    run(0.2);
    view.drive("turnRight", false);
    expect(view.camera.eye.y).toBeGreaterThan(flown.y + 1);
    expect(Math.hypot(view.camera.eye.x - flown.x, view.camera.eye.z - flown.z)).toBeLessThan(1e-6);
    expect(view.camera.azimuth).toBe(facing);

    // 松开右键：镜头的位置和朝向一点不变，之后也不会自己动。
    const [at, toward] = [view.camera.eye, view.camera.sight];
    send("pointerup", { x: 700, y: 330 }, { button: 2 });
    expect(view.airborne).toBe(false);
    for (const wait of [0, 0.05, 1]) {
      run(wait);
      expect(view.camera.eye.distanceTo(at)).toBeLessThan(1e-6);
      expect(view.camera.sight.distanceTo(toward)).toBeLessThan(1e-6);
    }
    // 环绕的中心落在视线指着的地面上。
    const { target } = view.camera;
    const { terrain } = session.state.plan;
    expect(Math.abs(target.y - terrain.height(Math.floor(target.x), Math.floor(target.z)))).toBeLessThanOrEqual(1);
    // 松开以后 Q E 又是转动。
    hold(island, "turnRight", 0.2);
    expect(view.camera.azimuth).not.toBeCloseTo(facing, 2);

    // 窗口失去焦点也会退出飞行；俯瞰全岛和触屏不会进入飞行。
    send("pointerdown", MIDDLE, { button: 2 });
    view.drive("forward", true);
    run(0.1);
    expect(view.airborne).toBe(true);
    window.dispatchEvent(new Event("blur"));
    expect(view.airborne).toBe(false);
    send("pointerup", MIDDLE, { button: 2 });
    send("pointerdown", MIDDLE, { button: 0, pointerType: "touch" });
    view.drive("forward", true);
    expect(view.airborne).toBe(false);
    view.drive("forward", false);
    send("pointerup", MIDDLE, { button: 0, pointerType: "touch" });
    session.leavePlot();
    run(1.2);
    send("pointerdown", MIDDLE, { button: 2 });
    view.drive("forward", true);
    expect(view.airborne).toBe(false);
    view.drive("forward", false);
    send("pointerup", MIDDLE, { button: 2 });
  });

  it("按着移动键或正在飞时换到游戏画面，岛马上停住，换回来也不会接着走", () => {
    const { session, view, run, send } = open();
    session.enterPlot(60, 90);
    run(1.1);
    send("pointerdown", MIDDLE, { button: 2 });
    view.drive("forward", true);
    run(0.3);
    expect(view.airborne).toBe(true);
    // W 还按着，松开的那一下可能已经归了主机。
    view.setScale(0.25);
    expect(view.airborne).toBe(false);
    run(0.6);
    const at = view.camera.eye;
    run(1);
    view.setScale(1);
    run(1);
    expect(view.camera.eye.distanceTo(at)).toBeLessThan(1e-6);
  });

  it("按 H 把环绕的中心定到光标指着的格或选中的物件，高度也跟过去，角度不变，太远就拉近", () => {
    const island = open();
    const { session, view, run } = island;
    session.enterPlot(60, 90);
    run(1.1);
    const { min } = session.state.plan.bounds;
    const { polar, azimuth, radius } = view.camera;
    // 什么都没指着时不动。
    session.hover(null);
    view.focus();
    run(0.6);
    expect(view.camera.radius).toBe(radius);

    view.zoom(1.6);
    run(0.6);
    const cell = vec(session.state.plot!.x + 5, session.state.layer + 9, session.state.plot!.z + 20);
    session.setLayer(cell.y);
    session.hover(cell);
    view.focus();
    run(1);
    const { target } = view.camera;
    expect(target.distanceTo(new Vector3(cell.x - min.x + 0.5, cell.y - min.y + 0.5, cell.z - min.z + 0.5))).toBeLessThan(0.05);
    expect([view.camera.polar, view.camera.azimuth]).toEqual([polar, azimuth]);
    expect(view.camera.radius).toBeLessThanOrEqual(radius * 1.001);

    // 选中了物件就对准它的正中。
    session.choose("furn_table_2x1x2");
    session.hover(cell);
    expect(session.apply()).toBe(true);
    session.selectVisible();
    const piece = [...session.state.plan.pieces.values()][0]!;
    const box = session.state.plan.boxOf(piece);
    session.hover(vec(cell.x + 8, cell.y, cell.z));
    view.focus();
    run(1);
    expect(view.camera.target.x).toBeCloseTo(box.min.x + box.size.x / 2 - min.x, 1);
    expect(view.camera.target.y).toBeCloseTo(box.min.y + box.size.y / 2 - min.y, 1);
    // 定过的高度，平移时不变。
    const held = view.camera.target.y;
    hold(island, "right", 2);
    expect(view.camera.target.y).toBeCloseTo(held, 6);
  });

  it("按层放时换工作层，环绕的中心跟到那一层；贴着放时不跟", () => {
    const island = open();
    const { session, view, run } = island;
    session.enterPlot(60, 90);
    run(1.1);
    const { min } = session.state.plan.bounds;
    const ground = view.camera.target.y;
    expect(session.state.snap).toBe("surface");
    const layer = session.state.layer;
    session.setLayer(layer + 7);
    expect(session.state.snap).toBe("layer");
    run(1);
    expect(view.camera.target.y).toBeCloseTo(layer + 7 - min.y, 2);
    expect(view.camera.target.y).not.toBeCloseTo(ground, 0);
    session.setLayer(layer + 2);
    run(1);
    expect(view.camera.target.y).toBeCloseTo(layer + 2 - min.y, 2);
    // 换层定下的高度，平移时不变。
    hold(island, "right", 2);
    expect(view.camera.target.y).toBeCloseTo(layer + 2 - min.y, 2);
  });

  it("不管从哪边进哪块地，缩小一倍不会退出，一直缩小才回到全岛", async () => {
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
        for (let i = 0; i < 40 && session.state.plot; i++) view.zoom(1.3);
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
