import {
  AmbientLight,
  DirectionalLight,
  HemisphereLight,
  Matrix4,
  OrthographicCamera,
  Scene,
  Vector3,
  type WebGLRenderer,
} from "three";
import type { Placeable } from "../core";
import { Batch } from "./Batch";
import type { Looks } from "./Looks";
import type { Stage } from "./world/stage";

/** 缩略图的边长，单位为像素。 */
const SIDE = 128;
/** 留在内存里的张数，超过后从最久没用的开始丢。 */
const KEEP = 300;
/** 每帧最多画几张，列表快速滚动时画面不会卡住。 */
const PER_FRAME = 3;

/**
 * 物件的三维缩略图，图标包里没有图标时用在列表和快捷栏里。
 * 借用主画面的画布：每帧先在角上画几张，取走以后再画正式的画面，看不到中间过程。
 * 图片以 `blob:` 地址给出，桌面端的安全策略不允许 `data:` 图片。
 */
export class Portraits {
  readonly #looks: Looks;
  readonly #stage: Stage;
  readonly #invalidate: () => void;
  readonly #scene = new Scene();
  readonly #sun = new DirectionalLight("#fff3dc", 2.75);
  readonly #camera = new OrthographicCamera();
  readonly #canvas = document.createElement("canvas");
  /** 按最近使用排序，最久没用的在前。值是图片地址，不用了必须释放。 */
  readonly #done = new Map<string, string>();
  /** 画完正在转成图片的，值用来认出是不是最近一次画的。 */
  readonly #developing = new Map<string, symbol>();
  readonly #users = new Map<string, { readonly placeable: Placeable; readonly notify: Set<() => void> }>();
  /** 等着画的。后来的先画：快速滚动时，最后停下的位置最先显示。 */
  readonly #waiting = new Set<string>();

  constructor(looks: Looks, stage: Stage, invalidate: () => void) {
    this.#looks = looks;
    this.#stage = stage;
    this.#invalidate = invalidate;
    this.#canvas.width = this.#canvas.height = SIDE;
    this.#sun.position.set(-3, 6, 5);
    this.#sun.castShadow = true;
    this.#scene.add(this.#sun, new HemisphereLight("#cfeaff", "#c9b48a", 1.7), new AmbientLight("#fff8ec", 0.7));
  }

  /** 与主画面的灯光同样多、同样投不投影子，着色器不必另外编译一份。 */
  set casting(on: boolean) {
    this.#sun.castShadow = on;
  }

  /** 开始显示一件物件的缩略图，画好后调用 `notify`。不再显示时必须调用返回的函数。 */
  acquire(placeable: Placeable, notify: () => void): () => void {
    const { id } = placeable;
    const user = this.#users.get(id) ?? { placeable, notify: new Set<() => void>() };
    this.#users.set(id, user);
    user.notify.add(notify);
    const url = this.#done.get(id);
    if (url !== undefined) {
      this.#done.delete(id);
      this.#done.set(id, url);
    } else if (!this.#developing.has(id)) {
      this.#request(id);
    }
    return () => {
      user.notify.delete(notify);
      if (user.notify.size > 0) return;
      this.#users.delete(id);
      this.#waiting.delete(id);
    };
  }
  /** 还没画好时为 null。 */
  peek(id: string): string | null {
    return this.#done.get(id) ?? null;
  }

  /** 外观变了，正在显示的重画。不指明时全部重画。 */
  refresh(ids?: ReadonlySet<string>): void {
    for (const id of ids ?? [...this.#done.keys(), ...this.#developing.keys()]) this.#drop(id);
    for (const id of this.#users.keys()) {
      if (!this.#done.has(id) && !this.#developing.has(id)) this.#request(id);
    }
  }
  dispose(): void {
    for (const id of [...this.#done.keys(), ...this.#developing.keys()]) this.#drop(id);
    this.#users.clear();
    this.#waiting.clear();
  }

  /** 画几张等着的。必须在主画面之前调用。 */
  draw(renderer: WebGLRenderer): void {
    const { domElement: canvas, shadowMap } = renderer;
    const context = this.#canvas.getContext("2d");
    if (this.#waiting.size === 0 || !context || Math.min(canvas.width, canvas.height) < SIDE) return;
    // 缩略图里的东西不在岛上：不切、不淡化、不摆动，也不算岛上的水和影子；总在白天，夜里也看得清颜色。
    const { ceiling, focus, breeze, night, wet, baked } = this.#stage;
    const kept = [ceiling.value, focus.value, breeze.value, night.value, wet.value, baked.value] as const;
    [ceiling.value, focus.value, breeze.value, night.value, wet.value, baked.value] = [1e4, 0, 0, 0, 0, 0];
    // 这里不画阴影，主画面要更新的阴影留到主画面再画。
    const shadows = shadowMap.needsUpdate;
    shadowMap.needsUpdate = false;
    const side = SIDE / renderer.getPixelRatio();
    renderer.setViewport(0, 0, side, side);
    renderer.setScissor(0, 0, side, side);
    renderer.setScissorTest(true);
    renderer.setClearAlpha(0);

    const batch = [...this.#waiting].slice(-PER_FRAME).reverse();
    for (const id of batch) {
      this.#waiting.delete(id);
      const user = this.#users.get(id);
      if (!user) continue;
      this.#shoot(renderer, user.placeable);
      context.clearRect(0, 0, SIDE, SIDE);
      context.drawImage(canvas, 0, canvas.height - SIDE, SIDE, SIDE, 0, 0, SIDE, SIDE);
      this.#develop(id);
    }

    renderer.setScissorTest(false);
    renderer.setClearAlpha(1);
    const { width, height } = canvas;
    renderer.setViewport(0, 0, width / renderer.getPixelRatio(), height / renderer.getPixelRatio());
    shadowMap.needsUpdate = shadows;
    [ceiling.value, focus.value, breeze.value, night.value, wet.value, baked.value] = kept;
    if (this.#waiting.size > 0) this.#invalidate();
  }

  /** 把刚画好的转成图片。画布随后可以接着画下一张。 */
  #develop(id: string): void {
    const turn = Symbol(id);
    this.#developing.set(id, turn);
    this.#canvas.toBlob((blob) => {
      // 等待期间外观又变了，或者画面已经关掉。
      if (this.#developing.get(id) !== turn) return;
      this.#developing.delete(id);
      if (!blob) return;
      this.#done.set(id, URL.createObjectURL(blob));
      this.#trim();
      for (const notify of [...(this.#users.get(id)?.notify ?? [])]) notify();
    });
  }
  #drop(id: string): void {
    this.#developing.delete(id);
    const url = this.#done.get(id);
    if (url === undefined) return;
    this.#done.delete(id);
    URL.revokeObjectURL(url);
  }

  #request(id: string): void {
    this.#waiting.delete(id);
    this.#waiting.add(id);
    this.#invalidate();
  }
  #trim(): void {
    for (const id of [...this.#done.keys()]) {
      if (this.#done.size <= KEEP) return;
      if (!this.#users.has(id)) this.#drop(id);
    }
  }

  #shoot(renderer: WebGLRenderer, placeable: Placeable): void {
    const { parts, color, skin, accent } = this.#looks.of(placeable);
    const batch = new Batch(this.#scene, parts, (mesh) => {
      mesh.receiveShadow = false;
    });
    batch.add(0, STILL, color, { born: -1e3, skin, accent });
    // 从右前上方看，取景刚好装下整件东西。
    const [min, max] = [new Vector3(Infinity, Infinity, Infinity), new Vector3(-Infinity, -Infinity, -Infinity)];
    for (const { geometry } of parts) {
      geometry.computeBoundingBox();
      const box = geometry.boundingBox!;
      for (let i = 0; i < 8; i++) {
        const corner = new Vector3(
          i & 1 ? box.max.x : box.min.x,
          i & 2 ? box.max.y : box.min.y,
          i & 4 ? box.max.z : box.min.z,
        ).applyMatrix4(VIEW);
        min.min(corner);
        max.max(corner);
      }
    }
    const half = (Math.max(max.x - min.x, max.y - min.y) / 2) * 1.06;
    const [x, y] = [(min.x + max.x) / 2, (min.y + max.y) / 2];
    const camera = this.#camera;
    Object.assign(camera, { left: x - half, right: x + half, top: y + half, bottom: y - half });
    Object.assign(camera, { near: -max.z - 1, far: -min.z + 1 });
    camera.matrixAutoUpdate = false;
    camera.matrix.copy(VIEW).invert();
    camera.updateMatrixWorld(true);
    camera.updateProjectionMatrix();
    renderer.render(this.#scene, camera);
    batch.dispose();
  }
}

const STILL = new Matrix4();
const VIEW = new Matrix4()
  .lookAt(new Vector3(0.52, 0.62, 1), new Vector3(), new Vector3(0, 1, 0))
  .invert();
