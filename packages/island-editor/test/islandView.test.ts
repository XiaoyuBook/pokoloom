// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CanvasTexture, SpriteMaterial } from "three";
import { EditorSession, Plan, vec } from "../src/core";
import { IslandView } from "../src/render/IslandView";
import { sampleCatalog } from "./helpers";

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
    render(): void {}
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
    vi.stubGlobal("requestAnimationFrame", () => 1);
    vi.stubGlobal("cancelAnimationFrame", () => {});
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((kind) => {
      if (kind !== "2d") return null;
      return {
        font: "",
        textAlign: "center",
        textBaseline: "middle",
        fillStyle: "#000000",
        fillRect: vi.fn(),
        getImageData: () => ({ data: new Uint8ClampedArray([0, 0, 0, 255]) }),
        fillText: vi.fn(),
      } as unknown as CanvasRenderingContext2D;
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

  it("画布点击会确认放置物件，非法位置保留危险预览且不改计划", () => {
    const host = document.createElement("div");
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
    session.choose("furn_bench_2x1x1");
    session.hover(vec(7, 0, 7));
    expect(session.state.preview?.problems.length).toBeGreaterThan(0);
    const before = session.state.plan.pieces.size;
    expect(session.apply()).toBe(false);
    expect(session.state.plan.pieces.size).toBe(before);
    view.dispose();
    host.remove();
  });
});
