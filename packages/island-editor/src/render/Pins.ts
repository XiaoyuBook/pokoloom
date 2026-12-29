import { type PerspectiveCamera, Vector3 } from "three";
import type { Insets } from "./CameraRig";
import { type Label, declutter } from "./declutter";

interface Pin {
  readonly at: Vector3;
  /** 元素要指向的另一个位置，例如箭头所指的方向。 */
  readonly toward: Vector3 | null;
  readonly weight: number;
}

/** 画面上固定的一块，单位是像素。 */
export interface Note {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
}

/** 箭头按钮的半径。 */
const EDGE = 19;

/**
 * 钉在三维位置上的网页元素，分两种：
 * - 给了 `toward` 的是箭头按钮，以中心定位。它在画面上的方向写进 `--pl-turn`，朝右为 0，顺时针为正。
 *   落在面板底下时不显示，免得露出半个。
 * - 其余是文字，以底边中点定位。互相挡住时只显示 `weight` 大的，相同时显示离镜头近的。
 */
export class Pins {
  readonly #pins = new Map<HTMLElement, Pin>();
  #note: Label | null = null;
  #changed = true;

  /** 返回的函数用来取下。 */
  add(element: HTMLElement, at: Vector3, toward: Vector3 | null = null, weight = 0): () => void {
    this.#pins.set(element, { at, toward, weight });
    this.#changed = true;
    return () => {
      this.#pins.delete(element);
      this.#changed = true;
    };
  }
  /** 固定印在画面上的说明。文字和它重叠时不显示，焦点所在的除外。 */
  keepClear(note: Note | null): void {
    this.#note = note && {
      x: note.left + note.width / 2,
      y: note.top + note.height,
      width: note.width,
      height: note.height,
      weight: Number.MAX_VALUE,
      depth: 0,
    };
    this.#changed = true;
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
    // 先把尺寸量完再改样式，浏览器只排一次版。
    const spots = [...this.#pins].map(([element, { at, toward, weight }]) => {
      const focused = element.contains(document.activeElement);
      return {
        element,
        toward,
        focused,
        weight: focused ? Infinity : weight,
        width: element.offsetWidth,
        height: element.offsetHeight,
        ...project(at),
      };
    });
    const labels = spots.filter((s) => !s.toward && s.inView);
    const texts = declutter<Label>(this.#note ? [this.#note, ...labels] : labels);
    for (const spot of spots) {
      const { element, toward, focused, x, y } = spot;
      const covered =
        x < insets.left + EDGE ||
        x > width - insets.right - EDGE ||
        y < insets.top + EDGE ||
        y > height - insets.bottom - EDGE;
      const shown = toward ? spot.inView && !covered : texts.has(spot);
      // 焦点所在的只变透明。隐藏的话浏览器会收走焦点，键盘操作就断了。
      element.style.visibility = shown || focused ? "visible" : "hidden";
      element.style.opacity = shown ? "" : "0";
      if (!shown && !focused) continue;
      element.style.transform = `translate(${x.toFixed(1)}px, ${y.toFixed(1)}px)`;
      if (!toward) continue;
      const to = project(toward);
      element.style.setProperty("--pl-turn", `${Math.atan2(to.y - y, to.x - x).toFixed(3)}rad`);
    }
  }
}
