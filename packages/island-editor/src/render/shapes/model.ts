import { BoxGeometry, type BufferGeometry, Color, CylinderGeometry, Vector3 } from "three";
import { type Finish, combine, facets, finish, lump, roundBox, tube } from "../world/sculpt";
import type { Tile } from "../world/tiles";

/** 占地的宽、高、深。 */
export interface Size {
  readonly w: number;
  readonly h: number;
  readonly d: number;
}
/** 屋顶上瓦的样式：圆瓦、凹凸瓦、石板、鳞片，以及没有瓦的薄棚布。 */
export type Roofing = "barrel" | "roll" | "slab" | "scale" | "cloth";
/** 以占地的底面中心为原点，正面朝 +z。 */
export type Builder = (size: Size, tile: Tile, roofing?: Roofing) => BufferGeometry;
export type Triple = readonly [number, number, number];

const surface = (tile?: Tile, grain?: number): Finish => ({
  color: "#ffffff",
  ...(tile && { tile }),
  ...(grain !== undefined && { grain }),
});
/** 主色乘以明暗。主色由实例给出：来自涂装、图标或名称。 */
export const main = (tone = 1, tile?: Tile, grain?: number): Finish => ({
  ...surface(tile, grain),
  color: () => new Color().setScalar(tone),
  tint: 1,
});
/** 点缀色乘以明暗：花、果等与主体不同的颜色。 */
export const accent = (tone = 1): Finish => ({ ...main(tone), tint: -1 });
/** 不随主色变化的部件，例如灯光和玻璃。 */
export const fixed = (color: string, tile?: Tile, grain?: number): Finish => ({
  ...surface(tile, grain),
  color,
});
/** 灯光，天黑以后发亮。 */
export const GLOW: Finish = { ...fixed("#ffe9a6"), lit: 1 };
export const CREAM = fixed("#fbf5e6");
export const DARK = fixed("#5c5560");
export const BRASS = fixed("#f3d07a");
export const WOOD = fixed("#b98755", "plank");
export const GLASS = fixed("#c3d9ea", "glass");
/** 窗玻璃，天黑以后透出屋里的灯光。 */
export const PANE: Finish = { ...GLASS, lit: 0.62 };
/** 墙面和衬布：浅色，只带一点主色。 */
export const PALE: Finish = { ...main(), tint: 0.14, color: "#f6eedd" };
export const WATER = fixed("#7fdbe2", "glass", 0.5);

/** 简化盒子的程度：大件用平角，或者全用平角。 */
export type Plain = boolean | "all";
let simpleBoxes: Plain = false;

/** 当前是否处于低面数模式（远处、大量物件或低画质档位）。 */
export const isSimpleBoxes = (): boolean => simpleBoxes !== false;

/** 仅在同步构建期间把圆角盒替换为 12 面盒子：`true` 只换三边不小于 0.9 格的，`"all"` 全换。 */
export function withSimpleBoxes<T>(simple: Plain, run: () => T): T {
  const previous = simpleBoxes;
  simpleBoxes = simple;
  try {
    return run();
  } finally {
    simpleBoxes = previous;
  }
}

/** 由几种基本体拼成一件东西。 */
export class Model {
  readonly #parts: BufferGeometry[] = [];

  /** `at` 是底面中心。 */
  box(size: Triple, at: Triple, how: Finish = main(), radius = 0.05): this {
    const g =
      simpleBoxes === "all" || (simpleBoxes && size[0] >= 0.9 && size[1] >= 0.9 && size[2] >= 0.9)
        ? new BoxGeometry(size[0], size[1], size[2]).translate(at[0], at[1] + size[1] / 2, at[2])
        : roundBox(size, [at[0], at[1] + size[1] / 2, at[2]], radius);
    return this.add(g, how);
  }
  /** 竖直的圆柱，`at` 是底面中心。 */
  drum(top: number, bottom: number, height: number, at: Triple, how: Finish = main(), sides = 14): this {
    const g = new CylinderGeometry(top, bottom, height, sides, 1);
    return this.add(g.translate(at[0], at[1] + height / 2, at[2]), how);
  }
  ball(radius: number, at: Triple, how: Finish = main(), squash = 1, detail = 3): this {
    const { geometry } = lump({ radius, detail, bumps: 1, relief: 0, seed: 0, squash });
    return this.add(geometry.translate(at[0], at[1], at[2]), how);
  }
  rod(from: Triple, to: Triple, radius: number, how: Finish = main(), sides = 7): this {
    const ends = [new Vector3(...from), new Vector3(...to)];
    return this.add(tube(ends, [radius, radius], sides), how);
  }
  /** 上沿是半圆的厚板，正面朝 +z，`at` 是底面中心。门洞和拱窗用它。 */
  arch(width: number, height: number, depth: number, at: Triple, how: Finish = main()): this {
    const r = width / 2;
    const rim = [new Vector3(-r, 0), new Vector3(r, 0)];
    for (let i = 0; i <= 12; i++) {
      const a = (i / 12) * Math.PI;
      rim.push(new Vector3(Math.cos(a) * r, height - r + Math.sin(a) * r));
    }
    const near = rim.map((p) => p.clone().setZ(depth / 2));
    const far = rim.map((p) => p.clone().setZ(-depth / 2));
    const edge = near.map((p, i) => {
      const next = (i + 1) % rim.length;
      return [p, far[i]!, far[next]!, near[next]!];
    });
    return this.add(facets([near, far.toReversed(), ...edge]).translate(at[0], at[1], at[2]), how);
  }
  add(geometry: BufferGeometry, how?: Finish): this {
    this.#parts.push(how ? finish(geometry, how) : geometry);
    return this;
  }
  /** 刚加上的一块，用来再挪动或拉伸。 */
  last(): BufferGeometry {
    return this.#parts.at(-1)!;
  }
  build(): BufferGeometry {
    return combine(this.#parts);
  }
}

/** 沿一条边均匀分布的位置，间隔约一格。数量有上限，再大的物件也不会生成过多面。 */
export const along = (length: number, inset: number): number[] => {
  const count = Math.min(24, Math.max(1, Math.round(length)));
  const span = length - inset * 2;
  return Array.from({ length: count + 1 }, (_, i) => -span / 2 + (span * i) / count);
};
/** 把一条边分成约一格宽的几段，返回各段的中点。 */
export const cells = (length: number): number[] => split(length, Math.min(24, Math.max(1, Math.round(length))));
export const split = (length: number, count: number): number[] =>
  Array.from({ length: count }, (_, i) => -length / 2 + ((i + 0.5) * length) / count);
export const corners = ({ w, d }: Pick<Size, "w" | "d">, inset: number): [number, number][] =>
  [-1, 1].flatMap((x) =>
    [-1, 1].map((z) => [x * (w / 2 - inset), z * (d / 2 - inset)] as [number, number]),
  );
