import type { StickSide } from "./client.ts";
import { STAMP, STAMP_BLANK, STAMP_RAIL } from "./layout.ts";
import { PAD_SIZES, type PadSize } from "./settings.ts";

/**
 * 悬浮窗的版面，单位为像素：一小版邮票。上排四枚小票是肩键，中间两枚大票是左右两半手柄，
 * 底下一条白边写字，右端撕得下来的一枚是急停。接缝上的齿孔都是透空的，看得到下面的画面。
 */

/** 以孔距计的位置。孔心都落在格点上，相邻两枚的孔因此对得齐。 */
type Cell = readonly [left: number, top: number, right: number, bottom: number];

interface Gauge {
  /** 横着有几个孔距，须是 4 的倍数。 */
  readonly columns: number;
  /** 上排、大票、白边各高几个孔距。 */
  readonly rows: readonly [shoulders: number, halves: number, foot: number];
  /** 急停宽几个孔距。 */
  readonly stop: number;
  /** 孔的半径。 */
  readonly hole: number;
  /** 票面四周留的白边。 */
  readonly rim: number;
}
const GAUGES: Record<PadSize, Gauge> = {
  s: { columns: 20, rows: [3, 11, 3], stop: 5, hole: 2.4, rim: 4 },
  m: { columns: 20, rows: [3, 12, 3], stop: 5, hole: 3, rim: 5.5 },
  l: { columns: 28, rows: [4, 17, 3], stop: 6, hole: 3, rim: 6 },
};
/** 窗口比纸大一圈，留给影子。 */
const MARGIN = { x: 2, top: 1, bottom: 4 } as const;

export interface Box {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}
/** 一枚大票。 */
export interface HalfStamp {
  readonly face: Box;
  /** 里侧的滑轨，从上到下。 */
  readonly rail: Box;
  /** 印的图的左上角。 */
  readonly print: { readonly x: number; readonly y: number };
  /** 撕下来时的整枚。 */
  readonly torn: string;
}
export interface Sheet {
  readonly width: number;
  readonly height: number;
  /** 整张纸。 */
  readonly paper: string;
  /** 四枚小票的票面，从左到右。 */
  readonly shoulders: readonly Box[];
  readonly halves: Readonly<Record<StickSide, HalfStamp>>;
  /** 大票上印的图放大多少。 */
  readonly scale: number;
  /** 左边大票上空着的一处，中心在这里。 */
  readonly blank: { readonly x: number; readonly y: number };
  /** 底下的白边。`paper` 是写字的那一段，不含急停。 */
  readonly foot: Box & { readonly paper: string };
  readonly stop: Box;
}

export const SHEETS = Object.fromEntries(
  (Object.keys(GAUGES) as PadSize[]).map((size) => [size, layOut(size)]),
) as Record<PadSize, Sheet>;

function layOut(size: PadSize): Sheet {
  const [width, height] = PAD_SIZES[size];
  const { columns, rows, stop, hole, rim } = GAUGES[size];
  const [upper, lower, end] = [rows[0], rows[0] + rows[1], rows[0] + rows[1] + rows[2]];
  const middle = columns / 2;
  const across = (i: number) => round(MARGIN.x + (i * (width - MARGIN.x * 2)) / columns);
  const down = (j: number) => round(MARGIN.top + (j * (height - MARGIN.top - MARGIN.bottom)) / end);

  /** 四边打了孔的一枚，四角也各有一个孔。 */
  const perforated = ([left, top, right, bottom]: Cell) => {
    const [x0, y0, x1, y1] = [across(left), down(top), across(right), down(bottom)];
    const bite = (x: number, y: number) => `A${hole} ${hole} 0 0 0 ${round(x)} ${round(y)}`;
    let path = `M${round(x0 + hole)} ${y0}`;
    for (let i = left + 1; i < right; i++) path += `H${round(across(i) - hole)}${bite(across(i) + hole, y0)}`;
    path += `H${round(x1 - hole)}${bite(x1, y0 + hole)}`;
    for (let j = top + 1; j < bottom; j++) path += `V${round(down(j) - hole)}${bite(x1, down(j) + hole)}`;
    path += `V${round(y1 - hole)}${bite(x1 - hole, y1)}`;
    for (let i = right - 1; i > left; i--) path += `H${round(across(i) + hole)}${bite(across(i) - hole, y1)}`;
    path += `H${round(x0 + hole)}${bite(x0, y1 - hole)}`;
    for (let j = bottom - 1; j > top; j--) path += `V${round(down(j) + hole)}${bite(x0, down(j) - hole)}`;
    return `${path}V${round(y0 + hole)}${bite(x0 + hole, y0)}Z`;
  };
  const punch = (i: number, j: number) =>
    `M${round(across(i) - hole)} ${down(j)}a${hole} ${hole} 0 1 0 ${hole * 2} 0a${hole} ${hole} 0 1 0 ${-hole * 2} 0Z`;
  const box = ([left, top, right, bottom]: Cell, inset = 0): Box => ({
    x: round(across(left) + inset),
    y: round(down(top) + inset),
    width: round(across(right) - across(left) - inset * 2),
    height: round(down(bottom) - down(top) - inset * 2),
  });
  const between = (from: number, to: number) => Array.from({ length: to - from - 1 }, (_, i) => from + 1 + i);
  const joints = [
    ...[upper, lower].flatMap((j) => between(0, columns).map((i) => punch(i, j))),
    ...[middle / 2, middle, middle * 1.5].flatMap((i) => between(0, upper).map((j) => punch(i, j))),
    ...between(upper, lower).map((j) => punch(middle, j)),
    ...between(lower, end).map((j) => punch(columns - stop, j)),
  ];

  const cells = { left: [0, upper, middle, lower], right: [middle, upper, columns, lower] } as const;
  const inked = box(cells.left, rim);
  const scale = Math.min(inked.width / STAMP.width, inked.height / STAMP.height);
  const half = (side: StickSide): HalfStamp => {
    const face = box(cells[side], rim);
    const [across, down] = [face.width - STAMP.width * scale, face.height - STAMP.height * scale];
    // 横着有富余时，两边印的图都靠里，滑轨上的键才紧挨着接缝。
    const print = { x: face.x + (side === "left" ? across : 0), y: face.y + down / 2 };
    const thick = round(STAMP_RAIL * scale);
    const rail = { ...face, x: side === "left" ? round(face.x + face.width - thick) : face.x, width: thick };
    return { face, rail, print, torn: perforated(cells[side]) };
  };
  const [left, right] = [half("left"), half("right")];
  return {
    width,
    height,
    paper: perforated([0, 0, columns, end]) + joints.join(""),
    shoulders: [0, 1, 2, 3].map((i) => box([(i * middle) / 2, 0, ((i + 1) * middle) / 2, upper], rim)),
    halves: { left, right },
    scale,
    blank: { x: left.print.x + STAMP_BLANK.x * scale, y: left.print.y + STAMP_BLANK.y * scale },
    foot: { ...box([0, lower, columns, end]), paper: perforated([0, lower, columns - stop, end]) },
    stop: box([columns - stop, lower, columns, end]),
  };
}

function round(value: number): number {
  return Math.round(value * 100) / 100;
}
