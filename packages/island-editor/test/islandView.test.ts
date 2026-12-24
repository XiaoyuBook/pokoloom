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
});
