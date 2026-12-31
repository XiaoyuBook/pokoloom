import { CanvasTexture, LinearFilter } from "three";
import type { Stage } from "./world/stage";

/** 一段字：左端和基线的位置、字号。描边让笔画更粗。单位都是网页像素。 */
interface Mark {
  readonly text: string;
  readonly x: number;
  readonly y: number;
  readonly size: number;
  readonly stroke: number;
}
interface Layout {
  readonly marks: readonly Mark[];
  readonly width: number;
  readonly height: number;
}

/** 二到七个汉字：前面的字竖着排成一列或两列，最后一个字放大。地名的末字说的就是地形。 */
const HAN = /^\p{Script=Han}{2,7}$/u;
/** 印在离左上角多远的地方。 */
const MARGIN = 28;

/** 排好岛名。`measure` 量一段字在某个字号下有多宽。 */
export function layoutTitle(
  name: string,
  { width, height }: { readonly width: number; readonly height: number },
  measure: (text: string, size: number) => number,
): Layout {
  const scale = Math.min(1.5, Math.max(0.45, Math.min(width / 1280, height / 800)));
  if (HAN.test(name)) {
    const lead = [...name];
    const last = lead.pop()!;
    const columns = lead.length > 4 ? 2 : 1;
    const rows = Math.ceil(lead.length / columns);
    const size = [0, 96, 84][rows] ?? Math.min(58, Math.round(176 / rows));
    // 小字的首行与大字的字顶对齐，末行与大字的字底对齐。
    const step = rows > 1 ? (170 - size * 0.93) / (rows - 1) : 0;
    const marks = lead.map((text, i) => ({
      text,
      x: (i % columns) * (size + 2) * scale,
      y: (28 + size * 0.93 + Math.floor(i / columns) * step) * scale,
      size: size * scale,
      stroke: 2 * scale,
    }));
    const left = 2 + columns * (size + (columns - 1) * 2);
    marks.push({ text: last, x: left * scale, y: 199 * scale, size: 204 * scale, stroke: 7 * scale });
    return { marks, width: (left + 204) * scale, height: 222 * scale };
  }
  // 其余的名字横着写。写不下先缩小，再折成两行，还写不下就省略。
  const room = Math.min(width * 0.34, 440 * scale);
  const fits = Math.min(72 * scale, (72 * scale * room) / Math.max(1, measure(name, 72 * scale)));
  const size = Math.max(fits, 38 * scale, 20);
  const lines = fits >= size ? [name] : wrap(name, room, (text) => measure(text, size));
  return {
    marks: lines.map((text, i) => ({
      text,
      x: 0,
      y: (i * 1.18 + 0.96) * size + 12 * scale,
      size,
      stroke: size * 0.03,
    })),
    width: Math.max(...lines.map((text) => measure(text, size))),
    height: (lines.length * 1.18 + 0.1) * size + 12 * scale,
  };
}

/** 最多两行，优先在空格、连字符或下划线处换行。按看到的字来切，不会把表情切成两半。 */
function wrap(name: string, room: number, measure: (text: string) => number): string[] {
  const letters = Array.from(new Intl.Segmenter().segment(name), ({ segment }) => segment);
  const part = (from: number, to?: number) => letters.slice(from, to).join("").trim();
  /** 从 `from` 起，连同 `end` 最多写得下到哪里。 */
  const fit = (from: number, end = "") => {
    let to = letters.length;
    while (to > from + 1 && measure(part(from, to) + end) > room) to--;
    return to;
  };
  const most = fit(0);
  const breakAt = Math.max(...[" ", "-", "_"].map((mark) => letters.lastIndexOf(mark, most - 1))) + 1;
  const first = breakAt > most / 3 ? breakAt : most;
  const lines = [part(0, first)];
  if (part(first)) lines.push(fit(first) < letters.length ? `${part(first, fit(first, "…"))}…` : part(first));
  return lines;
}

type Watcher = (edge: { readonly right: number; readonly bottom: number }) => void;

/** 印在海面上的岛名。画成一张图交给海面和天空的着色器，岛和云因此会挡住它。 */
export class Title {
  readonly #stage: Stage;
  #texture: CanvasTexture | null = null;
  #name = "";
  #edge = { right: 0, bottom: 0 };
  readonly #watchers = new Set<Watcher>();

  constructor(stage: Stage) {
    this.#stage = stage;
  }
  /** 右边和下边到哪里。马上告诉一次，之后每次变动再告诉。 */
  watch(listener: Watcher): () => void {
    this.#watchers.add(listener);
    listener(this.#edge);
    return () => void this.#watchers.delete(listener);
  }

  /** 画面有多大、此刻每个网页像素画几个像素。着色器靠它找到岛名印在哪里，画面的清晰度一变就要告诉它。 */
  fit(size: { readonly width: number; readonly height: number }, ratio: number): void {
    this.#stage.screen.value.set(size.width * ratio, size.height * ratio, ratio);
  }

  /** `ratio` 是字画得多清晰：每个网页像素几个像素。 */
  draw(name: string, size: { readonly width: number; readonly height: number }, ratio: number, font: string): void {
    this.#name = name;
    const { inkMap, inkBox } = this.#stage;
    const canvas = document.createElement("canvas");
    const context = canvas.getContext("2d")!;
    const face = (px: number) => `700 ${px}px ${font}`;
    const { marks, width, height } = layoutTitle(name, size, (text, px) => {
      context.font = face(px);
      return context.measureText(text).width;
    });
    this.#edge = { right: MARGIN + width, bottom: height };
    for (const watcher of this.#watchers) watcher(this.#edge);
    // 四周留一点，描边不会被切掉。
    const pad = 8;
    canvas.width = Math.max(1, Math.ceil((width + pad * 2) * ratio));
    canvas.height = Math.max(1, Math.ceil((height + pad * 2) * ratio));
    context.scale(ratio, ratio);
    context.translate(pad, pad);
    context.lineJoin = "round";
    for (const { text, x, y, size: px, stroke } of marks) {
      context.font = face(px);
      context.lineWidth = stroke;
      context.strokeText(text, x, y);
      context.fillText(text, x, y);
    }
    this.#texture?.dispose();
    this.#texture = new CanvasTexture(canvas);
    this.#texture.minFilter = this.#texture.magFilter = LinearFilter;
    this.#texture.generateMipmaps = false;
    inkMap.value = this.#texture;
    inkBox.value.set(MARGIN - pad, -pad, canvas.width / ratio, canvas.height / ratio);
  }
  /** 画面的大小或精细程度变了，照原来的名字重画。 */
  redraw(size: { readonly width: number; readonly height: number }, ratio: number, font: string): void {
    this.draw(this.#name, size, ratio, font);
  }
  dispose(): void {
    this.#texture?.dispose();
  }
}
