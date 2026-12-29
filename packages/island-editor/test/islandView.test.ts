// @vitest-environment jsdom
import { DirectionalLight, InstancedMesh, Matrix4, Quaternion, Vector3 } from "three";
import { afterEach, describe, expect, it } from "vitest";
import { EditorSession, Plan, vec } from "../src/core";
import { sampleCatalog } from "./helpers";
import { closeAll, drawn, open } from "./openIsland";

afterEach(closeAll);

describe("IslandView 资源生命周期与交互回归", () => {
  it("反复替换规划并重复 dispose 不会报错也不会残留未释放资源", () => {
    const session = EditorSession.empty(sampleCatalog, vec(6, 3, 6));
    const { view, run, held } = open(session);

    session.replace(new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(6, 3, 6) }));
    run(0.1);
    session.replace(new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(6, 3, 6) }));
    run(0.1);

    view.dispose();
    const afterFirst = held();
    expect(() => view.dispose()).not.toThrow();
    expect(held()).toEqual(afterFirst);
    expect(afterFirst.filter((kind) => !/Framebuffer|Program/.test(kind))).toEqual(
      Array(4).fill("Texture"),
    );
  });

  it("区域拖动被取消或换层后，松开指针不会落下物件", () => {
    const session = EditorSession.empty(sampleCatalog, vec(8, 3, 8));
    session.setTool("area");
    const { send, over, run } = open(session);
    run(1.5);
    const spot = over(vec(3, 0, 3))!;

    send("pointermove", spot);
    send("pointerdown", spot, { button: 0 });
    expect(session.state.corner).not.toBeNull();
    session.cancel();
    send("pointerup", spot, { button: 0 });
    expect(session.state.plan.pieces.size).toBe(0);

    send("pointermove", spot);
    send("pointerdown", spot, { button: 0 });
    expect(session.state.corner).not.toBeNull();
    session.setLayer(1);
    send("pointerup", spot, { button: 0 });
    expect(session.state.plan.pieces.size).toBe(0);
  });

  it("画布点击会确认放置物件，非法位置切换危险预览样式且不改计划", () => {
    const session = EditorSession.empty(sampleCatalog, vec(8, 3, 8));
    session.setTool("place");
    const island = open(session);
    const { click, over, run } = island;
    run(1.5);
    click(over(vec(3, 0, 3))!);
    expect(session.state.plan.pieces.size).toBe(1);

    session.choose("furn_bench_2x1x1");
    session.hover(vec(1, 0, 1));
    run(0.1);
    expect(drawn(island).refused).toHaveLength(0);

    session.hover(vec(7, 0, 7));
    expect(session.state.preview?.problems.length).toBeGreaterThan(0);
    run(0.1);
    expect(drawn(island).refused.length).toBeGreaterThan(0);

    const before = session.state.plan.pieces.size;
    expect(session.apply()).toBe(false);
    expect(session.state.plan.pieces.size).toBe(before);
  });

  it("模型随旋转角度转向，未确认物件不显示成已确认样式", () => {
    const session = EditorSession.empty(sampleCatalog, vec(8, 3, 8));
    const island = open(session);
    const { scene, run } = island;

    session.choose("furn_bench_2x1x1");
    session.hover(vec(0, 0, 0));
    expect(session.apply()).toBe(true);
    session.rotate(1);
    session.hover(vec(4, 0, 0));
    expect(session.apply()).toBe(true);
    session.hover(null);
    run(0.1);

    const meshes: InstancedMesh[] = [];
    scene.traverseVisible((o) => {
      if (o instanceof InstancedMesh && o.castShadow && o.count === 2) meshes.push(o);
    });
    expect(meshes).toHaveLength(1);
    const [benchMesh] = meshes;
    const m0 = new Matrix4();
    const m1 = new Matrix4();
    benchMesh!.getMatrixAt(0, m0);
    benchMesh!.getMatrixAt(1, m1);
    const q0 = new Quaternion();
    const q1 = new Quaternion();
    m0.decompose(new Vector3(), q0, new Vector3());
    m1.decompose(new Vector3(), q1, new Vector3());
    expect(Math.abs(q0.angleTo(q1) - Math.PI / 2)).toBeLessThan(1e-4);

    // 仅确认第一件长椅的占格，第二件未确认的边框样式必须与已确认不同。
    const first = [...session.state.plan.pieces.values()][0]!;
    const firstBox = session.state.plan.boxOf(first);
    session.setSite({ confirmed: [firstBox], empty: [] });
    run(0.1);
    const { frames } = drawn(island);
    expect(frames).toHaveLength(2);
    expect(frames[0]!.style).not.toBe(frames[1]!.style);
  });
});

describe("昼夜", () => {
  const sun = ({ scene }: ReturnType<typeof open>) => {
    let power = NaN;
    scene.traverse((o) => {
      if (o instanceof DirectionalLight) power = o.intensity;
    });
    return power;
  };

  it("打开时就是夜里则直接到位；之后切换逐渐过渡，到位后停下来", () => {
    const island = open(EditorSession.empty(sampleCatalog, vec(8, 3, 8)));
    const day = sun(island);
    island.view.setNight(true);
    island.run(0.15);
    const dusk = sun(island);
    expect(dusk).toBeLessThan(day);
    island.run(4);
    const night = sun(island);
    expect(night).toBeLessThan(dusk);
    island.run(1);
    expect(sun(island)).toBe(night);
    island.view.setNight(false);
    island.run(5);
    expect(sun(island)).toBe(day);

    const dark = open(EditorSession.empty(sampleCatalog, vec(8, 3, 8)), { night: true });
    expect(sun(dark)).toBe(night);
  });

  it("关掉之后再切换不报错", () => {
    const { view, run } = open(EditorSession.empty(sampleCatalog, vec(8, 3, 8)));
    view.dispose();
    expect(() => {
      view.setNight(true);
      run(0.5);
    }).not.toThrow();
  });
});
