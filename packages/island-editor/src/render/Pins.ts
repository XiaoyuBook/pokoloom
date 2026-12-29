import { type PerspectiveCamera, Vector3 } from "three";
import type { Insets } from "./CameraRig";
import { type Label, declutter, dodge } from "./declutter";

interface Pin {
  /** 可以待的地方，排在前面的优先。 */
  readonly spots: readonly Vector3[];
  /** 箭头指的方向。 */
  readonly heading: Vector3 | null;
  readonly weight: number;
}

/** 画面上被别的东西占着的一块，单位是像素。 */
export interface Taken {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
}

/** 箭头按钮的半径。 */
const EDGE = 19;

/**
 * 钉在三维位置上的网页元素，分两种：
 * - 给了 `heading` 的是箭头按钮，以中心定位。它在画面上的方向写进 `--pl-turn`，朝右为 0，顺时针为正。
 *   落在面板或 {@link keepClear} 的地方底下时换一处待着；处处都被挡住就不显示，免得露出半个，或者点不到。
 * - 其余是文字，只有一处，以底边中点定位。互相挡住时只显示 `weight` 大的，相同时显示离镜头近的。
 *   `weight` 是 `Infinity` 的一直显示，被挡住或者伸到画面外时，挪到最近的空处。
 */
export class Pins {
  readonly #pins = new Map<HTMLElement, Pin>();
  readonly #taken = new Set<Label>();
  #changed = true;

  /** 返回的函数用来取下。 */
  add(element: HTMLElement, spots: readonly Vector3[], heading: Vector3 | null = null, weight = 0): () => void {
    this.#pins.set(element, { spots, heading, weight });
    this.#changed = true;
    return () => {
      this.#pins.delete(element);
      this.#changed = true;
    };
  }
  /** 画面上这一块有别的东西，和它重叠的让开或者不显示，焦点所在的除外。返回的函数用来取消。 */
  keepClear({ left, top, width, height }: Taken): () => void {
    const box = { x: left + width / 2, y: top + height, width, height, weight: Number.MAX_VALUE, depth: 0 };
    this.#taken.add(box);
    this.#changed = true;
    return () => {
      this.#taken.delete(box);
      this.#changed = true;
    };
  }
  /** 镜头直接换了位置，下一帧重新摆放。 */
  touch(): void {
    this.#changed = true;
  }
  get stale(): boolean {
    return this.#changed;
  }

  /** 按当前镜头重新摆放。元素自身以左上角为原点，由样式对齐到定位点。 */
  place(camera: PerspectiveCamera, width: number, height: number, insets: Insets): void {
    this.#changed = false;
    const point = new Vector3();
    const project = (at: Vector3) => {
      point.copy(at).project(camera);
      return {
        x: ((point.x + 1) / 2) * width,
        y: ((1 - point.y) / 2) * height,
        depth: point.z,
        inView: point.z < 1 && Math.abs(point.x) < 1.1 && Math.abs(point.y) < 1.1,
      };
    };
    const taken = [...this.#taken];
    const area = { left: insets.left, right: width - insets.right, top: insets.top, bottom: height - insets.bottom };
    const covered = ({ x, y }: { x: number; y: number }) =>
      x < insets.left + EDGE ||
      x > width - insets.right - EDGE ||
      y < insets.top + EDGE ||
      y > height - insets.bottom - EDGE ||
      taken.some((box) => Math.abs(x - box.x) < box.width / 2 + EDGE && y > box.y - box.height - EDGE && y < box.y + EDGE);
    // 先把尺寸量完再改样式，浏览器只排一次版。
    const pinned = [...this.#pins].map(([element, { spots, heading, weight }]) => {
      const focused = element.contains(document.activeElement);
      const places = spots.map((at) => ({ at, ...project(at) }));
      const free = heading ? places.find((place) => place.inView && !covered(place)) : undefined;
      const label = {
        element,
        heading,
        focused,
        free: free !== undefined,
        weight: focused ? Infinity : weight,
        width: element.offsetWidth,
        height: element.offsetHeight,
        ...(free ?? places[0]!),
      };
      return weight === Infinity ? { ...dodge(label, taken, area), inView: true } : label;
    });
    const texts = declutter<Label>([...taken, ...pinned.filter((one) => !one.heading && one.inView)]);
    for (const one of pinned) {
      const { element, at, heading, focused, x, y } = one;
      const shown = heading ? one.free : texts.has(one);
      // 焦点所在的只变透明。隐藏的话浏览器会收走焦点，键盘操作就断了。
      element.style.visibility = shown || focused ? "visible" : "hidden";
      element.style.opacity = shown ? "" : "0";
      if (!shown && !focused) continue;
      element.style.transform = `translate(${x.toFixed(1)}px, ${y.toFixed(1)}px)`;
      if (!heading) continue;
      const to = project(at.clone().add(heading));
      element.style.setProperty("--pl-turn", `${Math.atan2(to.y - y, to.x - x).toFixed(3)}rad`);
    }
  }
}
