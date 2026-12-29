/** 画面上的一块文字，以底边中点定位，单位为像素。 */
export interface Label {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  /** 互相挡住时留下大的。 */
  readonly weight: number;
  /** 离镜头的远近，`weight` 相同时留下近的。 */
  readonly depth: number;
}

/** 四周的留白可以重叠这么多。 */
const SLACK = 4;

const overlaps = (a: Label, b: Label): boolean =>
  Math.abs(a.x - b.x) < (a.width + b.width) / 2 - SLACK &&
  a.y - a.height < b.y - SLACK &&
  b.y - b.height < a.y - SLACK;

/** 能放文字的范围，单位为像素。 */
export interface Area {
  readonly left: number;
  readonly right: number;
  readonly top: number;
  readonly bottom: number;
}

const clamp = (value: number, least: number, most: number) => Math.max(least, Math.min(most, value));

/** 挪到 `area` 里离原处最近、又不和 `taken` 重叠的地方。没有这样的地方时，只挪进 `area`。 */
export function dodge<T extends Label>(label: T, taken: readonly Label[], area: Area): T {
  const { width, height } = label;
  // 最近的空处要么和原处横竖对齐，要么紧挨着某一块。
  const xs = taken.flatMap((one) => [-1, 1].map((side) => one.x + (side * (one.width + width)) / 2));
  const ys = taken.flatMap((one) => [one.y - one.height, one.y + height]);
  const places = [label.x, ...xs].flatMap((x) =>
    [label.y, ...ys].map((y) => ({
      ...label,
      x: clamp(x, area.left + width / 2, area.right - width / 2),
      y: clamp(y, area.top + height, area.bottom),
    })),
  );
  const far = ({ x, y }: Label) => Math.hypot(x - label.x, y - label.y);
  const free = places.filter((place) => !taken.some((one) => overlaps(place, one)));
  return free.toSorted((a, b) => far(a) - far(b))[0] ?? places[0]!;
}

/** 从重要的开始放，与已经放下的重叠就不显示。返回要显示的。 */
export function declutter<T extends Label>(labels: readonly T[]): Set<T> {
  const shown = new Set<T>();
  for (const label of labels.toSorted((a, b) => b.weight - a.weight || a.depth - b.depth)) {
    if (![...shown].some((other) => overlaps(label, other))) shown.add(label);
  }
  return shown;
}
