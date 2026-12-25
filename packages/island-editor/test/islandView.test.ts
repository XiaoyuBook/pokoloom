// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  CanvasTexture,
  Color,
  InstancedMesh,
  Matrix4,
  Quaternion,
  type Scene,
  type ShaderMaterial,
  SpriteMaterial,
  Vector3,
} from "three";
import { EditorSession, Plan, vec } from "../src/core";
import { IslandView } from "../src/render/IslandView";
import { sampleCatalog } from "./helpers";

let renderedScene: Scene | null = null;
const frameQueue: FrameRequestCallback[] = [];
const flushFrames = () => {
  while (frameQueue.length > 0) frameQueue.shift()!(0);
};

vi.mock("three", async (importOriginal) => {
  const actual = await importOriginal<typeof import("three")>();
  class FakeWebGLRenderer {
    readonly domElement = document.createElement("canvas");
    readonly shadowMap = {
      enabled: false,
      type: actual.PCFShadowMap,
      autoUpdate: true,
      needsUpdate: false,
    };
    setPixelRatio(): void {}
    setSize(): void {}
    render(scene: Scene): void {
      renderedScene = scene;
    }
    dispose(): void {}
  }
  return { ...actual, WebGLRenderer: FakeWebGLRenderer };
});

describe("IslandView 资源生命周期", () => {
  beforeEach(() => {
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe(): void {}
        disconnect(): void {}
      },
    );
    vi.stubGlobal("matchMedia", () => ({
      matches: false,
      addEventListener(): void {},
      removeEventListener(): void {},
    }));
    renderedScene = null;
    frameQueue.length = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      frameQueue.push(cb);
      return frameQueue.length;
    });
    vi.stubGlobal("cancelAnimationFrame", () => {
      frameQueue.length = 0;
    });
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((kind) => {
      if (kind !== "2d") return null;
      const ctx = {
        font: "",
        textAlign: "center",
        textBaseline: "middle",
        fillStyle: "#000000",
        fillRect: vi.fn(),
        getImageData: () => {
          const hex = /^#([0-9a-f]{6})$/i.exec(ctx.fillStyle)?.[1];
          const rgb = hex
            ? [parseInt(hex.slice(0, 2), 16), parseInt(hex.slice(2, 4), 16), parseInt(hex.slice(4, 6), 16)]
            : [0, 0, 0];
          return { data: new Uint8ClampedArray([...rgb, 255]) };
        },
        fillText: vi.fn(),
      };
      return ctx as unknown as CanvasRenderingContext2D;
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("重建地面和重复 dispose 时每个刻度纹理、材质只释放一次", async () => {
    const textureDispose = vi.spyOn(CanvasTexture.prototype, "dispose");
    const materialDispose = vi.spyOn(SpriteMaterial.prototype, "dispose");
    const host = document.createElement("div");
    document.body.append(host);
    const session = EditorSession.empty(sampleCatalog, vec(6, 3, 6));
    const view = new IslandView(host, session);

    await act(async () => {
      session.replace(new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(6, 3, 6) }));
      session.replace(new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(6, 3, 6) }));
    });
    view.dispose();
    view.dispose();

    expect(textureDispose).toHaveBeenCalledTimes(18);
    expect(materialDispose).toHaveBeenCalledTimes(18);
    host.remove();
  });

  it("区域拖动被取消或换层后，松开指针不会落下物件", () => {
    const setCapture = vi.fn();
    const releaseCapture = vi.fn();
    Object.defineProperty(HTMLCanvasElement.prototype, "setPointerCapture", { value: setCapture });
    Object.defineProperty(HTMLCanvasElement.prototype, "releasePointerCapture", { value: releaseCapture });
    Object.defineProperty(HTMLCanvasElement.prototype, "hasPointerCapture", { value: () => true });
    const host = document.createElement("div");
    document.body.append(host);
    const session = EditorSession.empty(sampleCatalog, vec(8, 3, 8));
    session.setTool("area");
    const view = new IslandView(host, session);
    const canvas = host.querySelector("canvas")!;
    vi.spyOn(canvas, "getBoundingClientRect").mockReturnValue({
      left: 0,
      top: 0,
      width: 100,
      height: 100,
      right: 100,
      bottom: 100,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    });
    const pointer = (type: string) => {
      const event = new Event(type, { bubbles: true }) as PointerEvent;
      Object.defineProperties(event, {
        button: { value: 0 },
        buttons: { value: 1 },
        clientX: { value: 50 },
        clientY: { value: 50 },
        pointerId: { value: 7 },
      });
      return event;
    };

    canvas.dispatchEvent(pointer("pointerdown"));
    expect(session.state.corner).not.toBeNull();
    session.cancel();
    canvas.dispatchEvent(pointer("pointerup"));
    expect(session.state.plan.pieces.size).toBe(0);

    canvas.dispatchEvent(pointer("pointerdown"));
    expect(session.state.corner).not.toBeNull();
    session.setLayer(1);
    canvas.dispatchEvent(pointer("pointerup"));
    expect(session.state.plan.pieces.size).toBe(0);
    view.dispose();
    host.remove();
  });

  it("画布点击会确认放置物件，非法位置切换危险预览样式且不改计划", () => {
    const host = document.createElement("div");
    host.style.setProperty("--pl-plan", "#e6b450");
    host.style.setProperty("--pl-danger", "#e5484d");
    document.body.append(host);
    const session = EditorSession.empty(sampleCatalog, vec(8, 3, 8));
    session.setTool("place");
    const view = new IslandView(host, session);
    const canvas = host.querySelector("canvas")!;
    vi.spyOn(canvas, "getBoundingClientRect").mockReturnValue({ left: 0, top: 0, width: 100, height: 100, right: 100, bottom: 100, x: 0, y: 0, toJSON: () => ({}) });
    const pointer = (type: string, x = 50, y = 50) => {
      const event = new Event(type, { bubbles: true }) as PointerEvent;
      Object.defineProperties(event, { button: { value: 0 }, buttons: { value: 1 }, clientX: { value: x }, clientY: { value: y }, pointerId: { value: 8 } });
      return event;
    };
    canvas.dispatchEvent(pointer("pointerdown"));
    canvas.dispatchEvent(pointer("pointerup"));
    expect(session.state.plan.pieces.size).toBe(1);

    const previewMeshes = () => {
      flushFrames();
      const meshes = renderedScene!.children.filter((o): o is InstancedMesh => o instanceof InstancedMesh);
      const legal = meshes.find((m) => m.renderOrder === 3)!;
      const illegal = meshes.find((m) => m.renderOrder === 4)!;
      return { legal, illegal };
    };

    session.choose("furn_bench_2x1x1");
    session.hover(vec(1, 0, 1));
    const ok = previewMeshes();
    const okHex = ((ok.legal.material as ShaderMaterial).uniforms.color!.value as Color).getHex();
    expect(ok.illegal.count).toBe(0);

    session.hover(vec(7, 0, 7));
    expect(session.state.preview?.problems.length).toBeGreaterThan(0);
    const bad = previewMeshes();
    const badHex = ((bad.legal.material as ShaderMaterial).uniforms.color!.value as Color).getHex();
    expect(bad.illegal.count).toBeGreaterThan(0);
    expect(badHex).not.toBe(okHex);

    const before = session.state.plan.pieces.size;
    expect(session.apply()).toBe(false);
    expect(session.state.plan.pieces.size).toBe(before);
    view.dispose();
    host.remove();
  });

  it("模型随旋转角度转向，未确认物件不显示成已确认样式", () => {
    const host = document.createElement("div");
    document.body.append(host);
    const session = EditorSession.empty(sampleCatalog, vec(8, 3, 8));
    const view = new IslandView(host, session);

    session.choose("furn_bench_2x1x1");
    session.hover(vec(0, 0, 0));
    expect(session.apply()).toBe(true);
    session.rotate(1);
    session.hover(vec(4, 0, 0));
    expect(session.apply()).toBe(true);
    session.hover(null);

    flushFrames();
    const meshes = renderedScene!.children.filter((o): o is InstancedMesh => o instanceof InstancedMesh);
    const benchMesh = meshes.find((m) => m.castShadow && m.count === 2)!;
    const m0 = new Matrix4();
    const m1 = new Matrix4();
    benchMesh.getMatrixAt(0, m0);
    benchMesh.getMatrixAt(1, m1);
    const q0 = new Quaternion();
    const q1 = new Quaternion();
    m0.decompose(new Vector3(), q0, new Vector3());
    m1.decompose(new Vector3(), q1, new Vector3());
    expect(Math.abs(q0.angleTo(q1) - Math.PI / 2)).toBeLessThan(1e-4);

    // 仅确认第一件长椅的占格，第二件未确认的边框颜色必须与已确认不同。
    const first = [...session.state.plan.pieces.values()][0]!;
    const firstBox = session.state.plan.boxOf(first);
    session.setSite({ confirmed: [firstBox], empty: [] });
    flushFrames();
    const frameMesh = meshes.find((m) => m.renderOrder === 2)!;
    const confirmedColor = new Color();
    const unconfirmedColor = new Color();
    frameMesh.getColorAt(0, confirmedColor);
    frameMesh.getColorAt(1, unconfirmedColor);
    expect(confirmedColor.getHex()).not.toBe(unconfirmedColor.getHex());

    view.dispose();
    host.remove();
  });
});
