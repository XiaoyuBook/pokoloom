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

/** 从重要的开始放，与已经放下的重叠就不显示。返回要显示的。 */
export function declutter<T extends Label>(labels: readonly T[]): Set<T> {
  const shown = new Set<T>();
  for (const label of labels.toSorted((a, b) => b.weight - a.weight || a.depth - b.depth)) {
    if (![...shown].some((other) => overlaps(label, other))) shown.add(label);
  }
  return shown;
}
