// @vitest-environment jsdom
import * as fc from "fast-check";
import { InstancedMesh } from "three";
import { afterEach, describe, expect, it } from "vitest";
import { EditorSession, Plan, vec } from "../src/core";
import { Quality } from "../src/render/Quality";
import { sampleCatalog } from "./helpers";
import { type Island, closeAll, open, slowDown } from "./openIsland";

afterEach(closeAll);

const LOWEST = 0.75;
const SHARP = { density: 2 };

/** 当前画面里提交给显卡的物件三角面总数。 */
function pieceTriangles({ scene }: Island): number {
  let total = 0;
  scene.traverseVisible((o) => {
    if (!(o instanceof InstancedMesh) || !o.geometry.hasAttribute("info") || !o.castShadow) return;
    const g = o.geometry;
    const tris = (g.index ? g.index.count : g.getAttribute("position").count) / 3;
    total += tris * o.count;
  });
  return total;
}

/** 不停转动镜头。 */
function spin({ view, run }: Island, seconds: number) {
  view.drive("turnLeft", true);
  run(seconds);
  view.drive("turnLeft", false);
  run(1);
}

describe("画质", () => {
  it("操作断断续续不算画得慢，画质不降", async () => {
    const acts: Record<string, (island: Island, i: number) => void> = {
      按着方向键: ({ session }, i) => session.nudge(vec(i % 20 < 10 ? 1 : -1, 0, 0)),
      移动鼠标: ({ move }, i) => move({ x: 500 + (i % 50), y: 350 }),
      滚轮: ({ wheel }, i) => wheel({ x: 600, y: 350 }, i % 2 ? 4 : -4),
    };
    await fc.assert(
      fc.property(
        fc.constantFrom(...Object.keys(acts)),
        // 一段操作里相邻两次隔多久，单位为毫秒。
        fc.array(fc.integer({ min: 16, max: 900 }), { minLength: 1, maxLength: 10 }),
        fc.boolean(),
        (name, gaps, calm) => {
          const island = open(undefined, { ...SHARP, calm });
          island.session.enterPlot(98, 86);
          island.run(1.5);
          let passed = 0;
          for (let i = 0; passed < 12_000; i++) {
            const gap = gaps[i % gaps.length]!;
            acts[name]!(island, i);
            island.run(gap / 1000);
            passed += gap;
          }
          expect(island.sharpness()).toBe(2);
          closeAll();
        },
      ),
      {
        numRuns: 12,
        // 键盘重复按键的间隔；走走停停的鼠标，中间没有动画。
        examples: [
          ["按着方向键", [33], false],
          ["移动鼠标", [33], false],
          ["移动鼠标", [16, 16, 16, 16, 16, 16, 16, 16, 16, 300], true],
        ],
      },
    );
  });

  it("动起来一直跟不上就降到底，再慢的机器也一样；每秒 30 帧以上不降", async () => {
    await fc.assert(
      fc.property(fc.integer({ min: 17, max: 900 }), (ms) => {
        const island = open(undefined, SHARP);
        slowDown(() => ms);
        spin(island, Math.max(12, ms * 0.05));
        // 每秒 30 帧是省电时的上限，再往下到 28 帧之间不作要求。
        if (ms <= 34) expect(island.sharpness()).toBe(2);
        else if (ms >= 36) expect(island.sharpness()).toBe(LOWEST);
        closeAll();
      }),
      { numRuns: 12, examples: [[34], [36], [500], [900]] },
    );
  });

  it("只卡一下不降；忙过一阵降下来的，顺畅以后升回去", () => {
    const island = open(undefined, SHARP);
    let frame = 0;
    slowDown(() => (++frame % 12 === 0 ? 700 : 16));
    spin(island, 30);
    expect(island.sharpness()).toBe(2);

    slowDown(() => 80);
    spin(island, 4);
    expect(island.sharpness()).toBeLessThan(2);
    slowDown(() => 16);
    spin(island, 90);
    expect(island.sharpness()).toBe(2);
  });

  it("没有显卡加速时一开始就用最低画质", () => {
    for (const renderer of ["ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device))", "llvmpipe (LLVM 17.0)"]) {
      const island = open(undefined, { ...SHARP, renderer });
      expect(island.sharpness()).toBe(LOWEST);
      closeAll();
    }
  });

  it("停在机器刚好跟得上的那一档，不会来回跳", async () => {
    const tiers = 5;
    const phase = fc.record({ sustains: fc.nat({ max: tiers - 1 }), seconds: fc.integer({ min: 1, max: 60 }) });
    await fc.assert(
      fc.property(fc.array(phase, { maxLength: 12 }), fc.nat({ max: tiers - 1 }), (busy, sustains) => {
        const quality = new Quality(false);
        const levels = [quality.tier];
        const level = () => levels.indexOf(quality.tier);
        // 先把各档认全。
        const ladder = new Quality(false);
        while (levels.length < tiers) if (ladder.note(1)) levels.push(ladder.tier);

        let changes = 0;
        const run = (able: number, seconds: number) => {
          for (let t = 0; t < seconds; ) {
            const interval = level() < able ? 0.06 : 0.016;
            t += interval;
            if (quality.note(interval)) changes++;
          }
        };
        for (const { sustains: able, seconds } of busy) run(able, seconds);
        run(sustains, 400);
        expect(changes).toBeLessThanOrEqual(tiers * (tiers - 1));
        expect(level()).toBeGreaterThanOrEqual(sustains);
        if (busy.length === 0) expect(level()).toBe(sustains);
        const settled = changes;
        run(sustains, 400);
        expect(changes).toBe(settled);
      }),
      { numRuns: 60 },
    );
  });

  it("近处少量方块保持 108 面倒角；俯瞰远处与降画质档位会切到 12 面，顺畅后恢复", () => {
    const island = open(undefined, SHARP);
    const { session, run } = island;
    session.enterPlot(98, 86);
    run(1.5);
    session.choose("blk_brick");
    const count = 20;
    for (let i = 0; i < count; i++) {
      session.hover(vec(86 + i, 6, 86));
      expect(session.apply()).toBe(true);
    }
    run(0.1);
    // 近处、少量方块、最高画质：保留 108 面圆角倒角。
    expect(pieceTriangles(island)).toBe(count * 108);

    // 回到全岛俯瞰（远处）：自动切到 12 面。
    session.leavePlot();
    run(1.5);
    expect(pieceTriangles(island)).toBe(count * 12);

    // 再次飞回地块近处：恢复 108 面。
    session.enterPlot(98, 86);
    run(1.5);
    expect(pieceTriangles(island)).toBe(count * 108);

    // 掉帧触发降画质档位：面数随之下降到 12 面。
    slowDown(() => 80);
    spin(island, 10);
    expect(pieceTriangles(island)).toBe(count * 12);

    // 帧率恢复顺畅、画质回升后：近处少量方块恢复 108 面。
    slowDown(() => 16);
    spin(island, 90);
    expect(pieceTriangles(island)).toBe(count * 108);

    // 无显卡加速时一开局就在最低档，近处也直接用 12 面。
    closeAll();
    const sw = open(EditorSession.empty(sampleCatalog, vec(16, 4, 16)), {
      ...SHARP,
      renderer: "ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device))",
    });
    sw.session.choose("blk_brick");
    for (let i = 0; i < count; i++) {
      sw.session.hover(vec(i % 16, 0, Math.floor(i / 16)));
      expect(sw.session.apply()).toBe(true);
    }
    sw.run(0.1);
    expect(pieceTriangles(sw)).toBe(count * 12);
  });

  it("20,000 个方块时提交的三角面总数受上限约束（全景与进入地块均使用 12 面）", () => {
    const plan = new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(100, 4, 100) });
    const drafts = [];
    for (let y = 0; y < 2; y++) {
      for (let z = 0; z < 100; z++) {
        for (let x = 0; x < 100; x++) {
          drafts.push({ placeableId: "blk_brick", at: vec(x, y, z), rotation: 0 as const });
        }
      }
    }
    expect(plan.commit([], drafts).problems).toEqual([]);
    const session = new EditorSession(plan);
    const island = open(session, SHARP);
    island.run(0.2);

    // 20,000 个 1×1×1 方块：12 面版为 240,000（原 108 面为 2,160,000）。
    expect(session.state.plan.pieces.size).toBe(20_000);
    expect(pieceTriangles(island)).toBe(20_000 * 12);
    expect(pieceTriangles(island)).toBeLessThanOrEqual(300_000);

    // 进入地块近看时，因为总数仍达 20,000，依然受面数上限约束。
    session.enterPlot(50, 50);
    island.run(1.5);
    expect(pieceTriangles(island)).toBe(20_000 * 12);
    expect(pieceTriangles(island)).toBeLessThanOrEqual(300_000);
  });
});
