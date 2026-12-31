import { Group, InstancedMesh, Matrix4, Object3D, Quaternion, Scene, type ShaderMaterial, Vector3 } from "three";
import { vi } from "vitest";
import { type Box, EditorSession, type Plan, type Vec3, vec } from "../src/core";
import type { Insets } from "../src/render/CameraRig";
import { IslandView } from "../src/render/IslandView";
import type { QualityChoice } from "../src/render/Quality";
import { fakeBrowser } from "./fakeBrowser";
import { sampleCatalog } from "./helpers";

// 用真实的画面代码，只有 WebGL 和时钟是假的。每个用例之后要调用 `closeAll`。

export const NONE: Insets = { left: 0, right: 0, top: 0, bottom: 0 };
interface Pixel {
  readonly x: number;
  readonly y: number;
}

const opened = new Set<IslandView>();
export function closeAll(): void {
  for (const view of opened) view.dispose();
  opened.clear();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  vi.restoreAllMocks();
}

export function open(
  session = EditorSession.island(sampleCatalog),
  options: Parameters<typeof fakeBrowser>[0] & {
    readonly size?: { readonly width: number; readonly height: number };
    /** 第一帧之前就是夜里。 */
    readonly night?: boolean;
    /** 画质，不写为自动。 */
    readonly quality?: QualityChoice;
  } = {},
) {
  const browser = fakeBrowser(options);
  const size = { width: options.size?.width ?? 1200, height: options.size?.height ?? 700 };
  const host = document.body.appendChild(document.createElement("div"));
  Object.defineProperty(host, "clientWidth", { get: () => size.width });
  Object.defineProperty(host, "clientHeight", { get: () => size.height });
  const adding = vi.spyOn(Object3D.prototype, "add");
  const view = new IslandView(host, session, options.quality ? { quality: options.quality } : {});
  // 缩略图另有一个场景，里面只有灯。
  const scene = adding.mock.contexts.find(
    (o): o is Scene => o instanceof Scene && o.children.some((child) => child instanceof Group),
  )!;
  adding.mockRestore();
  opened.add(view);
  if (options.night) view.setNight(true);
  browser.run(0.1);
  const canvas = host.querySelector("canvas")!;

  const send = (type: string, { x, y }: Pixel, init: PointerEventInit = {}) =>
    canvas.dispatchEvent(
      new PointerEvent(type, { clientX: x, clientY: y, pointerId: 1, pointerType: "mouse", ...init }),
    );
  /** 规划里的这些点此刻在画面上的哪个像素。看不到的为 null。 */
  const pixels = (points: readonly Vec3[]): (Pixel | null)[] => {
    const marks = points.map(({ x, y, z }) => {
      const mark = document.createElement("i");
      return { mark, unpin: view.pin(mark, vec(x, y, z)) };
    });
    browser.run(0.02);
    return marks.map(({ mark, unpin }) => {
      unpin();
      const at = /translate\((.+)px, (.+)px\)/.exec(mark.style.transform);
      return mark.style.visibility === "visible" && at ? { x: Number(at[1]), y: Number(at[2]) } : null;
    });
  };

  return {
    ...browser,
    session,
    view,
    canvas,
    scene,
    size,
    send,
    resize(width: number, height: number, insets = NONE) {
      Object.assign(size, { width, height });
      view.setInsets(insets);
      browser.resized();
    },
    /** 每个 CSS 像素画几个像素。 */
    sharpness: () => canvas.width / size.width,
    move: (to: Pixel) => send("pointermove", to),
    click(at: Pixel) {
      send("pointermove", at);
      send("pointerdown", at, { button: 0 });
      send("pointerup", at, { button: 0 });
    },
    wheel: ({ x, y }: Pixel, deltaY: number, init: WheelEventInit = {}) =>
      canvas.dispatchEvent(new WheelEvent("wheel", { clientX: x, clientY: y, deltaY, cancelable: true, ...init })),
    pixels,
    pixel: (at: Vec3) => pixels([at])[0]!,
    /** 格子顶面或地面中心的像素。 */
    over: ({ x, y, z }: Vec3) => pixels([vec(x + 0.5, y, z + 0.5)])[0]!,
  };
}
export type Island = ReturnType<typeof open>;

/** 从现在起，每一帧都要画这么多毫秒。 */
export function slowDown(ms: () => number): void {
  const next = (f: FrameRequestCallback) => setTimeout(() => f(performance.now()), ms());
  vi.stubGlobal("requestAnimationFrame", next);
  vi.stubGlobal("cancelAnimationFrame", (id: number) => clearTimeout(id));
}

/** 画面里实际画着的物件与外框，坐标是规划里的。 */
export function drawn({ scene, session }: Island) {
  const { min } = session.state.plan.bounds;
  const pieces: Vec3[] = [];
  const frames: { readonly box: Box; readonly style: number }[] = [];
  /** 红色斜线标出的不能放的地方。 */
  const refused: Box[] = [];
  const at = new Vector3();
  const scale = new Vector3();
  const matrix = new Matrix4();
  scene.traverseVisible((mesh) => {
    if (!(mesh instanceof InstancedMesh) || !mesh.geometry.hasAttribute("info")) return;
    const { uniforms = {} } = mesh.material as Partial<ShaderMaterial>;
    for (let i = 0; i < mesh.count; i++) {
      mesh.getMatrixAt(i, matrix);
      matrix.decompose(at, new Quaternion(), scale);
      const min0 = vec(at.x + min.x, at.y + min.y, at.z + min.z);
      const box = { min: min0, size: vec(scale.x, scale.y, scale.z) };
      if (mesh.castShadow) pieces.push(min0);
      else if (uniforms.confirmed) frames.push({ box, style: mesh.instanceColor!.getX(i) });
      else if (uniforms.hatch?.value === 1) refused.push(box);
    }
  });
  return { pieces, frames, refused };
}

/** 陆地上的格，周围一圈同样高，指着它的中心时不会被旁边挡住。 */
export function flatCells({ terrain, bounds: { min } }: Plan): Vec3[] {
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
