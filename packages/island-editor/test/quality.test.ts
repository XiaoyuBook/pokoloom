// @vitest-environment jsdom
import * as fc from "fast-check";
import { Color, DirectionalLight, InstancedMesh, type Mesh, MeshBasicMaterial, type ShaderMaterial, type Vector3 } from "three";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EditorSession, Plan, vec } from "../src/core";
import { Looks } from "../src/render/Looks";
import { QUALITY_CHOICES, QUALITY_LABEL, Quality, type TierName, isQualityChoice } from "../src/render/Quality";
import { SKIN_SIDE, Skins } from "../src/render/Skins";
import { createStage } from "../src/render/world/stage";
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

describe("画质挡位", () => {
  const NAMES: readonly TierName[] = ["ultra", "high", "medium", "low", "lowest"];

  it("可以选自动和五档，每一档都有名字；不认识的不算", () => {
    expect(QUALITY_CHOICES).toEqual(["auto", ...NAMES]);
    expect(new Set(QUALITY_CHOICES.map((c) => QUALITY_LABEL[c])).size).toBe(6);
    for (const choice of QUALITY_CHOICES) expect(isQualityChoice(choice)).toBe(true);
    for (const other of ["", "AUTO", "best", null, undefined, 3]) expect(isQualityChoice(other)).toBe(false);
  });

  it("一档比一档省：分辨率、阴影、水面、远处的地面都只降不升", () => {
    const tiers = NAMES.map((name) => new Quality(false, name).tier);
    expect(tiers.map((t) => t.name)).toEqual(NAMES);
    for (let i = 1; i < tiers.length; i++) {
      const [better, worse] = [tiers[i - 1]!, tiers[i]!];
      expect(worse.ratio).toBeLessThanOrEqual(better.ratio);
      expect(worse.shadows).toBeLessThanOrEqual(better.shadows);
      expect(worse.water).toBeLessThanOrEqual(better.water);
      expect(worse.lean).toBeGreaterThanOrEqual(better.lean);
      expect(Number(worse.lively)).toBeLessThanOrEqual(Number(better.lively));
      expect(Number(worse.bevel)).toBeLessThanOrEqual(Number(better.bevel));
      // 停下后补的那一张不会比动着时更糊。
      expect(worse.still).toBeGreaterThanOrEqual(worse.ratio);
    }
  });

  it("固定在某一档后，画得再慢再快都不变；交回自动后接着调", () => {
    const quality = new Quality(false);
    expect([quality.choice, quality.tier.name]).toEqual(["auto", "ultra"]);
    expect(quality.choose("low")).toBe(true);
    expect([quality.choice, quality.tier.name]).toEqual(["low", "low"]);
    expect(quality.choose("low")).toBe(false);
    for (let i = 0; i < 400; i++) expect(quality.note(0.2)).toBe(false);
    for (let i = 0; i < 4000; i++) expect(quality.note(0.01)).toBe(false);
    expect(quality.tier.name).toBe("low");
    // 交回自动：回到自动原来所在的那一档，固定期间量到的不作数。
    expect(quality.choose("auto")).toBe(true);
    expect([quality.choice, quality.tier.name]).toEqual(["auto", "ultra"]);
    // 之后跟不上照样降。
    let changed = false;
    for (let i = 0; i < 60 && !changed; i++) changed = quality.note(0.1);
    expect(changed).toBe(true);
    expect(quality.tier.name).toBe("high");
    // 自动调到的那一档和选的一样时，换过去不算变了。
    expect(quality.choose("high")).toBe(false);
    expect(quality.choice).toBe("high");
  });

  it("没有显卡加速时自动从最低一档开始、不往上试，但仍可以手动选高的", () => {
    const quality = new Quality(true);
    expect(quality.tier.name).toBe("lowest");
    for (let i = 0; i < 6000; i++) expect(quality.note(0.01)).toBe(false);
    expect(quality.choose("high")).toBe(true);
    expect(quality.tier.name).toBe("high");
    expect(quality.choose("auto")).toBe(true);
    expect(quality.tier.name).toBe("lowest");
    expect(new Quality(true, "medium").tier.name).toBe("medium");
  });

  it("画面按选的那一档画，换档时告诉界面；固定后再卡也不降，交回自动才降", () => {
    const island = open(undefined, { ...SHARP, quality: "medium" });
    const sun = island.scene.children.find((o) => o instanceof DirectionalLight)!;
    expect(island.sharpness()).toBe(1);
    expect(sun.castShadow).toBe(true);
    const seen: TierName[] = [];
    const stop = island.view.watchQuality((tier) => seen.push(tier));
    expect(seen).toEqual(["medium"]);

    // 低画质不画阴影贴图，影子查按列算好的图。
    island.view.setQuality("lowest");
    expect(seen).toEqual(["medium", "lowest"]);
    expect(sun.castShadow).toBe(false);
    island.run(0.05);
    expect(island.sharpness()).toBe(LOWEST);
    // 停下后补一张清晰的。
    island.run(2);
    expect(island.sharpness()).toBe(1.5);
    island.view.setQuality("lowest");
    expect(seen).toHaveLength(2);

    island.view.setQuality("ultra");
    expect(sun.castShadow).toBe(true);
    slowDown(() => 80);
    spin(island, 10);
    expect(island.sharpness()).toBe(2);
    expect(seen).toEqual(["medium", "lowest", "ultra"]);

    island.view.setQuality("auto");
    expect(seen).toHaveLength(3);
    spin(island, 10);
    expect(island.sharpness()).toBeLessThan(2);
    expect(seen.length).toBeGreaterThan(3);
    expect(seen.at(-1)).not.toBe("ultra");

    // 不再听了就不再通知。
    stop();
    const heard = seen.length;
    island.view.setQuality("low");
    expect(seen).toHaveLength(heard);
  });

  // 岛名按屏幕上的像素印在海面。停下补画清晰的一张时像素数变了，不告诉着色器就会印歪、印大。
  it("动起来和停下时清晰度不同，印岛名用的画面尺寸始终等于实际画的像素数", () => {
    const island = open(undefined, { ...SHARP, quality: "lowest" });
    const { scene, canvas, view, run } = island;
    let screen: Vector3 | undefined;
    scene.traverse((o) => {
      const { uniforms } = ((o as Mesh).material ?? {}) as Partial<ShaderMaterial>;
      screen ??= uniforms?.screen?.value as Vector3 | undefined;
    });
    const fits = () => {
      // 画布的边长要取整。
      expect(Math.abs(screen!.x - canvas.width)).toBeLessThan(1);
      expect(Math.abs(screen!.y - canvas.height)).toBeLessThan(1);
      expect(screen!.z).toBe(island.sharpness());
    };
    run(2);
    expect(island.sharpness()).toBe(1.5);
    fits();
    view.drive("turnLeft", true);
    run(0.2);
    expect(island.sharpness()).toBe(LOWEST);
    fits();
    view.setScale(0.5);
    fits();
    run(2);
    fits();
  });

  it("低画质下放下、拿走方块，画面照常，关掉后显存全部交还", () => {
    const island = open(undefined, { ...SHARP, quality: "low" });
    const { session, run, held, view } = island;
    session.enterPlot(98, 86);
    run(1.5);
    session.choose("blk_brick");
    for (let i = 0; i < 6; i++) {
      session.hover(vec(86 + i, 6 + (i % 3), 86));
      expect(session.apply()).toBe(true);
      run(0.1);
    }
    expect(pieceTriangles(island)).toBe(6 * 12);
    session.select([...session.state.plan.pieces.keys()].slice(0, 3));
    session.removeSelected();
    run(0.1);
    expect(pieceTriangles(island)).toBe(3 * 12);
    // 隐藏草木、换规划时影子图跟着重算，不出错。
    view.setGreenery(false);
    session.replace(new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(12, 4, 12) }));
    run(0.2);
    view.setQuality("high");
    view.setQuality("lowest");
    run(0.2);
    view.dispose();
    expect(held().filter((kind) => !/Framebuffer|Program/.test(kind))).toEqual(Array(4).fill("Texture"));
  });
});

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
        else if (ms >= 36) {
          // 停下后补一张清晰的，一动又回到最低档。
          island.run(12);
          expect(island.sharpness()).toBe(1.5);
          slowDown(() => 1);
          island.view.drive("turnLeft", true);
          island.run(0.05);
          expect(island.sharpness()).toBe(LOWEST);
        }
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

  it("常见带面板窗口下，刚进 5 个地点时少量方块均保持 108 面倒角", () => {
    const viewports = [
      { width: 1280, height: 800, insets: { left: 260, right: 0, top: 56, bottom: 84 } },
      { width: 1920, height: 1080, insets: { left: 260, right: 0, top: 56, bottom: 84 } },
      { width: 2560, height: 1440, insets: { left: 260, right: 0, top: 56, bottom: 84 } },
    ] as const;
    for (const vp of viewports) {
      const island = open(undefined, SHARP);
      island.resize(vp.width, vp.height, vp.insets);
      const { session, run } = island;
      const { places } = session.state.plan.terrain;
      expect(places.length).toBeGreaterThanOrEqual(5);
      for (const place of places) {
        session.leavePlot();
        run(1.5);
        session.enterPlot(place.at.x, place.at.z);
        run(1.5);
        const { plan, plot } = session.state;
        expect(plot).not.toBeNull();
        session.choose("blk_brick");
        const x = Math.min(plot!.x + plot!.width - 1, Math.max(plot!.x, place.at.x));
        const z = Math.min(plot!.z + plot!.depth - 1, Math.max(plot!.z, place.at.z));
        const y = plan.terrain.standing(x - plan.bounds.min.x, z - plan.bounds.min.z) + plan.bounds.min.y;
        session.hover(vec(x, y, z));
        expect(session.apply()).toBe(true);
        run(0.1);
        expect(pieceTriangles(island), `${vp.width}×${vp.height} ${place.name}`).toBe(
          plan.pieces.size * 108,
        );
      }
      closeAll();
    }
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

  it("数量阈值与滞回：达到 2000 切 12 面，降到 1601 仍保持 12 面，降到 1599 恢复 108 面且升到 1799 保持 108 面", () => {
    const plan = new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(32, 4, 32) });
    const cellAt = (i: number) => vec(i % 32, Math.floor(i / 1024), Math.floor((i % 1024) / 32));
    const draftAt = (i: number) => ({ placeableId: "blk_brick", at: cellAt(i), rotation: 0 as const });
    expect(plan.commit([], Array.from({ length: 1999 }, (_, i) => draftAt(i))).problems).toEqual([]);
    const session = new EditorSession(plan);
    const island = open(session, SHARP);
    island.run(0.2);

    // 1999 个方块仍在阈值以下：保留 108 面。
    expect(pieceTriangles(island)).toBe(1999 * 108);

    // 补满到 2000 个：触发简化。
    session.choose("blk_brick");
    session.hover(cellAt(1999));
    expect(session.apply()).toBe(true);
    island.run(0.1);
    expect(session.state.plan.pieces.size).toBe(2000);
    expect(pieceTriangles(island)).toBe(2000 * 12);

    // 删掉 399 个剩 1601 个（高于滞回下限 1600）：保持 12 面不抖动。
    const drop = (n: number) => {
      const ids = [...session.state.plan.pieces.keys()].slice(-n);
      session.select(ids);
      session.removeSelected();
      island.run(0.1);
    };
    drop(399);
    expect(session.state.plan.pieces.size).toBe(1601);
    expect(pieceTriangles(island)).toBe(1601 * 12);

    // 再删 2 个剩 1599 个（低于 1600）：恢复 108 面。
    drop(2);
    expect(session.state.plan.pieces.size).toBe(1599);
    expect(pieceTriangles(island)).toBe(1599 * 108);

    // 补回 200 个到 1799 个（仍在 1600..2000 滞回区间内）：保持 108 面。
    session.choose("blk_brick");
    for (let i = 1599; i < 1799; i++) {
      session.hover(cellAt(i));
      expect(session.apply()).toBe(true);
    }
    island.run(0.1);
    expect(session.state.plan.pieces.size).toBe(1799);
    expect(pieceTriangles(island)).toBe(1799 * 108);
  });

  it("替换规划时重置简化滞回状态，新规划按自身数量重新评估倒角", () => {
    const brickPlan = (count: number) => {
      const plan = new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(32, 4, 32) });
      const drafts = Array.from({ length: count }, (_, i) => ({
        placeableId: "blk_brick",
        at: vec(i % 32, Math.floor(i / 1024), Math.floor((i % 1024) / 32)),
        rotation: 0 as const,
      }));
      expect(plan.commit([], drafts).problems).toEqual([]);
      return plan;
    };
    const session = new EditorSession(brickPlan(2000));
    const island = open(session, { ...SHARP, calm: true });
    island.run(0.2);
    expect(pieceTriangles(island)).toBe(2000 * 12);

    // 新规划有 1700 块（落在 1600..2000 滞回区间内）：不得继承旧规划的简化状态。
    session.replace(brickPlan(1700));
    island.run(0.2);
    expect(pieceTriangles(island)).toBe(1700 * 108);

    // 从俯瞰（简化态）替换为单地块 1700 块规划时同样重置滞回状态。
    session.replace(EditorSession.island(sampleCatalog).state.plan);
    island.run(0.2);
    session.replace(brickPlan(1700));
    island.run(0.2);
    expect(pieceTriangles(island)).toBe(1700 * 108);
  });

  it("距离阈值与双向滞回：地块内拉远超过 1.4 倍切 12 面，滞回区间内不抖动，拉近到 1.2 倍以下恢复 108 面", () => {
    // 24×4×24 小规划无俯瞰，只测试距离阈值与滞回。
    const session = EditorSession.empty(sampleCatalog, vec(24, 4, 24));
    const island = open(session, { ...SHARP, calm: true });
    session.choose("blk_brick");
    session.hover(vec(12, 0, 12));
    expect(session.apply()).toBe(true);
    island.run(0.1);
    expect(pieceTriangles(island)).toBe(108);

    // 拉远到 1.3×（< 1.4×）：仍保持 108 面。
    island.view.zoom(1.3);
    island.run(0.1);
    expect(pieceTriangles(island)).toBe(108);

    // 再拉远到 1.3 * 1.15 ≈ 1.495×（>= 1.4×）：切 12 面。
    island.view.zoom(1.15);
    island.run(0.1);
    expect(pieceTriangles(island)).toBe(12);

    // 拉近到 1.495 * 0.87 ≈ 1.30×（仍在 1.2..1.4 滞回区间内）：保持 12 面不抖动。
    island.view.zoom(0.87);
    island.run(0.1);
    expect(pieceTriangles(island)).toBe(12);

    // 再拉近到 1.30 * 0.85 ≈ 1.105×（< 1.2×）：恢复 108 面。
    island.view.zoom(0.85);
    island.run(0.1);
    expect(pieceTriangles(island)).toBe(108);

    // 再拉远到 1.105 * 1.18 ≈ 1.30×（仍在 1.2..1.4 滞回区间内）：保持 108 面不抖动。
    island.view.zoom(1.18);
    island.run(0.1);
    expect(pieceTriangles(island)).toBe(108);
  });

  it("单独俯瞰条件：即使俯瞰距离近于 1.4 倍地块取景距离，俯瞰仍使用 12 面", () => {
    // 50×4×50 > 48，存在俯瞰；先进入地块确认 #plotRadius，再回到俯瞰并放大到刚好不进地块的近距离。
    const plan = new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(50, 4, 50) });
    expect(plan.commit([], [{ placeableId: "blk_brick", at: vec(25, 0, 25), rotation: 0 }]).problems).toEqual([]);
    const session = new EditorSession(plan);
    expect(session.hasOverview).toBe(true);
    const island = open(session, { ...SHARP, calm: true });
    island.run(0.2);
    expect(session.state.plot).toBeNull();
    expect(pieceTriangles(island)).toBe(12);

    // 进入地块后立刻恢复 108 面（同时校准 #plotRadius）。
    session.enterPlot(25, 25);
    island.run(0.2);
    expect(pieceTriangles(island)).toBe(108);

    // 回到俯瞰并拉近到 0.5× 俯瞰距离（> ENTER_AT=0.45 不进入地块，但远小于 1.2×#plotRadius），仍须强制 12 面。
    session.leavePlot();
    island.run(0.2);
    island.view.zoom(0.5);
    island.run(0.2);
    expect(session.state.plot).toBeNull();
    expect(pieceTriangles(island)).toBe(12);
  });

  it("首次拿到画布尺寸并完成取景之前，不因占位距离提前切到 12 面", () => {
    const plan = new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(24, 4, 24) });
    expect(plan.commit([], [{ placeableId: "blk_brick", at: vec(12, 0, 12), rotation: 0 }]).problems).toEqual([]);
    const session = new EditorSession(plan);
    const setSimple = vi.spyOn(Looks.prototype, "setSimple");
    const island = open(session, { ...SHARP, calm: true, size: { width: 0, height: 0 } });

    // 初始化和首次布局前，占位半径不能触发距离降级。
    expect(setSimple).not.toHaveBeenCalledWith(true);
    expect(pieceTriangles(island)).toBe(108);

    // 首次拿到尺寸前哪怕拉近镜头触发近距钳制（near=7 > 占位半径 * 1.4），也不应降到 12 面。
    island.view.zoom(0.9);
    island.run(0.1);
    expect(pieceTriangles(island)).toBe(108);

    // 首次拿到有效尺寸完成取景后保持 108 面，再拉远才正常触发 12 面。
    island.resize(1200, 700);
    island.run(0.1);
    expect(pieceTriangles(island)).toBe(108);
    island.view.zoom(1.5);
    island.run(0.1);
    expect(pieceTriangles(island)).toBe(12);
  });

  it("画质档位 bevel 在前两档保留倒角，从第 2 档（索引 2）起切 12 面", () => {
    const quality = new Quality(false);
    const tiers = [quality.tier];
    while (tiers.length < 5) {
      if (quality.note(1)) tiers.push(quality.tier);
    }
    expect(tiers.map((t) => t.bevel)).toEqual([true, true, false, false, false]);

    // 集成校验：第 1 档（sharpness=1.5）保留 108 面，再降到第 2 档（sharpness=1）切 12 面。
    const session = EditorSession.empty(sampleCatalog, vec(16, 4, 16));
    const island = open(session, SHARP);
    session.choose("blk_brick");
    session.hover(vec(8, 0, 8));
    expect(session.apply()).toBe(true);
    island.run(0.1);
    expect(island.sharpness()).toBe(2);
    expect(pieceTriangles(island)).toBe(108);

    // 降 1 档到索引 1（ratio=1.5, bevel=true）。
    slowDown(() => 60);
    island.view.drive("turnLeft", true);
    for (let i = 0; i < 40 && island.sharpness() === 2; i++) island.run(0.2);
    expect(island.sharpness()).toBe(1.5);
    expect(pieceTriangles(island)).toBe(108);

    // 再降 1 档到索引 2（ratio=1, bevel=false）。
    for (let i = 0; i < 40 && island.sharpness() === 1.5; i++) island.run(0.2);
    island.view.drive("turnLeft", false);
    expect(island.sharpness()).toBe(1);
    expect(pieceTriangles(island)).toBe(12);
  });

  /** 构造符合 cubeFaces 轮廓的 72×72 纯色方块图标像素。 */
  const cubeIconPixels = (rgb: readonly [number, number, number]) => {
    const silhouette: readonly (readonly [number, number])[] = [
      [14, 11.7], [46.7, 8.7], [63.3, 22], [62.7, 56.7], [57.5, 60.3], [25, 65], [9.5, 49.5], [9.5, 16.3],
    ];
    const within = (x: number, y: number) => {
      let inside = false;
      silhouette.forEach(([ax, ay], i) => {
        const [bx, by] = silhouette[(i + 1) % silhouette.length]!;
        if (ay > y !== by > y && x < ax + ((y - ay) / (by - ay)) * (bx - ax)) inside = !inside;
      });
      return inside;
    };
    const side = 72;
    const data = new Uint8Array(side * side * 4);
    for (let y = 0; y < side; y++) {
      for (let x = 0; x < side; x++) {
        if (within(x + 0.5, y + 0.5)) data.set([...rgb, 255], (y * side + x) * 4);
      }
    }
    return { width: side, height: side, data };
  };

  it("切换高低面数时复用已上传的方块图标贴图层号，不重复占用贴图槽位", async () => {
    const brick = sampleCatalog.placeables.get("blk_brick")!;
    const pixels = cubeIconPixels([200, 120, 80]);
    // 仅给 2 层槽位（正好够一个方块的 side+top 两层）；若切换时不复用，第 2 次切换就会爆槽退回 skin=0。
    const skins = new Skins(2);
    const addSpy = vi.spyOn(skins, "add");
    const prop = new MeshBasicMaterial();
    const ghostProp = new MeshBasicMaterial();
    let onArrived!: () => void;
    const arrived = new Promise<void>((resolve) => {
      onArrived = resolve;
    });
    const looks = new Looks(
      {
        stage: createStage(),
        skins,
        prop,
        ghostProp,
        ghost: { tone: { value: new Color() }, blocked: { value: 0 } },
      },
      (changed) => {
        if (changed.has(brick.id)) onArrived();
      },
    );
    try {
      looks.use({
        name: "icon-reuse",
        assets: new Map(),
        issues: [],
        icons: {
          pixels: async (key: string) => (key === brick.assetKey ? pixels : null),
          dispose() {},
        } as unknown as NonNullable<Parameters<Looks["use"]>[0]>["icons"],
      });
      looks.of(brick);
      await arrived;
      const detailed = looks.of(brick);
      expect(detailed.skin).toBeGreaterThan(0);
      expect(addSpy).toHaveBeenCalledTimes(1);

      for (const simple of [true, false, true, false, true, false]) {
        expect(looks.setSimple(simple)).toBe(true);
        const look = looks.of(brick);
        expect(look.skin).toBe(detailed.skin);
      }
      expect(addSpy).toHaveBeenCalledTimes(1);
    } finally {
      looks.dispose();
      skins.dispose();
      prop.dispose();
      ghostProp.dispose();
    }
  });

  it("换素材包时清空图标层号缓存，新包重新上传贴图且不与旧层号冲突", async () => {
    const brick = sampleCatalog.placeables.get("blk_brick")!;
    const tile = sampleCatalog.placeables.get("blk_paint_tile")!;
    const red = cubeIconPixels([220, 40, 40]);
    const green = cubeIconPixels([40, 200, 60]);
    const blue = cubeIconPixels([40, 80, 220]);
    const skins = new Skins(4);
    const addSpy = vi.spyOn(skins, "add");
    const prop = new MeshBasicMaterial();
    const ghostProp = new MeshBasicMaterial();
    const waiters = new Map<string, () => void>();
    const waitFor = (id: string) =>
      new Promise<void>((resolve) => {
        waiters.set(id, resolve);
      });
    const looks = new Looks(
      {
        stage: createStage(),
        skins,
        prop,
        ghostProp,
        ghost: { tone: { value: new Color() }, blocked: { value: 0 } },
      },
      (changed) => {
        for (const id of changed) {
          waiters.get(id)?.();
          waiters.delete(id);
        }
      },
    );
    const iconPack = (name: string, entries: ReadonlyMap<string, ReturnType<typeof cubeIconPixels>>) => ({
      name,
      assets: new Map(),
      issues: [],
      icons: {
        pixels: async (key: string) => entries.get(key) ?? null,
        dispose() {},
      } as unknown as NonNullable<Parameters<Looks["use"]>[0]>["icons"],
    });
    const layerCenter = (skin: number) => {
      const layer = skin - 1;
      const offset = (layer * SKIN_SIDE * SKIN_SIDE + (SKIN_SIDE / 2) * SKIN_SIDE + SKIN_SIDE / 2) * 4;
      const bytes = skins.texture.value.image.data as Uint8Array;
      return [bytes[offset]!, bytes[offset + 1]!, bytes[offset + 2]!] as const;
    };
    try {
      looks.use(iconPack("pack-a", new Map([[brick.assetKey, red]])));
      const aBrickReady = waitFor(brick.id);
      looks.of(brick);
      await aBrickReady;
      const aBrick = looks.of(brick);
      expect(aBrick.skin).toBe(1);
      expect(addSpy).toHaveBeenCalledTimes(1);
      expect(layerCenter(aBrick.skin)[0]).toBeGreaterThan(layerCenter(aBrick.skin)[2]);

      // 换成新素材包后先加载 tile 占用层 0，再加载 brick 必须重新上传到独立层号而非复用旧层 0。
      looks.use(
        iconPack(
          "pack-b",
          new Map([
            [tile.assetKey, green],
            [brick.assetKey, blue],
          ]),
        ),
      );
      const bTileReady = waitFor(tile.id);
      looks.of(tile);
      await bTileReady;
      const bTile = looks.of(tile);
      expect(bTile.skin).toBe(1);
      expect(addSpy).toHaveBeenCalledTimes(2);

      const bBrickReady = waitFor(brick.id);
      looks.of(brick);
      await bBrickReady;
      const bBrick = looks.of(brick);
      expect(bBrick.skin).toBe(3);
      expect(bBrick.skin).not.toBe(bTile.skin);
      expect(addSpy).toHaveBeenCalledTimes(3);
      expect(layerCenter(bBrick.skin)[2]).toBeGreaterThan(layerCenter(bBrick.skin)[0]);
    } finally {
      looks.dispose();
      skins.dispose();
      prop.dispose();
      ghostProp.dispose();
    }
  });
});
